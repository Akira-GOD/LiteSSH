pub mod gui;
mod proxy;
pub use proxy::helper_mode as proxy_helper_mode;
use std::{
    env,
    fs::{self, OpenOptions},
    io::{self, Write},
    net::Ipv6Addr,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{SystemTime, UNIX_EPOCH},
};

const HELP: &str = "
LiteSSH | 轻量 OpenSSH 命令行助手

  litessh add <别名> <用户@主机> [-p 端口] [-i 私钥文件] [-J 跳板 | --proxy \"类型 主机 端口\"] [--keepalive 秒] [--replace]
  litessh list | show <别名> | remove <别名>
  litessh connect <别名> [-- SSH选项...]
  litessh run <别名> -- <远端命令>
  litessh config <别名>
  litessh sftp <别名> [-- SFTP选项...]
  litessh put <别名> <本地路径> <远端路径> [-r]
  litessh get <别名> <远端路径> <本地路径> [-r]
  litessh tunnel <别名> <local|remote|socks> <转发定义>
  litessh keygen [原生选项...] | agent [ssh-add选项...]
  litessh native <ssh|scp|sftp|ssh-keygen|ssh-add|ssh-agent|ssh-keyscan> [原生参数...]
  litessh doctor | --version | --help

例：litessh add n1 root@192.168.1.2
    litessh connect n1
    litessh run n1 -- 'ubus call system board'
    litessh tunnel n1 local 8080:127.0.0.1:80
";

type Res<T> = Result<T, Box<dyn std::error::Error>>;
fn err(s: impl Into<String>) -> Box<dyn std::error::Error> {
    s.into().into()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Profile {
    user: String,
    host: String,
    port: u16,
    key: String,
    jump: String,
    keep: u16,
    proxy: Option<proxy::Proxy>,
}

fn plain(s: &str) -> Res<()> {
    if s.len() > 4096 || s.chars().any(char::is_control) {
        return Err(err("字段太长或含控制字符"));
    }
    Ok(())
}

fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn alias(s: &str) -> Res<String> {
    let s = s.to_ascii_lowercase();
    let reserved = s.split('.').next().unwrap_or("");
    let device = ["con", "prn", "aux", "nul"].contains(&reserved)
        || (reserved.len() == 4
            && (reserved.starts_with("com") || reserved.starts_with("lpt"))
            && reserved.as_bytes()[3].is_ascii_digit());
    if !id(&s) || s.len() > 48 || s.ends_with('.') || device {
        return Err(err(
            "别名用 1–48 位字母、数字、点、下划线或连字符，且不能是系统设备名",
        ));
    }
    Ok(s)
}

fn hostname(s: &str) -> Res<String> {
    let h = s
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .unwrap_or(s);
    if (h.contains(':') && h.parse::<Ipv6Addr>().is_ok())
        || (!h.contains(':')
            && h.len() <= 253
            && !h.is_empty()
            && h.as_bytes()[0].is_ascii_alphanumeric()
            && h.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c)))
    {
        Ok(h.into())
    } else {
        Err(err("无效的主机名/地址（国际域名请用 Punycode）"))
    }
}

fn port(s: &str) -> Res<u16> {
    s.parse::<u16>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| err("端口必须为 1–65535"))
}

fn destination(s: &str) -> Res<(String, String)> {
    let (u, h) = s
        .split_once('@')
        .ok_or_else(|| err("目标格式为 用户@主机，端口另用 -p"))?;
    if !id(u) {
        return Err(err("无效的登录用户名"));
    }
    Ok((u.into(), hostname(h)?))
}

