// One PTY and one xterm per tab. Layout only changes visibility and geometry.
const $ = (selector) => document.querySelector(selector);
const modes = { single: 1, columns: 2, rows: 2, grid: 4 };

export class PaneLayout {
  mode = "single";
  visible = [];
  focused = 0;
  split = [50, 50];

  reconcile(mode, tabs, active) {
    this.mode = Object.hasOwn(modes, mode) ? mode : "single";
    const size = modes[this.mode];
    const prev = this.visible.filter((s) => tabs.includes(s));
    const next = prev.slice(0, size);
    if (active && !next.includes(active)) {
      const slot = next.length < size ? next.length : Math.min(this.focused, size - 1);
      next[slot] = active;
    }
    for (const s of tabs) {
      if (next.length >= size) break;
      if (!next.includes(s)) next.push(s);
    }
    this.visible = next;
    this.focused = Math.max(next.indexOf(active), 0);
  }

  remove(tab) {
    const i = this.visible.indexOf(tab);
    if (i >= 0) this.visible.splice(i, 1);
    return this.visible[Math.min(this.focused, this.visible.length - 1)];
  }
}

const icons = {
  save: "M4 3h12l4 4v14H4zM8 3v6h7V3M8 21v-7h8v7",
  terminal: "m4 6 6 6-6 6m9 0h7",
  plus: "M12 5v14M5 12h14",
  search: "M17 10.5a6.5 6.5 0 1 1-13 0 6.5 6.5 0 0 1 13 0ZM15 15l5.5 5.5",
  focus: "M4 10V4h6m4 0h6v6M4 14v6h6m4 0h6v-6",
  copy: "M9 8h11v13H9zM5 16H4V3h10v1",
  clear: "m4 13 10-10 7 7-10 10H8l-5-5zM9 8l7 7m-5 5h10",
  power: "M12 2v10m5-7a9 9 0 1 1-10 0",
  reopen: "M20 10a8 8 0 1 0-1 7M20 4v6h-6",
};
for (const mode of Object.keys(modes)) {
  icons[mode] =
    "M3 4h18v16H3z" +
    (["columns", "grid"].includes(mode) ? " M12 4v16" : "") +
    (["rows", "grid"].includes(mode) ? " M3 12h18" : "");
}
export function drawIcons() {
  for (const el of document.querySelectorAll("[data-icon]")) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true");
    const path = document.createElementNS(svg.namespaceURI, "path");
    path.setAttribute("d", icons[el.dataset.icon]);
    svg.append(path);
    el.append(svg);
  }
}

function divider(stage, axis, layout) {
  const handle = document.createElement("div");
  handle.className = "separator axis-" + axis;
  handle.tabIndex = 0;
  handle.setAttribute("role", "separator");
  handle.setAttribute("aria-orientation", axis === "x" ? "vertical" : "horizontal");
  handle.setAttribute("aria-label", axis === "x" ? "调整左右宽度" : "调整上下高度");
  handle.setAttribute("aria-valuemin", 25);
  handle.setAttribute("aria-valuemax", 75);
  let value;
  function update(n) {
    value = Math.round(Math.max(25, Math.min(75, n)));
    layout.split[axis === "x" ? 0 : 1] = value;
    stage.style.setProperty("--" + axis, value + "%");
    handle.setAttribute("aria-valuenow", value);
  }
  update(50);
  handle.onpointerdown = (e) => {
    if (e.button === 0) {
      e.preventDefault();
      handle.setPointerCapture(e.pointerId);
    }
  };
  handle.onpointermove = (e) => {
    if (!handle.hasPointerCapture(e.pointerId)) return;
    const b = stage.getBoundingClientRect();
    update((axis === "x" ? (e.clientX - b.left) / b.width : (e.clientY - b.top) / b.height) * 100);
  };
  handle.ondblclick = () => update(50);
  handle.onkeydown = (e) => {
    const keys = axis === "x" ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
    if (!keys.includes(e.key)) return;
    e.preventDefault();
    update(value + (e.key === keys[0] ? -5 : 5));
  };
  stage.append(handle);
  return update;
}

