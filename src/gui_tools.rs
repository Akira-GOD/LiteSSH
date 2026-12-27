use super::*;
use serde::Serialize;
use std::net::{SocketAddr, TcpStream};
use zeroize::Zeroize;

pub struct Secret(pub String);
impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}
pub struct Ask {
    pub secret: Arc<Secret>,
    pub created: Instant,
    pub panel: Option<std::sync::Weak<AtomicBool>>,
}
pub struct AskVars {
    pub host: String,
    pub token: String,
}

// The GUI uses an isolated callback for each foreground SSH process. The
// background password helper has no way to request a trust decision.
pub fn askpass_mode() -> Option<i32> {
    let interactive = env::var("LITESSH_PROMPT_ID").ok();
    let token = interactive
        .clone()
        .or_else(|| env::var("LITESSH_ASKPASS_ID").ok())?;
    let prompt = env::args().nth(1).unwrap_or_default();
    let expect = env::var("LITESSH_ASKPASS_PROMPT_VALUE").unwrap_or_default();
    if token.len() != 48
        || !token.bytes().all(|b| b.is_ascii_hexdigit())
        || prompt.is_empty()
        || prompt.len() > 16384
        || (interactive.is_none()
            && (expect.is_empty() || !prompt.trim_end().eq_ignore_ascii_case(&expect)))
    {
        return Some(1);
    }
    let (route, payload, timeout) = if interactive.is_some() {
        ("/_prompt", prompt.as_bytes(), 125)
    } else {
        ("/_ask", &[][..], 5)
    };
    let write = || -> Res<()> {
        let addr: SocketAddr = env::var("LITESSH_ASKPASS_HOST")?.parse()?;
        if !addr.ip().is_loopback() {
            return Err(err("askpass 只允许本机地址"));
        }
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
        s.set_read_timeout(Some(Duration::from_secs(timeout)))?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        write!(s,"POST {route} HTTP/1.1\r\nHost: {addr}\r\nX-Lite-Ask: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",payload.len())?;
        s.write_all(payload)?;
        let mut r = Vec::new();
        (&mut s).take(16385).read_to_end(&mut r)?;
        let sep = r.windows(4).position(|w| w == b"\r\n\r\n");
        let good = r.starts_with(b"HTTP/1.1 200 ") && sep.is_some() && r.len() <= 16384;
        let result = if good {
            let bytes = &r[sep.unwrap() + 4..];
            let mut out = io::stdout().lock();
            out.write_all(bytes)
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush())
        } else {
            Err(io::Error::other("密码请求未通过"))
        };
        r.zeroize();
        result?;
        Ok(())
    };
    Some(if write().is_ok() { 0 } else { 1 })
}

pub fn validate_password(secret: &Secret) -> Res<()> {
    if secret.0.is_empty() || secret.0.len() > 1024 || secret.0.chars().any(char::is_control) {
        return Err(err("SSH 密码需为 1–1024 字节，不能包含控制字符"));
    }
    Ok(())
}

pub fn create_ask(
    app: &App,
    secret: Arc<Secret>,
    panel: Option<std::sync::Weak<AtomicBool>>,
) -> Res<AskVars> {
    validate_password(&secret)?;
    let token = random_id()?;
    let mut map = app.secrets.lock().unwrap();
    map.retain(|_, v| v.created.elapsed() < Duration::from_secs(35));
    if map.len() >= 16 {
        return Err(err("正在验证的会话太多，请稍候"));
    }
    map.insert(
        token.clone(),
        Ask {
            secret,
            created: Instant::now(),
            panel,
        },
    );
    Ok(AskVars {
        host: app.host.clone(),
        token,
    })
}

pub fn ask_reply(app: &App, req: Request) {
    let key = header(&req, "X-Lite-Ask").unwrap_or_default();
    let secret = if *req.method() == Method::Post && header(&req, "Origin").is_none() {
        app.secrets.lock().unwrap().remove(&key)
    } else {
        None
    };
    if let Some(a) = secret.filter(|v| {
        v.created.elapsed() < Duration::from_secs(35)
            && v.panel
                .as_ref()
                .is_none_or(|w| w.upgrade().is_some_and(|open| open.load(Ordering::Acquire)))
    }) {
        // This one-use capability is consumed before responding. The session's
        // retained copy is never sent to its WebView and drops on disconnect.
        send_answer(req, &a.secret.0);
    } else {
        Http::error(403, "密码请求无效或已过期").send(req);
    }
}

