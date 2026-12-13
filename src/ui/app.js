"use strict";
const $ = s => document.querySelector(s);
const token=location.hash.slice(1)||sessionStorage.getItem("litessh-token");
if(location.hash && token){sessionStorage.setItem("litessh-token",token); history.replaceState(null,"","/");}
const E=new TextEncoder();
let ui={theme:"dark",font:14,blink:true,scrollback:3500},meta={};
let selecting=false, menuProfile=null, statusLogs=[], selected=new Set(), folded=new Set();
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
  if(active)requestAnimationFrame(()=>fit(active));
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
let finishPrompt = null;
let promptReturnFocus = null;
appPrompt.addEventListener("close", () => {
  if (!finishPrompt) return;
  const accept = appPrompt.returnValue === "accept";
  const answer = accept ? (appPrompt.dataset.mode === "input" ? promptInput.value : true) : null;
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
function showAppPrompt({title, description="", accept="确定", danger=false, field, initial="", publicKey}) {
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
  profiles=p;ui=d.ui;meta=d.sessions;passwordVault=!!d.password_vault;applyUi();refreshWorkspace();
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
    :passwordVault?"点保存后自动加密保存。首次连接请先核对主机指纹。":"此平台不保存密码；点「保存并连接」仅使用一次。";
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
  if(!tabs.length){els.tabs.append(node("span","终端标签将在此显示","empty-tabs"));return;}
  for(const s of tabs){
    const holder=node("div",undefined,"tab"+(s===active?" active":""));
    const o=btn((s.kind?"⇆ ":"›_ ")+s.name+(s.tunnel?" · "+tunnelState(s):s.closed?" · 已断开":""),()=>select(s),"tab-open");
    o.role="tab";o.setAttribute("aria-selected",String(s===active));o.title=s.tunnel?s.tunnel.description:s.name;
    const c=btn("×",()=>requestClose(s),"tab-close");c.title="关闭 "+s.name;
    holder.append(o,c);els.tabs.append(holder);
  }
}
function refreshWorkspace(){
  showProfiles();showTabs();
  const p=profileOf(active);
  els.welcome.hidden=!!active;
  for(const s of tabs)s.element.hidden=active!==s;
  els.scope.replaceChildren(node("b",active?(active.kind==="keygen"?"生成密钥 · "+active.name:active.kind==="verify"?"核对指纹 · "+active.name:active.kind==="key-debug"?"密钥诊断 · "+active.name:active.tunnel?active.name:active.kind?"端口转发 · "+active.name:active.name):"未连接"),
    node("span",active?.tunnel?active.tunnel.description:p?.host?p.user+"@"+p.host+":"+p.port:(active?.kind==="keygen"?"本机 OpenSSH":"选择一台服务器开始")));
  $("#quick").disabled=!hasShell(active);
  $("#quick").title=hasShell(active)?"单击即发送至当前终端":active&&!active.kind&&!active.closed?"正在等待 SSH 认证，认证成功后自动启用":"请先连接 SSH 终端";
  $("#term-clear").disabled=!active;
  $("#term-copy").disabled=!active?.term.hasSelection();
  $("#term-disconnect").disabled=!active||active.closed;
  $("#status-meta").textContent=active?.tunnel ? tunnelState(active) : active&&!active.kind ? (active.auth&&!active.closed?"已连接":active.closed?(active.failed?"连接失败":"已断开"):"连接中")+" · "+(active.encoding||"UTF-8").toUpperCase() : "未连接";
  $("#history-open").disabled=!active||!!active.kind;
  $("#forward").disabled=profiles.length===0;
  $("#key-debug").disabled=!active?.saved || active.kind==="keygen" || active.kind==="verify";
  for(const id of ["path","refresh","upload","mkdir"])$("#"+id).disabled=!hasFileTools(active);
  $("#up").disabled=!canGoUp(active);
  for(const id of ["command-line","command-save","command-send"])$("#"+id).disabled=!hasShell(active);
}
function select(s){
  hideFileMenu();
  if(active)active.draft=$("#command-line").value;
  active=s;
  $("#command-line").value=s?.draft||"";
  refreshWorkspace();
  if(panel==="log")renderLog();
  if(s){
    els.path.value=s.path;
    renderFiles(hasFileTools(s)?s.files:null);renderStats(hasFileTools(s)?s.stats:null);
    syncServerPanels(s);
    requestAnimationFrame(()=>{if(active===s)fit(s,true);});
  }else{renderFiles(null);renderStats(null);}
}
function fit(s,focus=false){
  if(s!==active)return;
  try{
    s.fit.fit();
    if(focus)s.term.focus();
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
    cursorBlink:ui.blink,scrollback:ui.scrollback,allowProposedApi:false,theme:palettes[ui.theme]});
  const addon=new FitAddon.FitAddon();term.loadAddon(addon);
  const element=node("div",undefined,"term");els.stage.append(element);term.open(element);
  const s={name:forward.tunnel?p.name+" · "+tunnelLabels[forward.kind]:p.name,tunnel:forward.tunnel||null,profile:p,saved:custom?null:p.name,element,term,fit:addon,path:".",files:null,stats:null,id:null,cursor:0,closed:false,destroyed:false,kind:forward.kind||custom?.kind||"",send:Promise.resolve(),ephemeralHistory:[],draft:"",auth:false,failed:false,encoding:"utf-8",decoder:null};
  tabs.push(s);select(s);fit(s);
  term.onData(text=>queueInput(s,text));
  term.onSelectionChange(()=>{if(s===active)$("#term-copy").disabled=!term.hasSelection();});
  term.attachCustomKeyEventHandler(e=>{
    if(e.type!=="keydown")return true;
    if(e.ctrlKey&&e.shiftKey&&e.code==="KeyC"){const x=term.getSelection();if(x)navigator.clipboard.writeText(x).catch(()=>note("剪贴板不可用，请用右键复制。",true));return false;}
    if(e.ctrlKey&&e.shiftKey&&e.code==="KeyV"){navigator.clipboard.readText().then(t=>term.paste(t)).catch(()=>note("请用系统粘贴快捷键。",true));return false;}
    return true;
  });
  try{
    const x=await (custom?custom.request(term.rows,term.cols):api("/api/open",{data:{name:p.name,rows:term.rows,cols:term.cols,kind:forward.kind||"",spec:forward.spec||""}}));
    s.id=x.id;if(custom)s.saved=x.saved||null;if(x.label)s.name=x.label;
    s.encoding=x.encoding||"utf-8";s.decoder=s.encoding==="utf-8"?null:new TextDecoder(s.encoding);
    addLog(s,s.kind?"任务已启动":"SSH 连接开始");
    refreshWorkspace();
    if(s.destroyed){await api("/api/session/"+s.id+"/close",{data:{}});return;}
    note(s.kind==="keygen"?"请在本地终端为新密钥设置口令。":s.kind==="verify"?"请对照可信的服务器指纹后再确认。":s.kind==="key-debug"?"日志会显示客户端尝试的密钥。分享报错时请遮住主机、用户和文件路径。":s.tunnel?"正在建立隧道。若提示密码或服务器指纹，请在终端处理。":s.kind?"转发进程已启动。":"SSH 进程已启动；认证状态以终端输出为准。");
    if(!s.kind)term.writeln(custom?"LiteSSH · 密码仅用于这次验证；未受信任的主机请先核对指纹。":"LiteSSH · 正在发起 SSH 连接");
    else if(s.kind==="keygen")term.writeln("LiteSSH · 本地 ssh-keygen（不是远端服务器）。");
    else if(s.kind==="verify")term.writeln("请通过可信来源核对指纹，匹配再输入 yes。只检查指纹，不会进行密码登录；之后出现 Permission denied 是正常的。");
    else if(s.kind==="key-debug")term.writeln("LiteSSH · 仅测试公钥认证，不尝试账号密码。");
    else if(s.tunnel){
      term.writeln("LiteSSH · "+s.tunnel.description);
      term.writeln("关闭此标签会停止隧道。");
    }
    fit(s,active===s);poll(s);
  }catch(e){s.closed=true;s.failed=true;if(!s.destroyed){term.writeln("无法启动: "+e.message);addLog(s,"无法启动会话",true);refreshWorkspace();note(e.message,true);}}
}
async function poll(s){
  if(s.destroyed||s.closed||closing)return;
  try{
    const r=await request("/api/session/"+s.id+"/out?from="+s.cursor);
    s.cursor=Number(r.headers.get("X-Lite-Next"))||s.cursor;
    const bytes=new Uint8Array(await r.arrayBuffer());
    if(s.destroyed)return;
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
    if(problem && problem!==s.problem){
      s.problem=problem;s.failed=true;
      const desc={auth:"SSH 认证失败",hostkey:"主机指纹验证失败",refused:"连接被拒绝",timeout:"连接超时",dns:"无法解析主机",agent:"尝试了过多的身份", "key-permission":"本机私钥权限不符合要求","forward-bind":"无法绑定监听端口，可能已被占用","forward-remote":"服务器没有接受远程转发"}[problem]||"连接失败";
      addLog(s,desc,true);
      if(s.tunnel){s.term.writeln("\r\n["+desc+"]");note(desc,true);}
      else note(desc+"；可用「密钥诊断」查看详细输出",true);
      refreshWorkspace();
    }
    if(r.headers.get("X-Lite-Closed")==="true"){
      s.closed=true;
      if(s.tunnel){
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
    setTimeout(()=>poll(s),s===active?48:260);
  }catch(e){
    if(!s.destroyed&&!closing){s.closed=true;s.failed=true;addLog(s,"终端通道断开",true);s.term.writeln("\r\n["+e.message+"]");refreshWorkspace();if(s===active){renderFiles(null);renderStats(null);note(e.message,true);}}
  }
}
async function requestClose(s){
  if(!s.closed&&!await showAppPrompt({title:"断开并关闭标签？",description:"将关闭「"+s.name+"」并结束此会话。",accept:"断开",danger:true}))return;
  close(s);
}
function close(s){
  const ix=tabs.indexOf(s);
  if(ix<0)return;
  tabs.splice(ix,1);s.destroyed=true;if(!s.closed)addLog(s,"已手动断开");
  if(s.id)api("/api/session/"+s.id+"/close",{data:{}}).catch(e=>note(e.message,true));
  s.term.dispose();s.element.remove();
  if(active===s)select(tabs[Math.min(ix,tabs.length-1)]||null);else showTabs();
}
let resizeTimer;
new ResizeObserver(()=>{clearTimeout(resizeTimer);resizeTimer=setTimeout(()=>{if(active)fit(active);},75);}).observe(els.stage);
function join(dir,name){return (dir==="/"?"":dir.replace(/\/$/,""))+"/"+name;}
function parent(dir){return dir.replace(/\/+$/,"").replace(/\/[^/]*$/,"")||"/";}
function canGoUp(s){return hasFileTools(s)&&!/^\/+$/u.test(s.path);}
function goUp(s=active){if(canGoUp(s))listFiles(s.path==="."?"..":parent(s.path),s);}
const fileMenu=$("#file-context-menu");
let fileMenuAnchor=null;
function hideFileMenu(restore=false){
  if(fileMenu.hidden)return;
  fileMenu.hidden=true;
  const target=fileMenuAnchor;
  fileMenuAnchor=null;
  fileMenu.replaceChildren();
  if(restore&&target?.isConnected)target.focus({preventScroll:true});
}
function showFileMenu(event,s,entry,anchor,path){
  if(!hasFileTools(s)||s!==active)return;
  event.preventDefault();event.stopPropagation();
  hideMenu();hideFileMenu();
  fileMenuAnchor=anchor;
  const add=(label,action,cls)=>{
    const b=btn(label,()=>{
      hideFileMenu(true);
      if(hasFileTools(s))Promise.resolve().then(action).catch(e=>note(e.message,true));
    },cls);
    b.role="menuitem";fileMenu.append(b);
  };
  if(entry){
    if(entry.dir||entry.link)add("打开",()=>listFiles(path,s));
    if(!entry.dir)add("下载",()=>download(path,s));
    add("重命名…",()=>rename(path,entry.name,s));
    add("复制远程路径",()=>copyText(path));
    add("删除…",()=>remove(path,entry.dir,s),"danger");
  }else{
    if(canGoUp(s))add("返回上一级",()=>goUp(s));
    add("刷新目录",()=>listFiles(path,s));
    add("上传文件…",()=>pickUpload(s,path));
    add("新建目录…",()=>makeDirectory(s,path));
  }
  const rect=anchor.getBoundingClientRect();
  const pointer=event.type==="contextmenu"&&(event.clientX||event.clientY);
  const x=pointer?event.clientX:rect.left+12, y=pointer?event.clientY:rect.bottom;
  fileMenu.hidden=false;
  fileMenu.style.left=Math.max(5,Math.min(x,innerWidth-fileMenu.offsetWidth-6))+"px";
  fileMenu.style.top=Math.max(5,Math.min(y,innerHeight-fileMenu.offsetHeight-6))+"px";
  fileMenu.firstElementChild?.focus({preventScroll:true});
}
function fileMenuShortcut(e){return e.key==="ContextMenu"||(e.shiftKey&&e.key==="F10");}
document.addEventListener("pointerdown",e=>{if(!fileMenu.hidden&&!fileMenu.contains(e.target))hideFileMenu();});
fileMenu.addEventListener("keydown",e=>{
  const items=Array.from(fileMenu.children), i=items.indexOf(document.activeElement);
  if(e.key==="Escape"||e.key==="Tab"){e.preventDefault();hideFileMenu(true);return;}
  const next={ArrowDown:(i+1)%items.length,ArrowUp:(i-1+items.length)%items.length,Home:0,End:items.length-1}[e.key];
  if(next!==undefined){e.preventDefault();items[next]?.focus();}
});
window.addEventListener("resize",()=>hideFileMenu());
els.files.addEventListener("scroll",()=>hideFileMenu(),{passive:true});
els.files.addEventListener("contextmenu",e=>showFileMenu(e,active,null,els.files,active?.path));
els.files.addEventListener("keydown",e=>{if(fileMenuShortcut(e))showFileMenu(e,active,null,els.files,active?.path);});
function basename(p){return p.split("/").filter(Boolean).at(-1)||"download";}
function size(n){if(n<1024)return n+" B";if(n<1048576)return (n/1024).toFixed(1)+" KiB";return (n/1048576).toFixed(1)+" MiB";}
function when(t){return t?new Date(t*1000).toLocaleString("zh-CN",{hour12:false}):"—";}
function renderFiles(x){
  hideFileMenu();
  els.files.replaceChildren();
  $("#up").disabled=!canGoUp(active);
  if(!hasFileTools(active)){els.files.append(node("p","SSH 认证成功后自动读取远程目录。","muted initial"));return;}
  if(active.filesPending)els.files.append(node("p","正在读取远程目录…","muted initial"));
  if(active.filesError)els.files.append(node("p",active.filesError,"errorline initial"));
  if(!x){
    if(!active.filesPending&&!active.filesError)els.files.append(node("p","点「刷新」读取当前目录。","muted initial"));
    return;
  }
  const tbl=node("table");const head=tbl.createTHead().insertRow();
  for(const t of ["名称","大小","修改时间","操作"])head.append(node("th",t));
  const body=tbl.createTBody();
  const s=active;
  for(const f of [...x.entries].sort((a,b)=>(Number(b.dir)-Number(a.dir))||a.name.localeCompare(b.name,"zh-CN"))){
    const name=f.name, path=join(x.path,name);
    const row=body.insertRow();const c=row.insertCell();
    row.tabIndex=0;
    row.setAttribute("aria-haspopup","menu");
    row.addEventListener("contextmenu",e=>showFileMenu(e,s,f,row,path));
    row.addEventListener("keydown",e=>{if(fileMenuShortcut(e))showFileMenu(e,s,f,row,path);});
    if(f.dir||f.link){
      const b=btn((f.dir?"▰ ":"↗ ")+name,()=>listFiles(path),"file-name dir");b.title=name;c.append(b);
    }else{c.textContent=name;c.title=name;}
    row.insertCell().textContent=f.dir?"—":size(f.size);
    row.insertCell().textContent=when(f.mtime);
    const act=row.insertCell();
    if(!f.dir)act.append(btn("下载",()=>download(path)));
    act.append(btn("改名",()=>rename(path,name)));
    act.append(btn("删除",()=>remove(path,f.dir)));
  }
  els.files.append(tbl);
  if(!x.entries.length)els.files.append(node("p","此目录为空。","muted initial"));
  if(x.truncated)els.files.append(node("p","目录较大：最多显示约 2,000 项。","muted initial"));
}
async function listFiles(p,s=active){
  if(!hasFileTools(s))return;
  const k=s.fileRequest=(s.fileRequest||0)+1;
  s.filesPending=true;s.filesError=null;
  if(s===active)renderFiles(s.files);
  try{
    const x=await api("/api/files/list",{headers:sessionHeaders(s),data:{name:s.saved||"",path:p||"."}});
    if(!hasFileTools(s)||k!==s.fileRequest)return;
    s.path=x.path;s.files=x;
    if(s===active)els.path.value=x.path;
  }catch(e){if(hasFileTools(s)&&k===s.fileRequest)s.filesError=e.message;}
  finally{
    if(k===s.fileRequest){
      s.filesPending=false;
      if(s===active&&hasFileTools(s))renderFiles(s.files);
    }
  }
}
async function download(path,s=active) {
  if(!hasFileTools(s))return;
  note("正在下载 "+basename(path)+"…");
  try{
    const r=await request("/api/files/download",{headers:sessionHeaders(s),data:{name:s.saved||"",path}});
    const blob=await r.blob();
    if(!hasFileTools(s))return;
    const href=URL.createObjectURL(blob);const a=node("a");a.href=href;a.download=basename(path);document.body.append(a);a.click();a.remove();setTimeout(()=>URL.revokeObjectURL(href),20000);
    if(s===active)note("已交给下载管理器："+basename(path));
  }catch(e){if(s===active)note(e.message,true);}
}
function safeName(s){return !!s&&!s.includes("/")&&!s.includes("\\")&&![".",".."].includes(s)&&!/[\x00-\x1f\x7f]/.test(s);}
async function changeFile(action,data,s=active){
  if(!hasFileTools(s))return;
  try{await api("/api/files/"+action,{headers:sessionHeaders(s),data:{name:s.saved||"",...data}});await listFiles(s.path,s);}
  catch(e){if(s===active)note(e.message,true);}
}
async function rename(path,name,s=active){
  if(!hasFileTools(s))return;
  const dest=await showAppPrompt({title:"重命名",description:path,field:"新名称",initial:name,accept:"重命名"});
  if(dest===null||dest===name)return;
  if(!safeName(dest)){note("名称无效。",true);return;}
  changeFile("rename",{path,dest:join(parent(path),dest)},s);
}
async function remove(path,dir,s=active){
  if(!hasFileTools(s))return;
  if(await showAppPrompt({title:"删除远程"+(dir?"目录":"文件")+"？",description:path+(dir?"\n只支持删除空目录。":""),accept:"删除",danger:true}))changeFile("remove",{path,dir},s);
}
async function makeDirectory(s,path){
  if(!hasFileTools(s))return;
  const n=await showAppPrompt({title:"新建目录",description:"当前位置："+path,field:"目录名称",accept:"创建"});
  if(n===null)return;if(!safeName(n)){note("目录名无效。",true);return;}
  changeFile("mkdir",{path:path==="."?n:join(path,n)},s);
}
$("#mkdir").onclick=()=>makeDirectory(active,active?.path);
function hex(s){return Array.from(E.encode(s),b=>b.toString(16).padStart(2,"0")).join("");}
let uploadTarget;
function pickUpload(s,path){if(hasFileTools(s)){uploadTarget={s,path};$("#file").click();}}
$("#upload").onclick=()=>pickUpload(active,active?.path);
async function uploadOne(s,f,target=s?.path){
  if(!f||!hasFileTools(s))return;
  if(f.size>32*1024*1024){note("单文件最大 32 MiB。",true);return;}
  if(!safeName(f.name)){note("文件名无效。",true);return;}
  const path=target==="."?f.name:join(target,f.name);
  try{
    if(active===s)note("正在上传 "+f.name+"…");
    await api("/api/files/upload",{body:f,headers:sessionHeaders(s,{"X-Lite-Path":hex(path)})});
    await listFiles(s.path,s);
    if(active===s)note("上传成功："+f.name);
  }catch(ex){if(active===s)note(ex.message,true);}
}
$("#file").onchange=e=>{const f=e.target.files[0],target=uploadTarget;uploadTarget=null;e.target.value="";if(target)uploadOne(target.s,f,target.path);};
els.files.addEventListener("dragover",e=>{if(hasFileTools(active)&&active.files){e.preventDefault();e.dataTransfer.dropEffect="copy";els.files.classList.add("drag");}});
els.files.addEventListener("dragleave",()=>els.files.classList.remove("drag"));
els.files.addEventListener("drop",async e=>{
  e.preventDefault();els.files.classList.remove("drag");
  const s=active, files=e.dataTransfer.files;
  if(!hasFileTools(s)||!s.files)return;
  if(files.length!==1){note("请一次拖入一个文件。",true);return;}
  // DataTransfer.files is only readable during the synchronous drop event.
  const file=files[0],target=s.path;
  if(await showAppPrompt({title:"上传文件？",description:file.name+" → "+s.name+":"+target,accept:"上传"}))uploadOne(s,file,target);
});
window.addEventListener("dragover",e=>e.preventDefault());
window.addEventListener("drop",e=>e.preventDefault());
function renderStats(s){
  els.stats.replaceChildren();
  const live=hasFileTools(active);
  $("#stats-live").hidden=!live;
  const loading=live&&active.metricsPending, error=live&&active.metricsError;
  if(live)$("#stats-live").textContent=loading?"采样中":error?"等待重试":"每 10 秒自动刷新";
  if(!s){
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
$("#path").addEventListener("keydown",e=>{if(e.key==="Enter")listFiles(e.target.value);});
$("#refresh").onclick=()=>listFiles(els.path.value);
$("#up").onclick=()=>goUp();
$("#collapse").onclick=()=>{
  hideFileMenu();
  const p=$("#panel-body"),b=$("#collapse");p.hidden=!p.hidden;b.textContent=p.hidden?"展开":"收起";b.setAttribute("aria-expanded",String(!p.hidden));
};
for(const b of document.querySelectorAll("[data-panel]"))b.onclick=()=>{
  hideFileMenu();
  panel=b.dataset.panel;$("#server-overview").hidden=panel!=="overview";$("#log-panel").hidden=panel!=="log";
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
$("#verify-host").onclick=()=>{
  for(const k of ["host","user","port"])if(!passForm.elements[k].reportValidity())return;
  const user=passForm.elements.user.value.trim(), host=passForm.elements.host.value.trim(), port=+passForm.elements.port.value;
  const name=$("#password-profile").value;
  const p={name:name||host,user,host,port};lastDirect=p;passDialog.close();
  openTab(p,{},{
    kind:"verify", request:(rows,cols)=>api("/api/verify-host",{data:{name,user,host,port,password:"",rows,cols}})
  });
};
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
  if(!hasShell(s)||!command.trim())return;
  if(/[\x00-\x1f\x7f]/.test(command)){note("只接受单行命令。",true);return;}
  cmd.value="";s.draft="";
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
      if(selectedHistory&&tabs.includes(selectedHistory)&&!selectedHistory.closed){select(selectedHistory);cmd.value=item.command;cmd.focus();}
      historyDialog.close();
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
  return showAppPrompt({title:"退出 LiteSSH？",description:"正在运行的 SSH 会话和隧道将断开。",accept:"退出并断开",danger:true});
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
function hideMenu(){menu.hidden=true;menuProfile=null;}
function showMenu(p,box){
  hideFileMenu();
  menuProfile=p;menu.replaceChildren();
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
async function copyText(s){
  if(!s)return;
  try{await navigator.clipboard.writeText(s);note("已复制");}
  catch{note("剪贴板权限不可用，请用 Ctrl+Shift+C。",true);}
}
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
$("#term-copy").onclick=()=>copyText(active?.term.getSelection());
$("#term-clear").onclick=()=>{if(active){active.term.clear();active.term.write("\x1b[2J\x1b[H");active.term.focus();note("已清屏，未修改命令历史。");}};
$("#term-disconnect").onclick=()=>{if(active)requestClose(active);};
function saveUi(next){
  return api("/api/prefs/ui",{data:next}).then(()=>{ui=next;applyUi();});
}
$("#theme-toggle").onclick=()=>saveUi({...ui,theme:ui.theme==="dark"?"light":"dark"}).catch(e=>note(e.message,true));
$("#settings-open").onclick=()=>{
  const f=$("#settings-form");
  for(const k of ["theme","font","scrollback"])f.elements[k].value=ui[k];
  f.elements.blink.checked=ui.blink;
  $("#settings-dialog").showModal();
};
$("#settings-form").addEventListener("submit",async e=>{
  if(e.submitter?.value!=="save")return;
  e.preventDefault();const f=e.target.elements;
  try{await saveUi({theme:f.theme.value,font:+f.font.value,scrollback:+f.scrollback.value,blink:f.blink.checked});$("#settings-dialog").close();note("显示设置已保存。");}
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
  catch(e){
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
