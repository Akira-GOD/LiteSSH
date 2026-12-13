use super::*;
#[path = "credential_vault.rs"]
mod credential_vault;

pub(super) fn forget_password(name: &str) -> Res<()> {
    credential_vault::remove(name)
}

pub(super) fn reconcile_password(name: &str, p: &Profile) -> Res<()> {
    credential_vault::invalidate_changed(name, p)
}
#[path = "gui_tools.rs"]
mod support;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    io::{BufReader, BufWriter, Read},
    process::{Child as Process, ChildStdin, ChildStdout, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use support::*;
use zeroize::Zeroizing;
#[cfg(windows)]
#[path = "native_window.rs"]
mod native_window;
#[path = "updater.rs"]
mod updater;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
pub use updater::run_helper as run_update_helper;
const MAX_FILE: usize = 32 * 1024 * 1024;
const MAX_TERMINAL: usize = 1024 * 1024;
const MAX_SESSIONS: usize = 16;

struct Output {
    data: VecDeque<u8>,
    end: u64,
    closed: bool,
}
struct Session {
    master: Mutex<Box<dyn MasterPty + Send>>,
    input: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    out: Arc<Mutex<Output>>,
    saved: Option<String>,
    encoding: String,
    auth: Arc<Mutex<AuthInfo>>,
    panels: Arc<Mutex<Option<PanelTarget>>>,
    panel_active: Arc<AtomicBool>,
}
struct PanelTarget {
    profile: Profile,
    password: Option<Arc<Secret>>,
}
impl Session {
    fn enable_panels(&self, profile: Profile, password: Option<Arc<Secret>>) {
        let mut target = self.panels.lock().unwrap();
        if self.panel_active.load(Ordering::Acquire) {
            *target = Some(PanelTarget { profile, password });
        }
    }
    fn disable_panels(&self) {
        self.panel_active.store(false, Ordering::Release);
        self.panels.lock().unwrap().take();
    }
}
#[derive(Default)]
struct AuthInfo {
    connected: bool,
    problem: &'static str,
}
fn auth_details(log: &str, state: &mut AuthInfo) {
    if log.lines().any(|l| {
        let clean = l
            .trim_start()
            .strip_prefix("debug1: ")
            .unwrap_or(l.trim_start());
        clean.starts_with("Authenticated to ")
            || clean.starts_with("Authentication succeeded (")
            || clean == "Authentication succeeded."
            || clean == "Entering interactive session."
    }) {
        state.connected = true;
    }
    for (pattern, code) in [
        ("Permission denied", "auth"),
        ("Host key verification failed", "hostkey"),
        ("REMOTE HOST IDENTIFICATION HAS CHANGED", "hostkey"),
        ("Connection refused", "refused"),
        ("Connection timed out", "timeout"),
        ("Could not resolve hostname", "dns"),
        ("Too many authentication failures", "agent"),
        ("UNPROTECTED PRIVATE KEY FILE", "key-permission"),
        ("Address already in use", "forward-bind"),
        ("Could not request local forwarding", "forward-bind"),
        ("remote port forwarding failed", "forward-remote"),
    ] {
        if log.contains(pattern) {
            state.problem = code;
            break;
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.disable_panels();
        if let Ok(child) = self.child.get_mut() {
            let _ = child.kill();
        }
    }
}
struct App {
    token: String,
    host: String,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    secrets: Mutex<HashMap<String, Ask>>,
    vault_io: Mutex<()>,
    panel_jobs: AtomicUsize,
    records: Mutex<Records>,
    updates: updater::SharedUpdate,
    stop: AtomicBool,
    alive: Mutex<Instant>,
}
struct Http {
    status: u16,
    mime: &'static str,
    bytes: Vec<u8>,
    extra: Vec<(&'static str, String)>,
}
impl Http {
    fn bytes(mime: &'static str, bytes: Vec<u8>) -> Self {
        Self {
            status: 200,
            mime,
            bytes,
            extra: Vec::new(),
        }
    }
    fn json(value: Value) -> Self {
        Self::bytes(
            "application/json; charset=utf-8",
            value.to_string().into_bytes(),
        )
    }
    fn error(status: u16, message: impl std::fmt::Display) -> Self {
        Self {
            status,
            ..Self::json(json!({"error":message.to_string()}))
        }
    }
    fn send(self, req: Request) {
        let mut res = Response::from_data(self.bytes).with_status_code(StatusCode(self.status));
        for (k, v) in [
            ("Content-Type",self.mime),("Cache-Control","no-store"),
            ("X-Content-Type-Options","nosniff"),("Referrer-Policy","no-referrer"),
            ("Content-Security-Policy","default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; font-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"),
        ] { res.add_header(Header::from_bytes(k,v).unwrap()); }
        for (k, v) in self.extra {
            res.add_header(Header::from_bytes(k, v).unwrap());
        }
        let _ = req.respond(res);
    }
}
fn random_id() -> Res<String> {
    let mut b = [0u8; 24];
    getrandom::getrandom(&mut b).map_err(|e| err(e.to_string()))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}
fn dims(rows: u16, cols: u16) -> PtySize {
    PtySize {
        rows: rows.clamp(5, 150),
        cols: cols.clamp(10, 400),
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn password_options(p: &Profile, timeout: u16) -> Res<Vec<String>> {
    // Password auth always uses a known host, a fixed route, and no alternate
    // authentication. A known application proxy is allowed, SSH jumps are not.
    let proxy = p
        .proxy
        .as_ref()
        .map_or(Ok("ProxyCommand=none".into()), |proxy| {
            proxy.ssh_option(&p.host, p.port)
        })?;
    Ok([
        "StrictHostKeyChecking=yes".to_owned(),
        "BatchMode=no".into(),
        "PasswordAuthentication=yes".into(),
        "PreferredAuthentications=password".into(),
        "KbdInteractiveAuthentication=no".into(),
        "NumberOfPasswordPrompts=1".into(),
        "PubkeyAuthentication=no".into(),
        proxy,
        "ProxyJump=none".into(),
        "ProxyUseFdpass=no".into(),
        "ControlMaster=no".into(),
        "ControlPath=none".into(),
        "CanonicalizeHostname=no".into(),
        format!("HostName={}", p.host),
        format!("ConnectTimeout={timeout}"),
        "ForwardAgent=no".into(),
    ]
    .into_iter()
    .flat_map(|v| ["-o".to_owned(), v])
    .collect())
}
fn new_session(
    p: &Profile,
    size: PtySize,
    forward: Option<(String, String)>,
    saved: Option<String>,
    ask: Option<&AskVars>,
    verify_only: bool,
    prefs: SessionPrefs,
) -> Res<Arc<Session>> {
    let b = Backend::find()?;
    let mut cmd = CommandBuilder::new(b.0.join(Backend::name("ssh")));
    let mut args = managed_opts(p, "ssh")?;
    args.splice(
        0..0,
        ["-o".to_owned(), format!("ConnectTimeout={}", prefs.timeout)],
    );
    let tcp_forward = match &forward {
        Some((kind, spec)) if kind != "key-debug" => Some(tunnel(&[kind.clone(), spec.clone()])?),
        _ => None,
    };
    let remote_port = tcp_forward
        .as_ref()
        .filter(|(flag, _)| flag == "-R")
        .and_then(|(_, spec)| spec.split(':').nth(1))
        .and_then(|port| port.parse::<u16>().ok());
    let tracked = (forward.is_none() && !verify_only) || tcp_forward.is_some();
    let probe = if tracked {
        // Remote forwarding is not ready until the server accepts its listener.
        // A local callback is sufficient for normal sessions and local/SOCKS
        // forwarding, which OpenSSH binds before executing LocalCommand.
        let marker = if remote_port.is_some() {
            args.splice(0..0, ["-o".into(), "PermitLocalCommand=no".into()]);
            String::new()
        } else {
            let marker = format!("__LITESSH_READY_{}__", random_id()?);
            args.splice(
                0..0,
                [
                    "-o".into(),
                    "PermitLocalCommand=yes".into(),
                    "-o".into(),
                    format!("LocalCommand=echo {marker}"),
                    "-o".into(),
                    "EscapeChar=none".into(),
                ],
            );
            marker
        };
        let log = if remote_port.is_some() {
            Some(runtime_auth_log()?)
        } else {
            runtime_auth_log().ok()
        };
        if let Some(path) = log.as_ref().and_then(|p| p.to_str()) {
            args.splice(
                0..0,
                [
                    "-o".into(),
                    "LogLevel=DEBUG1".into(),
                    "-E".into(),
                    path.into(),
                ],
            );
        }
        Some(AuthProbe {
            log,
            marker: marker.into_bytes(),
            remote_port,
            is_forward: tcp_forward.is_some(),
        })
    } else {
        None
    };
    if let Some(ask) = ask {
        let exe = env::current_exe()?;
        cmd.env("SSH_ASKPASS", exe);
        cmd.env("SSH_ASKPASS_REQUIRE", "force");
        cmd.env("DISPLAY", "litessh");
        cmd.env("LITESSH_ASKPASS_ID", &ask.token);
        cmd.env("LITESSH_ASKPASS_HOST", &ask.host);
        cmd.env(
            "LITESSH_ASKPASS_PROMPT_VALUE",
            format!("{}@{}'s password:", p.user, p.host),
        );
        args.splice(0..0, password_options(p, prefs.timeout)?);
    } else {
        cmd.env("SSH_ASKPASS_REQUIRE", "never");
        cmd.env_remove("LITESSH_ASKPASS_ID");
        cmd.env_remove("LITESSH_ASKPASS_HOST");
        cmd.env_remove("LITESSH_ASKPASS_PROMPT_VALUE");
    }
    if prefs.auth == "key" && ask.is_none() && !verify_only {
        args.splice(
            0..0,
            [
                "-o".into(),
                "PreferredAuthentications=publickey".into(),
                "-o".into(),
                "PasswordAuthentication=no".into(),
                "-o".into(),
                "KbdInteractiveAuthentication=no".into(),
            ],
        );
    }
    if verify_only {
        let strict = [
            "StrictHostKeyChecking=ask".to_owned(),
            "BatchMode=no".into(),
            "PreferredAuthentications=none".into(),
            "NumberOfPasswordPrompts=0".into(),
            "PubkeyAuthentication=no".into(),
            p.proxy
                .as_ref()
                .map_or(Ok("ProxyCommand=none".into()), |proxy| {
                    proxy.ssh_option(&p.host, p.port)
                })?,
            "ProxyJump=none".into(),
            "ControlMaster=no".into(),
            "ControlPath=none".into(),
            "CanonicalizeHostname=no".into(),
            format!("HostName={}", p.host),
            format!("ConnectTimeout={}", prefs.timeout),
        ];
        args.splice(0..0, strict.into_iter().flat_map(|v| ["-o".to_owned(), v]));
    }
    if forward
        .as_ref()
        .is_some_and(|(kind, _)| kind == "key-debug")
    {
        args.splice(
            0..0,
            [
                "-v".into(),
                "-o".into(),
                "PreferredAuthentications=publickey".into(),
                "-o".into(),
                "PasswordAuthentication=no".into(),
                "-o".into(),
                "KbdInteractiveAuthentication=no".into(),
            ],
        );
        args.push("-tt".into());
    } else if let Some((flag, spec)) = tcp_forward {
        args.extend([
            "-N".into(),
            "-T".into(),
            "-o".into(),
            "ExitOnForwardFailure=yes".into(),
            "-o".into(),
            "ControlMaster=no".into(),
            "-o".into(),
            "ControlPath=none".into(),
            "-o".into(),
            "GatewayPorts=no".into(),
            flag,
            spec,
        ]);
    } else {
        args.push("-tt".into());
    }
    args.extend(["--".into(), p.host.clone()]);
    cmd.args(args);
    cmd.env("TERM", "xterm-256color");
    let log = probe.as_ref().and_then(|p| p.log.clone());
    let result = pty_command(cmd, size, saved, prefs.encoding, probe);
    if result.is_err() {
        if let Some(log) = log {
            let _ = fs::remove_file(log);
        }
    }
    result
}
struct AuthProbe {
    log: Option<PathBuf>,
    marker: Vec<u8>,
    remote_port: Option<u16>,
    is_forward: bool,
}
fn remote_forward_ready(log: &str, port: u16) -> bool {
    let prefix = format!("remote forward success for: listen 127.0.0.1:{port},");
    log.lines().any(|line| {
        let line = line.trim_start();
        line.strip_prefix("debug1: ")
            .unwrap_or(line)
            .starts_with(&prefix)
    })
}
fn runtime_auth_log() -> Res<PathBuf> {
    let dir = profiles()?
        .parent()
        .ok_or_else(|| err("会话目录不存在"))?
        .join("runtime-logs");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("ssh-{}.log", random_id()?));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(&path)?;
    Ok(path)
}

#[derive(Default)]
struct MarkerFilter {
    marker: Vec<u8>,
    pending: Vec<u8>,
    newlines: u8,
}
impl MarkerFilter {
    fn new(marker: Vec<u8>) -> Self {
        Self {
            marker,
            ..Self::default()
        }
    }
    fn take(&mut self, chunk: &[u8]) -> (Vec<u8>, bool) {
        self.pending.extend_from_slice(chunk);
        if self.newlines != 0 {
            while let Some(c) = self.pending.first().copied() {
                if c == b'\r' && self.newlines > 1 {
                    self.pending.remove(0);
                    self.newlines -= 1;
                    continue;
                }
                if c == b'\n' {
                    self.pending.remove(0);
                }
                self.newlines = 0;
                break;
            }
        }
        if self.marker.is_empty() {
            return (std::mem::take(&mut self.pending), false);
        }
        if let Some(i) = self
            .pending
            .windows(self.marker.len())
            .position(|s| s == self.marker)
        {
            let n = self.marker.len();
            self.pending.drain(i..i + n);
            self.marker.clear();
            self.newlines = 3;
            let mut extra = 0;
            for &c in &self.pending[i..] {
                if c == b'\r' && self.newlines > 1 {
                    self.newlines -= 1;
                    extra += 1;
                    continue;
                }
                if c == b'\n' {
                    extra += 1;
                }
                self.newlines = 0;
                break;
            }
            self.pending.drain(i..i + extra);
            return (std::mem::take(&mut self.pending), true);
        }
        let max = self.pending.len().min(self.marker.len() - 1);
        let retain = (1..=max)
            .rev()
            .find(|&n| self.pending.ends_with(&self.marker[..n]))
            .unwrap_or(0);
        let tail = self.pending.split_off(self.pending.len() - retain);
        (std::mem::replace(&mut self.pending, tail), false)
    }
}
fn pty_command(
    cmd: CommandBuilder,
    size: PtySize,
    saved: Option<String>,
    encoding: String,
    probe: Option<AuthProbe>,
) -> Res<Arc<Session>> {
    let pair = native_pty_system().openpty(size)?;
    let child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let input = pair.master.take_writer()?;
    let out = Arc::new(Mutex::new(Output {
        data: VecDeque::new(),
        end: 0,
        closed: false,
    }));
    let auth = Arc::new(Mutex::new(AuthInfo::default()));
    let panels = Arc::new(Mutex::new(None));
    let panel_active = Arc::new(AtomicBool::new(true));
    let pane = panels.clone();
    let alive = panel_active.clone();
    let mut marker = MarkerFilter::default();
    if let Some(AuthProbe {
        log: Some(log),
        marker: marker_bytes,
        remote_port,
        is_forward,
    }) = probe
    {
        marker = MarkerFilter::new(marker_bytes);
        let a = auth.clone();
        let o = out.clone();
        thread::spawn(move || {
            loop {
                if !a.lock().unwrap().connected {
                    if let Ok(f) = fs::File::open(&log) {
                        let mut buf = Vec::new();
                        let _ = f.take(262144).read_to_end(&mut buf);
                        let data = String::from_utf8_lossy(&buf);
                        let mut info = a.lock().unwrap();
                        auth_details(&data, &mut info);
                        if let Some(port) = remote_port {
                            info.connected = remote_forward_ready(&data, port);
                        } else if is_forward {
                            info.connected = data
                                .lines()
                                .any(|line| line == "debug1: Entering interactive session.")
                                && info.problem.is_empty();
                        }
                    }
                }
                if o.lock().unwrap().closed {
                    break;
                }
                thread::sleep(Duration::from_millis(125));
            }
            for _ in 0..5 {
                if fs::remove_file(&log).is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(150));
            }
        });
    } else if let Some(probe) = probe {
        marker = MarkerFilter::new(probe.marker);
    }
    let o = out.clone();
    let state = auth.clone();
    thread::spawn(move || {
        let mut tmp = [0u8; 8192];
        let push = |data: &[u8]| {
            let mut x = o.lock().unwrap();
            x.data.extend(data);
            x.end += data.len() as u64;
            if x.data.len() > MAX_TERMINAL {
                let excess = x.data.len() - MAX_TERMINAL;
                x.data.drain(..excess);
            }
        };
        while let Ok(n) = reader.read(&mut tmp) {
            if n == 0 {
                break;
            }
            let (visible, ready) = marker.take(&tmp[..n]);
            if ready {
                let mut status = state.lock().unwrap();
                status.connected = true;
                status.problem = "";
            }
            push(&visible);
        }
        push(&marker.pending);
        o.lock().unwrap().closed = true;
        alive.store(false, Ordering::Release);
        pane.lock().unwrap().take();
    });
    Ok(Arc::new(Session {
        master: Mutex::new(pair.master),
        input: Mutex::new(input),
        child: Mutex::new(child),
        out,
        saved,
        encoding,
        auth,
        panels,
        panel_active,
    }))
}
fn encode_terminal<'a>(encoding: &str, bytes: &'a [u8]) -> Res<std::borrow::Cow<'a, [u8]>> {
    let codec = match encoding {
        "gbk" => encoding_rs::GBK,
        "big5" => encoding_rs::BIG5,
        _ => return Ok(std::borrow::Cow::Borrowed(bytes)),
    };
    let value = std::str::from_utf8(bytes)?;
    let (result, _, substituted) = codec.encode(value);
    if substituted {
        return Err(err(
            "输入含有当前终端编码无法表示的字符，请切换 UTF-8 或删去这些字符。",
        ));
    }
    Ok(result)
}
fn term_output(s: &Session, cursor: u64) -> Http {
    let x = s.out.lock().unwrap();
    let start = x.end - x.data.len() as u64;
    let off = (cursor.clamp(start, x.end) - start) as usize;
    let bytes: Vec<_> = x.data.iter().skip(off).take(65536).copied().collect();
    let next = start + off as u64 + bytes.len() as u64;
    let mut r = Http::bytes("application/octet-stream", bytes);
    r.extra.push(("X-Lite-Next", next.to_string()));
    let auth = s.auth.lock().unwrap();
    r.extra
        .push(("X-Lite-Authenticated", auth.connected.to_string()));
    r.extra.push(("X-Lite-Problem", auth.problem.into()));

    r.extra
        .push(("X-Lite-Closed", (x.closed && next == x.end).to_string()));
    r
}

fn info(name: &str, p: &Profile) -> Value {
    let proxy = p
        .proxy
        .as_ref()
        .map(|p| json!({"kind":p.kind,"host":p.host,"port":p.port}));
    json!({"name":name,"user":p.user,"host":p.host,"port":p.port,"key":p.key,"jump":p.jump,"keep":p.keep,"proxy":proxy,"password_saved":credential_vault::available(name,p)})
}
fn all_profiles() -> Res<Vec<Value>> {
    let mut v = Vec::new();
    let entries = match fs::read_dir(profiles()?) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(v),
        Err(e) => return Err(e.into()),
    };
    let mut names = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|s| s.strip_suffix(".profile"))
                .map(str::to_owned)
        })
        .collect::<Vec<_>>();
    names.sort();
    for n in names {
        if let Ok(p) = load(&n) {
            v.push(info(&n, &p));
        }
    }
    Ok(v)
}
#[derive(Deserialize)]
struct Save {
    name: String,
    user: String,
    host: String,
    port: u16,
    key: String,
    jump: String,
    keep: u16,
    replace: bool,
    #[serde(default)]
    proxy_kind: String,
    #[serde(default)]
    proxy_host: String,
    #[serde(default)]
    proxy_port: u16,
    #[serde(default)]
    auth_mode: String,
}
#[derive(Deserialize)]
struct SavedPassword {
    name: String,
    password: String,
    user: String,
    host: String,
    port: u16,
}
#[derive(Deserialize)]
struct Open {
    name: String,
    rows: u16,
    cols: u16,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    spec: String,
}
#[derive(Deserialize)]
struct PasswordOpen {
    user: String,
    host: String,
    port: u16,
    password: String,
    rows: u16,
    cols: u16,
    #[serde(default)]
    name: String,
}
fn password_session(
    app: &App,
    p: Profile,
    saved: Option<String>,
    size: PtySize,
    secret: Secret,
) -> Res<Http> {
    let mut sessions = app.sessions.lock().unwrap();
    if sessions.len() >= MAX_SESSIONS {
        return Err(err("最多同时打开 16 个会话"));
    }
    let id = random_id()?;
    let secret = Arc::new(secret);
    let ask = create_ask(app, secret.clone(), None)?;
    let prefs = saved
        .as_deref()
        .map(|n| session_prefs(app, n))
        .unwrap_or_default();
    let encoding = prefs.encoding.clone();
    let s = match new_session(&p, size, None, saved.clone(), Some(&ask), false, prefs) {
        Ok(s) => s,
        Err(e) => {
            app.secrets.lock().unwrap().remove(&ask.token);
            return Err(e);
        }
    };
    s.enable_panels(p.clone(), Some(secret));
    sessions.insert(id.clone(), s);
    Ok(Http::json(
        json!({"id":id,"saved":saved,"label":format!("{}@{}",p.user,p.host),"encoding":encoding}),
    ))
}