export function createPanes({ activate, fit, close, choose }) {
  const layout = new PaneLayout();
  const stage = $("#panes");
  const blanks = [];
  const schedule = new Map();
  const refresh = new ResizeObserver((entries) => {
    for (const entry of entries) {
      const tab = entry.target.session;
      if (!tab || tab.destroyed || tab.element.hidden) continue;
      clearTimeout(schedule.get(tab));
      schedule.set(
        tab,
        setTimeout(() => {
          schedule.delete(tab);
          fit(tab);
        }, 60),
      );
    }
  });
  for (let i = 0; i < 4; i++) {
    const blank = document.createElement("button");
    blank.className = "blank-pane";
    blank.textContent = "＋  打开会话";
    blank.hidden = true;
    blank.onclick = choose;
    stage.append(blank);
    blanks.push(blank);
  }
  const setX = divider(stage, "x", layout),
    setY = divider(stage, "y", layout);
  function place(el, i) {
    const cols = ["columns", "grid"].includes(layout.mode) ? 2 : 1;
    el.style.gridColumn = 1 + (i % cols);
    el.style.gridRow = 1 + Math.floor(i / cols);
  }
  return {
    layout,
    resize([x, y] = [50, 50]) {
      setX(x);
      setY(y);
    },
    mount(tab) {
      const box = tab.element,
        bar = document.createElement("div");
      const title = document.createElement("span"),
        dismiss = document.createElement("button");
      const viewport = document.createElement("div");
      viewport.className = "viewport";
      viewport.session = tab;
      bar.className = "pane-bar";
      dismiss.type = "button";
      dismiss.textContent = "×";
      dismiss.onclick = () => close(tab);
      bar.append(title, dismiss);
      box.append(bar, viewport);
      // Do not move the xterm node on focus: native selection and IME must survive.
      const capture = (e) => {
        if (!dismiss.contains(e.target) && !box.hidden) activate(tab, false);
      };
      box.addEventListener("pointerdown", capture, true);
      viewport.addEventListener("focusin", capture);
      bar.onclick = (e) => {
        if (e.target !== dismiss) tab.term.focus();
      };
      tab.title = title;
      tab.dismiss = dismiss;
      tab.viewport = viewport;
      stage.append(box);
      tab.term.open(viewport);
      refresh.observe(viewport);
    },
    unmount(tab) {
      refresh.unobserve(tab.viewport);
      clearTimeout(schedule.get(tab));
      schedule.delete(tab);
      tab.viewport.session = null;
      return layout.remove(tab);
    },
    paint(mode, tabs, active) {
      layout.reconcile(mode, tabs, active);
      stage.hidden = !active;
      stage.dataset.layout = layout.mode;
      for (const el of document.querySelectorAll("[data-layout].tool")) {
        el.setAttribute("aria-pressed", el.dataset.layout === layout.mode);
      }
      for (const [i, el] of blanks.entries()) {
        el.hidden = i >= modes[layout.mode] || !!layout.visible[i];
        if (!el.hidden) place(el, i);
      }
      for (const tab of tabs) {
        const index = layout.visible.indexOf(tab);
        tab.element.hidden = index < 0;
        if (index < 0) continue;
        place(tab.element, index);
        tab.element.classList.toggle("current", tab === active);
        tab.title.textContent =
          index +
          1 +
          "   " +
          (tab.nickname || tab.name) +
          (tab.closed ? " · 已结束" : tab.local ? " · 本地" : "");
        tab.title.title = tab.name;
        tab.dismiss.setAttribute("aria-label", "关闭 " + tab.name);
      }
    },
  };
}