fn check_jump(s: &str) -> Res<()> {
    plain(s)?;
    for hop in s.split(',') {
        let h = match hop.split_once('@') {
            Some((u, h)) if id(u) => h,
            Some(_) => return Err(err("跳板用户名不合法")),
            None => hop,
        };
        if let Some(rest) = h.strip_prefix('[') {
            let (ip, tail) = rest
                .split_once(']')
                .ok_or_else(|| err("跳板 IPv6 必须用方括号"))?;
            ip.parse::<Ipv6Addr>()
                .map_err(|_| err("跳板 IPv6 地址不合法"))?;
            if !tail.is_empty() {
                port(tail.strip_prefix(':').ok_or_else(|| err("跳板格式错误"))?)?;
            }
        } else if let Some((h, v)) = h.split_once(':') {
            hostname(h)?;
            port(v)?;
        } else {
            hostname(h)?;
        }
    }
    Ok(())
}

fn absolute(s: &str) -> Res<PathBuf> {
    plain(s)?;
    if s.is_empty() {
        return Err(err("路径不能为空"));
    }
    let p = Path::new(s);
    if p.is_absolute() {
        return Ok(p.into());
    }
    if cfg!(windows) && (p.has_root() || s.as_bytes().get(1) == Some(&b':')) {
        return Err(err("请使用完整的 Windows 路径，例如 C:\\Files\\notes.txt"));
    }
    Ok(env::current_dir()?.join(p))
}

impl Profile {
    fn encode(&self) -> String {
        let mut data = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n",
            self.user, self.host, self.port, self.key, self.jump, self.keep
        );
        if let Some(proxy) = &self.proxy {
            data.push_str(&proxy.encode());
            data.push('\n');
        }
        data
    }

    fn decode(s: &str) -> Res<Self> {
        let fields: Vec<_> = s.lines().collect();
        if !matches!(fields.len(), 6 | 7) || !id(fields[0]) {
            return Err(err("会话文件格式错误"));
        }
        let key = fields[3];
        plain(key)?;
        if !key.is_empty() && !Path::new(key).is_absolute() {
            return Err(err("会话私钥路径必须为绝对路径"));
        }
        if !fields[4].is_empty() {
            check_jump(fields[4])?;
        }
        let proxy = fields
            .get(6)
            .map(|line| proxy::Proxy::parse(line))
            .transpose()?;
        if proxy.is_some() && !fields[4].is_empty() {
            return Err(err("代理与 SSH 跳板不能同时设置"));
        }
        Ok(Self {
            user: fields[0].into(),
            host: hostname(fields[1])?,
            port: port(fields[2])?,
            key: key.into(),
            jump: fields[4].into(),
            keep: fields[5].parse()?,
            proxy,
        })
    }

    fn opts(&self, program: &str) -> Vec<String> {
        let mut a = vec![
            if program == "ssh" { "-p" } else { "-P" }.into(),
            self.port.to_string(),
            "-o".into(),
            format!("User={}", self.user),
        ];
        if !self.key.is_empty() {
            a.extend([
                "-i".into(),
                self.key.clone(),
                "-o".into(),
                "IdentitiesOnly=yes".into(),
            ]);
        }
        if !self.jump.is_empty() {
            a.extend(["-J".into(), self.jump.clone()]);
        }
        if self.keep != 0 {
            a.extend([
                "-o".into(),
                format!("ServerAliveInterval={}", self.keep),
                "-o".into(),
                "ServerAliveCountMax=3".into(),
            ]);
        }
        a
    }

    fn remote(&self, path: &str) -> Res<String> {
        plain(path)?;
        if path.is_empty() {
            return Err(err("远端路径不能为空"));
        }
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        Ok(format!("{}:{path}", host))
    }
}

fn profiles() -> Res<PathBuf> {
    let base = if let Some(p) = env::var_os("LITESSH_HOME") {
        PathBuf::from(p)
    } else if cfg!(windows) {
        PathBuf::from(
            env::var_os("LOCALAPPDATA")
                .ok_or_else(|| err("找不到 LOCALAPPDATA；可设置 LITESSH_HOME"))?,
        )
        .join("LiteSSH")
    } else if let Some(p) = env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty()) {
        PathBuf::from(p).join("litessh")
    } else {
        PathBuf::from(env::var_os("HOME").ok_or_else(|| err("找不到 HOME；可设置 LITESSH_HOME"))?)
            .join(".config")
            .join("litessh")
    };
    if !base.is_absolute() {
        return Err(err("配置目录必须是绝对路径"));
    }
    Ok(base.join("profiles"))
}

