import { createTransfers } from "./transfers.js";

const $ = (selector) => document.querySelector(selector);
const E = new TextEncoder();

export function createRemoteFiles({
  current,
  els,
  api,
  request,
  sessionHeaders,
  hasFileTools,
  showAppPrompt,
  hideMenu,
  copyText,
  note,
  node,
  btn,
}) {
  function join(dir, name) {
    return (dir === "/" ? "" : dir.replace(/\/$/, "")) + "/" + name;
  }
  function parent(dir) {
    return dir.replace(/\/+$/, "").replace(/\/[^/]*$/, "") || "/";
  }
  function canGoUp(s) {
    return hasFileTools(s) && !/^\/+$/u.test(s.path);
  }
  function goUp(s = current()) {
    if (canGoUp(s)) listFiles(s.path === "." ? ".." : parent(s.path), s);
  }
  const fileMenu = $("#file-context-menu");
  let fileMenuAnchor = null;
  function hideFileMenu(restore = false) {
    if (fileMenu.hidden) return;
    fileMenu.hidden = true;
    const target = fileMenuAnchor;
    fileMenuAnchor = null;
    fileMenu.replaceChildren();
    if (restore && target?.isConnected) target.focus({ preventScroll: true });
  }
  function showFileMenu(event, s, entry, anchor, path) {
    if (!hasFileTools(s) || s !== current()) return;
    event.preventDefault();
    event.stopPropagation();
    hideMenu();
    hideFileMenu();
    fileMenuAnchor = anchor;
    const add = (label, action, cls) => {
      const b = btn(
        label,
        () => {
          hideFileMenu(true);
          if (hasFileTools(s))
            Promise.resolve()
              .then(action)
              .catch((e) => note(e.message, true));
        },
        cls,
      );
      b.role = "menuitem";
      fileMenu.append(b);
    };
    if (entry) {
      if (entry.dir || entry.link) add("打开", () => listFiles(path, s));
      if (!entry.dir) add("下载", () => download(path, s));
      add("重命名…", () => rename(path, entry.name, s));
      add("复制远程路径", () => copyText(path));
      add("删除…", () => remove(path, entry.dir, s), "danger");
    } else {
      if (canGoUp(s)) add("返回上一级", () => goUp(s));
      add("刷新目录", () => listFiles(path, s));
      add("上传文件…", () => pickUpload(s, path));
      add("新建目录…", () => makeDirectory(s, path));
    }
    const rect = anchor.getBoundingClientRect();
    const pointer = event.type === "contextmenu" && (event.clientX || event.clientY);
    const x = pointer ? event.clientX : rect.left + 12,
      y = pointer ? event.clientY : rect.bottom;
    fileMenu.hidden = false;
    fileMenu.style.left = Math.max(5, Math.min(x, innerWidth - fileMenu.offsetWidth - 6)) + "px";
    fileMenu.style.top = Math.max(5, Math.min(y, innerHeight - fileMenu.offsetHeight - 6)) + "px";
    fileMenu.firstElementChild?.focus({ preventScroll: true });
  }
  function fileMenuShortcut(e) {
    return e.key === "ContextMenu" || (e.shiftKey && e.key === "F10");
  }
  document.addEventListener("pointerdown", (e) => {
    if (!fileMenu.hidden && !fileMenu.contains(e.target)) hideFileMenu();
  });
  fileMenu.addEventListener("keydown", (e) => {
    const items = Array.from(fileMenu.children),
      i = items.indexOf(document.activeElement);
    if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      hideFileMenu(true);
      return;
    }
    const next = {
      ArrowDown: (i + 1) % items.length,
      ArrowUp: (i - 1 + items.length) % items.length,
      Home: 0,
      End: items.length - 1,
    }[e.key];
    if (next !== undefined) {
      e.preventDefault();
      items[next]?.focus();
    }
  });
  window.addEventListener("resize", () => hideFileMenu());
  els.files.addEventListener("scroll", () => hideFileMenu(), { passive: true });
  els.files.addEventListener("contextmenu", (e) =>
    showFileMenu(e, current(), null, els.files, current()?.path),
  );
  els.files.addEventListener("keydown", (e) => {
    if (fileMenuShortcut(e)) showFileMenu(e, current(), null, els.files, current()?.path);
  });
  function basename(p) {
    return p.split("/").filter(Boolean).at(-1) || "download";
  }
  function size(n) {
    if (n < 1024) return n + " B";
    if (n < 1048576) return (n / 1024).toFixed(1) + " KiB";
    return (n / 1048576).toFixed(1) + " MiB";
  }
  function when(t) {
    return t ? new Date(t * 1000).toLocaleString("zh-CN", { hour12: false }) : "—";
  }
  function renderFiles(x) {
    const active = current();
    hideFileMenu();
    els.files.replaceChildren();
    $("#up").disabled = !canGoUp(active);
    if (!hasFileTools(active)) {
      els.files.append(
        node(
          "p",
          active?.local ? "本地终端不使用 SFTP。" : "SSH 认证成功后自动读取远程目录。",
          "muted initial",
        ),
      );
      return;
    }
    if (active.filesPending) els.files.append(node("p", "正在读取远程目录…", "muted initial"));
    if (active.filesError) els.files.append(node("p", active.filesError, "errorline initial"));
    if (!x) {
      if (!active.filesPending && !active.filesError)
        els.files.append(node("p", "点「刷新」读取当前目录。", "muted initial"));
      return;
    }
    const tbl = node("table");
    const head = tbl.createTHead().insertRow();
    for (const t of ["名称", "大小", "修改时间", "操作"]) head.append(node("th", t));
    const body = tbl.createTBody();
    const s = active;
    const filter = (s.filter || "").trim().toLowerCase();
    const entries = x.entries.filter((f) => f.name.toLowerCase().includes(filter));
    if (entries.length !== x.entries.length && !entries.length)
      els.files.append(node("p", "没有匹配的文件。", "muted initial"));
    for (const f of entries.sort(
      (a, b) => Number(b.dir) - Number(a.dir) || a.name.localeCompare(b.name, "zh-CN"),
    )) {
      const name = f.name,
        path = join(x.path, name);
      const row = body.insertRow();
      const c = row.insertCell();
      row.tabIndex = 0;
      row.setAttribute("aria-haspopup", "menu");
      row.addEventListener("contextmenu", (e) => showFileMenu(e, s, f, row, path));
      row.addEventListener("keydown", (e) => {
        if (fileMenuShortcut(e)) showFileMenu(e, s, f, row, path);
      });
      if (f.dir || f.link) {
        const b = btn((f.dir ? "▰ " : "↗ ") + name, () => listFiles(path, s), "file-name dir");
        b.title = name;
        c.append(b);
      } else {
        c.textContent = name;
        c.title = name;
      }
      row.insertCell().textContent = f.dir ? "—" : size(f.size);
      row.insertCell().textContent = when(f.mtime);
      const act = row.insertCell();
      if (!f.dir) act.append(btn("下载", () => download(path, s)));
      act.append(btn("改名", () => rename(path, name, s)));
      act.append(btn("删除", () => remove(path, f.dir, s)));
    }
    els.files.append(tbl);
    if (!x.entries.length) els.files.append(node("p", "此目录为空。", "muted initial"));
    if (x.truncated) els.files.append(node("p", "目录较大：最多显示约 2,000 项。", "muted initial"));
  }
  async function listFiles(p, s = current()) {
    if (!hasFileTools(s)) return;
    const k = (s.fileRequest = (s.fileRequest || 0) + 1);
    s.filesPending = true;
    s.filesError = null;
    if (s === current()) renderFiles(s.files);
    try {
      const x = await api("/api/files/list", {
        headers: sessionHeaders(s),
        data: { name: s.saved || "", path: p || "." },
      });
      if (!hasFileTools(s) || k !== s.fileRequest) return;
      if (s.path !== x.path) {
        s.filter = "";
        if (s === current()) $("#file-filter").value = "";
      }
      s.path = x.path;
      s.files = x;
      if (s === current()) els.path.value = x.path;
    } catch (e) {
      if (hasFileTools(s) && k === s.fileRequest) s.filesError = e.message;
    } finally {
      if (k === s.fileRequest) {
        s.filesPending = false;
        if (s === current() && hasFileTools(s)) renderFiles(s.files);
      }
    }
  }
  $("#file-filter").oninput = (e) => {
    if (!hasFileTools(current())) return;
    current().filter = e.target.value;
    renderFiles(current().files);
  };
  const transfers = createTransfers({
    available: hasFileTools,
    async execute(job) {
      const { tab: s, path, file } = job;
      try {
        if (job.fileUpload) {
          await api("/api/files/upload", {
            body: file,
            headers: sessionHeaders(s, { "X-Lite-Path": hex(path) }),
          });
          if (hasFileTools(s) && s.path === job.directory && !s.filesPending) await listFiles(s.path, s);
          note(s.name + " · 已上传 " + file.name);
        } else {
          const r = await request("/api/files/download", {
            headers: sessionHeaders(s),
            data: { name: s.saved || "", path },
          });
          const blob = await r.blob();
          if (!hasFileTools(s)) throw new Error("原会话已关闭");
          const href = URL.createObjectURL(blob);
          const a = node("a");
          a.href = href;
          a.download = basename(path);
          document.body.append(a);
          a.click();
          a.remove();
          setTimeout(() => URL.revokeObjectURL(href), 20000);
          note(s.name + " · 已交给下载管理器：" + basename(path));
        }
      } catch (e) {
        note(s.name + " · " + e.message, true);
        throw e;
      }
    },
  });
  function download(path, s = current()) {
    if (hasFileTools(s) && !transfers.enqueue([{ tab: s, path }]))
      note("队列已满，请清除已结束的任务。", true);
  }
  function safeName(s) {
    return (
      !!s && !s.includes("/") && !s.includes("\\") && ![".", ".."].includes(s) && !/[\x00-\x1f\x7f]/.test(s)
    );
  }
  async function changeFile(action, data, s = current()) {
    if (!hasFileTools(s)) return;
    try {
      await api("/api/files/" + action, {
        headers: sessionHeaders(s),
        data: { name: s.saved || "", ...data },
      });
      await listFiles(s.path, s);
    } catch (e) {
      if (s === current()) note(e.message, true);
    }
  }
  async function rename(path, name, s = current()) {
    if (!hasFileTools(s)) return;
    const dest = await showAppPrompt({
      title: "重命名",
      description: path,
      field: "新名称",
      initial: name,
      accept: "重命名",
    });
    if (dest === null || dest === name) return;
    if (!safeName(dest)) {
      note("名称无效。", true);
      return;
    }
    changeFile("rename", { path, dest: join(parent(path), dest) }, s);
  }
  async function remove(path, dir, s = current()) {
    if (!hasFileTools(s)) return;
    if (
      await showAppPrompt({
        title: "删除远程" + (dir ? "目录" : "文件") + "？",
        description: path + (dir ? "\n只支持删除空目录。" : ""),
        accept: "删除",
        danger: true,
      })
    )
      changeFile("remove", { path, dir }, s);
  }
  async function makeDirectory(s, path) {
    if (!hasFileTools(s)) return;
    const n = await showAppPrompt({
      title: "新建目录",
      description: "当前位置：" + path,
      field: "目录名称",
      accept: "创建",
    });
    if (n === null) return;
    if (!safeName(n)) {
      note("目录名无效。", true);
      return;
    }
    changeFile("mkdir", { path: path === "." ? n : join(path, n) }, s);
  }
  $("#mkdir").onclick = () => makeDirectory(current(), current()?.path);
  function hex(s) {
    return Array.from(E.encode(s), (b) => b.toString(16).padStart(2, "0")).join("");
  }
  let uploadTarget;
  function pickUpload(s, path) {
    if (hasFileTools(s)) {
      uploadTarget = { s, path };
      $("#file").click();
    }
  }
  $("#upload").onclick = () => pickUpload(current(), current()?.path);
  async function queueUploads(s, files, target, drag = false) {
    if (!files.length || !hasFileTools(s)) return;
    if (files.length > 100) {
      note("一次最多选择 100 个文件。", true);
      return;
    }
    const invalid = files.find((f) => f.size > 32 * 1024 * 1024 || !safeName(f.name));
    if (invalid) {
      note(invalid.name + "：文件名无效或超过 32 MiB，本批未加入队列。", true);
      return;
    }
    if (
      (drag || files.length > 1) &&
      !(await showAppPrompt({
        title: "确认上传 " + files.length + " 个文件？",
        description:
          (files.length === 1
            ? files[0].name
            : files
                .slice(0, 3)
                .map((f) => f.name)
                .join("、") + (files.length > 3 ? " 等" : "")) +
          " → " +
          s.name +
          ":" +
          target +
          "。同名文件不会覆盖。",
        accept: "加入队列",
      }))
    )
      return;
    if (!hasFileTools(s)) return;
    if (
      !transfers.enqueue(
        files.map((file) => ({
          tab: s,
          file,
          fileUpload: true,
          directory: target,
          path: target === "." ? file.name : join(target, file.name),
        })),
      )
    ) {
      note("队列已满，请清除已结束的任务。", true);
      return;
    }
    note(s.name + " · 已加入 " + files.length + " 个上传任务");
    if (files.length > 1) $('[data-panel="transfers"]').click();
  }
  $("#file").onchange = (e) => {
    const files = Array.from(e.target.files),
      target = uploadTarget;
    uploadTarget = null;
    e.target.value = "";
    if (target) queueUploads(target.s, files, target.path);
  };
  els.files.addEventListener("dragover", (e) => {
    if (hasFileTools(current()) && current().files) {
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
      els.files.classList.add("drag");
    }
  });
  els.files.addEventListener("dragleave", () => els.files.classList.remove("drag"));
  els.files.addEventListener("drop", (e) => {
    e.preventDefault();
    els.files.classList.remove("drag");
    if (!hasFileTools(current()) || !current().files) return;
    if (Array.from(e.dataTransfer.items || []).some((item) => item.webkitGetAsEntry?.()?.isDirectory)) {
      note("仅支持上传文件，请先选择目录中的文件。", true);
      return;
    }
    queueUploads(current(), Array.from(e.dataTransfer.files), current().path, true);
  });
  window.addEventListener("dragover", (e) => e.preventDefault());
  window.addEventListener("drop", (e) => e.preventDefault());
  $("#path").addEventListener("keydown", (e) => {
    if (e.key === "Enter") listFiles(e.target.value);
  });
  $("#refresh").onclick = () => listFiles(els.path.value);
  $("#up").onclick = () => goUp();

  return { renderFiles, listFiles, transfers, canGoUp, hideFileMenu, fileMenuShortcut, size };
}
