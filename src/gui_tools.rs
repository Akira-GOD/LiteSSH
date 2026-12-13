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
    pub secret: Secret,
    pub created: Instant,
}
pub struct AskVars {
    pub host: String,
    pub token: String,
}

// Only OpenSSH's password prompt can consume this capability. No password in args/env.
pub fn askpass_mode() -> Option<i32> {
    let token = env::var("LITESSH_ASKPASS_ID").ok()?;
    let prompt = env::args().nth(1).unwrap_or_default();
    let expect = env::var("LITESSH_ASKPASS_PROMPT_VALUE").unwrap_or_default();
    if expect.is_empty()
        || !prompt.trim_end().eq_ignore_ascii_case(&expect)
        || token.len() != 48
        || !token.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Some(1);
    }
    let write = || -> Res<()> {
        let addr: SocketAddr = env::var("LITESSH_ASKPASS_HOST")?.parse()?;
        if !addr.ip().is_loopback() {
            return Err(err("askpass 只允许本机地址"));
        }
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        write!(s,"POST /_ask HTTP/1.1\r\nHost: {addr}\r\nX-Lite-Ask: {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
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

pub fn create_ask(app: &App, secret: Secret) -> Res<AskVars> {
    if secret.0.is_empty() || secret.0.len() > 1024 || secret.0.chars().any(char::is_control) {
        return Err(err("请输入有效的 SSH 密码（不可包含控制字符）"));
    }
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
    if let Some(mut a) = secret.filter(|v| v.created.elapsed() < Duration::from_secs(35)) {
        // Move bytes into the reply. This capability is consumed before responding.
        let bytes = std::mem::take(&mut a.secret.0).into_bytes();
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
    } else {
        Http::error(403, "密码请求无效或已过期").send(req);
    }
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
    let s = match pty_command(cmd, dims(rows, cols), None) {
        Ok(s) => s,
        Err(e) => {
            let _ = forget_key(app, &name);
            return Err(e);
        }
    };
    slots.insert(id.clone(), s);
    Ok(json!({"id":id,"name":name,"path":path}))
}
