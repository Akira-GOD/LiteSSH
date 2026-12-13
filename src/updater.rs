use super::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;

const API: &str = "https://api.github.com/repos/Akira-GOD/LiteSSH/releases/latest";
const RELEASE: &str = "https://github.com/Akira-GOD/LiteSSH/releases/download/";
const ASSET: &str = "LiteSSH-Desktop-Windows-x64.exe";
const MIN_SIZE: u64 = 32_768;
const MAX_SIZE: u64 = 64 * 1024 * 1024;
const STAGE: &str = ".litessh-update-";

#[derive(Clone, Debug)]
pub struct Candidate {
    version: String,
    address: String,
    sha256: String,
    size: u64,
}
#[derive(Clone, Debug)]
pub enum UpdateState {
    Idle,
    Checking,
    Unsupported,
    Current,
    NoRelease,
    Available(Candidate),
    Downloading,
    Restarting(Instant),
    Error(String),
}
pub type SharedUpdate = Arc<Mutex<UpdateState>>;

fn system_curl() -> Res<PathBuf> {
    if !cfg!(windows) {
        return Err(err("自动更新只支持 Windows x64。"));
    }
    let p =
        PathBuf::from(env::var_os("SystemRoot").ok_or_else(|| err("找不到 Windows 系统目录。"))?)
            .join("System32")
            .join("curl.exe");
    if !p.is_file() {
        return Err(err("找不到系统 curl.exe，请从 GitHub Releases 手动下载。"));
    }
    Ok(p)
}
fn hidden(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}
fn get(url: &str, dest: &Path, limit: u64, timeout: &str, api: bool) -> Res<u16> {
    if !(url == API || url.starts_with(RELEASE)) {
        return Err(err("更新下载地址不属于 LiteSSH 官方仓库。"));
    }
    let mut cmd = Command::new(system_curl()?);
    hidden(&mut cmd);
    cmd.args([
        "-q",
        "--silent",
        "--show-error",
        "--location",
        "--max-redirs",
        "4",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "7",
        "--max-time",
        timeout,
        "--user-agent",
        "LiteSSH-Desktop-Updater",
        "--write-out",
        "%{http_code}",
        "--max-filesize",
        &limit.to_string(),
        "--output",
    ])
    .arg(dest);
    if api {
        cmd.args(["-H", "Accept: application/vnd.github+json"]);
    }
    let out = cmd.arg(url).stdin(Stdio::null()).output()?;
    if !out.status.success() {
        return Err(err("无法从 GitHub 获取更新，请检查网络后重试。"));
    }
    let code = String::from_utf8(out.stdout)?.trim().parse::<u16>()?;
    if fs::metadata(dest).map(|m| m.len() > limit).unwrap_or(false) {
        return Err(err("更新文件超过允许大小。"));
    }
    Ok(code)
}

fn version(s: &str) -> Res<(u32, u32, u32)> {
    let p: Vec<_> = s.split('.').collect();
    if p.len() != 3
        || p.iter().any(|s| {
            s.is_empty()
                || s.len() > 7
                || !s.bytes().all(|x| x.is_ascii_digit())
                || (s.len() > 1 && s.starts_with('0'))
        })
    {
        return Err(err("更新版本号不符合稳定版本格式。"));
    }
    Ok((p[0].parse()?, p[1].parse()?, p[2].parse()?))
}
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    state: String,
    size: u64,
}
fn parse_release(data: &[u8], current: &str) -> Res<Option<Candidate>> {
    let r: Release = serde_json::from_slice(data)?;
    if r.draft || r.prerelease {
        return Ok(None);
    }
    let new_version = r
        .tag_name
        .strip_prefix('v')
        .ok_or_else(|| err("GitHub 版本标签缺少 v 前缀。"))?;
    if version(new_version)? <= version(current)? {
        return Ok(None);
    }
    let mut assets = r
        .assets
        .into_iter()
        .filter(|a| a.name == ASSET && a.state == "uploaded");
    let a = assets
        .next()
        .ok_or_else(|| err("发现新版本，但还没有发布 Windows 更新文件。"))?;
    if assets.next().is_some() {
        return Err(err("发现多个同名更新文件，已停止。"));
    }
    let url = format!("{RELEASE}{}/{ASSET}", r.tag_name);
    let sha = a
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .unwrap_or("");
    if a.browser_download_url != url
        || !(MIN_SIZE..=MAX_SIZE).contains(&a.size)
        || !acceptable_hash(sha)
    {
        return Err(err(
            "GitHub 未提供有效的地址、文件大小或 SHA-256，已拒绝更新。",
        ));
    }
    Ok(Some(Candidate {
        version: new_version.into(),
        address: url,
        sha256: sha.to_ascii_lowercase(),
        size: a.size,
    }))
}
fn acceptable_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

