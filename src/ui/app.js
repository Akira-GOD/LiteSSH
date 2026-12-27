import {createTerminalCopy,createSshPrompt,writeClipboard} from "./terminal-actions.js";
import {snapshot,resolveSnapshot,drawIcons,createPanes,createPalette,createSearch,createPasteGuard} from "./workspace.js";
import {createRemoteFiles} from "./remote-files.js";
const $ = s => document.querySelector(s);
const token=location.hash.slice(1)||sessionStorage.getItem("litessh-token");
if(location.hash && token){sessionStorage.setItem("litessh-token",token); history.replaceState(null,"","/");}
const E=new TextEncoder();
let ui={theme:"dark",font:14,blink:true,confirm_tab_close:true,scrollback:3500,layout:"single"},meta={};
let selecting=false, statusLogs=[], selected=new Set(), folded=new Set();
const defaultPrefs={group:"",favorite:false,timeout:10,encoding:"utf-8",auth:"auto"};
function prefs(name){return {...defaultPrefs,...meta[name]};}
const palettes={
  dark:{background:"#0d1319",foreground:"#d8e4ef",cursor:"#b8d6f8",cursorAccent:"#0d1319",selectionBackground:"#345271"},
  light:{background:"#f8fafc",foreground:"#223042",cursor:"#244668",cursorAccent:"#ffffff",selectionBackground:"#bdd3ed",
    black:"#34465b",red:"#963e48",green:"#2d674a",yellow:"#765411",blue:"#355d92",magenta:"#774878",cyan:"#2b6573",white:"#e6edf4",
    brightBlack:"#4b6177",brightRed:"#a03d4d",brightGreen:"#26664d",brightYellow:"#795718",brightBlue:"#2d5c9a",brightMagenta:"#774d86",brightCyan:"#266777",brightWhite:"#f7f9fd"}
};
function applyUi(){
  document.documentElement.dataset.theme=ui.theme;
  $("#theme-toggle").textContent=ui.theme==="dark"?"☼":"☾";
  $("#theme-toggle").title=ui.theme==="dark"?"切换浅色":"切换深色";
  for(const t of tabs){t.term.options.theme=palettes[ui.theme];t.term.options.fontSize=ui.font;t.term.options.cursorBlink=ui.blink;t.term.options.scrollback=ui.scrollback;}
  panes.paint(ui.layout,tabs,active);
  requestAnimationFrame(()=>panes.layout.visible.forEach(t=>fit(t)));
}
function addLog(s,message,error=false){
  statusLogs.unshift({name:s?.saved||s?.name||"本地",at:Date.now(),message,error});
  if(statusLogs.length>180)statusLogs.length=180;
  if(panel==="log")renderLog();
}
function renderLog(){
  const el=$("#log-list"),filter=$("#log-filter").value;
  el.replaceChildren();
  for(const x of statusLogs.filter(x=>filter==="errors"?x.error:filter==="all"||x.name===(active?.saved||active?.name))){
    const row=node("div",undefined,"log-row"+(x.error?" error":""));
    row.append(node("time",new Date(x.at).toLocaleTimeString("zh-CN")),node("span",x.name),node("span",x.message));el.append(row);
  }
  if(!el.childNodes.length)el.append(node("p","没有匹配的连接事件。","muted initial"));
}
function sessionState(n){
  const t=tabs.filter(x=>x.saved===n&&!x.kind);
  if(t.some(x=>x.auth&&!x.closed))return ["live","已连接"];
  if(t.some(x=>!x.closed))return ["wait","连接中"];
  return t.some(x=>x.failed)?["failed","连接失败"]:["","未连接"];
}
let passwordVault=false;
let profiles=[], tabs=[], active=null, panel="overview", editing=null, closing=false;
const els={profiles:$("#profiles"),tabs:$("#tabs"),welcome:$("#welcome"),stage:$("#terminal-stage"),scope:$("#scope"),path:$("#path"),files:$("#file-list"),stats:$("#stats-list")};
function node(tag,value,cls){const n=document.createElement(tag);if(value!==undefined)n.textContent=value;if(cls)n.className=cls;return n;}
function btn(label,fn,cls){const b=node("button",label,cls);b.type="button";b.addEventListener("click",fn);return b;}
function note(s,err=false){const n=$("#note");n.textContent=s;n.title=s;n.classList.toggle("is-error",err);}
const appPrompt = $("#app-prompt");
const promptInput = $("#app-prompt-input"), promptCopy = $("#app-prompt-copy");
const promptCancel = $("#app-prompt-cancel"), promptAction = $("#app-prompt-action");
const promptOption = $("#app-prompt-option"), promptCheck = $("#app-prompt-check");
let finishPrompt = null;
let promptReturnFocus = null;
appPrompt.addEventListener("close", () => {
  if (!finishPrompt) return;
  const accept = appPrompt.returnValue === "accept";
  let answer = null;
  if (accept) {
    answer = appPrompt.dataset.mode === "input" ? promptInput.value : true;
    if (!promptOption.hidden) answer = { checked: promptCheck.checked };
  }
  promptOption.hidden = true;
  promptCheck.checked = false;
  const finish = finishPrompt;
  const oldFocus = promptReturnFocus;
  finishPrompt = promptReturnFocus = null;
  promptInput.value = promptCopy.value = "";
  if (oldFocus?.isConnected && oldFocus.getClientRects().length) oldFocus.focus({preventScroll:true});
  finish(answer);
});
appPrompt.addEventListener("cancel", event => {
  event.preventDefault();
  appPrompt.close("cancel");
});
promptInput.addEventListener("keydown", event => {
  // A real input can accept with Enter. Do not submit while composing CJK text.
  if (event.key === "Enter" && !event.isComposing && event.keyCode !== 229) {
    event.preventDefault();
    appPrompt.close("accept");
  }
});
function showAppPrompt({title, description="", accept="确定", danger=false, field, initial="", publicKey, checkbox=""}) {
  // Do not stack multiple pending decisions or reuse text from another action.
  if (finishPrompt) return Promise.resolve(null);
  const display = typeof publicKey === "string";
  const input = !!field;
  $("#app-prompt-title").textContent = title;
  $("#app-prompt-description").textContent = description;
  $("#app-prompt-type").textContent = display ? "手动复制" : input ? "输入信息" : danger ? "请确认操作" : "操作确认";
  $("#app-prompt-input-label").textContent = field || "";
  $("#app-prompt-input-row").hidden = !input;
  $("#app-prompt-copy-row").hidden = !display;
  promptInput.value = input ? initial : "";
  promptCopy.value = display ? publicKey : "";
  promptCancel.hidden = display;
  promptAction.textContent = accept;
  promptOption.hidden = !checkbox;
  promptCheck.checked = false;
  $("#app-prompt-check-label").textContent = checkbox;
  appPrompt.dataset.mode = input ? "input" : display ? "copy" : "confirm";
  appPrompt.dataset.tone = danger ? "danger" : "normal";
  appPrompt.returnValue = "cancel";
  promptReturnFocus = document.activeElement;
  return new Promise(resolve => {
    finishPrompt = resolve;
    appPrompt.showModal();
    if (input || display) {
      const editor = input ? promptInput : promptCopy;
      editor.focus();
      editor.select();
    } else {
      promptCancel.focus();
    }
  });
}
async function request(path, opts={}){
  const headers={"X-Lite-Token":token||"",...(opts.headers||{})};
  const options={method:opts.method||"GET",headers,cache:"no-store"};
  if(opts.data!==undefined){options.method="POST";headers["Content-Type"]="application/json";options.body=JSON.stringify(opts.data);}
  if(opts.body!==undefined){options.method="POST";options.body=opts.body;}
  const r=await fetch(path,options);
  if(!r.ok){let text;try{text=(await r.json()).error;}catch{}throw new Error(text||"请求失败（"+r.status+"）");}
  return r;
}
async function api(path,opts){return (await request(path,opts)).json();}
const { renderFiles, listFiles, transfers, canGoUp, hideFileMenu, fileMenuShortcut, size } =
  createRemoteFiles({
    current: () => active,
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
  });
