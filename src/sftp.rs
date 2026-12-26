//! SFTP file requests are always bound to the authenticated tab in the request header.
use super::*;
use std::{
    io::{BufReader, BufWriter},
    process::{Child as Process, ChildStdin, ChildStdout},
};

const MAX_FILE: usize = 32 * 1024 * 1024;
#[derive(Deserialize)]
struct Remote {
    path: String,
    #[serde(default)]
    dest: String,
    #[serde(default)]
    dir: bool,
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

pub(super) fn dispatch(app: &App, req: &mut Request, route: &str) -> Res<Http> {
    let op = match route {
        "/api/files/upload" => "upload",
        "/api/files/list" => "list",
        "/api/files/download" => "download",
        "/api/files/mkdir" => "mkdir",
        "/api/files/rename" => "rename",
        "/api/files/remove" => "remove",
        _ => return Ok(Http::error(404, "未知文件操作")),
    };
    let _job = panel_job(app)?;
    let session = panel_session(app, req)?;
    if op == "upload" {
        let path = unhex(&header(req, "X-Lite-Path").ok_or_else(|| err("缺少路径"))?)?;
        let bytes = body(req, MAX_FILE)?;
        Sftp::open(app, &session)?.upload(&path, &bytes)?;
    } else {
        let a: Remote = data(req)?;
        let mut s = Sftp::open(app, &session)?;
        match op {
            "list" => return Ok(Http::json(s.list(&a.path)?)),
            "download" => {
                return Ok(Http::bytes(
                    "application/octet-stream",
                    s.download(&a.path)?,
                ))
            }
            "mkdir" => s.mkdir(&a.path)?,
            "rename" => s.rename(&a.path, &a.dest)?,
            "remove" => s.remove(&a.path, a.dir)?,
            _ => return Ok(Http::error(404, "未知文件操作")),
        }
    }
    Ok(Http::json(json!({"ok":true})))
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
mod tests {
    use super::*;
    #[test]
    fn invalid_path_and_packets_are_rejected() {
        assert_eq!(unhex("2fe69687e4bbb6").unwrap(), "/文件");
        for raw in ["ff", "301", "xz"] {
            assert!(unhex(raw).is_err());
        }
        assert!(textpath("").is_err());
        assert!(textpath("one\ntwo").is_err());
        assert!(reads(&mut &[0, 0, 0, 2, 1][..]).is_err());
    }
}