pub(super) fn send_answer(req: Request, answer: &str) {
    let bytes = answer.as_bytes().to_vec();
    // zeroize response-owned bytes after the socket write, including send-failure paths
    let r = ScrubReader { bytes, offset: 0 };
    let len = r.bytes.len();
    let mut res = Response::new(
        StatusCode(200),
        vec![Header::from_bytes("Cache-Control", "no-store").unwrap()],
        r,
        Some(len),
        None,
    );
    res.add_header(Header::from_bytes("Content-Type", "application/octet-stream").unwrap());
    let _ = req.respond(res);
}

struct ScrubReader {
    bytes: Vec<u8>,
    offset: usize,
}
impl Read for ScrubReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.bytes.len() - self.offset);
        buf[..n].copy_from_slice(&self.bytes[self.offset..self.offset + n]);
        self.offset += n;
        Ok(n)
    }
}
impl Drop for ScrubReader {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Key {
    pub name: String,
    pub path: String,
}
#[derive(Serialize, Deserialize, Clone)]
struct CommandRecord {
    command: String,
    at: u64,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Records {
    keys: Vec<Key>,
    history: HashMap<String, Vec<CommandRecord>>,
    #[serde(default)]
    ui: UiPrefs,
    #[serde(default)]
    session_prefs: HashMap<String, SessionPrefs>,
}
fn records_path() -> Res<PathBuf> {
    Ok(profiles()?
        .parent()
        .ok_or_else(|| err("找不到会话目录"))?
        .join("desktop-records.json"))
}
pub fn load_records() -> Res<Records> {
    let path = records_path()?;
    match fs::read(path) {
        Ok(b) => Ok(serde_json::from_slice(&b)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Records::default()),
        Err(e) => Err(e.into()),
    }
}
fn persist(records: &Records) -> Res<()> {
    let path = records_path()?;
    let dir = path.parent().ok_or_else(|| err("找不到会话目录"))?;
    fs::create_dir_all(dir)?;
    let temp = dir.join(format!(".records-{}.tmp", random_id()?));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&temp)?;
    let result = f.write_all(&serde_json::to_vec(records)?);
    drop(f);
    if let Err(e) = result.and_then(|()| fs::rename(&temp, &path)) {
        let _ = fs::remove_file(temp);
        return Err(e.into());
    }
    Ok(())
}
pub fn history(app: &App, name: &str) -> Value {
    let records = app.records.lock().unwrap();
    json!(records
        .history
        .get(name)
        .map(|x| x.as_slice())
        .unwrap_or(&[]))
}
pub fn log_command(app: &App, name: &str, cmd: &str) -> Res<()> {
    let mut records = app.records.lock().unwrap();
    // Keep a bounded number per saved connection, latest first.
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    if !records.history.contains_key(name) && records.history.len() >= 256 {
        return Err(err("命令历史连接数达到上限，请先清理旧历史"));
    }
    let h = records.history.entry(name.into()).or_default();
    if h.first().is_some_and(|x| x.command == cmd) {
        h[0].at = now;
    } else {
        h.insert(
            0,
            CommandRecord {
                command: cmd.into(),
                at: now,
            },
        );
    }
    h.truncate(100);
    persist(&records)
}
pub fn clear_history(app: &App, name: &str) -> Res<()> {
    let mut r = app.records.lock().unwrap();
    r.history.remove(name);
    persist(&r)
}
pub fn remove_history_row(app: &App, name: &str, index: usize) -> Res<()> {
    let mut r = app.records.lock().unwrap();
    if let Some(rows) = r.history.get_mut(name) {
        if index < rows.len() {
            rows.remove(index);
        }
    }
    persist(&r)
}
pub fn key_name(s: &str) -> Res<String> {
    let s = s.trim();
    plain(s)?;
    if s.is_empty() || s.chars().count() > 60 {
        return Err(err("密钥名称应在 1–60 字以内"));
    }
    Ok(s.into())
}
pub fn register(app: &App, key: Key, require_file: bool) -> Res<()> {
    let key = Key {
        name: key_name(&key.name)?,
        path: key.path,
    };
    plain(&key.path)?;
    let p = Path::new(&key.path);
    if !p.is_absolute() {
        return Err(err("请输入私钥的完整绝对路径"));
    }
    if require_file && !p.is_file() {
        return Err(err("私钥文件不存在"));
    }
    if p.extension().is_some_and(|p| p.eq_ignore_ascii_case("pub")) {
        return Err(err("请填写私钥路径，不要选择 .pub 公钥文件"));
    }
    let mut r = app.records.lock().unwrap();
    if r.keys.len() >= 128 {
        return Err(err("密钥条目达到上限"));
    }
    if r.keys
        .iter()
        .any(|x| x.name.eq_ignore_ascii_case(&key.name) || x.path == key.path)
    {
        return Err(err("密钥名称或路径已登记"));
    }
    r.keys.push(key);
    persist(&r)
}
pub fn keys(app: &App) -> Value {
    let r = app.records.lock().unwrap();
    json!(r.keys.iter().map(|k|json!({"name":k.name,"path":k.path,"ready":Path::new(&k.path).is_file(),"public":public_path(k).is_file()})).collect::<Vec<_>>())
}
pub fn has_managed_key(app: &App, path: &str) -> bool {
    !path.is_empty()
        && Path::new(path).is_file()
        && app
            .records
            .lock()
            .unwrap()
            .keys
            .iter()
            .any(|key| key.path == path)
}
pub fn forget_key(app: &App, name: &str) -> Res<()> {
    let mut r = app.records.lock().unwrap();
    r.keys.retain(|k| k.name != name);
    persist(&r)
}
fn public_path(k: &Key) -> PathBuf {
    PathBuf::from(format!("{}.pub", k.path))
}
pub fn public_key(app: &App, name: &str) -> Res<Value> {
    let key = app
        .records
        .lock()
        .unwrap()
        .keys
        .iter()
        .find(|k| k.name == name)
        .cloned()
        .ok_or_else(|| err("密钥条目不存在"))?;
    let mut text = String::new();
    fs::File::open(public_path(&key))?
        .take(16385)
        .read_to_string(&mut text)?;
    let value = text.trim();
    let mut words = value.split_ascii_whitespace();
    let algo = words.next().unwrap_or_default();
    let payload = words.next().unwrap_or_default();
    if value.len() > 16384
        || value.chars().any(char::is_control)
        || !(algo.starts_with("ssh-") || algo.starts_with("ecdsa-") || algo.starts_with("sk-"))
        || payload.is_empty()
        || !payload
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"+/=".contains(&c))
    {
        return Err(err("对应 .pub 文件不是可识别的 SSH 公钥"));
    }
    Ok(json!({"public":value}))
}
pub fn keygen(app: &App, name: String, rows: u16, cols: u16) -> Res<Value> {
    let name = key_name(&name)?;
    let mut slots = app.sessions.lock().unwrap();
    if slots.len() >= MAX_SESSIONS {
        return Err(err("最多同时打开 16 个会话"));
    }
    let id = random_id()?;
    let dir = profiles()?.parent().unwrap().join("generated-keys");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("id_ed25519_{}", &id[..20]));
    let path = path
        .to_str()
        .ok_or_else(|| err("密钥路径无法转换为文本"))?
        .to_owned();
    let b = Backend::find()?;
    b.cmd("ssh-keygen")?;
    let mut cmd = CommandBuilder::new(b.0.join(Backend::name("ssh-keygen")));
    cmd.args(["-t", "ed25519", "-f", &path, "-C", "LiteSSH"]);
    cmd.env("SSH_ASKPASS_REQUIRE", "never");
    register(
        app,
        Key {
            name: name.clone(),
            path: path.clone(),
        },
        false,
    )?;
    let s = match pty_command(cmd, dims(rows, cols), None, "utf-8".into(), None, None) {
        Ok(s) => s,
        Err(e) => {
            let _ = forget_key(app, &name);
            return Err(e);
        }
    };
    slots.insert(id.clone(), s);
    Ok(json!({"id":id,"name":name,"path":path}))
}