fn password_profile(
    name: &str,
    user: String,
    host: String,
    port: u16,
) -> Res<(Profile, Option<String>)> {
    if port == 0 {
        return Err(err("端口必须为 1–65535"));
    }
    let mut result = Profile {
        user,
        host,
        port,
        ..Profile::default()
    };
    if name.is_empty() {
        return Ok((result, None));
    }
    let name = alias(name)?;
    let saved = load(&name)?;
    if result.user != saved.user || result.host != saved.host || result.port != saved.port {
        return Err(err("目标与保存的连接不一致；请重新选择连接，或选临时连接"));
    }
    if !saved.jump.is_empty() {
        return Err(err("带 SSH 跳板的连接请从终端交互输入密码，或改用密钥"));
    }
    result.proxy = saved.proxy;
    Ok((result, Some(name)))
}
#[derive(Deserialize)]
struct KeyStart {
    name: String,
    rows: u16,
    cols: u16,
}
#[derive(Deserialize)]
struct Enter {
    command: String,
    save: bool,
}
#[derive(Deserialize)]
struct Size {
    rows: u16,
    cols: u16,
}
#[derive(Deserialize)]
struct Remote {
    path: String,
    #[serde(default)]
    dest: String,
    #[serde(default)]
    dir: bool,
}

fn body(req: &mut Request, limit: usize) -> Res<Vec<u8>> {
    if req.body_length().is_some_and(|n| n > limit) {
        return Err(err("请求内容超过大小限制"));
    }
    let mut buf = Vec::new();
    req.as_reader()
        .take((limit + 1) as u64)
        .read_to_end(&mut buf)?;
    if buf.len() > limit {
        return Err(err("请求内容超过大小限制"));
    }
    Ok(buf)
}
fn data<T: serde::de::DeserializeOwned>(req: &mut Request) -> Res<T> {
    Ok(serde_json::from_slice(&body(req, 32768)?)?)
}
fn header(req: &Request, name: &str) -> Option<String> {
    req.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_owned())
}
fn unhex(s: &str) -> Res<String> {
    if s.len() > 16384 || !s.len().is_multiple_of(2) || !s.is_ascii() {
        return Err(err("路径编码错误"));
    }
    let mut out = Vec::new();
    for i in (0..s.len()).step_by(2) {
        out.push(u8::from_str_radix(&s[i..i + 2], 16)?);
    }
    Ok(String::from_utf8(out)?)
}
fn session(app: &App, id: &str) -> Res<Arc<Session>> {
    app.sessions
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .ok_or_else(|| err("终端会话未找到"))
}
fn work(app: &App, req: &mut Request, path: &str) -> Res<Http> {
    let is_post = *req.method() == Method::Post;
    let ok = || Http::json(json!({"ok":true}));
    match (is_post, path) {
        (false, "/api/profiles") => return Ok(Http::json(json!(all_profiles()?))),
        (false, "/api/live") => return Ok(ok()),
        (false, "/api/update") => return Ok(Http::json(updater::snapshot(&app.updates))),
        (true, "/api/update/check") => {
            updater::begin_check(&app.updates);
            return Ok(ok());
        }
        (true, "/api/update/install") => {
            let data: Value = data(req)?;
            if data["confirmed"] != true {
                return Err(err("请先确认需要更新并重启。"));
            }
            updater::begin_download(
                &app.updates,
                data["version"]
                    .as_str()
                    .ok_or_else(|| err("缺少更新版本"))?,
            )?;
            return Ok(ok());
        }
        (false, "/api/prefs") => {
            let mut v = read_prefs(app);
            v["password_vault"] = json!(cfg!(windows));
            return Ok(Http::json(v));
        }
        (true, "/api/prefs/ui") => {
            write_ui(app, data(req)?)?;
            return Ok(ok());
        }
        (true, "/api/prefs/sessions") => {
            update_session_prefs(app, data(req)?)?;
            return Ok(ok());
        }
        (true, "/api/quit") => {
            app.stop.store(true, Ordering::Relaxed);
            return Ok(ok());
        }
        (true, "/api/profile") => {
            let a: Save = data(req)?;
            match a.auth_mode.as_str() {
                "key" if !has_managed_key(app, &a.key) => {
                    return Err(err("请从密钥管理器选择一个已就绪的私钥"));
                }
                "password" if !a.key.is_empty() => {
                    return Err(err("密码登录不应同时指定私钥"));
                }
                "" | "auto" | "key" | "password" => {}
                _ => return Err(err("登录方式无效")),
            }
            let mut v = vec![
                a.name,
                format!("{}@{}", a.user, a.host),
                "-p".into(),
                a.port.to_string(),
                "--keepalive".into(),
                a.keep.to_string(),
            ];
            if !a.key.is_empty() {
                v.extend(["-i".into(), a.key]);
            }
            if !a.jump.is_empty() {
                v.extend(["-J".into(), a.jump]);
            }
            if !a.proxy_kind.is_empty() {
                let endpoint = hostname(&a.proxy_host)?;
                v.extend([
                    "--proxy".into(),
                    format!("{} {endpoint} {}", a.proxy_kind, a.proxy_port),
                ]);
            }
            if a.replace {
                v.push("--replace".into());
            }
            let _vault = app.vault_io.lock().unwrap();
            add(&v)?;
            return Ok(ok());
        }
        (true, "/api/profile/remove") => {
            let a: Value = data(req)?;
            let n = a["name"].as_str().ok_or_else(|| err("缺少别名"))?;
            let _vault = app.vault_io.lock().unwrap();
            credential_vault::remove(n)?;
            fs::remove_file(profile_path(n)?)?;
            return Ok(ok());
        }
        (false, "/api/keys") => return Ok(Http::json(keys(app))),
        (true, "/api/keys/paste") => {
            use zeroize::Zeroize;
            let mut bytes = body(req, 114688)?;
            let request = serde_json::from_slice::<PasteKey>(&bytes);
            bytes.zeroize();
            return Ok(Http::json(import_key(app, request?)?));
        }
        (true, "/api/keys/add") => {
            let k: Key = data(req)?;
            register(app, k, true)?;
            return Ok(ok());
        }
        (true, "/api/keys/remove" | "/api/keys/public") => {
            let a: Value = data(req)?;
            let n = a["name"].as_str().ok_or_else(|| err("缺少密钥名称"))?;
            if path.ends_with("/public") {
                return Ok(Http::json(public_key(app, n)?));
            }
            forget_key(app, n)?;
            return Ok(ok());
        }
        (true, "/api/keys/generate") => {
            let a: KeyStart = data(req)?;
            return Ok(Http::json(keygen(app, a.name, a.rows, a.cols)?));
        }
        (true, "/api/history" | "/api/history/clear" | "/api/history/remove") => {
            let a: Value = data(req)?;
            let n = alias(a["name"].as_str().ok_or_else(|| err("缺少连接名称"))?)?;
            load(&n)?;
            if path.ends_with("/clear") {
                clear_history(app, &n)?;
                return Ok(ok());
            }
            if path.ends_with("/remove") {
                let ix = a["index"]
                    .as_u64()
                    .filter(|n| *n < 100)
                    .ok_or_else(|| err("历史序号无效"))?;
                remove_history_row(app, &n, ix as usize)?;
                return Ok(ok());
            }
            return Ok(Http::json(history(app, &n)));
        }
        (true, "/api/password/store") => {
            let bytes = Zeroizing::new(body(req, 12_288)?);
            let a = serde_json::from_slice::<SavedPassword>(&bytes)?;
            drop(bytes);
            let secret = Secret(a.password);
            let (user, host) = destination(&format!("{}@{}", a.user, a.host))?;
            let _vault = app.vault_io.lock().unwrap();
            let (p, name) = password_profile(&a.name, user, host, a.port)?;
            let name = name.ok_or_else(|| err("请先保存连接，再保存密码"))?;
            credential_vault::save(&name, &p, &secret)?;
            return Ok(ok());
        }
        (true, "/api/password/remove") => {
            let a: Value = data(req)?;
            let name = alias(a["name"].as_str().ok_or_else(|| err("缺少连接名称"))?)?;
            let _vault = app.vault_io.lock().unwrap();
            credential_vault::remove(&name)?;
            return Ok(ok());
        }
        (true, "/api/password/use") => {
            let a: Open = data(req)?;
            let name = alias(&a.name)?;
            let (p, secret) = {
                let _vault = app.vault_io.lock().unwrap();
                let saved = load(&name)?;
                let (p, _) = password_profile(&name, saved.user, saved.host, saved.port)?;
                let secret = credential_vault::unlock(&name, &p)?;
                (p, secret)
            };
            return password_session(app, p, Some(name), dims(a.rows, a.cols), secret);
        }
        (true, "/api/verify-host") => {
            let bytes = Zeroizing::new(body(req, 8192)?);
            let a = serde_json::from_slice::<PasswordOpen>(&bytes)?;
            drop(bytes);
            let secret = Secret(a.password);
            if !secret.0.is_empty() {
                return Err(err("核对主机指纹时请不要发送密码"));
            }
            let (user, host) = destination(&format!("{}@{}", a.user, a.host))?;
            let (p, _) = password_profile(&a.name, user, host, a.port)?;
            let mut sessions = app.sessions.lock().unwrap();
            if sessions.len() >= MAX_SESSIONS {
                return Err(err("最多同时打开 16 个会话"));
            }
            let id = random_id()?;
            let s = new_session(
                &p,
                dims(a.rows, a.cols),
                None,
                None,
                None,
                true,
                SessionPrefs::default(),
            )?;
            sessions.insert(id.clone(), s);
            return Ok(Http::json(json!({"id":id,"label":p.host})));
        }
        (true, "/api/password") => {
            let bytes = Zeroizing::new(body(req, 8192)?);
            let a = serde_json::from_slice::<PasswordOpen>(&bytes)?;
            drop(bytes);
            let secret = Secret(a.password);
            let (user, host) = destination(&format!("{}@{}", a.user, a.host))?;
            let (p, saved) = password_profile(&a.name, user, host, a.port)?;
            return password_session(app, p, saved, dims(a.rows, a.cols), secret);
        }
        (true, "/api/open") => {
            let a: Open = data(req)?;
            let mut sessions = app.sessions.lock().unwrap();
            if sessions.len() >= MAX_SESSIONS {
                return Err(err("最多同时打开 16 个会话"));
            }
            let id = random_id()?;
            let forward = if a.kind.is_empty() {
                None
            } else {
                Some((a.kind, a.spec))
            };
            let n = alias(&a.name)?;
            let history_name = if forward.is_none() {
                Some(n.clone())
            } else {
                None
            };
            let prefs = session_prefs(app, &n);
            let encoding = prefs.encoding.clone();
            let profile = load(&n)?;
            let normal = forward.is_none();
            let s = new_session(
                &profile,
                dims(a.rows, a.cols),
                forward,
                history_name,
                None,
                false,
                prefs,
            )?;
            if normal {
                s.enable_panels(profile, None);
            }
            sessions.insert(id.clone(), s);
            return Ok(Http::json(json!({"id":id,"encoding":encoding})));
        }
        (true, "/api/files/upload") => {
            let _job = panel_job(app)?;
            let session = panel_session(app, req)?;
            let path = unhex(&header(req, "X-Lite-Path").ok_or_else(|| err("缺少路径"))?)?;
            let bytes = body(req, MAX_FILE)?;
            let mut f = Sftp::open(app, &session)?;
            f.upload(&path, &bytes)?;
            return Ok(ok());
        }
        (
            true,
            "/api/files/list"
            | "/api/files/download"
            | "/api/files/mkdir"
            | "/api/files/rename"
            | "/api/files/remove",
        ) => {
            let _job = panel_job(app)?;
            let session = panel_session(app, req)?;
            let a: Remote = data(req)?;
            let mut s = Sftp::open(app, &session)?;
            return Ok(match path {
                "/api/files/list" => Http::json(s.list(&a.path)?),
                "/api/files/download" => {
                    Http::bytes("application/octet-stream", s.download(&a.path)?)
                }
                "/api/files/mkdir" => {
                    s.mkdir(&a.path)?;
                    ok()
                }
                "/api/files/rename" => {
                    s.rename(&a.path, &a.dest)?;
                    ok()
                }
                _ => {
                    s.remove(&a.path, a.dir)?;
                    ok()
                }
            });
        }
        (true, "/api/status") => {
            let _job = panel_job(app)?;
            let session = panel_session(app, req)?;
            return Ok(Http::json(stats(app, &session)?));
        }
        _ => {}
    }
    if let Some(rest) = path.strip_prefix("/api/session/") {
        let (id, op) = rest.split_once('/').ok_or_else(|| err("会话路径错误"))?;
        let (action, query) = op.split_once('?').unwrap_or((op, ""));
        let sess = session(app, id)?;
        match (is_post, action) {
            (false, "out") => {
                return Ok(term_output(
                    &sess,
                    query
                        .strip_prefix("from=")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0),
                ))
            }
            (true, "in") => {
                let b = body(req, 65536)?;
                let mut w = sess.input.lock().unwrap();
                w.write_all(&encode_terminal(&sess.encoding, &b)?)?;
                w.flush()?;
                return Ok(ok());
            }
            (true, "command") => {
                let a: Enter = data(req)?;
                let line = a.command.trim_end();
                plain(line)?;
                if line.trim().is_empty() || line.len() > 2048 {
                    return Err(err("只接受 1–2048 字节的单行命令"));
                }
                if sess.out.lock().unwrap().closed {
                    return Err(err("终端已断开"));
                }
                if !sess.auth.lock().unwrap().connected {
                    return Err(err("等待 SSH 认证完成后再发送命令，输密码请使用终端。"));
                }
                {
                    let mut w = sess.input.lock().unwrap();
                    w.write_all(&encode_terminal(&sess.encoding, line.as_bytes())?)?;
                    w.write_all(b"\r")?;
                    w.flush()?;
                }
                let mut warning = None;
                if a.save {
                    if let Some(n) = sess.saved.as_deref() {
                        if let Err(e) = log_command(app, n, line) {
                            warning = Some(e.to_string());
                        }
                    }
                }
                return Ok(Http::json(json!({"ok":true,"warning":warning})));
            }
            (true, "size") => {
                let z: Size = data(req)?;
                sess.master.lock().unwrap().resize(dims(z.rows, z.cols))?;
                return Ok(ok());
            }
            (true, "close") => {
                sess.disable_panels();
                app.sessions.lock().unwrap().remove(id);
                return Ok(ok());
            }
            _ => {}
        }
    }
    Ok(Http::error(404, "这个操作不存在"))
}
fn handle(app: &App, mut req: Request) {
    let url = req.url().to_owned();
    let host = header(&req, "Host").unwrap_or_default();
    let origin = header(&req, "Origin");
    if host != app.host
        || origin
            .as_deref()
            .is_some_and(|v| v != format!("http://{}", app.host))
    {
        Http::error(403, "仅供本机应用窗口访问").send(req);
        return;
    }
    if url == "/_ask" {
        ask_reply(app, req);
        return;
    }
    if url.starts_with("/api/") {
        if header(&req, "X-Lite-Token").as_deref() != Some(&app.token) {
            Http::error(403, "应用授权已失效，请重新打开 LiteSSH").send(req);
            return;
        }
        if !matches!(req.method(), Method::Get | Method::Post) {
            Http::error(405, "不支持此方法").send(req);
            return;
        }
        *app.alive.lock().unwrap() = Instant::now();
        work(app, &mut req, &url)
            .unwrap_or_else(|e| Http::error(400, e))
            .send(req);
        return;
    }
    if *req.method() != Method::Get {
        Http::error(405, "不支持此方法").send(req);
        return;
    }
    if url == "/" {
        let page =
            include_str!("ui/index.html").replace("__LITESSH_VERSION__", env!("CARGO_PKG_VERSION"));
        Http::bytes("text/html; charset=utf-8", page.into_bytes()).send(req);
        return;
    }
    let asset: Option<(&str, &[u8])> = match url.as_str() {
        "/app.css" => Some(("text/css; charset=utf-8", include_bytes!("ui/app.css"))),
        "/app.js" => Some((
            "text/javascript; charset=utf-8",
            include_bytes!("ui/app.js"),
        )),
        "/xterm.js" => Some((
            "text/javascript; charset=utf-8",
            include_bytes!("ui/xterm.js"),
        )),
        "/xterm.css" => Some(("text/css; charset=utf-8", include_bytes!("ui/xterm.css"))),
        "/fit.js" => Some((
            "text/javascript; charset=utf-8",
            include_bytes!("ui/fit.js"),
        )),
        _ => None,
    };
    if let Some((m, b)) = asset {
        Http::bytes(m, b.to_vec()).send(req);
    } else {
        Http::error(404, "文件不存在").send(req);
    }
}
#[cfg(not(windows))]
fn browser(url: &str) -> Res<()> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(opener).arg(url).spawn()?;
    Ok(())
}
pub use support::askpass_mode;
pub fn start() -> Res<()> {
    let server = Arc::new(Server::http("127.0.0.1:0").map_err(|e| err(e.to_string()))?);
    let host = server
        .server_addr()
        .to_ip()
        .ok_or_else(|| err("本机地址不可用"))?
        .to_string();
    let token = random_id()?;
    let app = Arc::new(App {
        token,
        host,
        sessions: Mutex::new(HashMap::new()),
        secrets: Mutex::new(HashMap::new()),
        vault_io: Mutex::new(()),
        panel_jobs: AtomicUsize::new(0),
        records: Mutex::new(load_records()?),
        updates: Arc::new(Mutex::new(updater::UpdateState::Idle)),

        stop: AtomicBool::new(false),
        alive: Mutex::new(Instant::now()),
    });
    let url = format!("http://{}/#{}", app.host, app.token);
    updater::begin_check(&app.updates);
    for _ in 0..8 {
        let (a, s) = (app.clone(), server.clone());
        thread::spawn(move || {
            while !a.stop.load(Ordering::Relaxed) {
                match s.recv_timeout(Duration::from_millis(250)) {
                    Ok(Some(q)) => handle(&a, q),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });
    }
    let keep_running = || {
        if app.stop.load(Ordering::Relaxed) || updater::exit_to_install(&app.updates) {
            return false;
        }
        app.secrets
            .lock()
            .unwrap()
            .retain(|_, a| a.created.elapsed() < Duration::from_secs(35));
        true
    };
    let headless = env::args().any(|a| a == "--no-browser");
    let result = if headless {
        println!("{url}");
        Ok(())
    } else {
        #[cfg(windows)]
        {
            profiles().and_then(|path| {
                native_window::run(
                    &url,
                    path.with_file_name("desktop-webview"),
                    keep_running,
                    || !app.sessions.lock().unwrap().is_empty(),
                )
            })
        }
        #[cfg(not(windows))]
        browser(&url)
    };
    // The Windows window has its own message loop. Keep the headless / Unix paths
    // callable without a desktop and preserve their lost-browser timeout.
    if (headless || cfg!(not(windows))) && result.is_ok() {
        while keep_running() && app.alive.lock().unwrap().elapsed() < Duration::from_secs(180) {
            thread::sleep(Duration::from_millis(200));
        }
    }
    app.stop.store(true, Ordering::Relaxed);
    app.sessions.lock().unwrap().clear();
    result
}

fn panel_session(app: &App, req: &Request) -> Res<Arc<Session>> {
    let id =
        header(req, "X-Lite-Session").ok_or_else(|| err("请先登录 SSH，再查看文件或服务器状态"))?;
    let s = session(app, &id)?;
    if !s.panel_active.load(Ordering::Acquire) || s.out.lock().unwrap().closed {
        return Err(err("SSH 已断开，请重新连接"));
    }
    if !s.auth.lock().unwrap().connected || s.panels.lock().unwrap().is_none() {
        return Err(err("文件和状态仅对已认证的普通 SSH 终端开放"));
    }
    Ok(s)
}

struct PanelJob<'a>(&'a AtomicUsize);
impl Drop for PanelJob<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}
fn panel_job(app: &App) -> Res<PanelJob<'_>> {
    // Reserve HTTP workers for the one-use AskPass callback and terminal I/O.
    let mut count = app.panel_jobs.load(Ordering::Acquire);
    loop {
        if count >= 4 {
            return Err(err("正在处理其他文件或监控请求，请稍后刷新"));
        }
        match app.panel_jobs.compare_exchange_weak(
            count,
            count + 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Ok(PanelJob(&app.panel_jobs)),
            Err(current) => count = current,
        }
    }
}
struct PendingAsk<'a> {
    app: &'a App,
    token: String,
}
impl Drop for PendingAsk<'_> {
    fn drop(&mut self) {
        self.app.secrets.lock().unwrap().remove(&self.token);
    }
}

