const $ = (selector) => document.querySelector(selector);

// One dialog at a time. Tabs that can't present their request yet will see
// it on the next output poll. Never resolve a challenge against current().
export function createSshPrompt({ api, note, copyText, restart }) {
  const dialog = $("#ssh-question"),
    field = $("#ssh-answer");
  let shown = null;
  function valid(entry) {
    const { tab, id } = entry;
    return !tab.destroyed && !tab.closed && !tab.auth && tab.question === id;
  }
  function release() {
    field.value = "";
    $("#ssh-message").textContent = "";
    $("#ssh-fingerprint").textContent = "";
    shown = null;
  }
  field.onkeydown = (e) => {
    if (e.key === "Enter" && !e.isComposing && e.keyCode !== 229) {
      e.preventDefault();
      if (field.reportValidity()) dialog.close("accept");
    }
  };
  dialog.oncancel = (e) => {
    e.preventDefault();
    dialog.close("cancel");
  };
  dialog.onclose = async () => {
    if (!shown) return;
    const entry = shown;
    const { tab, id, trust } = entry;
    if (!valid(entry)) {
      release();
      return;
    }
    const accept = dialog.returnValue === "accept";
    const data = { id, accept };
    if (entry.replace) {
      tab.repairing = true;
      data.rows = tab.term.rows;
      data.cols = tab.term.cols;
    }
    if (accept && !trust) data.value = field.value;
    field.value = "";
    tab.handled = id;
    try {
      const pending = api("/api/session/" + tab.id + "/answer", { data });
      delete data.value;
      const response = await pending;
      if (entry.replace && accept) {
        restart(tab, response);
        return;
      }
      if (!accept) {
        tab.declined = true;
        note("已取消连接");
      } else if (trust) {
        note("已确认主机指纹，正在继续登录…");
      }
    } catch (e) {
      tab.handled = null;
      note(e.message, true);
    } finally {
      tab.repairing = false;
      release();
    }
  };
  $("#ssh-copy").onclick = () => copyText($("#ssh-fingerprint").textContent);
  return async (tab, id) => {
    tab.question = id;
    if (shown?.tab === tab && !valid(shown) && dialog.open) dialog.close("expired");
    if (!id || shown || id === tab.handled || document.querySelector("dialog[open]")) return;
    const entry = { tab, id };
    shown = entry;
    try {
      const result = await api("/api/session/" + tab.id + "/question");
      if (!valid(entry) || result?.id !== id || document.querySelector("dialog[open]")) {
        release();
        return;
      }
      entry.replace = result.kind === "replace";
      const trust = entry.replace || result.kind === "host";
      $("#ssh-old").hidden = !entry.replace;
      $("#ssh-previous").textContent = result.previous || "";
      entry.trust = trust;
      $("#ssh-title").textContent = entry.replace ? "主机指纹已变化" : trust ? "信任此 SSH 主机？" : "SSH 身份验证";
      $("#ssh-destination").textContent = result.destination;
      $("#ssh-message").textContent = entry.replace
        ? "可能是系统重装，也可能是有人冒充服务器。请通过可信控制台核对新指纹。确认后将备份 known_hosts，仅替换此地址和端口的旧记录并重连。"
        : trust
        ? "请与服务器管理员或可信控制台提供的指纹核对。确认后将保存主机密钥，并在当前标签继续登录。"
        : result.message;
      $("#ssh-host-details").hidden = !trust;
      const address = result.host || "";
      const addressLabel = $("#ssh-host");
      const host = address.split(" (")[0];
      const name = address === host + " (" + host + ")" ? host : address;
      addressLabel.hidden =
        result.destination.endsWith("@" + name) ||
        result.destination.endsWith("@" + name.replace(/^\[([^\]]+)\]:/, "$1:"));
      addressLabel.textContent = name;
      $("#ssh-algorithm").textContent = (entry.replace ? "新指纹 · " : "") + (result.algorithm || "");
      $("#ssh-fingerprint").textContent = result.fingerprint || "";
      $("#ssh-input-row").hidden = trust;
      field.disabled = trust;
      field.value = "";
      $("#ssh-accept").textContent = entry.replace ? "信任并重新连接" : trust ? "信任并连接" : "继续登录";
      dialog.returnValue = "cancel";
      dialog.showModal();
      (trust ? $("#ssh-decline") : field).focus();
    } catch (e) {
      release();
      if (valid(entry)) note(e.message, true);
    }
  };
}