// Search is scoped to a live xterm buffer, never to a second copy of the output.
export function createSearch() {
  const bar = $("#find-bar"),
    q = $("#find-query"),
    counter = $("#find-count");
  let target = null,
    timer;
  const toggled = (id) => $(id).getAttribute("aria-pressed") === "true";
  function hide(focus = false) {
    clearTimeout(timer);
    const old = target;
    target = null;
    if (old?.search && !old.destroyed) {
      old.search.clearDecorations();
      old.term.clearSelection();
    }
    bar.hidden = true;
    counter.textContent = "";
    q.value = "";
    if (focus && old && !old.destroyed) old.term.focus();
  }
  function find(back = false, incremental = false) {
    clearTimeout(timer);
    if (!target) return;
    if (!q.value) {
      target.search.clearDecorations();
      target.term.clearSelection();
      counter.textContent = "";
      return;
    }
    const light = document.documentElement.dataset.theme === "light";
    const opts = {
      incremental,
      caseSensitive: toggled("#find-case"),
      wholeWord: toggled("#find-word"),
      decorations: {
        matchBackground: light ? "#ffeba7" : "#624e23",
        activeMatchBorder: light ? "#986800" : "#ffd172",
        matchOverviewRuler: "#bc993c",
        activeMatchColorOverviewRuler: "#f7b735",
      },
    };
    const found = back ? target.search.findPrevious(q.value, opts) : target.search.findNext(q.value, opts);
    if (!found) counter.textContent = "无匹配";
  }
  q.oninput = () => {
    clearTimeout(timer);
    timer = setTimeout(() => find(false, true), 75);
  };
  bar.onkeydown = (e) => {
    if (e.isComposing) return;
    if (e.key === "Escape") {
      e.preventDefault();
      hide(true);
    }
    if (e.key === "Enter" && e.target === q) {
      e.preventDefault();
      find(e.shiftKey);
    }
  };
  for (const el of [$("#find-case"), $("#find-word")])
    el.onclick = () => {
      el.setAttribute("aria-pressed", el.getAttribute("aria-pressed") !== "true");
      find(false, true);
      q.focus();
    };
  $("#find-next").onclick = () => find();
  $("#find-prev").onclick = () => find(true);
  $("#find-close").onclick = () => hide(true);
  return {
    hide,
    open(tab) {
      if (!tab) return;
      if (!tab.search) {
        tab.search = new window.SearchAddon.SearchAddon({ highlightLimit: 500 });
        tab.term.loadAddon(tab.search);
        tab.search.onDidChangeResults(({ resultIndex, resultCount }) => {
          if (target === tab && q.value)
            counter.textContent =
              resultCount > 0 ? (resultIndex < 0 ? "–" : resultIndex + 1) + " / " + resultCount : "无匹配";
        });
      }
      target = tab;
      bar.hidden = false;
      const selection = tab.term.getSelection();
      if (selection && !/[\r\n]/.test(selection) && selection.length <= 256) q.value = selection;
      q.focus();
      q.select();
      if (q.value) find(false, true);
    },
  };
}