#[derive(Deserialize)]
pub struct PasteKey {
    name: String,
    contents: String,
}

fn canonical_private(contents: Secret) -> Res<Secret> {
    let input = contents.0.trim_start_matches('\u{feff}').trim();
    if input.starts_with("PuTTY-User-Key-File") {
        return Err(err(
            "检测到 PuTTY PPK；请先用 PuTTYgen 导出为 OpenSSH 私钥。",
        ));
    }
    if input.len() > 32768 {
        return Err(err("私钥文本超过 32 KiB。"));
    }
    let normalized = Secret(format!("{}\n", input.replace("\r\n", "\n")));
    let mut lines = normalized.0.lines();
    let first = lines.next().unwrap_or("");
    let end = match first {
        "-----BEGIN OPENSSH PRIVATE KEY-----" => "-----END OPENSSH PRIVATE KEY-----",
        "-----BEGIN RSA PRIVATE KEY-----" => "-----END RSA PRIVATE KEY-----",
        "-----BEGIN EC PRIVATE KEY-----" => "-----END EC PRIVATE KEY-----",
        "-----BEGIN DSA PRIVATE KEY-----" => "-----END DSA PRIVATE KEY-----",
        "-----BEGIN PRIVATE KEY-----" => "-----END PRIVATE KEY-----",
        "-----BEGIN ENCRYPTED PRIVATE KEY-----" => "-----END ENCRYPTED PRIVATE KEY-----",
        _ => {
            return Err(err(
                "请粘贴完整私钥（含 BEGIN/END）；.pub 公钥不能用于登录。",
            ))
        }
    };
    let mut base64_len = 0;
    let mut closed = false;
    for line in lines {
        if closed {
            return Err(err("私钥结束行后不能再有其他内容。"));
        }
        if line == end {
            closed = true;
            continue;
        }
        if first != "-----BEGIN OPENSSH PRIVATE KEY-----"
            && (line.is_empty()
                || line.starts_with("Proc-Type: ")
                || line.starts_with("DEK-Info: "))
        {
            if line.chars().any(char::is_control) {
                return Err(err("PEM 私钥头部格式不正确。"));
            }
            continue;
        }
        if line.is_empty()
            || !line
                .bytes()
                .all(|x| x.is_ascii_alphanumeric() || b"+/=".contains(&x))
        {
            return Err(err("私钥正文格式不正确，请从原文件复制完整内容。"));
        }
        base64_len += line.len();
    }
    if !closed || base64_len < 32 || base64_len % 4 != 0 {
        return Err(err("私钥不完整，请检查头、正文与结束行。"));
    }
    Ok(normalized)
}

