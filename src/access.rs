//! The model, UI snapshots, exports, subprocesses and plugin tools never
//! receive the credential. The only durable representation is a DPAPI blob.
use crate::{model::TOKEN_ENV, storage::atomic_write};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use zeroize::Zeroizing;

pub type Secret = Zeroizing<String>;
pub fn checked(value: &str) -> Result<Secret> {
    let v = value.trim();
    ensure!(
        v.starts_with("sk-sp-")
            && (14..=280).contains(&v.len())
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
        "请输入 Token Plan 专属密钥（sk-sp- 开头）。此应用不接受按量付费密钥。"
    );
    Ok(Zeroizing::new(v.to_owned()))
}

static KEY_LIKE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bsk-(?:sp-|ws-)?[a-z0-9._-]{8,}").unwrap());
pub fn redact(s: &str) -> String {
    KEY_LIKE.replace_all(s, "[密钥已隐藏]").into_owned()
}
pub fn has_plan_key(s: &str) -> bool {
    s.to_ascii_lowercase().contains("sk-sp-") && KEY_LIKE.is_match(s)
}

pub struct Access {
    secret: Option<Secret>,
    pub source: &'static str,
    file: PathBuf,
}
impl Access {
    pub fn empty(dir: &Path) -> Self {
        Self {
            secret: None,
            source: "未设置",
            file: dir.join("plan.dpapi"),
        }
    }
    pub fn load(dir: &Path) -> Result<Self> {
        let mut access = Self::empty(dir);
        if access.file.try_exists()? {
            let blob = fs::read(&access.file)?;
            let value = protect(&blob, false).context("无法解锁本机密钥，请重新输入。")?;
            access.secret = Some(checked(std::str::from_utf8(&value)?)?);
            access.source = "本机加密";
        } else if let Ok(value) = std::env::var(TOKEN_ENV) {
            let value = Zeroizing::new(value);
            if !value.is_empty() {
                access.secret = Some(checked(&value)?);
                access.source = "环境变量";
            }
        }
        Ok(access)
    }
    pub fn configured(&self) -> bool {
        self.secret.is_some()
    }
    pub fn credential(&self) -> Result<Secret> {
        self.secret
            .clone()
            .context("请先设置 Token Plan 专属密钥。")
    }
    pub fn change(&mut self, value: &str, save: bool) -> Result<()> {
        let secret = checked(value)?;
        if save {
            let blob = protect(secret.as_bytes(), true)
                .context("系统加密不可用。取消勾选后可仅在本次运行中使用。")?;
            atomic_write(&self.file, &blob)?;
        } else {
            self.erase()?;
        }
        self.secret = Some(secret);
        self.source = if save { "本机加密" } else { "本次运行" };
        Ok(())
    }
    fn erase(&self) -> Result<()> {
        match fs::remove_file(&self.file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn forget(&mut self) -> Result<()> {
        self.erase()?;
        self.secret = None;
        self.source = "未设置";
        Ok(())
    }
}

// Windows user scope, not CRYPTPROTECT_LOCAL_MACHINE.
// https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata
#[cfg(windows)]
fn protect(data: &[u8], encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    use zeroize::Zeroize;
    ensure!(
        !data.is_empty() && data.len() <= 16_384,
        "密钥文件格式无效。"
    );
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut dest = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI reads a live, bounded input slice synchronously. The
    // returned buffer is owned by LocalAlloc until LocalFree below.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dest,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dest,
            )
        };
        if ok == 0 || dest.pbData.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let bytes = std::slice::from_raw_parts_mut(dest.pbData, dest.cbData as usize);
        let value = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(dest.pbData.cast());
        Ok(value)
    }
}
#[cfg(not(windows))]
fn protect(_: &[u8], _: bool) -> Result<Zeroizing<Vec<u8>>> {
    anyhow::bail!("此平台默认只在内存中保存密钥。")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_keys_are_rejected_without_echo() {
        for value in [
            "sk-ws-pay-as-you-go",
            "sk-other-example",
            "sk-sp-",
            "sk-sp-something\nbad",
            "sk-sp-aaaaaaa bbb",
        ] {
            assert!(
                !checked(value)
                    .unwrap_err()
                    .to_string()
                    .contains(value.trim_end_matches('-').to_owned().as_str())
                    || value == "sk-sp-"
            );
        }
        assert_eq!(
            redact("token sk-sp-example01234 done"),
            "token [密钥已隐藏] done"
        );
    }
    #[test]
    fn ephemeral_does_not_write() {
        let temp = tempfile::tempdir().unwrap();
        let mut access = Access::empty(temp.path());
        access.change("sk-sp-example00001234", false).unwrap();
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        access.forget().unwrap();
        assert!(!access.configured());
    }
    #[test]
    #[cfg(windows)]
    fn dpapi_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        let mut access = Access::empty(temp.path());
        let key = "sk-sp-onlyAUnitTest01234";
        access.change(key, true).unwrap();
        assert!(
            !fs::read(&access.file)
                .unwrap()
                .windows(key.len())
                .any(|b| b == key.as_bytes())
        );
        assert_eq!(
            Access::load(temp.path())
                .unwrap()
                .credential()
                .unwrap()
                .as_str(),
            key
        );
        access.forget().unwrap();
        assert!(!access.file.exists());
    }
}