fn check() -> Res<UpdateState> {
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return Ok(UpdateState::Unsupported);
    }
    let dir = profiles()?
        .parent()
        .ok_or_else(|| err("找不到本机数据目录。"))?
        .join("update-checks");
    fs::create_dir_all(&dir)?;
    let dest = dir.join(format!("check-{}.json", random_id()?));
    let result = (|| -> Res<UpdateState> {
        match get(API, &dest, 2 * 1024 * 1024, "16", true)? {
            404 => Ok(UpdateState::NoRelease),
            200 => Ok(
                match parse_release(&fs::read(&dest)?, env!("CARGO_PKG_VERSION"))? {
                    Some(c) => UpdateState::Available(c),
                    None => UpdateState::Current,
                },
            ),
            _ => Err(err("GitHub 暂时无法提供更新信息，请稍后重试。")),
        }
    })();
    let _ = fs::remove_file(dest);
    result
}
pub fn begin_check(state: &SharedUpdate) -> bool {
    {
        let mut s = state.lock().unwrap();
        if matches!(
            *s,
            UpdateState::Checking | UpdateState::Downloading | UpdateState::Restarting(_)
        ) {
            return false;
        }
        *s = UpdateState::Checking;
    }
    let state = state.clone();
    thread::spawn(move || {
        let next = check().unwrap_or_else(|e| UpdateState::Error(e.to_string()));
        *state.lock().unwrap() = next;
    });
    true
}
pub fn snapshot(state: &SharedUpdate) -> Value {
    let s = state.lock().unwrap();
    let current = env!("CARGO_PKG_VERSION");
    let (label, version, error) = match &*s {
        UpdateState::Idle => ("idle", None, None),
        UpdateState::Checking => ("checking", None, None),
        UpdateState::Unsupported => ("unsupported", None, Some("自动更新只支持 Windows x64。")),
        UpdateState::Current => ("current", None, None),
        UpdateState::NoRelease => ("no_release", None, None),
        UpdateState::Available(c) => ("available", Some(c.version.as_str()), None),
        UpdateState::Downloading => ("downloading", None, None),
        UpdateState::Restarting(_) => ("restarting", None, None),
        UpdateState::Error(e) => ("error", None, Some(e.as_str())),
    };
    json!({"state":label,"current":current,"version":version,"error":error})
}
pub fn exit_to_install(state: &SharedUpdate) -> bool {
    matches!(&*state.lock().unwrap(),UpdateState::Restarting(at) if at.elapsed()>Duration::from_millis(1200))
}
pub fn begin_download(state: &SharedUpdate, version: &str) -> Res<()> {
    let candidate = {
        let mut s = state.lock().unwrap();
        match &*s {
            UpdateState::Available(c) if c.version == version => {
                let candidate = c.clone();
                *s = UpdateState::Downloading;
                candidate
            }
            _ => return Err(err("这个更新已失效，请重新检查。")),
        }
    };
    let state = state.clone();
    thread::spawn(move || {
        let result = prepare_update(candidate);
        *state.lock().unwrap() = match result {
            Ok(()) => UpdateState::Restarting(Instant::now()),
            Err(e) => UpdateState::Error(e.to_string()),
        };
    });
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Handoff {
    basename: String,
    parent_pid: u32,
    expected_len: u64,
    sha256: String,
    version: String,
}
fn prepare_update(c: Candidate) -> Res<()> {
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return Err(err("自动更新只支持 Windows x64。"));
    }
    let exe = env::current_exe()?;
    let base = exe
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| err("找不到当前程序文件名。"))?;
    if !safe_basename(base) {
        return Err(err("程序文件名不是可更新的 EXE。"));
    }
    let parent = exe.parent().ok_or_else(|| err("找不到程序安装目录。"))?;
    let root = parent.join(format!("{STAGE}{}", random_id()?));
    fs::create_dir(&root)
        .map_err(|_| err("程序目录不可写。请解压至个人文件夹，或手动下载新版。"))?;
    let result = (|| -> Res<()> {
        let incoming = root.join("replacement.exe");
        if get(&c.address, &incoming, MAX_SIZE, "120", false)? != 200 {
            return Err(err("GitHub 下载未完成，仍保留当前程序。"));
        }
        verify_binary(&incoming, c.size, &c.sha256)?;
        let worker = root.join("updater.exe");
        fs::copy(&exe, &worker)?;
        let plan = Handoff {
            basename: base.into(),
            parent_pid: std::process::id(),
            expected_len: c.size,
            sha256: c.sha256,
            version: c.version,
        };
        fs::write(root.join("handoff.json"), serde_json::to_vec(&plan)?)?;
        Command::new(worker)
            .arg("--install-update")
            .current_dir(&root)
            .stdin(Stdio::null())
            .spawn()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&root);
    }
    result
}
fn safe_basename(s: &str) -> bool {
    Path::new(s).file_name().and_then(OsStr::to_str) == Some(s)
        && s.to_ascii_lowercase().ends_with(".exe")
        && !s.starts_with('.')
        && !s.chars().any(|c| c.is_control() || "/\\:<>\0".contains(c))
}
fn verify_binary(file: &Path, len: u64, sha: &str) -> Res<()> {
    if !(MIN_SIZE..=MAX_SIZE).contains(&len)
        || !acceptable_hash(sha)
        || fs::metadata(file)?.len() != len
    {
        return Err(err("更新文件大小与 GitHub 记录不符。"));
    }
    let mut f = fs::File::open(file)?;
    let mut head = [0u8; 64];
    f.read_exact(&mut head)?;
    if &head[..2] != b"MZ" {
        return Err(err("下载文件不是 Windows 程序。"));
    }
    let offset = u32::from_le_bytes(head[60..64].try_into()?) as u64;
    if offset < 64 || offset > len - 6 {
        return Err(err("无效的 Windows EXE 头。"));
    }
    use std::io::{Seek, SeekFrom};
    f.seek(SeekFrom::Start(offset))?;
    let mut pe = [0; 6];
    f.read_exact(&mut pe)?;
    if pe != [b'P', b'E', 0, 0, 0x64, 0x86] {
        return Err(err("下载文件不是 Windows x64 程序。"));
    }
    f.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    io::copy(&mut f, &mut hasher)?;
    if !format!("{:x}", hasher.finalize()).eq_ignore_ascii_case(sha) {
        return Err(err("SHA-256 校验失败，已拒绝更新。"));
    }
    Ok(())
}
fn install_files<F>(current: &Path, incoming: &Path, backup: &Path, restart: F) -> Res<()>
where
    F: FnOnce(&Path) -> io::Result<()>,
{
    // Copy first: an interrupted install before the same-volume rename leaves the app intact.
    fs::copy(current, backup)?;
    fs::rename(incoming, current)?;
    if let Err(e) = restart(current) {
        return match fs::rename(backup, current) {
            Ok(()) => Err(err(format!("新版启动失败，已恢复旧版：{e}"))),
            Err(r) => Err(err(format!(
                "新版无法启动。恢复未完成，请用同目录下的备份手动恢复：{r}"
            ))),
        };
    }
    Ok(())
}
#[cfg(windows)]
fn wait_parent(pid: u32) -> Res<()> {
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn WaitForSingleObject(h: isize, ms: u32) -> u32;
        fn CloseHandle(h: isize) -> i32;
    }
    let h = unsafe { OpenProcess(0x0010_0000, 0, pid) };
    if h == 0 {
        let e = io::Error::last_os_error();
        // Windows returns ERROR_INVALID_PARAMETER when the PID no longer exists.
        if e.raw_os_error() == Some(87) {
            return Ok(());
        }
        return Err(e.into());
    }
    let code = unsafe { WaitForSingleObject(h, 60000) };
    unsafe {
        CloseHandle(h);
    }
    if code != 0 {
        return Err(err("旧程序没有退出，保留原版。"));
    }
    Ok(())
}
#[cfg(not(windows))]
fn wait_parent(_pid: u32) -> Res<()> {
    Err(err("此平台不支持自动替换。"))
}

