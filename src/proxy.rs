//! A no-credentials transport for OpenSSH ProxyCommand. The proxy only carries
//! the TCP stream; OpenSSH still verifies the host key and encrypts the session.
use super::{err, hostname, port, Res};
use std::{
    env,
    io::{self, Read, Write},
    net::{IpAddr, Shutdown, TcpStream, ToSocketAddrs},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Proxy {
    pub kind: String,
    pub host: String,
    pub port: u16,
}

impl Proxy {
    pub fn parse(value: &str) -> Res<Self> {
        let mut parts = value.split_whitespace();
        let kind = parts.next().unwrap_or("");
        if !matches!(kind, "socks5" | "socks4a" | "http") {
            return Err(err("代理类型必须为 SOCKS5、SOCKS4a 或 HTTP CONNECT"));
        }
        let host = hostname(parts.next().ok_or_else(|| err("缺少代理地址"))?)?;
        let port = port(parts.next().ok_or_else(|| err("缺少代理端口"))?)?;
        if parts.next().is_some() {
            return Err(err("代理仅填写类型、主机和端口，不支持账号密码"));
        }
        Ok(Self {
            kind: kind.into(),
            host,
            port,
        })
    }

    pub fn encode(&self) -> String {
        format!("{} {} {}", self.kind, self.host, self.port)
    }

    pub fn ssh_option(&self, target: &str, port: u16) -> Res<String> {
        // All five parameters come from strict host/port/enum validators.
        // Quote only the local executable. Refuse OpenSSH's own percent
        // substitutions and shell-sensitive Windows executable paths.
        let exe = env::current_exe()?;
        let exe = exe
            .to_str()
            .ok_or_else(|| err("LiteSSH 路径不是有效 Unicode"))?;
        if exe.contains('%') || exe.chars().any(char::is_control) {
            return Err(err(
                "启用连接代理时，请将 LiteSSH 移到不含百分号或控制字符的路径",
            ));
        }
        let exe = if cfg!(windows) {
            if exe.contains(['"', '!', '&', '^', '|', '<', '>', '(', ')']) {
                return Err(err(
                    "启用连接代理时，请将 LiteSSH 移到不含 Shell 特殊符号的文件夹",
                ));
            }
            format!("\"{exe}\"")
        } else {
            format!("'{}'", exe.replace('\'', "'\"'\"'"))
        };
        Ok(format!(
            "ProxyCommand={exe} --litessh-proxy {} {} {} {target} {port}",
            self.kind, self.host, self.port
        ))
    }

    fn connect(&self, host: &str, port: u16) -> Res<TcpStream> {
        let mut conn = None;
        for addr in (self.host.as_str(), self.port).to_socket_addrs()?.take(4) {
            if let Ok(s) = TcpStream::connect_timeout(&addr, Duration::from_secs(4)) {
                conn = Some(s);
                break;
            }
        }
        let mut conn = conn.ok_or_else(|| err("无法连接代理地址，请检查代理是否运行和监听端口"))?;
        conn.set_read_timeout(Some(Duration::from_secs(8)))?;
        conn.set_write_timeout(Some(Duration::from_secs(8)))?;
        handshake(&mut conn, &self.kind, host, port)?;
        conn.set_read_timeout(None)?;
        conn.set_write_timeout(None)?;
        conn.set_nodelay(true)?;
        Ok(conn)
    }
}

fn handshake(stream: &mut (impl Read + Write), kind: &str, host: &str, port: u16) -> Res<()> {
    match kind {
        "socks5" => {
            stream.write_all(&[5, 1, 0])?;
            let mut selection = [0; 2];
            stream.read_exact(&mut selection)?;
            if selection != [5, 0] {
                return Err(err("SOCKS5 代理未接受无认证连接"));
            }
            let mut request = vec![5, 1, 0];
            match host.parse::<IpAddr>() {
                Ok(IpAddr::V4(ip)) => {
                    request.push(1);
                    request.extend(ip.octets());
                }
                Ok(IpAddr::V6(ip)) => {
                    request.push(4);
                    request.extend(ip.octets());
                }
                Err(_) => {
                    request.extend([3, u8::try_from(host.len())?]);
                    request.extend(host.as_bytes());
                }
            }
            request.extend(port.to_be_bytes());
            stream.write_all(&request)?;
            let mut r = [0; 4];
            stream.read_exact(&mut r)?;
            if r[0] != 5 || r[1] != 0 || r[2] != 0 {
                return Err(err(format!("SOCKS5 建立连接失败（响应码 {}）", r[1])));
            }
            let length = match r[3] {
                1 => 4,
                4 => 16,
                3 => {
                    let mut n = [0];
                    stream.read_exact(&mut n)?;
                    usize::from(n[0])
                }
                _ => return Err(err("SOCKS5 返回了未知的地址类型")),
            };
            stream.read_exact(&mut [0; 257][..length + 2])?;
        }
        "socks4a" => {
            if host.contains(':') {
                return Err(err("SOCKS4a 不支持 IPv6 字面地址，请使用 SOCKS5 或域名"));
            }
            let mut request = vec![4, 1];
            request.extend(port.to_be_bytes());
            if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
                request.extend(ip.octets());
                request.push(0);
            } else {
                request.extend([0, 0, 0, 1, 0]);
                request.extend(host.as_bytes());
                request.push(0);
            }
            stream.write_all(&request)?;
            let mut response = [0; 8];
            stream.read_exact(&mut response)?;
            if response[0] != 0 || response[1] != 90 {
                return Err(err("SOCKS4a 代理拒绝连接"));
            }
        }
        "http" => {
            let target = if host.contains(':') {
                format!("[{host}]:{port}")
            } else {
                format!("{host}:{port}")
            };
            write!(
                stream,
                "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n"
            )?;
            // Do not over-read: a proxy may coalesce its response with the SSH banner.
            let mut header = Vec::with_capacity(1024);
            while !header.ends_with(b"\r\n\r\n") {
                if header.len() == 16 * 1024 {
                    return Err(err("HTTP CONNECT 的响应头过长"));
                }
                let mut byte = [0];
                stream.read_exact(&mut byte)?;
                header.push(byte[0]);
            }
            let first_line = header.split(|&b| b == b'\n').next().unwrap_or(&[]);
            let status = std::str::from_utf8(first_line).ok().and_then(|line| {
                let mut fields = line.split_ascii_whitespace();
                let protocol = fields.next()?;
                if !matches!(protocol, "HTTP/1.0" | "HTTP/1.1") {
                    return None;
                }
                fields.next()?.parse::<u16>().ok()
            });
            match status {
                Some(200..=299) => {}
                Some(407) => return Err(err("HTTP 代理要求认证；本版本仅支持无认证代理")),
                Some(code) => return Err(err(format!("HTTP CONNECT 被代理拒绝（{code}）"))),
                None => return Err(err("HTTP CONNECT 代理返回了无效响应")),
            }
        }
        _ => return Err(err("不支持的代理协议")),
    }
    Ok(())
}