drawIcons();
let shells = [];
const terminalCopy=createTerminalCopy({copyText,current:()=>active,note});
const sshPrompt=createSshPrompt({api,note,copyText,restart(s,response){
  if(s.destroyed||closing){
    api("/api/session/"+response.id+"/close",{data:{}}).catch(()=>{});
    return;
  }
  Object.assign(s,{id:response.id,cursor:0,closed:false,failed:false,declined:false,problem:null,question:null,handled:null,auth:false});
  s.encoding=response.encoding||"utf-8";
  s.decoder=s.encoding==="utf-8"?null:new TextDecoder(s.encoding);
  s.term.writeln("\r\n[已备份旧记录并更新指纹，正在重新连接…]");
  addLog(s,"主机重新配对，正在重连");
  refreshWorkspace();
  poll(s);
}});
const palette = createPalette();
const finder = createSearch();
const safePaste = createPasteGuard(() => active, note);
const panes = createPanes({
  activate: (s, focus) => {
    if (active !== s) select(s, focus);
  },
  fit,
  close: requestClose,
  choose: () => showPalette(true),
});
let uiWrites = Promise.resolve();
async function saveWorkspace() {
  const plan = snapshot(tabs, panes.layout, active);
  if (!plan) {
    note("请先打开已保存的 SSH 连接或本地终端。", true);
    return;
  }
  const excluded = tabs.length - plan.tabs.length;
  if (
    !(await showAppPrompt({
      title: ui.workspace ? "覆盖已保存的工作区？" : "保存当前工作区？",
      description:
        "保存 " +
        plan.tabs.length +
        " 个标签及分屏布局。" +
        (excluded ? "已跳过 " + excluded + " 个临时、任务或已结束的标签。" : "") +
        "不保存终端内容、草稿或密码。下次启动后可手动恢复。",
      accept: "保存",
    }))
  )
    return;
  try {
    await saveUi({ workspace: plan });
    note("已保存工作区，可从启动页恢复。");
  } catch (e) {
    note(e.message, true);
  }
}
async function restoreWorkspace() {
  const plan = ui.workspace;
  if (!plan || tabs.length) return;
  const items = resolveSnapshot(plan, profiles, shells, prefs);
  const available = items.filter(Boolean);
  if (!available.length) {
    note("已保存的连接不可用或需要单独输入密码。", true);
    return;
  }
  const skipped = items.length - available.length;
  const description =
    available.map((s) => s.label).join("\n") +
    (skipped ? "\n已跳过 " + skipped + " 个不可用或需手动输入密码的标签。" : "");
  if (
    !(await showAppPrompt({
      title: "打开工作区的 " + available.length + " 个终端？",
      description,
      accept: "打开并连接",
    }))
  )
    return;
  if (tabs.length) return;
  try {
    await saveUi({ layout: plan.layout });
  } catch (e) {
    note(e.message, true);
    return;
  }
  if (tabs.length) return;
  const restored = items.map((entry) => {
    if (!entry) return null;
    const n = tabs.length;
    if (entry.shell) openLocal(entry.shell);
    else openConnection(entry.profile);
    return tabs[n];
  });
  panes.resize(plan.split);
  panes.layout.visible = plan.visible.map((i) => restored[i]).filter(Boolean);
  select(restored[plan.active] || panes.layout.visible[0] || tabs[0] || null);
}
$("#workspace-save").onclick = saveWorkspace;
$("#workspace-restore").onclick = restoreWorkspace;
function openLocal(shell) {
  if (!shell) return;
  openTab(
    { name: shell.label },
    {},
    {
      kind: "local",
      local: shell,
      request: (rows, cols) => api("/api/local", { data: { shell: shell.key, rows, cols } }),
    },
  );
}
function renderShells(items) {
  shells = items;
  const list = $("#local-shells");
  list.replaceChildren();
  list.parentElement.hidden = !shells.length;
  for (const shell of shells) {
    const b = btn(shell.label, () => openLocal(shell));
    b.prepend(node("span", "›_", "command-symbol"));
    list.append(b);
  }
  $("#launch-local").disabled = !shells.length;
  $("#launch-local").title = shells[0]?.label || "当前系统没有可用的本地 Shell";
}
function canReopen(s) {
  return !!s && (!!s.local || (!s.kind && !!s.saved && profiles.some((p) => p.name === s.saved)));
}
function reopen(s) {
  if (!canReopen(s)) return;
  const p = profiles.find((p) => p.name === s.saved);
  if (s.closed) close(s);
  if (s.local) openLocal(s.local);
  else openConnection(p);
}
function changeLayout(layout) {
  saveUi({ layout }).catch((e) => note(e.message, true));
}
function toggleFocus() {
  const on = document.body.classList.toggle("focus-mode");
  $("#focus-mode").setAttribute("aria-pressed", on);
  $("#focus-mode").title = (on ? "退出专注" : "专注模式") + " (Ctrl+Shift+M)";
  requestAnimationFrame(() => active?.term.focus());
}
function showPalette(launch = false) {
  const items = [];
  const action = (group, label, run, hint = "") => items.push({ group, label, run, hint });
  if (!launch)
    for (const s of tabs) {
      action("标签", s.nickname || s.name, () => select(s), s.local ? "本地" : s.closed ? "已结束" : s.name);
    }
  for (const shell of shells) action("本地", shell.label, () => openLocal(shell), shell.key);
  action("会话", "新建 SSH 连接", () => openProfile());
  action("会话", "密码直连", () => openPassword());
  for (const p of profiles)
    action(
      "连接",
      p.name,
      () => openConnection(p),
      [prefs(p.name).group, p.user + "@" + p.host + ":" + p.port].join(" "),
    );
  if (!launch) {
    for (const b of document.querySelectorAll("#layouts button"))
      action("布局", b.title, () => changeLayout(b.dataset.layout));
    if (tabs.length) action("布局", "保存工作区", saveWorkspace);
    else if (ui.workspace) action("布局", "恢复工作区", restoreWorkspace);
    if (ui.workspace)
      action("布局", "清除已保存的工作区", async () => {
        if (
          await showAppPrompt({
            title: "清除已保存的工作区？",
            description: "已保存的连接和当前标签都会保留。",
            danger: true,
            accept: "清除",
          })
        ) {
          try {
            await saveUi({ workspace: null });
            refreshWorkspace();
          } catch (e) {
            note(e.message, true);
          }
        }
      });
    action("布局", "切换专注模式", toggleFocus, "Ctrl Shift M");
    if (active) action("终端", "查找终端内容", () => finder.open(active), "Ctrl Shift F");
    if (canReopen(active)) action("终端", active.closed ? "重新连接" : "复制当前会话", () => reopen(active));
    for (const id of [
      "quick",
      "history-open",
      "key-debug",
      "forward",
      "keys-open",
      "settings-open",
      "term-clear",
      "term-copy",
      "term-disconnect",
    ]) {
      const b = $("#" + id);
      if (!b.disabled) action("操作", b.textContent || b.title, () => b.click());
    }
    action("操作", "切换深浅主题", () => $("#theme-toggle").click());
    for (const b of document.querySelectorAll("[data-panel]"))
      action("面板", b.textContent.trim(), () => {
        if (document.body.classList.contains("focus-mode")) toggleFocus();
        b.click();
      });
  }
  palette(items);
}
$("#palette-open").onclick = $("#launcher-switch").onclick = () => showPalette();
$("#new-tab").onclick = () => showPalette(true);
$("#launch-local").onclick = () => openLocal(shells[0]);
$("#term-search").onclick = () => finder.open(active);
$("#term-reopen").onclick = () => reopen(active);
$("#focus-mode").onclick = toggleFocus;
for (const button of document.querySelectorAll("#layouts button")) {
  button.onclick = () => changeLayout(button.dataset.layout);
}
els.tabs.addEventListener(
  "wheel",
  (event) => {
    if (
      event.ctrlKey ||
      event.shiftKey ||
      !event.deltaY ||
      event.deltaX ||
      els.tabs.scrollWidth <= els.tabs.clientWidth
    )
      return;
    event.preventDefault();
    els.tabs.scrollLeft += event.deltaY * (event.deltaMode === 1 ? 24 : 1);
  },
  { passive: false },
);
const tabMenu = $("#tab-menu");
function hideTabMenu() {
  tabMenu.hidden = true;
  tabMenu.replaceChildren();
}
function showTabMenu(s, x, y) {
  hideTabMenu();
  hideMenu();
  hideFileMenu();
  function option(text, run, disabled = false) {
    const button = btn(text, () => {
      hideTabMenu();
      run();
    });
    button.role = "menuitem";
    button.disabled = disabled;
    tabMenu.append(button);
  }
  option(s.closed ? "重新连接" : "复制会话", () => reopen(s), !canReopen(s));
  option("重命名标签", async () => {
    const label = await showAppPrompt({
      title: "重命名标签",
      field: "仅修改当前标签名称",
      initial: s.nickname || s.name,
    });
    if (label === null || s.destroyed) return;
    s.nickname = label.trim().slice(0, 48);
    refreshWorkspace();
  });
  option("关闭当前标签", () => requestClose(s));
  const right = tabs.slice(tabs.indexOf(s) + 1);
  const others = tabs.filter((t) => t !== s);
  for (const [text, group] of [
    ["关闭右侧标签", right],
    ["关闭其他标签", others],
  ])
    option(
      text,
      async () => {
        if (
          await showAppPrompt({
            title: text + "？",
            description: "将关闭 " + group.length + " 个标签，相关终端和隧道将断开。",
            danger: true,
            accept: "关闭",
          })
        ) {
          for (const t of group) close(t);
        }
      },
      !group.length,
    );
  tabMenu.hidden = false;
  tabMenu.style.left = Math.max(4, Math.min(x, innerWidth - tabMenu.offsetWidth - 6)) + "px";
  tabMenu.style.top = Math.max(4, Math.min(y, innerHeight - tabMenu.offsetHeight - 6)) + "px";
  tabMenu.querySelector("button:enabled")?.focus();
}
document.addEventListener("pointerdown", (e) => {
  if (!tabMenu.contains(e.target)) hideTabMenu();
});
window.addEventListener("resize", hideTabMenu);
document.addEventListener(
  "keydown",
  (e) => {
    if (e.isComposing || e.keyCode === 229 || document.querySelector("dialog[open]")) return;
    if (!tabMenu.hidden) {
      if (e.key === "Escape") {
        hideTabMenu();
        active?.term.focus();
        e.preventDefault();
        return;
      }
      if (["ArrowDown", "ArrowUp"].includes(e.key)) {
        const items = [...tabMenu.querySelectorAll("button:enabled")];
        items[
          (items.indexOf(document.activeElement) + (e.key === "ArrowDown" ? 1 : -1) + items.length) %
            items.length
        ]?.focus();
        e.preventDefault();
        return;
      }
    }
    if (!e.ctrlKey || !e.shiftKey || e.altKey || e.metaKey) return;
    const action = {
      KeyP: () => showPalette(),
      KeyM: toggleFocus,
      KeyF: () => finder.open(active),
      KeyD: () => changeLayout(ui.layout === "columns" ? "single" : "columns"),
      KeyN: () => openLocal(shells[0]),
      PageUp: () => cycle(-1),
      PageDown: () => cycle(1),
    }[e.code];
    if (!action) return;
    e.preventDefault();
    e.stopPropagation();
    if (!e.repeat) {
      hideTabMenu();
      hideMenu();
      hideFileMenu();
      action();
    }
  },
  true,
);
function cycle(delta) {
  if (tabs.length) select(tabs[(tabs.indexOf(active) + delta + tabs.length) % tabs.length]);
}