#[cfg(windows)]
fn restrict_windows_key(path: &Path) -> Res<()> {
    use std::os::windows::process::CommandExt;
    let root =
        PathBuf::from(env::var_os("SystemRoot").ok_or_else(|| err("未找到 Windows 系统目录。"))?)
            .join("System32");
    const NO_WINDOW: u32 = 0x08000000;
    let me = Command::new(root.join("whoami.exe"))
        .args(["/user", "/fo", "csv", "/nh"])
        .creation_flags(NO_WINDOW)
        .output()?;
    let output = String::from_utf8_lossy(&me.stdout);
    let sid = output
        .split(|c: char| c.is_whitespace() || c == ',' || c == '"')
        .find(|s| s.starts_with("S-1-") && s[2..].bytes().all(|b| b.is_ascii_digit() || b == b'-'))
        .ok_or_else(|| err("无法识别 Windows 当前用户，未写入私钥。"))?;
    if !me.status.success() {
        return Err(err("无法识别 Windows 当前用户，未写入私钥。"));
    }
    let acl = Command::new(root.join("icacls.exe"))
        .arg(path)
        .args(["/inheritancelevel:r", "/grant:r", &format!("*{sid}:F")])
        .creation_flags(NO_WINDOW)
        .output()?;
    if !acl.status.success() {
        return Err(err("无法把文件设为仅当前 Windows 用户可访问，未写入私钥。"));
    }
    Ok(())
}

