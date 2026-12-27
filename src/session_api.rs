//! Terminal lifecycle. Remote tools always require a separately authenticated
//! SSH session. A local PTY is never marked as SSH-authenticated.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalOpen {
    shell: String,
    rows: u16,
    cols: u16,
}

struct Shell {
    key: &'static str,
    label: &'static str,
    program: PathBuf,
    args: &'static [&'static str],
}

#[cfg(windows)]
fn shells() -> Vec<Shell> {
    let Some(root) = env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    else {
        return Vec::new();
    };
    let system = root.join("System32");
    vec![
        Shell {
            key: "powershell",
            label: "Windows PowerShell",
            program: system.join(r"WindowsPowerShell\v1.0\powershell.exe"),
            args: &["-NoLogo", "-NoProfile"],
        },
        Shell {
            key: "cmd",
            label: "命令提示符",
            program: system.join("cmd.exe"),
            args: &["/D"],
        },
    ]
}

#[cfg(not(windows))]
fn shells() -> Vec<Shell> {
    vec![
        Shell {
            key: "bash",
            label: "Bash",
            program: "/bin/bash".into(),
            args: &["--noprofile", "--norc", "-i"],
        },
        Shell {
            key: "sh",
            label: "Shell",
            program: "/bin/sh".into(),
            args: &["-i"],
        },
    ]
}

pub(super) fn available() -> Vec<Value> {
    shells()
        .into_iter()
        .filter(|s| s.program.is_file())
        .map(|s| json!({"key":s.key,"label":s.label}))
        .collect()
}

fn local_command(name: &str) -> Res<CommandBuilder> {
    // A request only ever selects a predefined shell. Paths, arguments, env
    // and the working directory are never sourced from a remote profile.
    let shell = shells()
        .into_iter()
        .find(|s| s.key == name && s.program.is_file())
        .ok_or_else(|| err("该本地终端不可用"))?;
    let mut cmd = CommandBuilder::new(shell.program);
    cmd.args(shell.args.iter().copied());
    if let Some(path) = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
    {
        cmd.cwd(path);
    }
    cmd.env("TERM", "xterm-256color");
    for var in [
        "LITESSH_PROMPT_ID",
        "LITESSH_ASKPASS_ID",
        "LITESSH_ASKPASS_HOST",
        "LITESSH_ASKPASS_PROMPT_VALUE",
    ] {
        cmd.env_remove(var);
    }
    Ok(cmd)
}

pub(super) fn open_local(app: &App, req: &mut Request) -> Res<Http> {
    let a: LocalOpen = data(req)?;
    let cmd = local_command(&a.shell)?;
    register(app, "utf-8".into(), || {
        pty_command(cmd, dims(a.rows, a.cols), None, "utf-8".into(), None, None)
    })
}

fn register(app: &App, encoding: String, start: impl FnOnce() -> Res<Arc<Session>>) -> Res<Http> {
    let mut sessions = app.sessions.lock().unwrap();
    if sessions.len() >= MAX_SESSIONS {
        return Err(err("最多同时打开 16 个会话"));
    }
    let id = random_id()?;
    sessions.insert(id.clone(), start()?);
    Ok(Http::json(json!({"id":id,"encoding":encoding})))
}

pub(super) fn open_ssh(app: &App, req: &mut Request) -> Res<Http> {
    let a: Open = data(req)?;
    let forward = (!a.kind.is_empty()).then_some((a.kind, a.spec));
    let n = alias(&a.name)?;
    let normal = forward.is_none();
    let prefs = session_prefs(app, &n);
    let profile = load(&n)?;
    register(app, prefs.encoding.clone(), || {
        let s = new_session(
            app,
            &profile,
            dims(a.rows, a.cols),
            forward,
            normal.then_some(n),
            None,
            prefs,
        )?;
        if normal {
            s.enable_panels(profile, None);
        }
        Ok(s)
    })
}

pub(super) fn dispatch(app: &App, req: &mut Request, rest: &str, is_post: bool) -> Res<Http> {
    let ok = || Http::json(json!({"ok":true}));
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
        (false, "question") | (true, "answer") => {
            if sess.out.lock().unwrap().closed {
                return host_repair::request(app, &sess, id, req, is_post);
            }
            let bridge = sess
                .prompt
                .as_ref()
                .ok_or_else(|| err("本地终端不提供 SSH 验证"))?;
            if is_post {
                bridge.answer(req)?;
                return Ok(ok());
            }
            return Ok(bridge.question());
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
    Ok(Http::error(404, "这个操作不存在"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_request_is_not_a_command_line() {
        assert!(local_command("/bin/sh").is_err());
        assert!(local_command("cmd /c dir").is_err());
        assert!(serde_json::from_value::<LocalOpen>(json!({
            "shell":"bash","args":["-c","echo"],"rows":30,"cols":80
        }))
        .is_err());
        for item in available() {
            assert!(local_command(item["key"].as_str().unwrap()).is_ok());
        }
    }
    #[test]
    fn old_ui_preferences_open_in_single_pane() {
        let previous: UiPrefs = serde_json::from_value(json!({
            "theme":"light", "font":16,"scrollback":4000,"blink":false
        }))
        .unwrap();
        assert_eq!(previous.layout, "single");
        assert_eq!(previous.font, 16);
        assert!(!previous.blink);
    }
}
