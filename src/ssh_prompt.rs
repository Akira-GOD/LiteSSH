//! A foreground OpenSSH child calls the desktop binary as SSH_ASKPASS.
//! Terminal bytes and server banners are never parsed to grant trust. A
//! pending request is the reply channel to that exact OpenSSH handshake.
use super::*;
use std::sync::Weak;

const LIMIT: Duration = Duration::from_secs(120);

pub(super) struct Bridge {
    token: String,
    destination: String,
    password: Option<(String, Mutex<Weak<Secret>>)>,
    pending: Mutex<Option<Pending>>,
    cancelled: AtomicBool,
}

struct Pending {
    id: String,
    created: Instant,
    details: Value,
    trust: bool,
    reply: Request,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    id: String,
    accept: bool,
    #[serde(default)]
    value: String,
}

// Recognize only OpenSSH's new-host confirmation. Refuse changed-key,
// revocation, malformed and unrelated yes/no questions.
fn fingerprint(prompt: &str) -> Option<Value> {
    let mut lines = prompt.trim().lines();
    let host = lines
        .next()?
        .strip_prefix("The authenticity of host '")?
        .strip_suffix("' can't be established.")?;
    let (algorithm, digest) = lines.next()?.split_once(" key fingerprint is SHA256:")?;
    let digest = digest.strip_suffix('.')?;
    let last = lines.next_back()?;
    if host.is_empty()
        || host.len() > 768
        || host.chars().any(char::is_control)
        || algorithm.is_empty()
        || algorithm.len() > 64
        || !algorithm
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_@.".contains(&c))
        || digest.len() != 43
        || !digest
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"+/".contains(&c))
        || !matches!(
            last,
            "Are you sure you want to continue connecting (yes/no/[fingerprint])?"
                | "Are you sure you want to continue connecting (yes/no)?"
        )
    {
        return None;
    }
    Some(
        json!({"kind":"host","host":host,"algorithm":algorithm,"fingerprint":format!("SHA256:{digest}")}),
    )
}

impl Bridge {
    pub(super) fn attach(
        cmd: &mut CommandBuilder,
        app: &App,
        p: &Profile,
        secret: Option<Arc<Secret>>,
    ) -> Res<Self> {
        let token = random_id()?;
        cmd.env("SSH_ASKPASS", env::current_exe()?);
        cmd.env("SSH_ASKPASS_REQUIRE", "force");
        cmd.env("DISPLAY", "litessh");
        cmd.env("LITESSH_PROMPT_ID", &token);
        cmd.env("LITESSH_ASKPASS_HOST", &app.host);
        cmd.env_remove("LITESSH_ASKPASS_ID");
        cmd.env_remove("LITESSH_ASKPASS_PROMPT_VALUE");
        let host = if p.host.contains(':') {
            format!("[{}]", p.host)
        } else {
            p.host.clone()
        };
        Ok(Self {
            token,
            destination: format!("{}@{}:{}", p.user, host, p.port),
            password: secret.map(|s| {
                (
                    format!("{}@{}'s password:", p.user, p.host),
                    Mutex::new(Arc::downgrade(&s)),
                )
            }),
            pending: Mutex::new(None),
            cancelled: AtomicBool::new(false),
        })
    }

    fn begin(&self, prompt: &str, reply: Request) {
        let deny = |req| Http::error(403, "验证请求不匹配").send(req);
        let mut slot = self.pending.lock().unwrap();
        if self.cancelled.load(Ordering::Acquire) || slot.is_some() {
            return deny(reply);
        }
        let prompt = prompt.trim_end();
        let (trust, mut details) = if let Some(host) = fingerprint(prompt) {
            (true, host)
        } else if let Some((expected, weak)) = &self.password {
            // Password mode disables keyboard-interactive, agent forwarding and
            // jumps. Only the expected password prompt consumes the capability.
            if prompt.eq_ignore_ascii_case(expected) {
                if let Some(secret) = std::mem::take(&mut *weak.lock().unwrap()).upgrade() {
                    drop(slot);
                    return send_answer(reply, &secret.0);
                }
            }
            return deny(reply);
        } else if prompt.is_empty()
            || prompt.starts_with("The authenticity of host ")
            || prompt.contains("yes/no")
            || prompt.contains("HOST IDENTIFICATION HAS CHANGED")
        {
            return deny(reply);
        } else {
            // Key passphrases, manual passwords and interactive MFA are asked
            // separately. Never supply a saved value to these prompts.
            (false, json!({"kind":"input","message":prompt}))
        };
        let Ok(id) = random_id() else {
            return deny(reply);
        };
        details["id"] = json!(id);
        details["destination"] = json!(self.destination);
        // Deferring the response releases the HTTP worker even for a batch
        // of new hosts. Closing the session drops the pending reply.
        *slot = Some(Pending {
            id,
            created: Instant::now(),
            details,
            trust,
            reply,
        });
    }

