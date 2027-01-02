//! The model, UI snapshots, exports, subprocesses and plugin tools never
//! receive the credential. Persistence is opt-in and OS-specific.
use crate::model::TOKEN_ENV;
#[cfg(not(target_os = "macos"))]
use crate::storage::atomic_write;
#[cfg(windows)]
use anyhow::ensure;
use anyhow::{Context, Result};
use regex::Regex;
#[cfg(target_os = "macos")]
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
#[cfg(target_os = "macos")]
use security_framework_sys::base::errSecItemNotFound;
use std::{
    collections::HashSet,
    path::Path,
    sync::{LazyLock, Mutex, MutexGuard},
};
#[cfg(not(target_os = "macos"))]
use std::{fs, path::PathBuf};

#[cfg(target_os = "macos")]
const SERVICE: &str = "com.JiashengFu.LightQwenCloud";
#[cfg(target_os = "macos")]
const SAVED: &str = "系统钥匙串";
#[cfg(not(target_os = "macos"))]
const SAVED: &str = "本机加密";
use zeroize::Zeroizing;

pub type Secret = Zeroizing<String>;
pub fn checked(value: &str) -> Result<Secret> {
    crate::plan_key::parse(value).map_err(anyhow::Error::msg)
}

/// Keys used since the program started, see `hide_pieces`.
static KNOWN: Mutex<Vec<Secret>> = Mutex::new(Vec::new());
fn known() -> MutexGuard<'static, Vec<Secret>> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}
fn remember(secret: &Secret) {
    let mut known = known();
    if !known.iter().any(|k| k.as_str() == secret.as_str()) {
        known.push(secret.clone());
        // A key may have been pasted without its end at first.
        known.sort_by_key(|k| std::cmp::Reverse(k.len()));
    }
}

/// Hide the parts of a key that a length limit or a line wrap has cut, which
/// no pattern can recognise. Shorter parts could be ordinary text.
const PIECE: usize = 12;
fn hide_pieces(text: &str, key: &str) -> String {
    let pieces: HashSet<&[u8]> = key.as_bytes().windows(PIECE).collect();
    let mut used = [false; 256];
    key.bytes().for_each(|b| used[usize::from(b)] = true);
    let bytes = text.as_bytes();
    let (mut out, mut copied, mut at) = (String::new(), 0, 0);
    while let Some(next) = bytes.get(at..at + PIECE) {
        // A byte that the key does not have rules out every piece around it.
        if let Some(gap) = next.iter().rposition(|&b| !used[usize::from(b)]) {
            at += gap + 1;
        } else if !pieces.contains(next) {
            at += 1;
        } else {
            out.push_str(&text[copied..at]);
            out.push_str(HIDDEN);
            while bytes
                .get(at..at + PIECE)
                .is_some_and(|b| pieces.contains(b))
            {
                at += 1;
            }
            at += PIECE - 1;
            copied = at;
        }
    }
    out.push_str(&text[copied..]);
    out
}