// Copy synchronously within the original user gesture whenever possible.
// WebView2 and browser policies can deny the async clipboard permission.
export async function writeClipboard(text, note) {
  if (!text) return;
  try {
    await navigator.clipboard.writeText(text);
    note("已复制");
    return;
  } catch {
    const old = document.activeElement;
    const target = document.querySelector("dialog[open]") || document.body;
    const area = document.createElement("textarea");
    area.className = "clipboard-helper";
    area.value = text;
    area.readOnly = true;
    target.append(area);
    try {
      area.focus({ preventScroll: true });
      area.select();
      if (!document.execCommand("copy")) throw new Error();
      note("已复制");
    } catch {
      note("无法写入剪贴板，请检查系统剪贴板权限。", true);
    } finally {
      area.remove();
      old?.focus({ preventScroll: true });
    }
  }
}

export function createTerminalCopy({ copyText, current, note }) {
  const menu = $("#terminal-menu"),
    button = $("#term-copy");
  let source = null;
  function sync() {
    button.disabled = !current()?.term.hasSelection();
  }
  function hide() {
    source = null;
    menu.hidden = true;
  }
  function copy(tab) {
    if (!tab || tab.destroyed) return;
    const selection = tab.term.getSelection();
    if (selection) copyText(selection);
    else note("请先拖动鼠标选择要复制的文字。");
  }
  function act(action) {
    const tab = source;
    hide();
    if (!tab || tab.destroyed || tab !== current()) return;
    tab.term.focus();
    if (action === "all" || action === "select") tab.term.selectAll();
    if (action === "all" || action === "copy") copy(tab);
    if (action === "all") tab.term.clearSelection();
  }
  for (const el of menu.querySelectorAll("button")) el.onclick = () => act(el.dataset.action);
  button.onclick = () => copy(current());
  document.addEventListener(
    "pointerdown",
    (e) => {
      if (!menu.contains(e.target)) hide();
    },
    true,
  );
  window.addEventListener("blur", hide);
  window.addEventListener("resize", hide);
  menu.onkeydown = (e) => {
    if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      act("cancel");
    }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const items = [...menu.querySelectorAll("button:enabled")];
      items[
        (items.indexOf(document.activeElement) + (e.key === "ArrowDown" ? 1 : -1) + items.length) %
          items.length
      ].focus();
    }
  };
  function bind(tab) {
    const { term, viewport } = tab;
    // xterm 5.5 may omit a selection event on a click after selectAll().
    viewport.addEventListener("pointerup", () => requestAnimationFrame(sync));
    term.onSelectionChange(() => {
      if (tab === current()) sync();
    });
    viewport.addEventListener(
      "contextmenu",
      (e) => {
        e.preventDefault();
        e.stopImmediatePropagation();
        if (tab.destroyed || tab !== current()) return;
        source = tab;
        menu.querySelector('[data-action="copy"]').disabled = !term.hasSelection();
        menu.hidden = false;
        const bounds = viewport.getBoundingClientRect();
        menu.style.left =
          Math.max(4, Math.min(e.clientX || bounds.left + 10, innerWidth - menu.offsetWidth - 6)) + "px";
        menu.style.top =
          Math.max(4, Math.min(e.clientY || bounds.top + 10, innerHeight - menu.offsetHeight - 6)) + "px";
        menu.querySelector("button:enabled").focus({ preventScroll: true });
      },
      true,
    );
    viewport.addEventListener(
      "keydown",
      (e) => {
        if (e.isComposing || e.altKey || e.metaKey || !e.ctrlKey) return;
        const c = e.code === "KeyC" || e.key?.toLowerCase() === "c";
        if ((c && (e.shiftKey || term.hasSelection())) || (e.code === "Insert" && !e.shiftKey)) {
          e.preventDefault();
          e.stopImmediatePropagation();
          if (!e.repeat) copy(tab);
        }
      },
      true,
    );
  }
  return { bind, hide, sync };
}
