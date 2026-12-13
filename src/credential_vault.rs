//! Windows password vault. An authenticated password ciphertext is stored in
//! LiteSSH's data directory; the non-exportable RSA private key stays in CNG.
use super::*;
#[cfg(any(windows, test))]
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use sha2::{Digest, Sha256};
#[cfg(windows)]
use zeroize::Zeroize;
#[cfg(any(windows, test))]
use zeroize::Zeroizing;

const MAX_ENTRY: u64 = 12_288;

#[derive(Deserialize, serde::Serialize)]
struct Envelope {
    version: u8,
    binding: [u8; 32],
    nonce: [u8; 12],
    wrapped: Vec<u8>,
    cipher: Vec<u8>,
}

fn binding(name: &str, p: &Profile) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"LiteSSH password target v1\0");
    // Host, user, port, and route changes invalidate rather than re-use a
    // password for a different destination. All text fields exclude NUL.
    for v in [name, &p.user, &p.host, &p.jump] {
        digest.update(v.as_bytes());
        digest.update([0]);
    }
    digest.update(p.port.to_be_bytes());
    if let Some(proxy) = &p.proxy {
        digest.update(proxy.encode().as_bytes());
    }
    digest.finalize().into()
}

fn path(name: &str) -> Res<PathBuf> {
    Ok(profiles()?
        .with_file_name("password-vault")
        .join(format!("{}.json", alias(name)?)))
}

fn envelope(path: &Path) -> Res<Option<Envelope>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_ENTRY + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_ENTRY as usize {
        return Err(err("本地密码记录格式不正确"));
    }
    let record: Envelope =
        serde_json::from_slice(&bytes).map_err(|_| err("本地密码记录格式不正确"))?;
    if record.version != 1
        || record.wrapped.len() != 256
        || !(17..=1040).contains(&record.cipher.len())
    {
        return Err(err("本地密码记录格式不正确"));
    }
    Ok(Some(record))
}

pub(super) fn available(name: &str, p: &Profile) -> bool {
    cfg!(windows)
        && path(name)
            .ok()
            .and_then(|path| envelope(&path).ok().flatten())
            .is_some_and(|e| e.binding == binding(name, p))
}

pub(super) fn remove(name: &str) -> Res<()> {
    match fs::remove_file(path(name)?) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn invalidate_changed(name: &str, p: &Profile) -> Res<()> {
    let path = path(name)?;
    if path.exists() && !matches!(envelope(&path), Ok(Some(e)) if e.binding == binding(name,p)) {
        remove(name)?;
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn encrypt(key: &[u8; 32], nonce: &[u8; 12], binding: &[u8; 32], password: &[u8]) -> Res<Vec<u8>> {
    Aes256Gcm::new(key.into())
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: password,
                aad: binding,
            },
        )
        .map_err(|_| err("本地密码加密失败"))
}

#[cfg(any(windows, test))]
fn decrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    binding: &[u8; 32],
    cipher: &[u8],
) -> Res<Zeroizing<Vec<u8>>> {
    Aes256Gcm::new(key.into())
        .decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: cipher,
                aad: binding,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| err("本地密码记录验证失败，请重新填写密码"))
}