pub fn helper_mode() -> Option<u8> {
    let mut args = env::args().skip(1);
    if args.next().as_deref() != Some("--litessh-proxy") {
        return None;
    }
    let run = || -> Res<()> {
        let args: Vec<_> = args.collect();
        if args.len() != 5 {
            return Err(err("无效的内部代理命令"));
        }
        let proxy = Proxy::parse(&args[..3].join(" "))?;
        let target = hostname(&args[3])?;
        let mut inbound = proxy.connect(&target, port(&args[4])?)?;
        let mut outbound = inbound.try_clone()?;
        std::thread::spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut outbound);
            let _ = outbound.shutdown(Shutdown::Write);
        });
        let mut stdout = io::stdout().lock();
        let mut buf = [0u8; 16384];
        // Stdout is line-buffered on some targets. Flush binary SSH data too.
        loop {
            let n = inbound.read(&mut buf)?;
            if n == 0 {
                break;
            }
            stdout.write_all(&buf[..n])?;
            stdout.flush()?;
        }
        Ok(())
    };
    Some(match run() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("LiteSSH 代理：{e}");
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Wire {
        reply: io::Cursor<Vec<u8>>,
        sent: Vec<u8>,
    }
    impl Read for Wire {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.reply.read(b)
        }
    }
    impl Write for Wire {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.sent.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn handshakes_preserve_following_ssh_bytes() {
        let cases: [(&str, &[u8], &[u8]); 3] = [
            (
                "http",
                b"HTTP/1.1 200 OK\r\n\r\nSSH",
                b"CONNECT server.test:22 HTTP/1.1\r\nHost: server.test:22\r\n\r\n",
            ),
            (
                "socks5",
                b"\x05\x00\x05\x00\x00\x01\0\0\0\0\0\0SSH",
                b"\x05\x01\x00\x05\x01\x00\x03\x0bserver.test\0\x16",
            ),
            (
                "socks4a",
                b"\0\x5a\0\0\0\0\0\0SSH",
                b"\x04\x01\0\x16\0\0\0\x01\0server.test\0",
            ),
        ];
        for (kind, reply, expected) in cases {
            let mut s = Wire {
                reply: io::Cursor::new(reply.to_vec()),
                sent: vec![],
            };
            handshake(&mut s, kind, "server.test", 22).unwrap();
            assert_eq!(s.sent, expected);
            let mut ssh = String::new();
            s.read_to_string(&mut ssh).unwrap();
            assert_eq!(ssh, "SSH");
        }
    }

    #[test]
    fn invalid_proxies_and_authentication_are_rejected() {
        for v in [
            "socks5 bad;host 1080",
            "socks5 localhost 0",
            "http user@proxy 8080",
            "http proxy 8080 extra",
            "ssh proxy 22",
        ] {
            assert!(Proxy::parse(v).is_err(), "{v}");
        }
        let mut s = Wire {
            reply: io::Cursor::new(b"HTTP/1.1 407 Authentication Required\r\n\r\n".to_vec()),
            sent: vec![],
        };
        assert!(handshake(&mut s, "http", "server.test", 22)
            .unwrap_err()
            .to_string()
            .contains("认证"));
    }
}