pub fn run_helper() -> Option<Res<()>> {
    if env::args().nth(1).as_deref() != Some("--install-update") {
        return None;
    }
    Some((|| -> Res<()> {
        if !cfg!(all(windows, target_arch = "x86_64")) {
            return Err(err("仅支持 Windows x64。"));
        }
        let exe = env::current_exe()?;
        let root = exe.parent().ok_or_else(|| err("找不到更新工作目录。"))?;
        if exe.file_name() != Some(OsStr::new("updater.exe"))
            || !root.file_name().and_then(OsStr::to_str).is_some_and(|s| {
                s.strip_prefix(STAGE)
                    .is_some_and(|v| v.len() == 48 && v.bytes().all(|c| c.is_ascii_hexdigit()))
            })
        {
            return Err(err("无效的更新工作目录。"));
        }
        let plan: Handoff = serde_json::from_slice(&fs::read(root.join("handoff.json"))?)?;
        if !safe_basename(&plan.basename)
            || version(&plan.version)? <= version(env!("CARGO_PKG_VERSION"))?
            || plan.parent_pid == 0
        {
            return Err(err("拒绝不匹配的更新计划。"));
        }
        let incoming = root.join("replacement.exe");
        verify_binary(&incoming, plan.expected_len, &plan.sha256)?;
        wait_parent(plan.parent_pid)?;
        // This app is portable: settings are not in the executable directory and are not replaced.
        let parent = root.parent().ok_or_else(|| err("找不到安装目录。"))?;
        let current = parent.join(plan.basename);
        if !fs::symlink_metadata(&current)?.file_type().is_file() {
            return Err(err("拒绝替换不是普通文件的程序。"));
        }
        // Keep the original EXE for manual rollback; no other installed file is touched.
        install_files(&current, &incoming, &root.join("previous.exe"), |exe| {
            Command::new(exe)
                .current_dir(parent)
                .stdin(Stdio::null())
                .spawn()
                .map(|_| ())
        })?;
        let _ = fs::write(root.join("installed"), b"ok\n");
        Ok(())
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn data(tag: &str, prerelease: bool, url: &str, digest: Option<String>) -> Vec<u8> {
        json!({"tag_name":tag,"draft":false,"prerelease":prerelease,"assets":[{"name":ASSET,"state":"uploaded","size":40000,"browser_download_url":url,"digest":digest}]}).to_string().into_bytes()
    }
    #[test]
    fn accepts_only_newer_stable_official_assets() {
        let url = format!("{RELEASE}v2.5.0/{ASSET}");
        let digest = Some(format!("sha256:{}", "a".repeat(64)));
        assert!(
            parse_release(&data("v2.5.0", false, &url, digest.clone()), "2.4.0")
                .unwrap()
                .is_some()
        );
        assert!(
            parse_release(&data("v2.5.0", true, &url, digest.clone()), "2.4.0")
                .unwrap()
                .is_none()
        );
        assert!(
            parse_release(&data("v2.4.0", false, &url, digest.clone()), "2.4.0")
                .unwrap()
                .is_none()
        );
        assert!(parse_release(
            &data("v2.5.0", false, "https://example.org/update.exe", digest),
            "2.4.0"
        )
        .is_err());
        assert!(parse_release(&data("v2.5.0", false, &url, None), "2.4.0").is_err());
    }
    #[test]
    fn checks_pe_header_length_and_digest() {
        let t = env::temp_dir().join(format!("lite-verify-{}", random_id().unwrap()));
        fs::create_dir(&t).unwrap();
        let p = t.join("test.exe");
        let mut b = vec![0u8; 40000];
        b[..2].copy_from_slice(b"MZ");
        b[60] = 64;
        b[64..70].copy_from_slice(&[b'P', b'E', 0, 0, 0x64, 0x86]);
        fs::write(&p, &b).unwrap();
        let sha = format!("{:x}", Sha256::digest(&b));
        assert!(verify_binary(&p, b.len() as u64, &sha).is_ok());
        assert!(verify_binary(&p, b.len() as u64, &"0".repeat(64)).is_err());
        assert!(verify_binary(&p, 40001, &sha).is_err());
        b[68] = 0x4c;
        fs::write(&p, &b).unwrap();
        assert!(verify_binary(&p, b.len() as u64, &format!("{:x}", Sha256::digest(&b))).is_err());
        fs::remove_dir_all(t).unwrap();
    }
    #[test]
    fn atomically_replaces_and_can_roll_back() {
        let t = env::temp_dir().join(format!("lite-install-{}", random_id().unwrap()));
        fs::create_dir(&t).unwrap();
        let a = t.join("installed.exe");
        let b = t.join("new.exe");
        let c = t.join("previous.exe");
        fs::write(&a, b"old").unwrap();
        fs::write(&b, b"new").unwrap();
        assert!(install_files(&a, &b, &c, |_| Err(io::Error::other(
            "simulated startup failure"
        )))
        .is_err());
        assert_eq!(fs::read(&a).unwrap(), b"old");
        fs::write(&b, b"new").unwrap();
        install_files(&a, &b, &c, |_| Ok(())).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"new");
        assert_eq!(fs::read(&c).unwrap(), b"old");
        assert!(!safe_basename("../invalid.exe"));
        assert!(!safe_basename("C:\\evil.exe"));
        fs::remove_dir_all(t).unwrap();
    }
}