fn profile_path(name: &str) -> Res<PathBuf> {
    Ok(profiles()?.join(format!("{}.profile", alias(name)?)))
}

fn load(name: &str) -> Res<Profile> {
    let path = profile_path(name)?;
    let body = fs::read_to_string(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            err(format!("找不到会话 {name}；用 litessh list 查看"))
        } else {
            e.into()
        }
    })?;
    Profile::decode(&body)
}

fn add(a: &[String]) -> Res<()> {
    if a.len() < 2 {
        return Err(err("用法：litessh add <别名> <用户@主机> [选项]"));
    }
    let name = alias(&a[0])?;
    let (user, host) = destination(&a[1])?;
    let mut p = Profile {
        user,
        host,
        port: 22,
        ..Profile::default()
    };
    let mut replace = false;
    let mut args = a[2..].iter();
    while let Some(k) = args.next() {
        if k == "--replace" {
            replace = true;
            continue;
        }
        let v = args.next().ok_or_else(|| err(format!("{k} 后缺少值")))?;
        match k.as_str() {
            "-p" => p.port = port(v)?,
            "-i" => {
                p.key = absolute(v)?
                    .to_str()
                    .ok_or_else(|| err("私钥路径不是 Unicode"))?
                    .into()
            }
            "-J" => {
                check_jump(v)?;
                p.jump = v.clone()
            }
            "--proxy" => p.proxy = Some(proxy::Proxy::parse(v)?),
            "--keepalive" => {
                p.keep = v
                    .parse::<u16>()
                    .map_err(|_| err("保活秒数必须为 0–65535"))?
            }
            _ => return Err(err(format!("未知选项 {k}"))),
        }
    }
    if p.proxy.is_some() && !p.jump.is_empty() {
        return Err(err("代理与 SSH 跳板不能同时设置"));
    }
    if p.proxy
        .as_ref()
        .is_some_and(|proxy| proxy.kind == "socks4a")
        && p.host.contains(':')
    {
        return Err(err("IPv6 目标请使用 SOCKS5 或 HTTP CONNECT"));
    }
    let path = profile_path(&name)?;
    let dir = profiles()?;
    fs::create_dir_all(&dir)?;
    if !replace {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    err("会话已存在；要覆盖请加 --replace")
                } else {
                    e.into()
                }
            })?;
        if let Err(e) = f.write_all(p.encode().as_bytes()) {
            drop(f);
            let _ = fs::remove_file(&path);
            return Err(e.into());
        }
    } else {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let tmp = dir.join(format!(".{}-{nonce}.tmp", std::process::id()));
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        let write = f.write_all(p.encode().as_bytes());
        drop(f);
        if let Err(e) = write.and_then(|()| fs::rename(&tmp, &path)) {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
    }
    gui::reconcile_password(&name, &p)?;
    println!("已保存 {name}（{}@{}，端口 {}）", p.user, p.host, p.port);
    Ok(())
}

fn display(name: &str, p: &Profile, f: &mut dyn Write) -> io::Result<()> {
    writeln!(
        f,
        "{name:<16} {}@{}  端口 {}{}",
        p.user,
        p.host,
        p.port,
        if p.jump.is_empty() {
            String::new()
        } else {
            format!("  跳板 {}", p.jump)
        }
    )
}