const HIDDEN: &str = "[密钥已隐藏]";
static KEY_LIKE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?-u:\b)sk-(?:(?:spd?|ws|ant|proj|or|admin|svcacct)-[a-z0-9._~+/=-]+",
        r"|[a-z0-9]{20,}[a-z0-9._~+/=-]*)",
    ))
    .unwrap()
});
fn hide_keys(text: &str) -> String {
    let out = KEY_LIKE
        .replace_all(text, |found: &regex::Captures| {
            let found = &found[0];
            // Keys of other services are long and random. Shorter words, such
            // as the CSS class sk-folding-cube, are ordinary project text.
            let plan = found.get(..6).is_some_and(|s| {
                ["sk-sp-", "sk-spd", "sk-ws-"].contains(&s.to_ascii_lowercase().as_str())
            });
            let random = found.len() >= 20 && found.bytes().any(|b| b.is_ascii_digit());
            if plan || random { HIDDEN } else { found }.to_owned()
        })
        .into_owned();
    known().iter().fold(out, |out, key| hide_pieces(&out, key))
}
/// Credentials of other services that project files and command output often
/// contain. Patterns match documented, distinctive formats only.
static OTHER_SECRETS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\bgh[pousr]_[A-Za-z0-9]{30,}",
        r"|\bgithub_pat_[A-Za-z0-9_]{30,}",
        r"|\bglpat-[A-Za-z0-9_-]{20,}",
        r"|\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
        r"|\bxox[abeoprs]-[A-Za-z0-9-]{10,}",
        r"|\bAIza[A-Za-z0-9_-]{35}",
        r"|\bnpm_[A-Za-z0-9]{36}",
        r"|\bhf_[A-Za-z0-9]{30,}",
        r"|\bLTAI[A-Za-z0-9]{12,}",
        // Only with a body near it: code and questions often name the first
        // line alone. Command output can put a file name before every line.
        r"|-----BEGIN [A-Z ]*PRIVATE KEY-----(?:[^-]|-{1,4}[^-]){0,200}?[A-Za-z0-9+/=]{40,}",
        r"(?s:.*?)(?:-----END [A-Z ]*PRIVATE KEY-----|\z)",
    ))
    .unwrap()
});
pub fn redact(s: &str) -> String {
    OTHER_SECRETS
        .replace_all(&redact_plan_keys(s), HIDDEN)
        .into_owned()
}
fn redact_plan_keys(s: &str) -> String {
    if s.chars().any(crate::plan_key::invisible) {
        let clean = Zeroizing::new(
            s.chars()
                .filter(|&ch| !crate::plan_key::invisible(ch))
                .collect::<String>(),
        );
        if KEY_LIKE.is_match(&clean) {
            return hide_keys(&clean);
        }
    }
    hide_keys(s)
}
pub use crate::plan_key::contains_plan_key as has_plan_key;

