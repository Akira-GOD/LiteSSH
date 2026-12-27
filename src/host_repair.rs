//! A changed host key is a new trust decision. Never edit a revocation,
//! a shared pattern, an administrator's host file, or a path supplied by JS.
use super::*;
use std::net::IpAddr;

static WRITE: Mutex<()> = Mutex::new(());
const TTL: Duration = Duration::from_secs(120);

pub(super) struct Offer {
    pub id: String,
    created: Instant,
    target: PanelTarget,
    file: PathBuf,
    original: String,
    line: usize,
    previous: String,
    ip: IpAddr,
    algorithm: String,
    pin: String,
}

fn tool(name: &str) -> Res<Command> {
    let mut c = Backend::find()?.cmd(name)?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c.stderr(Stdio::null());
    Ok(c)
}
fn fingerprint(key: &str) -> Res<String> {
    let mut child = tool("ssh-keygen")?
        .args(["-lf", "-", "-E", "sha256"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let written = writeln!(
        child.stdin.take().ok_or_else(|| err("无法核对指纹"))?,
        "{key}"
    );
    let result = child.wait_with_output()?;
    written?;
    let out = String::from_utf8(result.stdout)?;
    if !result.status.success() || out.lines().count() != 1 {
        return Err(err("无法核对指纹"));
    }
    out.split_whitespace()
        .nth(1)
        .filter(|s| s.starts_with("SHA256:"))
        .map(str::to_owned)
        .ok_or_else(|| err("未取得指纹"))
}
fn key_type(algorithm: &str) -> Option<&'static str> {
    match algorithm {
        "ssh-ed25519" => Some("ed25519"),
        "ssh-rsa" => Some("rsa"),
        "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521" => Some("ecdsa"),
        _ => None,
    }
}
fn unique<'a>(log: &'a str, prefix: &str) -> Option<&'a str> {
    let mut fields = log.lines().filter_map(|l| l.strip_prefix(prefix));
    let found = fields.next()?;
    fields.next().is_none().then_some(found)
}
fn endpoint(log: &str, host: &str, port: u16) -> Option<(IpAddr, String)> {
    let address = unique(log, "debug1: Connecting to ")?;
    let (name, tail) = address.split_once(" [")?;
    if !name.eq_ignore_ascii_case(host) {
        return None;
    }
    let ip = tail
        .strip_suffix(&format!("] port {port}."))?
        .parse()
        .ok()?;
    let lookup = if port == 22 {
        host.to_ascii_lowercase()
    } else {
        format!("[{}]:{port}", host.to_ascii_lowercase())
    };
    let changed = unique(log, "Host key for ")?
        .strip_suffix(" has changed and you have requested strict checking.")?;
    changed
        .eq_ignore_ascii_case(&lookup)
        .then_some((ip, lookup))
}
fn key_fields(line: &str) -> Option<(&str, &str, &str)> {
    let mut words = line.split_whitespace();
    let (name, algorithm, key) = (words.next()?, words.next()?, words.next()?);
    if name.contains(['*', '?', '!', ',', '@'])
        || line.len() > 16384
        || key_type(algorithm).is_none()
    {
        return None;
    }
    Some((name, algorithm, key))
}
impl Offer {
    pub fn from_log(target: PanelTarget, log: &str) -> Option<Self> {
        let p = &target.profile;
        if p.proxy.is_some()
            || !p.jump.is_empty()
            || log.to_ascii_lowercase().contains("revoked")
            || !log.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
        {
            return None;
        }
        let (ip, lookup) = endpoint(log, &p.host, p.port)?;
        let (algorithm, pin) = unique(log, "debug1: Server host key: ")?.split_once(' ')?;
        key_type(algorithm)?;
        if !pin.starts_with("SHA256:")
            || pin.len() != 50
            || !pin[7..]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/'))
        {
            return None;
        }
        let (name, n) = unique(log, "Offending ")?
            .split_once(" key in ")?
            .1
            .rsplit_once(':')?;
        let line = n.parse::<usize>().ok()?.checked_sub(1)?;
        let file = PathBuf::from(env::var_os(if cfg!(windows) {
            "USERPROFILE"
        } else {
            "HOME"
        })?)
        .join(".ssh")
        .join("known_hosts");
        let meta = file.symlink_metadata().ok()?;
        if !file.is_absolute()
            || !meta.is_file()
            || meta.len() > 4 * 1024 * 1024
            || file.canonicalize().ok()? != Path::new(name).canonicalize().ok()?
        {
            return None;
        }
        let original = fs::read_to_string(&file).ok()?;
        let old = original.lines().nth(line)?;
        let (alias, kind, key) = key_fields(old)?;
        if !alias.eq_ignore_ascii_case(&lookup) && !alias.starts_with("|1|") {
            return None;
        }
        let found = tool("ssh-keygen")
            .ok()?
            .args(["-F", &lookup, "-f"])
            .arg(&file)
            .output()
            .ok()?;
        let out = String::from_utf8(found.stdout).ok()?;
        let mut lines = out.lines();
        if !found.status.success()
            || !lines
                .next()?
                .trim_end()
                .ends_with(&format!("found: line {n}"))
            || lines.next()? != old
            || lines.next().is_some()
        {
            return None;
        }
        let previous = fingerprint(&format!("{kind} {key}")).ok()?;
        if previous == pin {
            return None;
        }
        Some(Self {
            id: random_id().ok()?,
            target,
            created: Instant::now(),
            file,
            original,
            line,
            previous,
            ip,
            algorithm: algorithm.into(),
            pin: pin.into(),
        })
    }
    fn question(&self) -> Http {
        let p = &self.target.profile;
        Http::json(
            json!({"id":self.id,"kind":"replace","destination":format!("{}@{}:{}",p.user,p.host,p.port),
           "host":self.ip.to_string(),"algorithm":self.algorithm,"fingerprint":self.pin,"previous":self.previous}),
        )
    }
    fn replace(&self) -> Res<()> {
        // Only retrieve the public key at the exact endpoint of the failed
        // handshake. The independently approved fingerprint is mandatory.
        let probe = tool("ssh-keyscan")?
            .args([
                "-T",
                "5",
                "-t",
                key_type(&self.algorithm).ok_or_else(|| err("不支持此密钥类型"))?,
                "-p",
                &self.target.profile.port.to_string(),
                &self.ip.to_string(),
            ])
            .output()?;
        let out = String::from_utf8(probe.stdout)?;
        let mut lines = out
            .lines()
            .filter(|s| !s.starts_with('#') && !s.trim().is_empty());
        let (_, kind, key) = lines
            .next()
            .and_then(key_fields)
            .ok_or_else(|| err("无法获取新公钥，已保留旧记录"))?;
        if !probe.status.success()
            || lines.next().is_some()
            || kind != self.algorithm
            || fingerprint(&format!("{kind} {key}"))? != self.pin
        {
            return Err(err("指纹再次发生变化，未修改 known_hosts"));
        }
        let _guard = WRITE.lock().unwrap();
        let mut changed = String::new();
        for (i, value) in self.original.split_inclusive('\n').enumerate() {
            if i == self.line {
                let (alias, _, _) = key_fields(value).ok_or_else(|| err("原记录无法识别"))?;
                let nl = if value.ends_with("\r\n") {
                    "\r\n"
                } else if value.ends_with('\n') {
                    "\n"
                } else {
                    ""
                };
                changed.push_str(&format!("{alias} {kind} {key}{nl}"));
            } else {
                changed.push_str(value)
            }
        }
        let check = || -> Res<()> {
            if !self.file.symlink_metadata()?.is_file()
                || fs::read_to_string(&self.file)? != self.original
            {
                return Err(err("known_hosts 已被修改，请重新连接核对"));
            }
            Ok(())
        };
        check()?;
        let backup = self
            .file
            .with_file_name(format!("known_hosts.litessh-{}.bak", self.id));
        let temp = backup.with_extension("tmp");
        let write = |path: &Path, bytes: &[u8]| -> Res<()> {
            let mut opts = OpenOptions::new();
            opts.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(path)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            Ok(())
        };
        write(&backup, self.original.as_bytes())?;
        write(&temp, changed.as_bytes())?;
        let result = check().and_then(|_| Ok(fs::rename(&temp, &self.file)?));
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}
pub(super) fn expire(auth: &Arc<Mutex<AuthInfo>>) {
    let weak = Arc::downgrade(auth);
    thread::spawn(move || {
        thread::sleep(TTL);
        if let Some(a) = weak.upgrade() {
            a.lock().unwrap().offer.take();
        }
    });
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    id: String,
    accept: bool,
    rows: u16,
    cols: u16,
}
pub(super) fn request(
    app: &App,
    sess: &Arc<Session>,
    sid: &str,
    req: &mut Request,
    post: bool,
) -> Res<Http> {
    let closed = || err("配对请求已结束，请重新连接");
    if !post {
        return Ok(sess
            .auth
            .lock()
            .unwrap()
            .offer
            .as_ref()
            .ok_or_else(closed)?
            .question());
    }
    let answer: Answer = data(req)?;
    let offer = {
        let mut a = sess.auth.lock().unwrap();
        let o = a.offer.as_ref().ok_or_else(closed)?;
        if a.connected || a.problem != "changed" || o.id != answer.id || o.created.elapsed() > TTL {
            return Err(closed());
        }
        a.offer.take().ok_or_else(closed)?
    };
    if !answer.accept {
        return Ok(Http::json(json!({"ok":true})));
    }
    if !Arc::ptr_eq(&session(app, sid)?, sess) {
        return Err(closed());
    }
    offer.replace()?;
    let PanelTarget { profile, password } = offer.target;
    let prefs = sess
        .saved
        .as_deref()
        .map(|n| session_prefs(app, n))
        .unwrap_or_default();
    let encoding = prefs.encoding.clone();
    let mut sessions = app.sessions.lock().unwrap();
    if !sessions.get(sid).is_some_and(|s| Arc::ptr_eq(s, sess)) {
        return Err(closed());
    }
    let id = random_id()?;
    let next = new_session(
        app,
        &profile,
        dims(answer.rows, answer.cols),
        None,
        sess.saved.clone(),
        password.clone(),
        prefs,
    )?;
    next.enable_panels(profile, password);
    sessions.remove(sid);
    sessions.insert(id.clone(), next);
    Ok(Http::json(json!({"id":id,"encoding":encoding})))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn endpoint_must_be_unambiguous() {
        let log="debug1: Connecting to node.local [127.0.0.1] port 2222.\nHost key for [node.local]:2222 has changed and you have requested strict checking.\n";
        assert!(endpoint(log, "node.local", 2222).is_some());
        assert!(endpoint(log, "node.local", 22).is_none());
        assert!(endpoint(log, "other", 2222).is_none());
        assert!(endpoint(&log.repeat(2), "node.local", 2222).is_none());
    }
    #[test]
    fn special_hosts_are_never_overwritten() {
        for s in [
            "@revoked host ssh-ed25519 key",
            "@cert-authority host ssh-ed25519 key",
            "host,other ssh-ed25519 key",
            "*.local ssh-ed25519 key",
            "!host ssh-ed25519 key",
        ] {
            assert!(key_fields(s).is_none())
        }
    }
    #[test]
    fn revoked_wins_over_changed() {
        let mut a = AuthInfo::default();
        auth_details(
            "REMOTE HOST IDENTIFICATION HAS CHANGED\nWARNING: REVOKED HOST KEY DETECTED!",
            &mut a,
        );
        assert_eq!(a.problem, "revoked");
    }
}