pub fn import_key(app: &App, input: PasteKey) -> Res<Value> {
    let contents = canonical_private(Secret(input.contents))?;
    let name = key_name(&input.name)?;
    if app
        .records
        .lock()
        .unwrap()
        .keys
        .iter()
        .any(|k| k.name.eq_ignore_ascii_case(&name))
    {
        return Err(err("密钥名称已存在，请换一个名称。"));
    }
    let dir = profiles()?
        .parent()
        .ok_or_else(|| err("无法保存到本地密钥目录"))?
        .join("imported-keys");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("identity_{}", &random_id()?[..24]));
    let path_text = path
        .to_str()
        .ok_or_else(|| err("本地密钥路径无法转换为文本。"))?
        .to_owned();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    let result = (|| -> Res<()> {
        #[cfg(windows)]
        restrict_windows_key(&path)?;
        file.write_all(contents.0.as_bytes())?;
        file.flush()?;
        Ok(())
    })();
    drop(file);
    if let Err(e) = result {
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    // OpenSSH validates modern private key structure and can derive a public key from
    // an unencrypted private key without prompting. Preserve encrypted keys as-is.
    if let Ok(b) = Backend::find() {
        if let Ok(mut cmd) = b.cmd("ssh-keygen") {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            let out = cmd
                .args(["-y", "-P", "", "-f", &path_text])
                .stdin(Stdio::null())
                .output();
            if let Ok(out) = out {
                if out.status.success() {
                    let p = PathBuf::from(format!("{path_text}.pub"));
                    let _ = fs::write(p, out.stdout);
                } else if !String::from_utf8_lossy(&out.stderr)
                    .to_ascii_lowercase()
                    .contains("passphrase")
                {
                    let _ = fs::remove_file(&path);
                    return Err(err(
                        "OpenSSH 无法读取此私钥。请核对私钥格式、完整性或本机访问权限。",
                    ));
                }
            }
        }
    }
    if let Err(e) = register(
        app,
        Key {
            name: name.clone(),
            path: path_text.clone(),
        },
        true,
    ) {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(format!("{path_text}.pub"));
        return Err(e);
    }
    Ok(json!({"name":name,"path":path_text}))
}