struct PanelTransport<'a> {
    command: Command,
    args: Vec<String>,
    host: String,
    password: bool,
    ask: Option<PendingAsk<'a>>,
}
fn background<'a>(app: &'a App, s: &Session) -> Res<PanelTransport<'a>> {
    let target = s.panels.lock().unwrap();
    let p = target
        .as_ref()
        .filter(|_| s.panel_active.load(Ordering::Acquire))
        .ok_or_else(|| err("SSH 已断开，请重新连接"))?;
    let host = p.profile.host.clone();
    let mut cmd = Backend::find()?.cmd("ssh")?;
    let mut args = managed_opts(&p.profile, "ssh")?;
    args.splice(
        0..0,
        [
            "-o".into(),
            "StrictHostKeyChecking=yes".into(),
            "-o".into(),
            "ClearAllForwardings=yes".into(),
            "-o".into(),
            "ForwardAgent=no".into(),
            "-o".into(),
            "ConnectTimeout=8".into(),
            "-o".into(),
            "ServerAliveInterval=10".into(),
            "-o".into(),
            "ServerAliveCountMax=2".into(),
        ],
    );
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let ask = if let Some(secret) = &p.password {
        if !p.profile.jump.is_empty() {
            return Err(err("不会向 SSH 跳板自动提交密码"));
        }
        args.splice(0..0, password_options(&p.profile, 8)?);
        let exe = env::current_exe()?;
        let ask = create_ask(app, secret.clone(), Some(Arc::downgrade(&s.panel_active)))?;
        cmd.env("SSH_ASKPASS", exe)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("DISPLAY", "litessh")
            .env("LITESSH_ASKPASS_ID", &ask.token)
            .env("LITESSH_ASKPASS_HOST", &ask.host)
            .env(
                "LITESSH_ASKPASS_PROMPT_VALUE",
                format!("{}@{}'s password:", p.profile.user, p.profile.host),
            );
        Some(PendingAsk {
            app,
            token: ask.token,
        })
    } else {
        args.splice(0..0, ["-o".into(), "BatchMode=yes".into()]);
        cmd.env("SSH_ASKPASS_REQUIRE", "never");
        None
    };
    let password = ask.is_some();
    Ok(PanelTransport {
        command: cmd,
        args,
        host,
        password,
        ask,
    })
}
fn stats(app: &App, session: &Session) -> Res<Value> {
    let PanelTransport {
        command: mut cmd,
        args,
        host,
        password,
        ask: _ask,
    } = background(app, session)?;
    let query = r#"export LC_ALL=C
printf 'HOST '; hostname; printf 'UP '; cat /proc/uptime; printf 'LOAD '; cat /proc/loadavg
awk '/^MemTotal:|^MemAvailable:|^MemFree:/ {print $1, $2}' /proc/meminfo
df -Pk / | awk 'NR>1 && $NF=="/" && $(NF-1) ~ /^[0-9]+%$/ { print "DISK", $(NF-4), $(NF-3), $(NF-1) }'
sample() {
  awk '/^cpu / {print "CPU", $2+$3+$4+$5+$6+$7+$8+$9, $5+$6; exit}' /proc/stat
  awk -F: 'NR>2 {name=$1; gsub(/^[[:space:]]+/, "", name); if(name=="lo") next; sub(/^[[:space:]]+/, "", $2); split($2, f, /[[:space:]]+/); rx+=f[1]; tx+=f[9]} END {printf "NET %.0f %.0f\n", rx, tx}' /proc/net/dev
}
sample; sleep 1; sample"#;
    let out = cmd
        .args(args)
        .args(["-T", "--", &host, query])
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(err(format!(
            "状态读取失败：{}。{}",
            String::from_utf8_lossy(&out.stderr).trim(),
            if password {
                "后台沿用本次 SSH 密码；请检查认证或服务端执行权限"
            } else {
                "后台需要已授权密钥或 ssh-agent；若在终端手动输入了密码，请选密码登录后重连"
            }
        )));
    }
    Ok(parse_stats(&String::from_utf8_lossy(&out.stdout)))
}