function profileOf(s){return profiles.find(x=>x.name===s?.saved)||s?.profile;}
function hasShell(s){return !!s&&!s.kind&&!s.closed&&!!s.id&&s.auth;}
function hasFileTools(s){return hasShell(s)&&!s.destroyed;}
function sessionHeaders(s,more={}){return {...more,"X-Lite-Session":s.id};}
function syncServerPanels(s){
  if(!hasFileTools(s)||s.overviewStarted)return;
  s.overviewStarted=true;
  listFiles(s.path,s);
  pumpStatus();
}
function showProfiles(){
  const needle=$("#search").value.trim().toLowerCase();
  els.profiles.replaceChildren();
  const filtered=profiles.filter(x=>(x.name+" "+x.host+" "+x.user+" "+prefs(x.name).group).toLowerCase().includes(needle));
  const groups=new Map();
  for(const p of filtered){
    const g=prefs(p.name).group||"未分组";
    if(!groups.has(g))groups.set(g,[]);
    groups.get(g).push(p);
  }
  if(filtered.some(p=>prefs(p.name).favorite)) drawGroup("收藏",filtered.filter(p=>prefs(p.name).favorite),"favorites");
  for(const [g,list] of [...groups].sort((a,b)=>a[0].localeCompare(b[0],"zh-CN")))drawGroup(g,list,"g:"+g);
  if(!filtered.length)els.profiles.append(node("p",needle?"没有匹配的连接":"还没有连接。点击 ＋ 新建。","empty-side"));
  $("#selection-count").textContent=selecting?"已选 "+selected.size:"";
  $("#batch-controls").hidden=!selecting||!selected.size;
  function drawGroup(g,items,groupId){
    const group=node("div",undefined,"group-list"), label=btn(g,()=>{
      folded.has(groupId)?folded.delete(groupId):folded.add(groupId);showProfiles();
    },"group-label");
    label.setAttribute("aria-expanded",String(!folded.has(groupId)||!!needle));
    label.append(node("b",(folded.has(groupId)&&!needle?"＋ ":"− ")+items.length));
    group.append(label);
    if(folded.has(groupId)&&!needle){els.profiles.append(group);return;}
    for(const p of items){
      const item=node("div",undefined,"profile-row"+(selecting?" with-check":""));
      const open=btn("",()=>selecting?selectProfile(p.name):openConnection(p),"profile-main");
      open.classList.toggle("active",active?.saved===p.name);
      const txt=node("span",undefined,"txt"), [state,meaning]=sessionState(p.name);
      txt.append(node("b",p.name),node("small",p.user+"@"+p.host+":"+p.port));
      const dot=node("i",undefined,"state-dot "+state);dot.title=meaning;dot.setAttribute("aria-label",meaning);
      open.append(dot,txt);
      if(prefs(p.name).favorite)open.append(node("span","★","profile-star"));
      open.title="打开 "+p.name;open.setAttribute("aria-label","打开 "+p.name+"，"+meaning);
      const more=btn("⋯",e=>showMenu(p,e.currentTarget.getBoundingClientRect()),"edit");more.title="会话操作 "+p.name;more.setAttribute("aria-haspopup","menu");
      open.addEventListener("contextmenu",e=>{e.preventDefault();showMenu(p,{left:e.clientX,bottom:e.clientY});});
      open.addEventListener("keydown",e=>{if(e.key==="ContextMenu"||(e.shiftKey&&e.key==="F10")){e.preventDefault();showMenu(p,open.getBoundingClientRect());}});
      if(selecting){
        const box=node("input");box.type="checkbox";box.checked=selected.has(p.name);box.title="选择 "+p.name;
        box.onchange=()=>selectProfile(p.name);item.append(box);
      }
      item.append(open,more);group.append(item);
    }
    els.profiles.append(group);
  }
}
function selectProfile(n){selected.has(n)?selected.delete(n):selected.add(n);showProfiles();}
async function reloadProfiles(){
  const [p,d]=await Promise.all([api("/api/profiles"),api("/api/prefs")]);
  profiles=p;ui={...ui,...d.ui};renderShells(d.shells||[]);meta=d.sessions;passwordVault=!!d.password_vault;applyUi();refreshWorkspace();
}
function openConnection(p,forceTerminal=false){
  if(!forceTerminal && !p.jump && prefs(p.name).auth==="password"){
    if(p.password_saved)connectWithPassword(p);
    else openPassword(p);
    return;
  }
  openTab(p);
}
function proxyFields(form) {
  const enabled = !!form.elements.proxy_kind.value;
  for (const key of ["proxy_host","proxy_port"]) {
    const input = form.elements[key];
    input.disabled = !enabled;
    input.required = enabled;
    input.closest("label").hidden = !enabled;
  }
  $("#proxy-help").hidden = !enabled;
  $("#jump-field").hidden = enabled;
  form.elements.jump.disabled = enabled;
}
$("#profile-form").elements.proxy_kind.onchange = e => {
  const form=e.target.form;
  if (!form.elements.proxy_port.value) {
    const suggested={socks5:1080,socks4a:1080,http:8080}[e.target.value];
    if(suggested) form.elements.proxy_port.placeholder=String(suggested);
  }
  proxyFields(form);
};
function connectWithPassword(p, entered=""){
  const path=entered?"/api/password":"/api/password/use";
  const data=entered?{name:p.name,user:p.user,host:p.host,port:p.port,password:entered}:{name:p.name};
  entered="";
  openTab(p,{},{
    request(rows,cols){
      const pending=api(path,{data:{...data,rows,cols}});
      delete data.password;
      return pending;
    }
  });
}
const profileForm=$("#profile-form"), profileDialog=$("#profile-dialog"), advanced=$("#profile-advanced");
let oldProfileKey="", profileSaving=false;
function profileAuthentication() {
  const form=profileForm;
  const auth=form.elements.auth.value;
  const key=auth==="key";
  const usesJump=!!form.elements.jump.value.trim()&&!form.elements.proxy_kind.value;
  const password=auth==="password"&&!usesJump;
  const saved=!!profiles.find(p=>p.name===editing)?.password_saved;
  $("#profile-key-fields").hidden=!key;
  form.elements.keyref.disabled=!key;
  form.elements.keyref.required=key;
  $("#profile-password-fields").hidden=auth!=="password";
  form.elements.edit_password.disabled=!password;
  if(!password)form.elements.edit_password.value="";
  $("#profile-password-remove").hidden=!saved||!password;
  $("#profile-password-state").textContent=usesJump
    ?"走 SSH 跳板时请在终端输入密码，或改用密钥。"
    :saved?"已加密保存，留空保留；改主机或代理后需重填。"
    :passwordVault?"点保存后自动加密保存。首次连接时会弹出指纹确认窗口。":"此平台不保存密码；点「保存并连接」仅使用一次。";
}
function profileAdvancedSummary(){
  const f=profileForm.elements;
  const parts=[];
  if(f.proxy_kind.value)parts.push(f.proxy_kind.selectedOptions[0].textContent);
  else if(f.jump.value.trim())parts.push("已设跳板机");
  if(f.group.value.trim())parts.push(f.group.value.trim());
  if(f.encoding.value!=="utf-8")parts.push(f.encoding.value.toUpperCase());
  $("#profile-advanced-summary").textContent=parts.join(" · ")||"代理、跳板机、终端参数";
}
async function refreshProfileKeys(){
  const ref=profileForm.elements.keyref;
  const previous=ref.value||oldProfileKey;
  const state=$("#profile-key-state");
  try{
    const ready=(await api("/api/keys")).filter(k=>k.ready);
    ref.replaceChildren(new Option(ready.length?"请选择密钥":"暂无已登记的密钥",""),...ready.map(k=>new Option(k.name,k.path)));
    if(ready.some(k=>k.path===previous))ref.value=previous;
    state.textContent=oldProfileKey&&!ready.some(k=>k.path===oldProfileKey)
      ?"原私钥未在管理器登记。可点「密钥管理器」登记后再选。"
      :ready.length?"这里只显示密钥管理器中已就绪的密钥。":"先在「密钥管理器」导入或登记，再回来选择。";
  }catch(error){ref.replaceChildren(new Option("无法读取密钥",""));state.textContent=error.message;}
}
profileForm.elements.auth.addEventListener("change",profileAuthentication);
for(const key of ["jump","proxy_kind","group","encoding"]){
  profileForm.elements[key].addEventListener("input",()=>{profileAuthentication();profileAdvancedSummary();});
}
profileForm.addEventListener("invalid",event=>{if(advanced.contains(event.target))advanced.open=true;},true);
for(const button of profileForm.querySelectorAll("[data-profile-close]")){
  button.onclick=()=>{if(!profileSaving)profileDialog.close();};
}
profileDialog.addEventListener("cancel",event=>{if(profileSaving)event.preventDefault();});
profileDialog.addEventListener("close",()=>{profileForm.elements.edit_password.value="";});
$("#profile-keys-manage").onclick=()=>{
  const add=$("#key-add");
  add.reset();
  if(oldProfileKey&&!Array.from(profileForm.elements.keyref.options).some(o=>o.value===oldProfileKey)){
    add.elements.path.value=oldProfileKey;
    add.elements.name.value=(profileForm.elements.name.value.trim()+" 私钥").trim();
  }
  $("#keys-open").click();
};
$("#keys-dialog").addEventListener("close",()=>{if(profileDialog.open)refreshProfileKeys();});
$("#profile-password-remove").onclick=async()=>{
  const name=editing;
  if(!name||!await showAppPrompt({title:"移除已保存的密码？",description:"下次使用密码连接时，需要重新输入。",accept:"移除密码",danger:true}))return;
  try{
    await api("/api/password/remove",{data:{name}});
    const row=profiles.find(p=>p.name===name);if(row)row.password_saved=false;
    profileAuthentication();
  }catch(ex){$("#profile-error").textContent=ex.message;}
};
async function openProfile(p){
  if(p && tabs.some(s=>s.saved===p.name)){note("请先关闭此连接的所有标签，再修改或删除连接。",true);return;}
  if(profileDialog.open)return;
  editing=p?.name||null;
  oldProfileKey=p?.key||"";
  const form=profileForm;
  form.reset();advanced.open=false;form.elements.keyref.replaceChildren(new Option("正在读取…",""));
  $("#profile-title").textContent=p?"编辑连接":"新建连接";
  $("#profile-error").textContent="";
  form.elements.name.readOnly=!!p;
  form.querySelector(".delete-profile")?.remove();
  if(p){
    for(const k of ["group","auth","encoding","timeout"])form.elements[k].value=prefs(p.name)[k];
    for(const k of ["name","user","host","port","jump","keep"])form.elements[k].value=p[k];
    const del=btn("删除连接",async()=>{
      if(!await showAppPrompt({title:"删除连接？",description:"将删除「"+p.name+"」的连接和已保存密码，不会删除密钥文件。",accept:"删除连接",danger:true}))return;
      try{await api("/api/profile/remove",{data:{name:p.name}});profileDialog.close();await reloadProfiles();note("已删除连接 "+p.name);}
      catch(e){$("#profile-error").textContent=e.message;}
    },"delete-profile");
    form.querySelector(".dialog-end").prepend(del);
  }
  form.elements.proxy_kind.value=p?.proxy?.kind||"";
  form.elements.proxy_host.value=p?.proxy?.host||"";
  form.elements.proxy_port.value=p?.proxy?.port||"";
  proxyFields(form);profileAuthentication();profileAdvancedSummary();
  profileDialog.showModal();
  await refreshProfileKeys();
}
profileForm.addEventListener("submit",async e=>{
  if(!["save","save-open"].includes(e.submitter?.value))return;
  e.preventDefault();if(profileSaving)return;
  const shouldOpen=e.submitter.value==="save-open";
  const form=e.currentTarget, d=Object.fromEntries(new FormData(form).entries());
  let entered=d.edit_password||"";
  delete d.edit_password;
  const persist=!!entered&&passwordVault;
  if(entered&&!persist&&!shouldOpen){
    $("#profile-error").textContent="此平台不能保存密码。请点「保存并连接」仅使用一次，或清空密码。";return;
  }
  const props={names:[d.name.trim()],group:d.group.trim(),timeout:+d.timeout,auth:d.auth,encoding:d.encoding};
  d.auth_mode=d.auth;
  d.key=d.auth==="key"?(d.keyref||""):d.auth==="auto"?oldProfileKey:"";
  for(const k of ["keyref","group","timeout","auth","encoding"])delete d[k];
  d.port=+d.port;d.keep=+d.keep;d.replace=!!editing;
  d.proxy_host=(d.proxy_host||"").trim();
  d.proxy_port=+(d.proxy_port||0);
  d.jump=d.jump||"";
  for(const k of ["name","user","host","jump"])d[k]=d[k].trim();
  profileSaving=true;
  const controls=[...form.querySelectorAll("button[value=save],button[value=save-open]")];
  for(const button of controls)button.disabled=true;
  let saved=false;
  try{
    await api("/api/profile",{data:d});
    saved=true;
    const savedName=d.name.toLowerCase();
    editing=savedName;form.elements.name.readOnly=true;
    await api("/api/prefs/sessions",{data:props});
    if(persist){
      await api("/api/password/store",{data:{name:d.name,user:d.user,host:d.host,port:d.port,password:entered}});
      entered="";
    }
    form.elements.edit_password.value="";
    profileDialog.close();await reloadProfiles();note(persist?"已保存连接和加密密码":"已保存连接 "+d.name);
    if(shouldOpen){
      const p=profiles.find(p=>p.name===savedName);
      if(p){if(entered)connectWithPassword(p,entered);else openConnection(p);}
    }
  }
  catch(ex){$("#profile-error").textContent=(saved&&persist?"连接已保存，密码未保存：":"")+ex.message;}
  finally{entered="";profileSaving=false;for(const button of controls)button.disabled=false;}
});