export function createPalette() {
  const dialog = $("#palette"),
    input = $("#palette-query"),
    list = $("#palette-items");
  let items = [],
    selected = 0;
  function pick(i) {
    const hit = items[i];
    if (!hit) return;
    dialog.close();
    hit.run();
  }
  function highlight(i) {
    if (!items.length) return;
    list.children[selected]?.setAttribute("aria-selected", "false");
    selected = (i + items.length) % items.length;
    const row = list.children[selected];
    row.setAttribute("aria-selected", "true");
    row.scrollIntoView({ block: "nearest" });
    input.setAttribute("aria-activedescendant", row.id);
  }
  function draw(actions) {
    const words = input.value.toLowerCase().trim().split(/\s+/);
    items = actions.filter((a) => {
      const haystack = [a.group, a.label, a.hint].join(" ").toLowerCase();
      return words.every((w) => haystack.includes(w));
    });
    selected = 0;
    list.replaceChildren();
    input.removeAttribute("aria-activedescendant");
    for (const [i, item] of items.entries()) {
      const row = document.createElement("div");
      row.setAttribute("role", "option");
      row.id = "choice-" + i;
      row.setAttribute("aria-selected", "false");
      for (const value of [item.group, item.label, item.hint || ""]) {
        const el = document.createElement("span");
        el.textContent = value;
        row.append(el);
      }
      row.onclick = () => pick(i);
      list.append(row);
    }
    if (!items.length) {
      const p = document.createElement("p");
      p.textContent = "没有匹配项";
      list.append(p);
    } else highlight(0);
  }
  input.onkeydown = (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === "Enter") {
      e.preventDefault();
      pick(selected);
    }
    if (["ArrowDown", "ArrowUp"].includes(e.key)) {
      e.preventDefault();
      highlight(selected + (e.key === "ArrowDown" ? 1 : -1));
    }
  };
  dialog.addEventListener("close", () => {
    items = [];
    input.oninput = null;
    input.value = "";
    list.replaceChildren();
  });
  return (actions) => {
    if (dialog.open) return;
    input.value = "";
    input.oninput = () => draw(actions);
    dialog.showModal();
    draw(actions);
    input.focus();
  };
}

export function needsReview(text) {
  return /[\x00-\x1f\x7f-\x9f\u2028\u2029]/.test(text);
}
export function createPasteGuard(current, note) {
  const dialog = $("#paste-review"),
    field = $("#paste-preview");
  let target = null;
  const available = (t) => t && current() === t && !t.destroyed && !t.closed && !!t.id;
  function paste(tab, text) {
    if (!text || !available(tab) || document.querySelector("dialog[open]")) return;
    if (!needsReview(text)) {
      tab.term.paste(text);
      return;
    }
    if (/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(text)) {
      note("粘贴内容包含不可见控制字符，已取消。", true);
      return;
    }
    target = tab;
    $("#paste-target").textContent = "确认粘贴到 " + tab.name;
    field.value = text;
    dialog.returnValue = "cancel";
    dialog.showModal();
  }
  dialog.addEventListener("close", () => {
    const tab = target,
      text = field.value;
    field.value = "";
    target = null;
    if (dialog.returnValue !== "paste" || !text) return;
    if (!available(tab)) {
      note("原终端已关闭或切换，已取消粘贴。", true);
      return;
    }
    if (/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(text)) {
      note("请先移除控制字符。", true);
      return;
    }
    tab.term.paste(text);
    tab.term.focus();
  });
  return paste;
}

// Only include saved SSH aliases and predefined local shell IDs. Drop
// transient password, tunnel, verification and key-generation tabs.
export function snapshot(tabs, layout, active) {
  const refs = [],
    indices = new Map();
  for (const s of tabs) {
    if (s.closed || s.destroyed || !s.id) continue;
    if (s.local) refs.push({ type: "local", name: s.local.key });
    else if (!s.kind && s.saved) refs.push({ type: "ssh", name: s.saved });
    else continue;
    indices.set(s, refs.length - 1);
  }
  if (!refs.length) return null;
  const visible = layout.visible.filter((t) => indices.has(t)).map((t) => indices.get(t));
  if (!visible.length) visible.push(0);
  return {
    tabs: refs,
    layout: layout.mode,
    split: [...layout.split],
    visible,
    active: indices.get(active) ?? visible[0],
  };
}

export function resolveSnapshot(plan, profiles, shells, prefs) {
  return plan.tabs.map((ref) => {
    if (ref.type === "local") {
      const shell = shells.find((s) => s.key === ref.name);
      return shell && { shell, label: shell.label };
    }
    const profile = profiles.find((p) => p.name === ref.name);
    if (!profile || (prefs(profile.name).auth === "password" && !profile.password_saved)) return null;
    return {
      profile,
      label: profile.name + " (" + profile.user + "@" + profile.host + ":" + profile.port + ")",
    };
  });
}