fn parse_stats(output: &str) -> Value {
    let mut host = "";
    let mut up = 0.0;
    let mut load = "-";
    let mut total = 0_u64;
    let mut avail = None;
    let mut free = None;
    let mut disk = None;
    let mut cpu = Vec::new();
    let mut net = Vec::new();
    for l in output.lines() {
        if let Some(x) = l.strip_prefix("HOST ") {
            host = x;
        } else if let Some(x) = l.strip_prefix("UP ") {
            up = x
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0);
        } else if let Some(x) = l.strip_prefix("LOAD ") {
            load = x.split_whitespace().next().unwrap_or("-");
        } else if let Some(x) = l.strip_prefix("MemTotal: ") {
            total = x.parse().unwrap_or(0);
        } else if let Some(x) = l.strip_prefix("MemAvailable: ") {
            avail = x.parse::<u64>().ok();
        } else if let Some(x) = l.strip_prefix("MemFree: ") {
            free = x.parse::<u64>().ok();
        } else if let Some(x) = l.strip_prefix("CPU ") {
            if let Some((a, b)) = pair_numbers(x) {
                cpu.push((a, b));
            }
        } else if let Some(x) = l.strip_prefix("NET ") {
            if let Some((a, b)) = pair_numbers(x) {
                net.push((a, b));
            }
        } else if let Some(x) = l.strip_prefix("DISK ") {
            let mut fields = x.split_whitespace();
            if let (Some(blocks), Some(used), Some(percent)) = (
                fields.next().and_then(|v| v.parse::<u64>().ok()),
                fields.next().and_then(|v| v.parse::<u64>().ok()),
                fields
                    .next()
                    .and_then(|v| v.strip_suffix('%'))
                    .and_then(|v| v.parse::<u32>().ok()),
            ) {
                if blocks > 0 && used <= blocks {
                    disk = Some(json!({"total_kib":blocks,"used_kib":used,"percent":percent}));
                }
            }
        }
    }
    let cpu = match cpu.as_slice() {
        [(t1, i1), (t2, i2), ..] if t2 > t1 && i2 >= i1 => {
            Some((1.0 - ((i2 - i1) / (t2 - t1))).clamp(0.0, 1.0) * 100.0)
        }
        _ => None,
    };
    let (rx, tx) = match net.as_slice() {
        [(r1, t1), (r2, t2), ..] => (Some((r2 - r1).max(0.0)), Some((t2 - t1).max(0.0))),
        _ => (None, None),
    };
    let memory_available = avail.or(free).filter(|a| total > 0 && *a <= total);
    json!({"host":host,"cpu":cpu,"rx":rx,"tx":tx,"uptime":up,"load":load,"memory_total":total,"memory_available":memory_available,"memory_estimated":avail.is_none() && memory_available.is_some(),"disk":disk})
}