#[cfg(windows)]
pub(super) fn save(name: &str, p: &Profile, secret: &Secret) -> Res<()> {
    validate_password(secret)?;
    let path = path(name)?;
    let dir = path.parent().ok_or_else(|| err("密码目录不可用"))?;
    fs::create_dir_all(dir)?;
    let mut key = Zeroizing::new([0u8; 32]);
    let mut nonce = [0u8; 12];
    getrandom::getrandom(&mut *key).map_err(|_| err("不能生成密码密钥"))?;
    getrandom::getrandom(&mut nonce).map_err(|_| err("不能生成密码密钥"))?;
    let binding = binding(name, p);
    let wrapped = cng::wrap(&key)?;
    let cipher = encrypt(&key, &nonce, &binding, secret.0.as_bytes())?;
    let e = Envelope {
        version: 1,
        binding,
        nonce,
        wrapped,
        cipher,
    };
    let tmp = dir.join(format!(".{}.tmp", random_id()?));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = file
        .write_all(&serde_json::to_vec(&e)?)
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written.and_then(|()| fs::rename(&tmp, &path)) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn unlock(name: &str, p: &Profile) -> Res<Secret> {
    let e = envelope(&path(name)?)?.ok_or_else(|| err("没有保存密码，请在连接编辑中重新填写"))?;
    let b = binding(name, p);
    if e.binding != b || !p.jump.is_empty() {
        return Err(err("连接目标已变化，不会使用旧密码"));
    }
    let key = cng::unwrap(&e.wrapped)?;
    let mut clear = decrypt(&key, &e.nonce, &b, &e.cipher)?;
    let text = std::str::from_utf8(&clear)
        .map_err(|_| err("密码内容无效"))?
        .to_owned();
    clear.zeroize();
    let secret = Secret(text);
    validate_password(&secret)?;
    Ok(secret)
}

#[cfg(not(windows))]
pub(super) fn save(_: &str, _: &Profile, _: &Secret) -> Res<()> {
    Err(err("保存密码目前只支持 Windows"))
}

#[cfg(not(windows))]
pub(super) fn unlock(_: &str, _: &Profile) -> Res<Secret> {
    Err(err("保存密码目前只支持 Windows"))
}

#[cfg(windows)]
mod cng {
    use super::*;
    use std::{ffi::c_void, ptr};
    use windows_sys::{
        core::w,
        Win32::{
            Foundation::{NTE_BAD_KEYSET, NTE_EXISTS, NTE_NOT_FOUND},
            Security::Cryptography::*,
        },
    };
    const KEY_NAME: *const u16 = w!("LiteSSH Desktop Password Vault RSA-2048 v1");

    struct Handle(usize);
    impl Drop for Handle {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: this is an owned CNG key/provider handle.
                unsafe { NCryptFreeObject(self.0) };
            }
        }
    }
    fn check(code: i32) -> Res<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(err(format!(
                "Windows 密钥库操作失败（0x{:08X}）",
                code as u32
            )))
        }
    }

    fn key(create: bool) -> Res<(Handle, Handle)> {
        let mut provider = Handle(0);
        let mut key = Handle(0);
        // SAFETY: all in/out buffers and the two NUL-terminated properties
        // are valid for the calls. Omit the machine flag for current-user scope.
        unsafe {
            check(NCryptOpenStorageProvider(
                &mut provider.0,
                MS_KEY_STORAGE_PROVIDER,
                0,
            ))?;
            let opened = NCryptOpenKey(provider.0, &mut key.0, KEY_NAME, 0, NCRYPT_SILENT_FLAG);
            if create && matches!(opened, NTE_BAD_KEYSET | NTE_NOT_FOUND) {
                let created = NCryptCreatePersistedKey(
                    provider.0,
                    &mut key.0,
                    BCRYPT_RSA_ALGORITHM,
                    KEY_NAME,
                    0,
                    NCRYPT_SILENT_FLAG,
                );
                if created == NTE_EXISTS {
                    check(NCryptOpenKey(
                        provider.0,
                        &mut key.0,
                        KEY_NAME,
                        0,
                        NCRYPT_SILENT_FLAG,
                    ))?;
                } else {
                    check(created)?;
                    for (property, value) in [
                        (NCRYPT_LENGTH_PROPERTY, 2048u32),
                        (NCRYPT_EXPORT_POLICY_PROPERTY, 0u32),
                        (NCRYPT_KEY_USAGE_PROPERTY, NCRYPT_ALLOW_DECRYPT_FLAG),
                    ] {
                        check(NCryptSetProperty(
                            key.0,
                            property,
                            value.to_le_bytes().as_ptr(),
                            4,
                            NCRYPT_SILENT_FLAG,
                        ))?;
                    }
                    check(NCryptFinalizeKey(key.0, NCRYPT_SILENT_FLAG))?;
                }
            } else {
                check(opened)?;
            }
            for (property, expected) in [
                (NCRYPT_LENGTH_PROPERTY, 2048u32),
                (NCRYPT_EXPORT_POLICY_PROPERTY, 0u32),
            ] {
                let mut b = [0; 4];
                let mut n = 0;
                check(NCryptGetProperty(
                    key.0,
                    property,
                    b.as_mut_ptr(),
                    4,
                    &mut n,
                    NCRYPT_SILENT_FLAG,
                ))?;
                if n != 4 || u32::from_le_bytes(b) != expected {
                    return Err(err(
                        "Windows 密钥库里的 LiteSSH 密钥不符合 RSA-2048 非导出策略",
                    ));
                }
            }
        }
        Ok((provider, key))
    }

    fn oaep() -> BCRYPT_OAEP_PADDING_INFO {
        BCRYPT_OAEP_PADDING_INFO {
            pszAlgId: BCRYPT_SHA256_ALGORITHM,
            pbLabel: ptr::null_mut(),
            cbLabel: 0,
        }
    }

    pub(super) fn wrap(clear: &[u8; 32]) -> Res<Vec<u8>> {
        let (_provider, key) = key(true)?;
        let p = oaep();
        let mut wrapped = vec![0; 256];
        let mut n = 0;
        // SAFETY: the actual buffer lengths, padding structure and owned key
        // lifetime agree with the corresponding API arguments.
        check(unsafe {
            NCryptEncrypt(
                key.0,
                clear.as_ptr(),
                32,
                (&p as *const BCRYPT_OAEP_PADDING_INFO).cast::<c_void>(),
                wrapped.as_mut_ptr(),
                256,
                &mut n,
                NCRYPT_PAD_OAEP_FLAG | NCRYPT_SILENT_FLAG,
            )
        })?;
        if n != 256 {
            return Err(err("RSA 密码封装长度无效"));
        }
        Ok(wrapped)
    }

    pub(super) fn unwrap(wrapped: &[u8]) -> Res<Zeroizing<[u8; 32]>> {
        if wrapped.len() != 256 {
            return Err(err("RSA 密码封装长度无效"));
        }
        let (_provider, key) = key(false)?;
        let p = oaep();
        let mut clear = Zeroizing::new([0; 256]);
        let mut n = 0;
        // SAFETY: as above. Use a full-size zeroized output buffer to satisfy CNG.
        check(unsafe {
            NCryptDecrypt(
                key.0,
                wrapped.as_ptr(),
                256,
                (&p as *const BCRYPT_OAEP_PADDING_INFO).cast::<c_void>(),
                clear.as_mut_ptr(),
                256,
                &mut n,
                NCRYPT_PAD_OAEP_FLAG | NCRYPT_SILENT_FLAG,
            )
        })?;
        if n != 32 {
            return Err(err("密码密钥长度无效"));
        }
        let mut result = Zeroizing::new([0; 32]);
        result.copy_from_slice(&clear[..32]);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ciphertext_is_bound_and_tamper_evident() {
        let mut p = Profile {
            user: "dev".into(),
            host: "server.example".into(),
            port: 22,
            ..Profile::default()
        };
        let b = binding("demo", &p);
        let key = [19; 32];
        let nonce = [42; 12];
        let pass = b"fixture-not-a-real-password";
        let mut cipher = encrypt(&key, &nonce, &b, pass).unwrap();
        assert!(!cipher.windows(pass.len()).any(|w| w == pass));
        assert_eq!(&*decrypt(&key, &nonce, &b, &cipher).unwrap(), pass);
        p.port = 2222;
        assert!(decrypt(&key, &nonce, &binding("demo", &p), &cipher).is_err());
        assert!(decrypt(&key, &nonce, &binding("other", &p), &cipher).is_err());
        cipher[0] ^= 1;
        assert!(decrypt(&key, &nonce, &b, &cipher).is_err());
    }
}