// A workspace is a list of references, never a serialization of a live PTY,
// command buffer, credential or connection target.
#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "name",
    rename_all = "lowercase",
    deny_unknown_fields
)]
enum TabRef {
    Ssh(String),
    Local(String),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Workspace {
    layout: String,
    tabs: Vec<TabRef>,
    #[serde(default = "equal_split")]
    split: [u8; 2],
    active: usize,
    visible: Vec<usize>,
}

fn equal_split() -> [u8; 2] {
    [50, 50]
}

fn capacity(layout: &str) -> usize {
    match layout {
        "single" => 1,
        "rows" | "columns" => 2,
        "grid" => 4,
        _ => 0,
    }
}

impl Workspace {
    fn valid(&self) -> bool {
        let n = self.tabs.len();
        (1..=MAX_SESSIONS).contains(&n)
            && self.split.iter().all(|n| (25..=75).contains(n))
            && self.active < n
            && self.visible.contains(&self.active)
            && self.visible.len() <= capacity(&self.layout)
            && self
                .visible
                .iter()
                .enumerate()
                .all(|(i, &index)| index < n && !self.visible[..i].contains(&index))
            && self.tabs.iter().all(|tab| match tab {
                TabRef::Ssh(name) => alias(name).is_ok(),
                TabRef::Local(name) => {
                    matches!(name.as_str(), "powershell" | "cmd" | "bash" | "sh")
                }
            })
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    pub theme: String,
    pub font: u16,
    pub blink: bool,
    pub confirm_tab_close: bool,
    pub scrollback: u16,
    pub layout: String,
    workspace: Option<Workspace>,
}
impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            font: 14,
            blink: true,
            confirm_tab_close: true,
            scrollback: 3500,
            layout: "single".into(),
            workspace: None,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionPrefs {
    pub group: String,
    pub favorite: bool,
    pub timeout: u16,
    pub encoding: String,
    pub auth: String,
}
impl Default for SessionPrefs {
    fn default() -> Self {
        Self {
            group: String::new(),
            favorite: false,
            timeout: 10,
            encoding: "utf-8".into(),
            auth: "auto".into(),
        }
    }
}
pub fn session_prefs(app: &App, name: &str) -> SessionPrefs {
    app.records
        .lock()
        .unwrap()
        .session_prefs
        .get(name)
        .cloned()
        .unwrap_or_default()
}
pub fn read_prefs(app: &App) -> Value {
    let r = app.records.lock().unwrap();
    json!({"ui":r.ui,"sessions":r.session_prefs})
}
pub fn write_ui(app: &App, p: UiPrefs) -> Res<()> {
    if !matches!(p.theme.as_str(), "dark" | "light")
        || !(11..=25).contains(&p.font)
        || p.scrollback > 15000
        || capacity(&p.layout) == 0
        || p.workspace.as_ref().is_some_and(|plan| !plan.valid())
    {
        return Err(err("显示设置超出可用范围"));
    }
    let mut r = app.records.lock().unwrap();
    let previous = std::mem::replace(&mut r.ui, p);
    if let Err(e) = persist(&r) {
        r.ui = previous;
        return Err(e);
    }
    Ok(())
}
#[derive(Deserialize)]
pub struct SessionChange {
    pub names: Vec<String>,
    pub group: Option<String>,
    pub favorite: Option<bool>,
    pub timeout: Option<u16>,
    pub encoding: Option<String>,
    pub auth: Option<String>,
}
pub fn update_session_prefs(app: &App, c: SessionChange) -> Res<()> {
    if c.names.is_empty() || c.names.len() > 256 {
        return Err(err("请选择 1–256 个已保存连接"));
    }
    let mut names = Vec::new();
    for n in c.names {
        let n = alias(&n)?;
        load(&n)?;
        names.push(n);
    }
    if let Some(s) = c.group.as_deref() {
        plain(s)?;
        if s.chars().count() > 40 {
            return Err(err("分组名称最多 40 个字符"));
        }
    }
    if c.timeout.is_some_and(|n| !(2..=120).contains(&n)) {
        return Err(err("连接超时须为 2–120 秒"));
    }
    if c.encoding
        .as_deref()
        .is_some_and(|x| !matches!(x, "utf-8" | "gbk" | "big5"))
    {
        return Err(err("不支持所选编码"));
    }
    if c.auth
        .as_deref()
        .is_some_and(|x| !matches!(x, "auto" | "key" | "password"))
    {
        return Err(err("认证方式不支持"));
    }
    let mut r = app.records.lock().unwrap();
    for n in names {
        let p = r.session_prefs.entry(n).or_default();
        if let Some(x) = c.group.as_deref() {
            p.group = x.trim().into();
        }
        if let Some(x) = c.favorite {
            p.favorite = x;
        }
        if let Some(x) = c.timeout {
            p.timeout = x;
        }
        if let Some(x) = c.auth.as_deref() {
            p.auth = x.into();
        }
        if let Some(x) = c.encoding.as_deref() {
            p.encoding = x.into();
        }
    }
    persist(&r)
}

#[test]
fn workspace_contains_only_profile_and_shell_references() {
    let item = json!({"type":"ssh","name":"server"});
    let mut plan = json!({"layout":"columns","tabs":[item,{"type":"local","name":"cmd"}],"active":1,"visible":[0,1]});
    let valid = |v: &Value| serde_json::from_value::<Workspace>(v.clone()).is_ok_and(|p| p.valid());
    assert!(valid(&plan));
    plan["split"] = json!([24, 75]);
    assert!(!valid(&plan));
    plan["split"] = json!([25, 75]);
    assert!(valid(&plan));
    plan["visible"] = json!([1, 1]);
    assert!(!valid(&plan));
    plan["visible"] = json!([1, 2]);
    assert!(!valid(&plan));
    plan["visible"] = json!([0, 1]);
    plan["tabs"][1]["name"] = json!("unknown");
    assert!(!valid(&plan));
    plan["tabs"][1]["name"] = json!("cmd");
    plan["tabs"][0]["password"] = json!("unexpected");
    assert!(!valid(&plan));
}

#[test]
fn tab_close_confirmation_defaults_on_and_can_be_restored() {
    let mut prefs: UiPrefs = serde_json::from_value(json!({"theme":"light"})).unwrap();
    assert!(prefs.confirm_tab_close);
    for enabled in [false, true] {
        prefs.confirm_tab_close = enabled;
        let saved = serde_json::to_vec(&prefs).unwrap();
        prefs = serde_json::from_slice(&saved).unwrap();
        assert_eq!(prefs.confirm_tab_close, enabled);
        assert_eq!(prefs.theme, "light");
    }
}