#[cfg(test)]
#[test]
fn metrics_distinguish_unavailable_from_zero() {
    let s = parse_stats(
        "CPU 100 80\nCPU 200 160\nMemTotal: 1024\nMemAvailable: 0\nMemFree: 5\nDISK 1000 300 31%\n",
    );
    assert!((s["cpu"].as_f64().unwrap() - 20.0).abs() < 0.001);
    assert_eq!(s["memory_available"], 0);
    assert_eq!(s["memory_estimated"], false);
    assert_eq!(s["disk"]["percent"], 31);
    let missing = parse_stats("MemTotal: 1024\nDISK 0 0 0%\n");
    assert!(
        missing["cpu"].is_null()
            && missing["disk"].is_null()
            && missing["memory_available"].is_null()
    );
    let estimate = parse_stats("MemTotal: 1024\nMemFree: 128\n");
    assert_eq!(estimate["memory_available"], 128);
    assert_eq!(estimate["memory_estimated"], true);
}

fn pair_numbers(s: &str) -> Option<(f64, f64)> {
    let mut x = s.split_whitespace();
    Some((x.next()?.parse().ok()?, x.next()?.parse().ok()?))
}

// SFTP v3 over an OpenSSH-authenticated subsystem. All paths are protocol strings, not shell text.
struct Sftp {
    child: Process,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    id: u32,
    panel_active: Arc<AtomicBool>,
}
impl Drop for Sftp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn u32v(v: &mut Vec<u8>, x: u32) {
    v.extend(x.to_be_bytes());
}
fn u64v(v: &mut Vec<u8>, x: u64) {
    v.extend(x.to_be_bytes());
}
fn strv(v: &mut Vec<u8>, s: &[u8]) {
    u32v(v, s.len() as u32);
    v.extend(s);
}
fn take<'a>(v: &mut &'a [u8], n: usize) -> Res<&'a [u8]> {
    if v.len() < n {
        return Err(err("SFTP 返回的包不完整"));
    }
    let (front, tail) = v.split_at(n);
    *v = tail;
    Ok(front)
}
fn read32(v: &mut &[u8]) -> Res<u32> {
    Ok(u32::from_be_bytes(take(v, 4)?.try_into()?))
}
fn read64(v: &mut &[u8]) -> Res<u64> {
    Ok(u64::from_be_bytes(take(v, 8)?.try_into()?))
}
fn reads<'a>(v: &mut &'a [u8]) -> Res<&'a [u8]> {
    let n = read32(v)?;
    take(v, n as usize)
}
fn textpath(p: &str) -> Res<Vec<u8>> {
    plain(p)?;
    if p.is_empty() {
        return Err(err("远端路径不能为空"));
    }
    let mut v = Vec::new();
    strv(&mut v, p.as_bytes());
    Ok(v)
}
fn status(v: &[u8]) -> Res<u32> {
    let mut v = v;
    let n = read32(&mut v)?;
    if n <= 1 {
        return Ok(n);
    }
    let why = String::from_utf8_lossy(reads(&mut v).unwrap_or_default());
    Err(err(format!("SFTP 错误 {n}：{why}")))
}
fn attrs(v: &mut &[u8]) -> Res<(u64, u32, u32)> {
    let flags = read32(v)?;
    let size = if flags & 1 != 0 { read64(v)? } else { 0 };
    if flags & 2 != 0 {
        take(v, 8)?;
    }
    let mode = if flags & 4 != 0 { read32(v)? } else { 0 };
    let mtime = if flags & 8 != 0 {
        read32(v)?;
        read32(v)?
    } else {
        0
    };
    if flags & 0x80000000 != 0 {
        let n = read32(v)?;
        for _ in 0..n {
            reads(v)?;
            reads(v)?;
        }
    }
    Ok((size, mode, mtime))
}
impl Sftp {
    fn open(app: &App, session: &Session) -> Res<Self> {
        let PanelTransport {
            command: mut cmd,
            args,
            host,
            password,
            ask: _ask,
        } = background(app, session)?;
        let mut child = cmd
            .args(args)
            .args(["-T", "-s", "--", &host, "sftp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = BufWriter::new(child.stdin.take().unwrap());
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut s = Self {
            child,
            stdin,
            stdout,
            id: 0,
            panel_active: session.panel_active.clone(),
        };
        s.send(&[1, 0, 0, 0, 3])?;
        let r=s.recv().map_err(|_| if password {
            err("无法读取服务器文件。后台沿用本次 SSH 密码；请确认服务器允许 SFTP")
        } else {
            err("无法读取服务器文件。请确认服务器支持 SFTP，并使用密钥、ssh-agent 或选择密码登录后重连")
        })?;
        if r.first() != Some(&2) || read32(&mut &r[1..])? != 3 {
            return Err(err("服务器未提供 SFTP v3"));
        }
        Ok(s)
    }
    fn recv(&mut self) -> Res<Vec<u8>> {
        let mut n = [0u8; 4];
        self.stdout.read_exact(&mut n)?;
        let count = u32::from_be_bytes(n) as usize;
        if count == 0 || count > 2 * 1024 * 1024 {
            return Err(err("SFTP 数据包长度超出限制"));
        }
        let mut b = vec![0; count];
        self.stdout.read_exact(&mut b)?;
        Ok(b)
    }
    fn send(&mut self, data: &[u8]) -> Res<()> {
        if !self.panel_active.load(Ordering::Acquire) {
            return Err(err("SSH 已断开"));
        }
        self.stdin.write_all(&(data.len() as u32).to_be_bytes())?;
        self.stdin.write_all(data)?;
        self.stdin.flush()?;
        Ok(())
    }
    fn ask(&mut self, code: u8, v: Vec<u8>) -> Res<(u8, Vec<u8>)> {
        self.id += 1;
        let mut q = vec![code];
        u32v(&mut q, self.id);
        q.extend(v);
        self.send(&q)?;
        let packet = self.recv()?;
        let mut x = packet.as_slice();
        let msg = take(&mut x, 1)?[0];
        if read32(&mut x)? != self.id {
            return Err(err("SFTP 请求号不匹配"));
        }
        Ok((msg, x.to_vec()))
    }
    fn expect(&mut self, code: u8, v: Vec<u8>, result: u8) -> Res<Vec<u8>> {
        let (kind, v) = self.ask(code, v)?;
        if kind == result {
            return Ok(v);
        }
        if kind == 101 {
            status(&v)?;
        }
        Err(err("服务器返回了意外的 SFTP 响应"))
    }
    fn yes(&mut self, code: u8, v: Vec<u8>) -> Res<()> {
        let bytes = self.expect(code, v, 101)?;
        if status(&bytes)? != 0 {
            return Err(err("SFTP 操作未成功"));
        }
        Ok(())
    }
    fn list(&mut self, path: &str) -> Res<Value> {
        let resolved = self.expect(16, textpath(path)?, 104)?;
        let mut c = resolved.as_slice();
        if read32(&mut c)? == 0 {
            return Err(err("远端路径不存在"));
        }
        let path = String::from_utf8(reads(&mut c)?.to_vec())?;
        let handle = self.expect(11, textpath(&path)?, 102)?;
        let mut items = Vec::new();
        while items.len() < 2000 {
            let (kind, v) = self.ask(12, handle.clone())?;
            if kind == 101 {
                if status(&v)? == 1 {
                    break;
                }
                return Err(err("SFTP 目录响应有误"));
            }
            if kind != 104 {
                return Err(err("SFTP 目录响应有误"));
            }
            let mut x = v.as_slice();
            let n = read32(&mut x)?;
            for _ in 0..n {
                let raw = reads(&mut x)?;
                reads(&mut x)?;
                let (size, mode, mtime) = attrs(&mut x)?;
                if let Ok(name) = std::str::from_utf8(raw) {
                    if name != "." && name != ".." && !name.contains('/') && plain(name).is_ok() {
                        items.push(json!({"name":name,"size":size,"dir":mode&0o170000==0o040000,"link":mode&0o170000==0o120000,"mtime":mtime}));
                    }
                }
            }
        }
        self.yes(4, handle)?;
        Ok(json!({"path":path,"entries":items,"truncated":items.len()>=2000}))
    }
    fn download(&mut self, path: &str) -> Res<Vec<u8>> {
        let mut q = textpath(path)?;
        u32v(&mut q, 1);
        u32v(&mut q, 0);
        let handle = self.expect(3, q, 102)?;
        let mut out = Vec::new();
        loop {
            let mut q = handle.clone();
            u64v(&mut q, out.len() as u64);
            u32v(&mut q, 32768);
            let (kind, v) = self.ask(5, q)?;
            if kind == 101 && status(&v)? == 1 {
                break;
            }
            if kind != 103 {
                return Err(err("SFTP 文件读取失败"));
            }
            let packet = reads(&mut &v[..])?;
            if packet.is_empty() {
                break;
            }
            if out.len() + packet.len() > MAX_FILE {
                return Err(err("单个文件上限为 32 MiB，请用终端里的原生工具传大文件"));
            }
            out.extend(packet);
        }
        self.yes(4, handle)?;
        Ok(out)
    }
    fn upload(&mut self, path: &str, bytes: &[u8]) -> Res<()> {
        let mut q = textpath(path)?;
        u32v(&mut q, 2 | 8 | 32);
        u32v(&mut q, 0); // write, create, exclusive
        let h = self.expect(3, q, 102)?;
        for (i, chunk) in bytes.chunks(32768).enumerate() {
            let mut q = h.clone();
            u64v(&mut q, (i * 32768) as u64);
            strv(&mut q, chunk);
            self.yes(6, q)?;
        }
        self.yes(4, h)
    }
    fn mkdir(&mut self, path: &str) -> Res<()> {
        let mut q = textpath(path)?;
        u32v(&mut q, 0);
        self.yes(14, q)
    }
    fn remove(&mut self, path: &str, dir: bool) -> Res<()> {
        self.yes(if dir { 15 } else { 13 }, textpath(path)?)
    }
    fn rename(&mut self, src: &str, dst: &str) -> Res<()> {
        let mut q = textpath(src)?;
        q.extend(textpath(dst)?);
        self.yes(18, q)
    }
}

#[cfg(test)]
mod auth_tests {
    use super::*;
    #[test]
    fn strips_random_marker_across_chunks_and_preserves_non_utf8() {
        let mut m = MarkerFilter::new(b"__READY_123__".to_vec());
        assert_eq!(m.take(b"normal\xff__REA"), (b"normal\xff".to_vec(), false));
        assert_eq!(m.take(b"DY_123__\r"), (Vec::new(), true));
        assert_eq!(m.take(b"\nroot$ "), (b"root$ ".to_vec(), false));
    }
    #[test]
    fn waits_for_exact_remote_listener_confirmation() {
        let connected = "debug1: Authenticated to testhost using publickey.";
        let accepted =
            "debug1: remote forward success for: listen 127.0.0.1:8092, connect 127.0.0.1:80";
        let refused =
            "debug1: remote forward failure for: listen 127.0.0.1:8092, connect 127.0.0.1:80";
        assert!(!remote_forward_ready(connected, 8092));
        assert!(!remote_forward_ready(refused, 8092));
        assert!(!remote_forward_ready(accepted, 809));
        assert!(remote_forward_ready(accepted, 8092));
    }

    #[test]
    fn partial_marker_is_not_authentication() {
        let mut m = MarkerFilter::new(b"__READY_123__".to_vec());
        assert_eq!(
            m.take(b"__READY_124__\n"),
            (b"__READY_124__\n".to_vec(), false)
        );
        let mut a = AuthInfo::default();
        auth_details(
            "debug1: Remote: Authentication succeeded (x).\nPermission denied",
            &mut a,
        );
        assert!(!a.connected);
        assert_eq!(a.problem, "auth");
        auth_details("debug1: Entering interactive session.", &mut a);
        assert!(a.connected);
    }
}