const tunnelLabels={local:"本地转发",remote:"远程转发",socks:"动态 SOCKS5"};
function tunnelState(s){
  if(!s)return "";
  return s.closed?(s.failed?"启动失败":"已停止"):s.auth?"监听已就绪":"正在建立";
}
function showTabs(){
  els.tabs.replaceChildren();
  if(!tabs.length){els.tabs.append(node("span","终端","empty-tabs"));return;}
  for(const s of tabs){
    const holder=node("div",undefined,"tab"+(s===active?" active":""));
    const o=btn((s.kind&&!s.local?"⇆ ":"")+(s.nickname||s.name)+(s.tunnel?" · "+tunnelState(s):s.closed?" · 已断开":""),()=>select(s),"tab-open");
    o.role="tab";o.setAttribute("aria-selected",String(s===active));o.title=s.tunnel?s.tunnel.description:s.name+(s.local?" · 本地":"");
    const c=btn("×",()=>requestClose(s),"tab-close");c.title="关闭 "+s.name;
    o.prepend(node("i",undefined,"state-dot "+(s.closed?"":s.auth||s.local?"live":"wait")));
    holder.classList.toggle("visible-pane",panes.layout.visible.includes(s));
    holder.oncontextmenu=e=>{e.preventDefault();showTabMenu(s,e.clientX,e.clientY);};
    o.onkeydown=e=>{
      if(fileMenuShortcut(e)){e.preventDefault();const box=holder.getBoundingClientRect();showTabMenu(s,box.left,box.bottom);}
    };
    holder.onauxclick=e=>{if(e.button===1)requestClose(s);};
    holder.append(o,c);els.tabs.append(holder);
  }
}
function refreshWorkspace(){
  panes.paint(ui.layout,tabs,active);
  showProfiles();showTabs();
  const p=profileOf(active);
  els.welcome.hidden=!!active;
  $("#workspace-save").disabled=!active;
  $("#workspace-restore").hidden=!ui.workspace;
  if(ui.workspace)$("#workspace-restore").textContent="恢复工作区  ·  "+ui.workspace.tabs.length+" 个标签";
  $(".work").classList.toggle("idle",!active);
  els.scope.replaceChildren(node("b",active?(active.kind==="keygen"?"生成密钥 · "+active.name:active.kind==="key-debug"?"密钥诊断 · "+active.name:active.tunnel?active.name:active.kind?"端口转发 · "+active.name:active.name):"未连接"),
    node("span",active?.tunnel?active.tunnel.description:p?.host?p.user+"@"+p.host+":"+p.port:(active?.kind==="keygen"?"本机 OpenSSH":"选择一台服务器开始")));
  if(active?.local)els.scope.replaceChildren(node("b",active.name),node("span","本机"));
  $("#term-search").disabled=!active;
  $("#term-reopen").disabled=!canReopen(active);
  $("#term-reopen").title=active?.closed?"重新连接":"复制会话";
  $("#quick").disabled=!hasShell(active);
  $("#quick").title=hasShell(active)?"单击即发送至当前终端":active&&!active.kind&&!active.closed?"正在等待 SSH 认证，认证成功后自动启用":"请先连接 SSH 终端";
  $("#term-clear").disabled=!active;
  terminalCopy.sync();
  $("#term-disconnect").disabled=!active||active.closed;
  $("#status-meta").textContent=active?.local?(active.closed?"本地终端已结束":"本地终端"):active?.tunnel ? tunnelState(active) : active&&!active.kind ? (active.auth&&!active.closed?"已连接":active.closed?(active.failed?"连接失败":"已断开"):"连接中")+" · "+(active.encoding||"UTF-8").toUpperCase() : "未连接";
  $("#history-open").disabled=!active||!!active.kind;
  $("#forward").disabled=profiles.length===0;
  $("#key-debug").disabled=!active?.saved || active.kind==="keygen";
  for(const id of ["path","refresh","upload","mkdir","file-filter"])$("#"+id).disabled=!hasFileTools(active);
  $("#up").disabled=!canGoUp(active);
  $("#command-save").disabled=!hasShell(active);
  const localReady=active?.local && !!active.id && !active.closed;
  for(const id of ["command-line","command-send"])$("#"+id).disabled=!hasShell(active)&&!localReady;
  $("#command-line").placeholder=active?.local?"输入本地命令，仅发送到当前终端":"确认已进入远端 Shell 后输入命令";
}
function select(s,focus=true){
  terminalCopy.hide();
  hideFileMenu();
  if(s!==active)finder.hide();
  $("#file-filter").value=s?.filter||"";
  if(active){
    active.draft=$("#command-line").value;
    if(panel==="overview")active.collapsed=$("#panel-body").hidden;
    active.recordHistory=$("#command-save").checked;
  }
  active=s;
  $("#command-line").value=s?.draft||"";
  $("#command-save").checked=!!s?.recordHistory;
  const compact=innerHeight<650 && ["grid","rows"].includes(ui.layout);
  setCollapsed(panel==="overview" && (s?.collapsed??(!!s?.local || compact)));
  refreshWorkspace();
  els.tabs.querySelector(".active")?.scrollIntoView({block:"nearest",inline:"nearest"});
  if(panel==="log")renderLog();
  if(s){
    els.path.value=s.path;
    renderFiles(hasFileTools(s)?s.files:null);renderStats(hasFileTools(s)?s.stats:null);
    syncServerPanels(s);
    requestAnimationFrame(()=>{if(active===s)fit(s,focus);});
  }else{els.path.value=".";renderFiles(null);renderStats(null);}
}
function fit(s,focus=false){
  if(!s||s.destroyed||s.element.hidden)return;
  try{
    s.fit.fit();
    if(focus && active===s && !document.querySelector("dialog[open]") && $("#find-bar").hidden)s.term.focus();
    if(s.id&&!s.closed){
      const size=s.term.rows+":"+s.term.cols;
      if(size!==s.lastSize){
        s.lastSize=size;
        api("/api/session/"+s.id+"/size",{data:{rows:s.term.rows,cols:s.term.cols}}).catch(()=>{});
      }
    }
  }catch{}
}
function queueInput(s,text){
  if(s.closed||s.destroyed||!s.id)return;
  const bytes=E.encode(text);
  s.send=s.send.then(async()=>{
    for(let i=0;i<bytes.length&&!s.destroyed;){
      let end=Math.min(i+32768,bytes.length);
      while(end<bytes.length&&(bytes[end]&0xc0)===0x80)end--;
      await api("/api/session/"+s.id+"/in",{body:bytes.subarray(i,end)});i=end;
    }
  }).catch(e=>note(e.message,true));
}
async function openTab(p,forward={},custom=null){
  if(tabs.length>=16){note("最多打开 16 个标签。",true);return;}
  const term=new Terminal({fontFamily:"'Cascadia Mono', Consolas, monospace",fontSize:ui.font,lineHeight:1.14,
    cursorBlink:ui.blink,scrollback:ui.scrollback,allowProposedApi:true,theme:palettes[ui.theme]});
  const addon=new FitAddon.FitAddon();term.loadAddon(addon);
  const element=node("div",undefined,"term");
  const s={local:custom?.local, name:forward.tunnel?p.name+" · "+tunnelLabels[forward.kind]:p.name,tunnel:forward.tunnel||null,profile:p,saved:custom?null:p.name,element,term,fit:addon,path:".",files:null,stats:null,id:null,cursor:0,closed:false,destroyed:false,kind:forward.kind||custom?.kind||"",send:Promise.resolve(),ephemeralHistory:[],draft:"",auth:false,failed:false,encoding:"utf-8",decoder:null};
  tabs.push(s);panes.mount(s);select(s);fit(s);
  element.addEventListener("paste",e=>{
    e.stopImmediatePropagation();e.preventDefault();
    safePaste(s,e.clipboardData?.getData("text/plain")||"");
  },true);
  term.onData(text=>queueInput(s,text));
  terminalCopy.bind(s);
  term.attachCustomKeyEventHandler(e=>{
    if(e.type!=="keydown")return true;
    if(e.ctrlKey&&e.shiftKey&&e.code==="KeyV"){e.preventDefault();navigator.clipboard.readText().then(t=>safePaste(s,t)).catch(()=>note("请用系统粘贴快捷键。",true));return false;}
    return true;
  });
  try{
    const x=await (custom?custom.request(term.rows,term.cols):api("/api/open",{data:{name:p.name,rows:term.rows,cols:term.cols,kind:forward.kind||"",spec:forward.spec||""}}));
    s.id=x.id;if(custom)s.saved=x.saved||null;if(x.label)s.name=x.label;
    s.encoding=x.encoding||"utf-8";s.decoder=s.encoding==="utf-8"?null:new TextDecoder(s.encoding);
    addLog(s,s.local?"本地终端已启动":s.kind?"任务已启动":"SSH 连接开始");
    refreshWorkspace();
    if(s.destroyed){await api("/api/session/"+s.id+"/close",{data:{}});return;}
    if(s===active)note(s.local?"已打开本地终端 "+s.name:s.kind==="keygen"?"请在本地终端为新密钥设置口令。":s.kind==="key-debug"?"日志会显示客户端尝试的密钥。分享报错时请遮住主机、用户和文件路径。":s.tunnel?"正在建立隧道…":s.kind?"转发进程已启动。":"SSH 进程已启动；认证状态以终端输出为准。");
    if(!s.kind)term.writeln("LiteSSH · 正在发起 SSH 连接");
    else if(s.kind==="keygen")term.writeln("LiteSSH · 本地 ssh-keygen（不是远端服务器）。");
    else if(s.kind==="key-debug")term.writeln("LiteSSH · 仅测试公钥认证，不尝试账号密码。");
    else if(s.tunnel){
      term.writeln("LiteSSH · "+s.tunnel.description);
      term.writeln("关闭此标签会停止隧道。");
    }
    fit(s,false);poll(s);
  }catch(e){s.closed=true;s.failed=true;if(!s.destroyed){term.writeln("无法启动: "+e.message);addLog(s,"无法启动会话",true);refreshWorkspace();note(e.message,true);}}
}
async function poll(s){
  if(s.destroyed||s.closed||closing)return;
  const sid=s.id;
  if(s.repairing)return setTimeout(()=>{if(s.id===sid)poll(s);},100);
  try{
    const r=await request("/api/session/"+sid+"/out?from="+s.cursor);
    const bytes=new Uint8Array(await r.arrayBuffer());
    if(s.destroyed||s.id!==sid)return;
    if(s.repairing)return setTimeout(()=>{if(s.id===sid)poll(s);},100);
    s.cursor=Number(r.headers.get("X-Lite-Next"))||s.cursor;
    sshPrompt(s,r.headers.get("X-Lite-Question"));
    if(bytes.length)s.term.write(s.decoder?s.decoder.decode(bytes,{stream:true}):bytes);
    if(!s.auth&&r.headers.get("X-Lite-Authenticated")==="true"){
      s.auth=true;s.failed=false;addLog(s,s.tunnel?"隧道监听已就绪":"SSH 认证成功");
      if(s.tunnel){
        s.term.writeln("\r\n[隧道监听已就绪；目标服务需实际访问验证]");
        if(s===active)note(s.tunnel.description+"；监听已就绪。");
      }
      refreshWorkspace();
      if(r.headers.get("X-Lite-Closed")!=="true")syncServerPanels(s);
    }
    const problem=r.headers.get("X-Lite-Problem");
    if(problem && problem!==s.problem && !s.declined){
      s.problem=problem;s.failed=problem!=="unsaved";
      const desc={auth:"SSH 认证失败",hostkey:"主机指纹验证失败",changed:"主机指纹已变化。未重新配对，请核实主机和 known_hosts 记录。",revoked:"主机密钥已撤销，禁止重新配对。请联系管理员。",unsaved:"主机密钥未能写入 known_hosts，请检查文件权限。",refused:"连接被拒绝",timeout:"连接超时",dns:"无法解析主机",agent:"尝试了过多的身份", "key-permission":"本机私钥权限不符合要求","forward-bind":"无法绑定监听端口，可能已被占用","forward-remote":"服务器没有接受远程转发"}[problem]||"连接失败";
      addLog(s,desc,true);
      if(s.tunnel||["changed","revoked","unsaved","hostkey"].includes(problem)){s.term.writeln("\r\n["+desc+"]");note(desc,true);}
      else note(desc+"；可用「密钥诊断」查看详细输出",true);
      refreshWorkspace();
    }
    if(r.headers.get("X-Lite-Closed")==="true"){
      s.closed=true;sshPrompt(s,null);transfers.detach(s);
      if(s.local){
        addLog(s,"本地终端已结束");s.term.writeln("\r\n[本地终端已结束]");
      }else if(s.tunnel){
        s.failed=!s.auth||s.failed;
        const msg=s.failed?"隧道启动失败":"隧道已停止";
        addLog(s,msg,s.failed);s.term.writeln("\r\n["+msg+"]");
        if(s===active&&!s.problem)note(msg,s.failed);
      }else{
        if(!s.auth&&!s.kind)s.failed=true;
        addLog(s,s.auth?"SSH 已断开":!s.kind?"SSH 未建立或已结束":"任务已结束",!s.kind&&!s.auth);
        s.term.writeln(s.kind==="keygen"?"\r\n[密钥任务已结束，请回管理器检查]":"\r\n[连接已关闭]");
      }
      refreshWorkspace();
      if(s===active){renderFiles(null);renderStats(null);}
      return;
    }
    setTimeout(()=>{if(s.id===sid)poll(s);},s.element.hidden?260:48);
  }catch(e){
    if(sid!==s.id)return;
    if(s.repairing)return setTimeout(()=>{if(s.id===sid)poll(s);},100);
    if(!s.destroyed&&!closing){s.closed=true;s.failed=true;sshPrompt(s,null);transfers.detach(s);addLog(s,"终端通道断开",true);s.term.writeln("\r\n["+e.message+"]");refreshWorkspace();if(s===active){renderFiles(null);renderStats(null);note(e.message,true);}}
  }
}
async function requestClose(s) {
  if (s.destroyed) return;
  if (!s.closed && ui.confirm_tab_close !== false) {
    const choice = await showAppPrompt({
      title: "断开并关闭标签？",
      description: "将关闭「" + (s.nickname || s.name) + "」并结束此会话。",
      accept: "断开并关闭",
      danger: true,
      checkbox: "不再提示",
    });
    if (!choice || s.destroyed) return;
    if (choice.checked) {
      try {
        await saveUi({ confirm_tab_close: false });
        note("已关闭单个标签的确认提示，可在设置中恢复。");
      } catch {
        note("未能保存偏好，下次关闭标签时仍会提示。", true);
      }
    }
  }
  close(s);
}
function close(s){
  hideTabMenu();terminalCopy.hide();sshPrompt(s,null);
  const ix=tabs.indexOf(s);
  if(ix<0)return;
  tabs.splice(ix,1);s.destroyed=true;if(!s.closed)addLog(s,"已手动断开");
  if(s.id)api("/api/session/"+s.id+"/close",{data:{}}).catch(e=>note(e.message,true));
  if(active===s)finder.hide();
  transfers.detach(s);
  const next=panes.unmount(s);
  s.term.dispose();s.element.remove();
  if(active===s)select(next||tabs[Math.min(ix,tabs.length-1)]||null);else refreshWorkspace();
}
function renderStats(s){
  els.stats.replaceChildren();
  const live=hasFileTools(active);
  $("#stats-live").hidden=!live;
  const loading=live&&active.metricsPending, error=live&&active.metricsError;
  if(live)$("#stats-live").textContent=loading?"采样中":error?"等待重试":"每 10 秒自动刷新";
  if(!s){
    if(active?.local){els.stats.append(node("p","本地终端不采集远程状态。","muted initial"));return;}
    els.stats.append(node("p",loading?"正在读取并采样 CPU 占用…":error||(!hasFileTools(active)?"SSH 认证成功后自动读取状态。支持 Linux / OpenWrt。":"等待自动采样…"),"muted initial"));
    return;
  }
  const grid=node("div",undefined,"metrics");
  const available=Number.isFinite(s.memory_available)&&s.memory_total>0;
  const memoryUsed=available?s.memory_total-s.memory_available:null;
  const mem=available?memoryUsed/s.memory_total*100:null;
  const uptime=s.uptime?Math.floor(s.uptime/3600)+"h "+Math.floor(s.uptime%3600/60)+"m":"—";
  const network=Number.isFinite(s.rx)&&Number.isFinite(s.tx)?"↓"+size(s.rx)+"/s ↑"+size(s.tx)+"/s":"—";
  const capacity=n=>n>=1048576?(n/1048576).toFixed(1)+" GiB":n>=1024?(n/1024).toFixed(1)+" MiB":n+" KiB";
  for(const [label,pct,sub,digits] of [
    ["CPU 占用",s.cpu,"最近约 1 秒",1],
    ["内存占用",mem,available?capacity(memoryUsed)+" / "+capacity(s.memory_total)+(s.memory_estimated?"（估算）":""):"",0],
    ["磁盘占用 · /",s.disk?.percent,s.disk?capacity(s.disk.used_kib)+" / "+capacity(s.disk.total_kib):"",0],
  ]){
    const cell=node("div",undefined,"metric usage-metric");
    const valid=Number.isFinite(pct);
    cell.append(node("span",label,"label"),node("b",valid?pct.toFixed(digits)+"%":"—"));
    if(valid){
      const meter=document.createElement("meter");
      meter.min=0;meter.max=100;meter.value=Math.max(0,Math.min(100,pct));meter.setAttribute("aria-label",label);
      cell.append(meter);
    }
    cell.append(node("span",valid?sub:"未能读取此指标","metric-sub"));
    grid.append(cell);
  }
  const details="负载（1m） "+(s.load||"—")+" · 运行 "+uptime+" · 网络 "+network;
  const caption=(s.host||"远程主机")+" · 采样 "+new Date(s.sampledAt).toLocaleTimeString("zh-CN");
  els.stats.append(grid,node("p",details,"muted stats-caption"),node("p",caption+(loading?" · 正在刷新…":error?" · 上次成功采样（刷新失败）":""),"muted stats-caption"));
  if(error)els.stats.append(node("p",error,"stats-caption stats-error"));
}
let statsRequests=0;
function pumpStatus(){
  if(closing||statsRequests>=2)return;
  const now=Date.now();
  const due=tabs.filter(s=>hasFileTools(s)&&s.overviewStarted&&!s.metricsPending&&(s.nextStatsAt||0)<=now);
  due.sort((a,b)=>(a.nextStatsAt||0)-(b.nextStatsAt||0)||(b===active)-(a===active));
  for(const s of due){if(statsRequests>=2)break;status(s);}
}
async function status(s){
  if(!hasFileTools(s)||s.metricsPending||statsRequests>=2)return;
  statsRequests++;
  s.metricsPending=true;
  if(s===active)renderStats(s.stats);
  try{
    const x=await api("/api/status",{headers:sessionHeaders(s),data:{name:s.saved||""}});
    if(hasFileTools(s))s.stats={...x,sampledAt:Date.now()};
    s.metricsError=null;s.metricsFailures=0;
  }catch(e){
    if(hasFileTools(s))s.metricsError=e.message;
    s.metricsFailures=Math.min(3,(s.metricsFailures||0)+1);
  }finally{
    s.nextStatsAt=Date.now()+Math.min(60000,10000*2**(s.metricsFailures||0));
    s.metricsPending=false;statsRequests--;
    if(s===active&&hasFileTools(s))renderStats(s.stats);
  }
}
setInterval(pumpStatus,1000);
function setCollapsed(collapsed){
  hideFileMenu();
  const p=$("#panel-body"),b=$("#collapse");
  p.hidden=collapsed;
  b.textContent=collapsed?"展开":"收起";
  b.setAttribute("aria-expanded",String(!collapsed));
}
$("#collapse").onclick=()=>setCollapsed(!$("#panel-body").hidden);
for(const b of document.querySelectorAll("[data-panel]"))b.onclick=()=>{
  hideFileMenu();
  if($("#panel-body").hidden)$("#collapse").click();
  panel=b.dataset.panel;$("#transfers-panel").hidden=panel!=="transfers";$("#server-overview").hidden=panel!=="overview";$("#log-panel").hidden=panel!=="log";
  if(panel==="log")renderLog();
  for(const q of document.querySelectorAll("[data-panel]"))q.classList.toggle("selected",q===b);
};
$("#search").oninput=showProfiles;
$("#new").onclick=$("#start").onclick=()=>openProfile();
$("#key-debug").onclick=()=>{const p=profileOf(active);if(p&&active?.saved)openTab(p,{kind:"key-debug"});};
const tunnelForm=$("#tunnel-form");
const tunnelHelp={
  local:"在本机监听 127.0.0.1。SSH 服务器负责连接目标主机和端口。例：本机 8080 → 服务器侧 127.0.0.1:80。",
  remote:"申请在 SSH 服务器的 127.0.0.1 上监听，由本机连接目标服务。服务器须允许远程转发；若管理员强制对外绑定，其他机器也可能访问。",
  socks:"在本机监听 127.0.0.1。把支持 SOCKS5 的应用指向该端口，由 SSH 服务器连接应用请求的目标。"
};
function updateTunnelForm(resetPort){
  const f=tunnelForm.elements, isSocks=f.kind.value==="socks";
  for(const row of tunnelForm.querySelectorAll("[data-tunnel-target]")){
    row.hidden=isSocks;row.querySelector("input").disabled=isSocks;
  }
  if(resetPort)f.listen.value=isSocks?"1080":f.kind.value==="remote"?"9090":"8080";
  $("#tunnel-help").textContent=tunnelHelp[f.kind.value];
  $("#tunnel-error").textContent="";
}
function openTunnel(p){
  if(!profiles.length){note("请先保存一条 SSH 连接。",true);return;}
  tunnelForm.reset();
  const sel=tunnelForm.elements.profile;
  sel.replaceChildren(...profiles.map(x=>new Option(x.name+" · "+x.user+"@"+x.host,x.name)));
  if(p&&profiles.some(x=>x.name===p.name))sel.value=p.name;
  updateTunnelForm(true);
  $("#tunnel-dialog").showModal();
}
$("#forward").onclick=()=>openTunnel(profileOf(active));
tunnelForm.elements.kind.onchange=()=>updateTunnelForm(true);
tunnelForm.addEventListener("submit",e=>{
  if(e.submitter?.value!=="open")return;
  e.preventDefault();
  if(tabs.length>=16){$("#tunnel-error").textContent="最多打开 16 个标签，请先关闭一个。";return;}
  const f=tunnelForm.elements, p=profiles.find(x=>x.name===f.profile.value);
  if(!p){$("#tunnel-error").textContent="请选择一条已保存的连接。";return;}
  const kind=f.kind.value, listen=+f.listen.value, target=+f.target.value, host=f.host.value.trim();
  if(kind!=="socks"&&!host){$("#tunnel-error").textContent="请输入目标主机。";return;}
  const spec=kind==="socks"?String(listen):listen+":"+host+":"+target;
  const description=kind==="socks"
    ? "本机 SOCKS5 127.0.0.1:"+listen
    : (kind==="local"?"本机":"服务器")+" 127.0.0.1:"+listen+" → "+(kind==="local"?"服务器侧 ":"本机侧 ")+(host.includes(":")&&!host.startsWith("[")?"["+host+"]":host)+":"+target;
  $("#tunnel-dialog").close();
  openTab(p,{kind,spec,tunnel:{description}});
});
$("#quick").onclick=()=>$("#quick-dialog").showModal();
$("#quick-close").onclick=()=>$("#quick-dialog").close();
for(const [label,cmd] of [["磁盘空间","df -h"],["系统运行时间","uptime"],["内存","free -m"],["实时进程","top"],["OpenWrt 设备信息","ubus call system board"]]){
  $("#quick-commands").append(btn(label+"  /  "+cmd,()=>{
    const s=active;if(!hasShell(s))return;
    $("#quick-dialog").close();sendCommand(s,cmd,$("#command-save").checked);
  },"quick-option"));
}
const passForm=$("#password-form"), passDialog=$("#password-dialog");
let lastDirect=null;
function passPreset(){
  const p=profiles.find(x=>x.name===$("#password-profile").value);
  if(p){passForm.elements.host.value=p.host;passForm.elements.user.value=p.user;passForm.elements.port.value=p.port;}
  $("#direct-saved-password").hidden=!p?.password_saved;
  passForm.elements.password.required=!p?.password_saved;
  for(const key of ["user","host","port"])passForm.elements[key].readOnly=!!p;
}
$("#password-profile").onchange=passPreset;
function openPassword(preset=null){
  passForm.reset();
  const sel=$("#password-profile");sel.replaceChildren(new Option("临时连接，不保存地址",""));
  for(const p of profiles)if(!p.jump)sel.append(new Option(p.name+" · "+p.user+"@"+p.host,p.name));
  const pick=preset?.name||active?.saved;passPreset();
  if(pick&&[...sel.options].some(o=>o.value===pick)){sel.value=pick;passPreset();}
  else if(lastDirect){passForm.elements.host.value=lastDirect.host;passForm.elements.user.value=lastDirect.user;passForm.elements.port.value=lastDirect.port;}
  passDialog.showModal();
};
$("#password-open").onclick=()=>openPassword();
passDialog.addEventListener("close",()=>{passForm.elements.password.value="";});
passForm.addEventListener("submit",e=>{
  if(e.submitter?.value!=="connect")return;
  e.preventDefault();
  const d={name:$("#password-profile").value,user:passForm.elements.user.value.trim(),host:passForm.elements.host.value.trim(),port:+passForm.elements.port.value,password:passForm.elements.password.value};
  passForm.elements.password.value="";passDialog.close();
  if(tabs.length>=16){d.password="";note("最多打开 16 个标签。",true);return;}
  const p={name:d.name||d.host,user:d.user,host:d.host,port:d.port};
  lastDirect=p;
  if(d.name){
    const saved=profiles.find(p=>p.name===d.name);
    if(saved)connectWithPassword(saved,d.password);
    d.password="";
  }else{
    openTab(p,{},{
      request(rows,cols){
        const pending=api("/api/password",{data:{...d,rows,cols}});
        d.password="";
        return pending;
      }
    });
  }
});
const keyDialog=$("#keys-dialog"),keyError=$("#key-error");
async function refreshKeys(){
  const list=$("#keys-list");list.replaceChildren();
  const keys=await api("/api/keys");
  if(!keys.length)list.append(node("p","尚未登记密钥。","muted initial"));
  for(const k of keys){
    const row=node("div",undefined,"record-row"), text=node("div",undefined,"record-main");
    text.append(node("strong",k.name+(k.ready?"":" · 未就绪")),node("small",k.path));row.append(text);
    if(k.public)row.append(btn("复制公钥",async()=>{
      try{
        const r=await api("/api/keys/public",{data:{name:k.name}});
        if(navigator.clipboard){try{await navigator.clipboard.writeText(r.public);note("公钥已复制");return;}catch{}}
        await showAppPrompt({title:"复制 SSH 公钥",description:"已选中公钥，请按 Ctrl+C 复制。",accept:"完成",publicKey:r.public});
      }catch(e){keyError.textContent=e.message;}
    }));
    row.append(btn("移除引用",async()=>{
      if(!await showAppPrompt({title:"移除密钥引用？",description:"将移除「"+k.name+"」的引用，磁盘上的文件会保留。",accept:"移除引用",danger:true}))return;
      try{await api("/api/keys/remove",{data:{name:k.name}});await refreshKeys();}catch(e){keyError.textContent=e.message;}
    }));
    list.append(row);
  }
}
$("#keys-open").onclick=()=>{keyError.textContent="";keyDialog.showModal();refreshKeys().catch(e=>keyError.textContent=e.message);};
$("#keys-close").onclick=()=>keyDialog.close();
$("#key-add").addEventListener("submit",async e=>{
  e.preventDefault();keyError.textContent="";
  try{await api("/api/keys/add",{data:Object.fromEntries(new FormData(e.target))});e.target.reset();await refreshKeys();}catch(x){keyError.textContent=x.message;}
});
$("#key-gen").addEventListener("submit",e=>{
  e.preventDefault();
  const name=new FormData(e.target).get("name");
  e.target.reset();keyDialog.close();
  openTab({name},{},{kind:"keygen",request:(rows,cols)=>api("/api/keys/generate",{data:{name,rows,cols}})});
});