fn listing() -> Res<()> {
    let dir = profiles()?;
    let entries = match fs::read_dir(dir) {
        Ok(x) => x,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            println!("还没有会话：litessh add n1 root@192.168.1.2");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    let mut names = Vec::new();
    for e in entries {
        let e = e?;
        if e.file_type()?.is_file() {
            if let Some(name) = e
                .file_name()
                .to_str()
                .and_then(|s| s.strip_suffix(".profile"))
            {
                if alias(name).as_deref().ok() == Some(name) {
                    names.push(name.to_owned());
                }
            }
        }
    }
    names.sort();
    let mut out = io::stdout().lock();
    if names.is_empty() {
        writeln!(out, "还没有会话：litessh add n1 root@192.168.1.2")?;
    }
    for name in names {
        match load(&name) {
            Ok(p) => display(&name, &p, &mut out)?,
            Err(e) => writeln!(out, "{name:<16} 无法读取：{e}")?,
        }
    }
    Ok(())
}

struct Backend(PathBuf);

impl Backend {
    fn name(tool: &str) -> String {
        if cfg!(windows) {
            format!("{tool}.exe")
        } else {
            tool.into()
        }
    }
    fn find() -> Res<Self> {
        if let Some(root) = env::var_os("LITESSH_OPENSSH_DIR") {
            let root = PathBuf::from(root);
            if root.is_absolute() && root.join(Self::name("ssh")).is_file() {
                return Ok(Self(root));
            }
            return Err(err("LITESSH_OPENSSH_DIR 必须指向包含 ssh 的绝对目录"));
        }
        let mut dirs = Vec::new();
        if cfg!(windows) {
            if let Some(win) = env::var_os("SystemRoot") {
                dirs.push(PathBuf::from(win).join("System32").join("OpenSSH"));
            }
        }
        if let Some(path) = env::var_os("PATH") {
            dirs.extend(env::split_paths(&path));
        }
        dirs.into_iter()
            .find(|d| d.is_absolute() && d.join(Self::name("ssh")).is_file())
            .map(Self)
            .ok_or_else(|| err("找不到 OpenSSH Client；请安装系统客户端或设置 LITESSH_OPENSSH_DIR"))
    }
    fn cmd(&self, tool: &str) -> Res<Command> {
        let path = self.0.join(Self::name(tool));
        if !path.is_file() {
            return Err(err(format!(
                "当前 OpenSSH 目录缺少 {tool}：{}",
                self.0.display()
            )));
        }
        Ok(Command::new(path))
    }
    fn version(&self) -> Res<String> {
        let out = self.cmd("ssh")?.arg("-V").output()?;
        if !out.status.success() {
            return Err(err("无法读取 OpenSSH 版本"));
        }
        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
        .trim()
        .into())
    }
    fn execute(&self, tool: &str, args: &[String]) -> Res<ExitCode> {
        let mut cmd = self.cmd(tool)?;
        cmd.args(args);
        // On Unix replace the wrapper so PTY, terminal signals and exit status stay native.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            Err(cmd.exec().into())
        }
        #[cfg(not(unix))]
        {
            let status = cmd.status()?;
            Ok(ExitCode::from(
                status
                    .code()
                    .and_then(|n| u8::try_from(n).ok())
                    .unwrap_or(1),
            ))
        }
    }
}

fn tail(a: &[String]) -> Res<&[String]> {
    match a.split_first() {
        None => Ok(a),
        Some((s, rest)) if s == "--" => Ok(rest),
        _ => Err(err("额外参数请放在 -- 之后")),
    }
}

fn major(s: &str) -> Option<u32> {
    let s = s
        .strip_prefix("OpenSSH_")
        .or_else(|| s.strip_prefix("OpenSSH_for_Windows_"))?;
    if let Some(t) = s.strip_prefix("for_Windows_") {
        return major_number(t);
    }
    major_number(s)
}

fn major_number(s: &str) -> Option<u32> {
    s.split('.').next()?.parse().ok()
}

fn one(a: &[String]) -> Res<&str> {
    if a.len() == 1 {
        Ok(&a[0])
    } else {
        Err(err("此命令需要且只接受一个会话别名"))
    }
}