pub struct Access {
    secret: Option<Secret>,
    pub source: &'static str,
    #[cfg(not(target_os = "macos"))]
    file: PathBuf,
    #[cfg(target_os = "macos")]
    account: Option<String>,
}
impl Access {
    pub fn empty(dir: &Path) -> Self {
        Self {
            secret: None,
            source: "未设置",
            #[cfg(not(target_os = "macos"))]
            file: dir.join("plan.dpapi"),
            // Never open the desktop Keychain item from the Harness, an
            // offline smoke test, or a scratch store.
            #[cfg(target_os = "macos")]
            account: crate::storage::data_path("desktop")
                .is_ok_and(|p| dir == p)
                .then(|| "Individual Token Plan".to_owned()),
        }
    }
    pub fn load(dir: &Path) -> Result<Self> {
        let mut access = Self::empty(dir);
        access.populate()?;
        Ok(access)
    }
    /// Load credentials using an isolated persistence slot (e.g. a dedicated
    /// macOS Keychain account or plugin-local DPAPI file) without touching the
    /// desktop app's credential store.
    pub fn load_with_store(dir: &Path, keychain_account: Option<&str>) -> Result<Self> {
        let mut access = Self {
            secret: None,
            source: "未设置",
            #[cfg(not(target_os = "macos"))]
            file: dir.join("plan.dpapi"),
            #[cfg(target_os = "macos")]
            account: keychain_account.map(str::to_owned),
        };
        #[cfg(not(target_os = "macos"))]
        let _ = keychain_account;
        #[cfg(target_os = "macos")]
        let _ = dir;
        access.populate()?;
        Ok(access)
    }
    pub fn can_persist(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.account.is_some()
        }
        #[cfg(windows)]
        {
            true
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            false
        }
    }
    fn populate(&mut self) -> Result<()> {
        // The variable can hold another key. Commands may print it, so it has
        // to be recognised even while the saved key is in use.
        let value = Zeroizing::new(std::env::var(TOKEN_ENV).unwrap_or_default());
        let named = (!value.is_empty()).then(|| checked(&value));
        if let Some(Ok(secret)) = &named {
            remember(secret);
        }
        if let Some(value) = self.saved()? {
            self.keep(checked(std::str::from_utf8(&value)?)?, SAVED);
        } else if let Some(secret) = named {
            self.keep(secret?, "环境变量");
        }
        Ok(())
    }
    fn keep(&mut self, secret: Secret, source: &'static str) {
        remember(&secret);
        self.secret = Some(secret);
        self.source = source;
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
            self.save(secret.as_bytes())?;
        } else {
            self.erase()?;
        }
        self.keep(secret, if save { SAVED } else { "本次运行" });
        Ok(())
    }
    #[cfg(target_os = "macos")]
    fn saved(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let Some(account) = &self.account else {
            return Ok(None);
        };
        match get_generic_password(SERVICE, account) {
            Ok(value) => Ok(Some(Zeroizing::new(value))),
            Err(e) if e.code() == errSecItemNotFound => Ok(None),
            Err(e) => Err(e).context("无法读取系统钥匙串。可重新输入密钥，仅在本次运行中使用。"),
        }
    }
    #[cfg(target_os = "macos")]
    fn save(&self, data: &[u8]) -> Result<()> {
        let account = self
            .account
            .as_deref()
            .context("只有桌面版可以保存到系统钥匙串。")?;
        set_generic_password(SERVICE, account, data)
            .context("无法写入系统钥匙串。取消勾选后可仅在本次运行中使用。")
    }
    #[cfg(target_os = "macos")]
    fn erase(&self) -> Result<()> {
        // A temporary key must not delete an item the user declined to unlock.
        if self.source != SAVED {
            return Ok(());
        }
        let account = self.account.as_deref().context("系统钥匙串账户不可用。")?;
        match delete_generic_password(SERVICE, account) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == errSecItemNotFound => Ok(()),
            Err(e) => Err(e).context("无法清除系统钥匙串中的密钥。"),
        }
    }
    #[cfg(not(target_os = "macos"))]
    fn saved(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
        if !self.file.try_exists()? {
            return Ok(None);
        }
        let blob = fs::read(&self.file)?;
        Ok(Some(
            protect(&blob, false).context("无法解锁本机密钥，请重新输入。")?,
        ))
    }
    #[cfg(not(target_os = "macos"))]
    fn save(&self, data: &[u8]) -> Result<()> {
        let blob =
            protect(data, true).context("系统加密不可用。取消勾选后可仅在本次运行中使用。")?;
        atomic_write(&self.file, &blob)
    }
    #[cfg(not(target_os = "macos"))]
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
#[cfg(not(any(windows, target_os = "macos")))]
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
    fn redaction_and_chat_guard_cover_bearer_punctuation_and_hidden_chars() {
        for value in [
            "sk-sp-Demo/.+~_a==",
            "sk-spd-synthetic.part_one.part-two",
            "sk-spd-synthetic\u{200b}.part_one.part-two",
            "sk-sp-D\u{200b}emo/.+~_a==",
            "sk-\u{feff}sp-Demo/.+~_a==",
        ] {
            let text = format!("密钥{value} end");
            assert!(has_plan_key(&text));
            assert_eq!(redact(&text), "密钥[密钥已隐藏] end");
        }
        assert_eq!(redact("task-description"), "task-description");
        let other = format!("sk-{}", "a1B2".repeat(8));
        assert_eq!(redact(&format!("KEY={other}")), "KEY=[密钥已隐藏]");
    }
    #[test]
    fn redaction_covers_common_credentials_but_not_ordinary_code() {
        let body = "a1B2".repeat(10);
        for value in [
            format!("ghp_{body}"),
            format!("github_pat_{body}"),
            format!("glpat-{body}"),
            format!("AKIA{}", "A1".repeat(8)),
            format!("xoxb-{body}"),
            format!("npm_{}", &body[..36]),
            format!("hf_{body}"),
            format!("-----BEGIN RSA PRIVATE KEY-----\n{body}\n-----END RSA PRIVATE KEY-----"),
            format!("-----BEGIN PRIVATE KEY-----\n{body}"),
        ] {
            assert_eq!(redact(&format!("x = {value}")), "x = [密钥已隐藏]");
        }
        for code in [
            "npm_config_cache=/tmp",
            "let hf_model = load();",
            "-----BEGIN CERTIFICATE-----",
            "AKIA is a prefix",
            "const ghp_token_name = 1;",
            ".sk-folding-cube .sk-cube1",
            "locales/sk-SK/messages.json",
            "locales/sk-SK/2024/messages/common.json",
            "docs/risk-sp-500.md",
        ] {
            assert_eq!(redact(code), code);
        }
    }
    #[test]
    fn a_key_cut_in_two_stays_hidden() {
        let key = "sk-sp-Cut0Qz7.Xw9vB2_mK4-tR8~pL1+yN6";
        remember(&checked(key).unwrap());
        for at in 0..key.len() {
            let (a, b) = key.split_at(at);
            let shown = redact(&format!("错误 {a}\n   {b} 结束"));
            let parts = shown.split(|c: char| !c.is_ascii() || c.is_ascii_whitespace());
            let most = parts.map(|s| s.trim_matches(['[', ']']).len()).max();
            assert!(most < Some(PIECE), "{shown}");
            assert!(shown.starts_with("错误 ") && shown.ends_with(" 结束"));
        }
        let code = "let mK4 = part(\"Cut0Qz7\");";
        assert_eq!(redact(code), code);
    }
    #[test]
    fn the_first_line_of_a_private_key_alone_is_no_secret() {
        for text in [
            "s.starts_with(\"-----BEGIN PRIVATE KEY-----\")\n}\n\nfn other() { work(); }",
            "检查有没有 -----BEGIN PRIVATE KEY----- 开头的文件，再检查 .gitignore。",
            "pem.replace(\"-----BEGIN RSA PRIVATE KEY-----\", \"\").trim();\nlet next = 1;",
        ] {
            assert_eq!(redact(text), text);
        }
        let body = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIB";
        for text in [
            format!("-----BEGIN PRIVATE KEY-----\\n{body}\\n-----END PRIVATE KEY-----\\n"),
            format!(
                "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,00\n\n{body}"
            ),
            format!("keys/a.pem:1:-----BEGIN PRIVATE KEY-----\nkeys/a.pem:2:{body}"),
            format!("12\t-----BEGIN EC PRIVATE KEY-----\n13\t{body}\n14\t{body}"),
        ] {
            assert!(!redact(&text).contains(body), "{text}");
        }
    }
    #[test]
    fn ephemeral_does_not_write() {
        let temp = tempfile::tempdir().unwrap();
        let mut access = Access::empty(temp.path());
        access.change("sk-sp-example00001234", false).unwrap();
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
        access.forget().unwrap();
        assert!(!access.configured());
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn only_the_real_desktop_has_keychain_access() -> Result<()> {
        use crate::storage::data_path;
        assert!(Access::empty(&data_path("desktop")?).account.is_some());
        let mut panel = Access::empty(&data_path("harness")?);
        assert!(panel.account.is_none() && panel.saved()?.is_none());
        assert!(panel.change("sk-sp-fake-test-key", true).is_err());
        assert!(Access::empty(Path::new("/tmp/desktop")).account.is_none());
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "uses a unique temporary item in the login Keychain"]
    fn mac_keychain_roundtrip() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut access = Access::empty(temp.path());
        let account = format!("test-{}", uuid::Uuid::new_v4());
        access.account = Some(account.clone());
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = delete_generic_password(SERVICE, &self.0);
            }
        }
        assert!(access.saved()?.is_none());
        let _cleanup = Cleanup(account);
        for key in ["sk-sp-synthetic-first", "sk-sp-synthetic-second"] {
            access.change(key, true)?;
            assert_eq!(access.saved()?.unwrap().as_slice(), key.as_bytes());
        }
        access.change("sk-sp-synthetic-ephemeral", false)?;
        assert!(access.saved()?.is_none());
        access.change("sk-sp-synthetic-last", true)?;
        access.forget()?;
        assert!(!access.configured() && access.saved()?.is_none());
        assert_eq!(std::fs::read_dir(temp.path())?.count(), 0);
        Ok(())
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