const pasteDialog=$("#paste-dialog"),pasteForm=$("#paste-form");
function openPaste() {
  pasteForm.reset();
  pasteForm.elements.contents.classList.remove("revealed");
  $("#paste-show").textContent="显示文本";
  $("#paste-error").textContent="";
  pasteDialog.showModal();
}
$("#keys-paste").onclick=openPaste;
pasteDialog.addEventListener("close",()=>{pasteForm.elements.contents.value="";});
$("#paste-show").onclick=()=>{
  const visible=pasteForm.elements.contents.classList.toggle("revealed");
  $("#paste-show").textContent=visible?"隐藏文本":"显示文本";
};
pasteForm.addEventListener("submit",async e=>{
  if(e.submitter?.value!=="import")return;
  e.preventDefault();
  const button=e.submitter;
  button.disabled=true;$("#paste-error").textContent="";
  const input={name:pasteForm.elements.keyname.value.trim(),contents:pasteForm.elements.contents.value};
  pasteForm.elements.contents.value="";
  try{
    const pending=api("/api/keys/paste",{data:input});
    input.contents="";
    await pending;
    pasteDialog.close();
    await refreshKeys();note("私钥已导入本机。");
  }catch(e){$("#paste-error").textContent=e.message;}
  finally{button.disabled=false;}
});
const cmd=$("#command-line"),historyDialog=$("#history-dialog");
let selectedHistory=null,historyRows=[];
$("#command-form").addEventListener("submit",e=>{
  e.preventDefault();const s=active,command=cmd.value.trimEnd();
  if(!command.trim()||(!hasShell(s)&&!(s?.local&&s.id&&!s.closed)))return;
  if(/[\x00-\x1f\x7f]/.test(command)){note("只接受单行命令。",true);return;}
  cmd.value="";s.draft="";
  if(s.local){queueInput(s,command+"\r");s.term.focus();return;}
  sendCommand(s,command,$("#command-save").checked,()=>{if(active===s&&!cmd.value)cmd.value=command;});
});
function sendCommand(s,command,save,onError){
  if(!hasShell(s))return;
  s.send=s.send.then(async()=>{
    if(s.destroyed||!hasShell(s))return;
    const res=await api("/api/session/"+s.id+"/command",{data:{command,save}});
    if(save&&!s.saved){
      if(s.ephemeralHistory[0]?.command!==command)s.ephemeralHistory.unshift({command,at:Date.now()/1000});
      s.ephemeralHistory=s.ephemeralHistory.slice(0,100);
    }
    if(s===active)s.term.focus();
    note(res.warning?"命令已发送，历史保存失败："+res.warning:save?"命令已发送并记入历史。":"命令已发送，未记录。",!!res.warning);
  }).catch(e=>{onError?.();note(e.message,true);});
}
function showHistoryRows(){
  const list=$("#history-list"), filter=$("#history-filter").value.trim().toLowerCase();
  list.replaceChildren();
  historyRows.forEach((item,index)=>{
    if(filter&&!item.command.toLowerCase().includes(filter))return;
    const row=node("div",undefined,"record-row"), text=node("div",undefined,"record-main");
    text.append(node("code",item.command),node("small",new Date(item.at*1000).toLocaleString("zh-CN")));
    row.append(text,btn("填入",()=>{
      historyDialog.close();
      if(selectedHistory&&tabs.includes(selectedHistory)&&!selectedHistory.closed){select(selectedHistory,false);cmd.value=item.command;cmd.focus();}
    }),btn("删除",async()=>{
      const s=selectedHistory;if(!s)return;
      try{
        if(s.saved)await api("/api/history/remove",{data:{name:s.saved,index}});
        else s.ephemeralHistory.splice(index,1);
        await loadHistory(s);
      }catch(e){note(e.message,true);}
    }));
    list.append(row);
  });
  if(!list.childElementCount)list.append(node("p",filter?"没有匹配命令。":"还没有历史。勾选「记入历史」后从命令栏发送即可。","muted initial"));
}
async function loadHistory(s){
  const result=s.saved?await api("/api/history",{data:{name:s.saved}}):s.ephemeralHistory;
  if(s!==selectedHistory)return;
  historyRows=result;showHistoryRows();
}
$("#history-open").onclick=()=>{
  if(!active||active.kind)return;
  selectedHistory=active;historyRows=[];$("#history-filter").value="";historyDialog.showModal();
  loadHistory(active).catch(e=>note(e.message,true));
};
$("#history-close").onclick=()=>historyDialog.close();
$("#history-filter").oninput=showHistoryRows;
$("#history-clear").onclick=async()=>{
  const s=selectedHistory;
  if(!s||!await showAppPrompt({title:"清空命令历史？",description:"将删除「"+s.name+"」记录的命令，不会修改远程 Shell 的历史记录。",accept:"清空历史",danger:true}))return;
  try{if(s.saved)await api("/api/history/clear",{data:{name:s.saved}});else s.ephemeralHistory.length=0;await loadHistory(s);}catch(e){note(e.message,true);}
};