fn managed_opts(p: &Profile, tool: &str) -> Res<Vec<String>> {
    if !p.key.is_empty() {
        let path = Path::new(&p.key);
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("ppk"))
        {
            return Err(err(
                "这是 PuTTY .ppk；请用 PuTTYgen 导出 OpenSSH 私钥再导入。",
            ));
        }
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pub"))
        {
            return Err(err(
                "选中的是 .pub 公钥；连接需要私钥，或去掉路径改用 ssh-agent。",
            ));
        }
        if !path.is_file() {
            return Err(err(
                "指定的私钥文件不存在；请在连接设置重新选择或粘贴导入。",
            ));
        }
    }
    let mut opts = p.opts(tool);
    if let Some(proxy) = &p.proxy {
        for value in [
            proxy.ssh_option(&p.host, p.port)?,
            "ProxyUseFdpass=no".into(),
            "ControlMaster=no".into(),
            "ControlPath=none".into(),
            "CanonicalizeHostname=no".into(),
            format!("HostName={}", p.host),
        ] {
            opts.extend(["-o".into(), value]);
        }
    }
    if let Some(path) = env::var_os("LITESSH_SSH_CONFIG") {
        let path = PathBuf::from(path);
        if !path.is_absolute() || !path.is_file() {
            return Err(err("LITESSH_SSH_CONFIG 必须指向已存在的绝对文件路径"));
        }
        opts.extend([
            "-F".into(),
            path.to_str()
                .ok_or_else(|| err("SSH 配置路径不是 Unicode"))?
                .into(),
        ]);
    }
    Ok(opts)
}

fn transfer(b: &Backend, p: &Profile, a: &[String], put: bool) -> Res<ExitCode> {
    if !matches!(a.len(), 2 | 3) || (a.len() == 3 && a[2] != "-r") {
        return Err(err("文件传输需要源路径和目标路径；复制目录末尾加 -r"));
    }
    if major(&b.version()?).unwrap_or(0) < 9 {
        return Err(err(
            "get/put 需要 OpenSSH 9+（默认 SFTP 传输）。请用 litessh sftp <别名> 或升级客户端。",
        ));
    }
    let mut opts = managed_opts(p, "scp")?;
    opts.extend([
        "-S".into(),
        b.0.join(Backend::name("ssh"))
            .to_str()
            .ok_or_else(|| err("OpenSSH 路径不是 Unicode"))?
            .into(),
    ]);
    if a.len() == 3 {
        opts.push("-r".into());
    }
    opts.push("--".into());
    let (local, remote) = if put { (&a[0], &a[1]) } else { (&a[1], &a[0]) };
    let local = absolute(local)?
        .to_str()
        .ok_or_else(|| err("文件路径不是 Unicode"))?
        .to_owned();
    let remote = p.remote(remote)?;
    opts.extend(if put {
        [local, remote]
    } else {
        [remote, local]
    });
    b.execute("scp", &opts)
}

// Listen on loopback for the convenience command; native retains the full OpenSSH syntax.
fn tunnel(a: &[String]) -> Res<(String, String)> {
    if a.len() != 2 {
        return Err(err(
            "用法：litessh tunnel <别名> <local|remote|socks> <转发定义>",
        ));
    }
    let spec = &a[1];
    plain(spec)?;
    match a[0].as_str() {
        "socks" => Ok(("-D".into(), format!("127.0.0.1:{}", port(spec)?))),
        "local" | "remote" => {
            let (listen, dst) = spec
                .split_once(':')
                .ok_or_else(|| err("格式为 监听端口:目标主机:目标端口"))?;
            let (h, p) = dst.rsplit_once(':').ok_or_else(|| err("缺少目标端口"))?;
            let host = hostname(h)?;
            let host = if host.contains(':') {
                format!("[{host}]")
            } else {
                host
            };
            Ok((
                if a[0] == "local" { "-L" } else { "-R" }.into(),
                format!("127.0.0.1:{}:{host}:{}", port(listen)?, port(p)?),
            ))
        }
        _ => Err(err("转发类型应为 local、remote 或 socks")),
    }
}