    pub(super) fn pending_id(&self) -> Option<String> {
        let mut slot = self.pending.lock().unwrap();
        if slot.as_ref().is_some_and(|v| v.created.elapsed() >= LIMIT) {
            self.cancelled.store(true, Ordering::Release);
            slot.take();
        }
        slot.as_ref().map(|v| v.id.clone())
    }

    pub(super) fn question(&self) -> Http {
        let slot = self.pending.lock().unwrap();
        Http::json(
            slot.as_ref()
                .map(|v| v.details.clone())
                .unwrap_or(Value::Null),
        )
    }

    pub(super) fn answer(&self, req: &mut Request) -> Res<()> {
        let bytes = Zeroizing::new(body(req, 16384)?);
        let a: Answer = serde_json::from_slice(&bytes)?;
        let secret = Secret(a.value);
        let mut slot = self.pending.lock().unwrap();
        let item = slot
            .as_ref()
            .filter(|v| v.id == a.id && v.created.elapsed() < LIMIT)
            .ok_or_else(|| err("验证请求已结束，请重新连接"))?;
        if item.trust && !secret.0.is_empty() {
            return Err(err("指纹确认不接受输入内容"));
        }
        if !item.trust && a.accept {
            validate_password(&secret)?;
        }
        let pending = slot.take().unwrap();
        if !a.accept {
            self.cancelled.store(true, Ordering::Release);
        }
        drop(slot);
        if !a.accept {
            Http::error(403, "已取消").send(pending.reply);
        } else if pending.trust {
            // Only the waiting helper receives this response, never the PTY.
            send_answer(pending.reply, "yes");
        } else {
            send_answer(pending.reply, &secret.0);
        }
        Ok(())
    }
}

pub(super) fn receive(app: &App, mut req: Request) {
    let token = header(&req, "X-Lite-Ask").unwrap_or_default();
    if *req.method() != Method::Post || header(&req, "Origin").is_some() || token.len() != 48 {
        return Http::error(403, "无效的 SSH 请求").send(req);
    }
    let session = app
        .sessions
        .lock()
        .unwrap()
        .values()
        .find(|s| s.prompt.as_ref().is_some_and(|p| p.token == token))
        .cloned();
    if let Some(s) = session {
        if let Some(bridge) = &s.prompt {
            if s.panel_active.load(Ordering::Acquire) && !s.auth.lock().unwrap().connected {
                if let Ok(payload) = body(&mut req, 16384) {
                    if let Ok(prompt) = std::str::from_utf8(&payload) {
                        return bridge.begin(prompt, req);
                    }
                }
            }
        }
    }
    Http::error(403, "SSH 请求已失效").send(req);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_host_prompt_requires_complete_sha256_and_confirmation() {
        let example=format!("The authenticity of host '[test]:2222 ([127.0.0.1]:2222)' can't be established.\nED25519 key fingerprint is SHA256:{}.\nThis key is not known by any other names.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ","A".repeat(43));
        let parsed = fingerprint(&example).unwrap();
        assert_eq!(parsed["algorithm"], "ED25519");
        assert_eq!(parsed["fingerprint"], format!("SHA256:{}", "A".repeat(43)));
        assert!(fingerprint(&example.replace("SHA256:A", "SHA256:")).is_none());
        assert!(fingerprint(&example.replace("SHA256:", "MD5:")).is_none());
        assert!(fingerprint(&example.replace("connecting", "executing")).is_none());
        assert!(fingerprint(&format!(
            "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\n{example}"
        ))
        .is_none());
        assert!(fingerprint("user@test's password:").is_none());
    }
}