function confirmQuit(){
  return showAppPrompt({title:"退出 LiteSSH？",description:"正在运行的本地终端、SSH 会话和隧道将关闭。",accept:"退出并断开",danger:true});
}
$("#quit").onclick=async()=>{
  if(tabs.length&&!await confirmQuit())return;
  try{closing=true;await api("/api/quit",{data:{}});document.body.replaceChildren(node("p","LiteSSH 已退出，可以关闭窗口。","initial"));window.close();}
  catch(e){closing=false;note(e.message,true);}
};
window.addEventListener("pagehide",()=>{
  if(closing)return;
  for(const s of tabs)if(s.id)fetch("/api/session/"+s.id+"/close",{method:"POST",headers:{"X-Lite-Token":token,"Content-Type":"application/json"},body:"{}",keepalive:true}).catch(()=>{});
});
setInterval(()=>{if(!closing)api("/api/live").catch(e=>note(e.message,true));},14000);
const menu=$("#session-menu");
function hideMenu(){menu.hidden=true;}
function showMenu(p,box){
  hideFileMenu();
  menu.replaceChildren();
  const add=(label,fn,cls)=>{const b=btn(label,()=>{hideMenu();Promise.resolve().then(fn).catch(e=>note(e.message,true));},cls);b.role="menuitem";menu.append(b);};
  add("连接",()=>openConnection(p));
  add("打开普通终端",()=>openConnection(p,true));
  add("编辑连接",()=>openProfile(p));
  add("新建 SSH 隧道…",()=>openTunnel(p));
  add(prefs(p.name).favorite?"取消收藏":"加入收藏",()=>changePrefs([p.name],{favorite:!prefs(p.name).favorite}));
  add("移动到分组…",()=>moveGroup([p.name],prefs(p.name).group));
  add("复制地址",()=>copyText(p.user+"@"+p.host+":"+p.port));
  add("密钥诊断",()=>openTab(p,{kind:"key-debug"}));
  add("断开已打开的会话",()=>disconnectNames([p.name]),"danger");
  add("删除连接…",()=>removeProfile(p),"danger");
  menu.hidden=false;
  menu.style.left=Math.max(4,Math.min(box.left,innerWidth-menu.offsetWidth-6))+"px";
  menu.style.top=Math.max(4,Math.min(box.bottom,innerHeight-menu.offsetHeight-6))+"px";
  menu.firstElementChild?.focus();
}
document.addEventListener("pointerdown",e=>{if(!menu.hidden&&!menu.contains(e.target))hideMenu();});
document.addEventListener("keydown",e=>{
  if(menu.hidden)return;
  if(e.key==="Escape"){hideMenu();return;}
  if(e.key==="ArrowDown"||e.key==="ArrowUp"){
    e.preventDefault();
    const all=[...menu.children], index=all.indexOf(document.activeElement);
    all[(index+(e.key==="ArrowDown"?1:-1)+all.length)%all.length]?.focus();
  }
});
window.addEventListener("resize",hideMenu);
function copyText(s){return writeClipboard(s,note);}
async function changePrefs(names,changes){
  await api("/api/prefs/sessions",{data:{names,...changes}});
  const d=await api("/api/prefs");meta=d.sessions;showProfiles();
  note("已更新 "+names.length+" 个连接");
}
async function moveGroup(names,previous=""){
  const g=await showAppPrompt({title:"移动到分组",description:"留空则归入未分组。",field:"分组名称",initial:previous,accept:"移动"});
  if(g!==null)await changePrefs(names,{group:g.trim()});
}
async function removeProfile(p){
  if(tabs.some(s=>s.saved===p.name)){note("请先关闭这个连接的标签再删除。",true);return;}
  if(!await showAppPrompt({title:"删除连接？",description:"将删除「"+p.name+"」的连接设置，不会删除密钥文件。",accept:"删除连接",danger:true}))return;
  await api("/api/profile/remove",{data:{name:p.name}});
  selected.delete(p.name);
  await reloadProfiles();note("已删除 "+p.name);
}
async function disconnectNames(names){
  const targets=tabs.filter(t=>names.includes(t.saved)&&!t.closed);
  if(!targets.length){note("所选连接没有活动会话。");return;}
  if(await showAppPrompt({title:"断开选定会话？",description:"将断开并关闭 "+targets.length+" 个活动标签。",accept:"断开会话",danger:true}))targets.forEach(close);
}
$("#select-toggle").onclick=()=>{
  selecting=!selecting;if(!selecting)selected.clear();
  $("#select-toggle").setAttribute("aria-pressed",String(selecting));showProfiles();
};
$("#batch-connect").onclick=()=>{
  let deferred=0;
  for(const p of profiles.filter(p=>selected.has(p.name))){
    if(prefs(p.name).auth==="password"){deferred++;continue;}
    openConnection(p);
  }
  if(deferred)note("密码连接需逐个输入密码，已跳过 "+deferred+" 项。");
};
$("#batch-group").onclick=()=>moveGroup([...selected]).catch(e=>note(e.message,true));
$("#batch-star").onclick=()=>changePrefs([...selected],{favorite:true}).catch(e=>note(e.message,true));
$("#batch-close").onclick=()=>disconnectNames([...selected]);
$("#term-clear").onclick=()=>{if(active){active.term.clear();active.term.write("\x1b[2J\x1b[H");active.term.focus();note("已清屏，未修改命令历史。");}};
$("#term-disconnect").onclick=()=>{if(active)requestClose(active);};
function saveUi(next){
  const write=uiWrites.then(async()=>{
    const merged={...ui,...next};
    await api("/api/prefs/ui",{data:merged});ui=merged;applyUi();
  });
  uiWrites=write.catch(()=>{});
  return write;
}
$("#theme-toggle").onclick=()=>saveUi({theme:ui.theme==="dark"?"light":"dark"}).catch(e=>note(e.message,true));
$("#settings-open").onclick=()=>{
  const f=$("#settings-form");
  for(const k of ["theme","font","scrollback"])f.elements[k].value=ui[k];
  f.elements.blink.checked=ui.blink;
  f.elements.confirm_tab_close.checked=ui.confirm_tab_close!==false;
  $("#settings-dialog").showModal();
};
$("#settings-form").addEventListener("submit",async e=>{
  if(e.submitter?.value!=="save")return;
  e.preventDefault();const f=e.target.elements;
  try{await saveUi({theme:f.theme.value,font:+f.font.value,scrollback:+f.scrollback.value,blink:f.blink.checked,confirm_tab_close:f.confirm_tab_close.checked});$("#settings-dialog").close();note("终端设置已保存。");}
  catch(x){note(x.message,true);}
});
$("#log-filter").onchange=renderLog;
$("#log-clear").onclick=()=>{statusLogs.length=0;renderLog();};