fn main_result() -> Res<ExitCode> {
    let a: Vec<String> = env::args().skip(1).collect();
    let Some((verb, rest)) = a.split_first() else {
        print!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    };
    match verb.as_str() {
        "--help" | "-h" | "help" => print!("{HELP}"),
        "--version" | "-V" => println!("LiteSSH {}", env!("CARGO_PKG_VERSION")),
        "add" => add(rest)?,
        "list" => {
            if !rest.is_empty() {
                return Err(err("list 不接受参数"));
            }
            listing()?;
        }
        "show" => {
            let n = one(rest)?;
            let p = load(n)?;
            display(n, &p, &mut io::stdout().lock())?;
            println!(
                "私钥文件：{}\n保活：{} 秒（0 表示沿用 OpenSSH 配置）\n会话文件：{}",
                if p.key.is_empty() {
                    "OpenSSH 默认"
                } else {
                    &p.key
                },
                p.keep,
                profile_path(n)?.display()
            );
        }
        "remove" => {
            let n = one(rest)?;
            gui::forget_password(n)?;
            fs::remove_file(profile_path(n)?)?;
            println!("已移除 {n}");
        }
        "doctor" => {
            if !rest.is_empty() {
                return Err(err("doctor 不接受参数"));
            }
            println!("会话目录：{}", profiles()?.display());
            let b = Backend::find()?;
            let version = b.version()?;
            println!("客户端：{version}\n位置：{}", b.0.display());
            for tool in [
                "scp",
                "sftp",
                "ssh-keygen",
                "ssh-add",
                "ssh-agent",
                "ssh-keyscan",
            ] {
                println!(
                    "{tool}: {}",
                    if b.cmd(tool).is_ok() {
                        "可用"
                    } else {
                        "未找到"
                    }
                );
            }
            if major(&version).unwrap_or(0) < 9 {
                println!("此版本的快捷 get/put 不可用，交互 SFTP 仍可使用。");
            }
        }
        "keygen" | "agent" | "native" => {
            let (tool, mut opts) = match verb.as_str() {
                "keygen" => (
                    "ssh-keygen",
                    if rest.is_empty() {
                        vec!["-t".into(), "ed25519".into()]
                    } else {
                        rest.to_vec()
                    },
                ),
                "agent" => ("ssh-add", rest.to_vec()),
                _ => {
                    let (t, r) = rest
                        .split_first()
                        .ok_or_else(|| err("native 后需指定 OpenSSH 程序"))?;
                    if ![
                        "ssh",
                        "scp",
                        "sftp",
                        "ssh-keygen",
                        "ssh-add",
                        "ssh-agent",
                        "ssh-keyscan",
                    ]
                    .contains(&t.as_str())
                    {
                        return Err(err("未知的 OpenSSH 程序"));
                    }
                    (t.as_str(), r.to_vec())
                }
            };
            if verb == "agent" && opts.is_empty() {
                opts.push("-l".into());
            }
            return Backend::find()?.execute(tool, &opts);
        }
        "connect" | "run" | "sftp" | "tunnel" | "config" | "put" | "get" => {
            let (n, args) = rest.split_first().ok_or_else(|| err("缺少会话别名"))?;
            let p = load(n)?;
            let b = Backend::find()?;
            if verb == "put" || verb == "get" {
                return transfer(&b, &p, args, verb == "put");
            }
            let tool = if verb == "sftp" { "sftp" } else { "ssh" };
            let mut opts = managed_opts(&p, tool)?;
            match verb.as_str() {
                "connect" | "sftp" => opts.extend_from_slice(tail(args)?),
                "tunnel" => {
                    let (flag, spec) = tunnel(args)?;
                    opts.extend([
                        "-N".into(),
                        "-T".into(),
                        "-o".into(),
                        "ExitOnForwardFailure=yes".into(),
                        flag,
                        spec,
                    ]);
                }
                "config" => {
                    if !args.is_empty() {
                        return Err(err("config 仅接受一个会话别名"));
                    }
                    opts.push("-G".into());
                }
                _ => {}
            }
            opts.extend([
                "--".into(),
                if tool == "sftp" && p.host.contains(':') {
                    format!("[{}]", p.host)
                } else {
                    p.host
                },
            ]);
            if verb == "run" {
                let command = tail(args)?;
                if command.is_empty() {
                    return Err(err("用法：litessh run <别名> -- <远端命令>"));
                }
                opts.extend_from_slice(command);
            }
            return b.execute(tool, &opts);
        }
        _ => return Err(err(format!("未知命令 {verb}；用 litessh --help 查看帮助"))),
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    if let Some(code) = proxy_helper_mode() {
        return ExitCode::from(code);
    }
    match main_result() {
        Ok(status) => status,
        Err(e) => {
            if let Some(io) = e.downcast_ref::<io::Error>() {
                if io.kind() == io::ErrorKind::BrokenPipe {
                    return ExitCode::SUCCESS;
                }
            }
            eprintln!("litessh: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| x.to_string()).collect()
    }
    #[test]
    fn aliases() {
        assert_eq!(alias("Home.N1").unwrap(), "home.n1");
        for bad in ["", "../test", "-x", "Foo.", "com1", "nul.cfg", "a/b"] {
            assert!(alias(bad).is_err());
        }
    }
    #[test]
    fn targets() {
        assert_eq!(
            destination("root@[::1]").unwrap(),
            ("root".into(), "::1".into())
        );
        for bad in ["root@host:2222", "root@-x", "root@\nhost", "root@foo;bar"] {
            assert!(destination(bad).is_err());
        }
    }
    #[test]
    fn jumps() {
        check_jump("jumpuser@jump:222,root@[2001:db8::1]:22").unwrap();
        for bad in ["x;touch", "me@-x", "bad:65536", "x,", "[::1]:22 -X", "a\rb"] {
            assert!(check_jump(bad).is_err());
        }
    }
    #[test]
    fn roundtrip_and_args() {
        let p = Profile {
            user: "user".into(),
            host: "::1".into(),
            port: 2222,
            keep: 0,
            ..Profile::default()
        };
        assert_eq!(Profile::decode(&p.encode()).unwrap(), p);
        assert_eq!(p.opts("ssh"), args(&["-p", "2222", "-o", "User=user"]));
        assert_eq!(p.opts("scp")[0], "-P");
        assert_eq!(p.remote("/tmp/a b").unwrap(), "[::1]:/tmp/a b");
        assert!(p.remote("a\nb").is_err());
    }
    #[test]
    fn proxy_profiles_roundtrip_without_changing_legacy_format() {
        let legacy = "dev\nlocalhost\n22\n\n\n30\n";
        let mut p = Profile::decode(legacy).unwrap();
        assert_eq!(p.encode(), legacy);
        p.proxy = Some(proxy::Proxy::parse("socks5 ::1 1080").unwrap());
        assert_eq!(Profile::decode(&p.encode()).unwrap(), p);
        p.jump = "dev@jump".into();
        assert!(Profile::decode(&p.encode()).is_err());
    }
    #[test]
    fn forwards() {
        assert_eq!(
            tunnel(&args(&["local", "8080:[::1]:80"])).unwrap(),
            ("-L".into(), "127.0.0.1:8080:[::1]:80".into())
        );
        assert_eq!(
            tunnel(&args(&["socks", "1080"])).unwrap(),
            ("-D".into(), "127.0.0.1:1080".into())
        );
        assert!(tunnel(&args(&["remote", "0:example:80"])).is_err());
    }
    #[test]
    fn version_and_separator() {
        assert_eq!(major("OpenSSH_for_Windows_9.5p1, LibreSSL"), Some(9));
        assert_eq!(major("OpenSSH_10.0p1, OpenSSL"), Some(10));
        assert_eq!(major("Dropbear_1.2"), None);
        assert_eq!(tail(&args(&["--", "id"])).unwrap(), args(&["id"]));
        assert!(tail(&args(&["id"])).is_err());
    }
}