reloadProfiles().catch(e=>note(e.message,true));


const updDialog=$("#update-dialog"), updText=$("#update-description"), updTitle=$("#update-title");
let offeredVersion=null, dismissedVersion=null, updateLoading=false, updatePoll=null, userCheck=false;
const versionButton=$("#app-version");
function updateTimer(delay){
  clearTimeout(updatePoll);
  if(delay)updatePoll=setTimeout(()=>readUpdate(),delay);
}
function showUpdate(data,manual){
  const state=$("#update-pref-state"), current="当前 v"+data.current;
  const busy=["checking","downloading","restarting"].includes(data.state);
  $("#update-check").disabled=versionButton.disabled=busy;
  versionButton.setAttribute("aria-busy",String(busy));
  versionButton.textContent="v"+data.current;
  versionButton.title=busy?"正在处理更新":"点击检查 GitHub 更新";
  if(!busy && data.state!=="idle")userCheck=false;
  switch(data.state){
    case "idle":
    case "checking":state.textContent=current+" · 正在检查 GitHub…";updateTimer(1300);break;
    case "current":
      state.textContent=current+" · 已是最新版";if(manual)note("已是最新版（v"+data.current+"）。");updateTimer(0);break;
    case "no_release":
      state.textContent=current+" · 暂无已发布的版本";if(manual)note("GitHub 暂无可安装的发布版本。");updateTimer(0);break;
    case "unsupported":
      state.textContent=data.error;if(manual)note(data.error,true);updateTimer(0);break;
    case "available":
      offeredVersion=data.version;
      state.textContent=current+" · 可更新至 v"+offeredVersion;
      updateTimer(0);
      if(manual||dismissedVersion!==offeredVersion){
        updTitle.textContent="发现 LiteSSH v"+offeredVersion;
        updText.textContent="更新将从 GitHub 下载并校验文件，随后关闭本程序的 SSH 会话并重启。保存的会话配置和本地密钥不受影响。";
        $("#update-apply").disabled=false;$("#update-later").disabled=false;
        $("#update-apply").hidden=false;$("#update-later").textContent="稍后";
        if(!updDialog.open)updDialog.showModal();
      }
      break;
    case "downloading":
      state.textContent="正在下载并校验…";updTitle.textContent="正在准备更新";
      updText.textContent="正在下载并校验文件。下载失败时，当前程序不会被替换。";
      $("#update-apply").disabled=true;$("#update-later").disabled=true;
      if(!updDialog.open)updDialog.showModal();
      updateTimer(850);break;
    case "restarting":
      state.textContent="正在退出并安装…"; updTitle.textContent="正在更新并重启";
      updText.textContent="当前窗口即将停止响应，更新完成后会打开新窗口。若没有自动打开，请稍等后从原目录重新启动。";
      closing=true;updateTimer(0);
      setTimeout(()=>window.close(),2000);break;
    case "error":
      state.textContent=data.error||"无法检查更新。";updateTimer(0);
      if(updDialog.open){updTitle.textContent="更新没有完成";updText.textContent=state.textContent;$("#update-apply").hidden=true;$("#update-later").disabled=false;$("#update-later").textContent="关闭";}
      if(manual)note(state.textContent,true);
      break;
  }
}
async function readUpdate(manual=false){
  if(updateLoading)return;
  updateLoading=true;
  try{showUpdate(await api("/api/update"),manual||userCheck);}
  catch{
    if(!closing){
      const message="目前无法读取更新状态。";
      $("#update-pref-state").textContent=message;
      if(userCheck)note(message,true);
      userCheck=false;$("#update-check").disabled=versionButton.disabled=false;
      versionButton.setAttribute("aria-busy","false");
    }
  }
  finally{updateLoading=false;}
}
async function checkFromButton(){
  if(userCheck || versionButton.disabled)return;
  userCheck=true;dismissedVersion=null;
  $("#update-check").disabled=versionButton.disabled=true;
  versionButton.setAttribute("aria-busy","true");
  note("正在检查 GitHub 更新…");
  try{
    await api("/api/update/check",{data:{}});
    await readUpdate(true);
    if(userCheck)updateTimer(850);
  }catch(e){
    userCheck=false;$("#update-check").disabled=versionButton.disabled=false;
    versionButton.setAttribute("aria-busy","false");note(e.message,true);
  }
}
$("#update-check").onclick=versionButton.onclick=checkFromButton;
$("#update-later").onclick=()=>{dismissedVersion=offeredVersion;updDialog.close();};
updDialog.addEventListener("cancel",e=>{
  if($("#update-later").disabled){e.preventDefault();return;}
  dismissedVersion=offeredVersion;
});
$("#update-apply").onclick=async()=>{
  if(!offeredVersion)return;
  $("#update-apply").disabled=true;$("#update-later").disabled=true;
  try{
    await api("/api/update/install",{data:{version:offeredVersion,confirmed:true}});
    await readUpdate(true);
  }catch(e){updText.textContent=e.message;$("#update-apply").disabled=false;$("#update-later").disabled=false;}
};
readUpdate();

// Only the embedded Windows view has the limited native window bridge.
if (window.__litesshNativeWindow && window.ipc) {
  const sendWindow = action => window.ipc.postMessage(action);
  const controls = $("#window-controls");
  const drag = $("#window-drag");
  document.documentElement.dataset.nativeWindow = "true";
  controls.hidden = drag.hidden = false;
  $("#quit").hidden = true;
  $("#window-min").onclick = () => sendWindow("minimize");
  $("#window-max").onclick = () => sendWindow("maximize");
  $("#window-close").onclick = () => sendWindow("close");
  window.__liteWindowMaximized = maximized => {
    document.documentElement.dataset.maximized = String(maximized);
    const label = maximized ? "还原窗口" : "最大化";
    $("#window-max").setAttribute("aria-label", label);
    $("#window-max").title = label;
  };
  window.__liteRequestWindowClose = async () => {
    if (await confirmQuit()) {
      closing = true;
      sendWindow("close-confirmed");
    }
  };
  sendWindow("ready");
  // Modern WebView2 supports the system caption hit-test directly, including
  // double-click and touch. Older runtimes fall back to the native drag call.
  if (!CSS.supports("app-region", "drag")) {
    for (const area of [drag, $(".brand")]) {
      area.addEventListener("mousedown", event => {
        if (event.button === 0) {
          event.preventDefault();
          sendWindow(event.detail === 2 ? "maximize" : "drag");
        }
      });
    }
  }
  for (const edge of ["n", "s", "e", "w", "ne", "nw", "se", "sw"]) {
    const grip = node("div", undefined, "window-grip");
    grip.dataset.edge = edge;
    grip.setAttribute("aria-hidden", "true");
    grip.addEventListener("pointerdown", event => {
      if (event.button === 0) {
        event.preventDefault();
        sendWindow("resize-" + edge);
      }
    });
    document.body.append(grip);
  }
}
