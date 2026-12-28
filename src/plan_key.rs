//! Local input handling shared by the native client and the Wasm panel.
//! No network calls. Errors are static and cannot contain the input.
use zeroize::Zeroizing;

// Local compatibility only; the dedicated service verifies the actual
// credential. Do not rewrite a prefix or infer an account's billing type.
const PREFIXES: [&str; 2] = ["sk-sp-", "sk-spd-"];
const EMPTY: &str = "请在密钥框中粘贴一条完整的 Token Plan 密钥。";
const MASKED: &str = "复制的内容含掩码或省略号。请使用创建时保存的完整密钥。";
const MULTIPLE: &str = "检测到多条内容，请清空后只粘贴一条完整密钥。";
const WORKSPACE: &str = "这是工作区密钥。请从新加坡区的 Token Plan 栏复制个人套餐密钥。";
const OTHER: &str = "未识别到支持的套餐前缀，请核对来源和复制范围。尚未在线验证。";
const BREAK: &str = "密钥中间有空格或换行，请重新复制完整的一行。";
const BAD_CHAR: &str = "已识别套餐前缀，但密钥中含异常字符。请勿附带说明文字。";
const TOO_LONG: &str = "输入内容过长，请只粘贴一条密钥。";

fn unquote(s: &str) -> &str {
    let s = s.trim();
    for (start, end) in [
        ('"', '"'),
        ('\'', '\''),
        ('`', '`'),
        ('“', '”'),
        ('‘', '’'),
        ('「', '」'),
    ] {
        if let Some(inner) = s.strip_prefix(start).and_then(|v| v.strip_suffix(end)) {
            return inner.trim();
        }
    }
    s
}

fn after_word<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let word = s.get(..prefix.len())?;
    word.eq_ignore_ascii_case(prefix)
        .then(|| s[prefix.len()..].trim_start())
}

// Read one pasted value, not a whole settings document. Preserve the case and
// punctuation of the token itself, including its padding and '+' characters.
fn unwrap_input(input: &str) -> &str {
    let mut value = input.trim();
    if let Some(v) = after_word(value, "export ").or_else(|| after_word(value, "set ")) {
        value = v;
    }
    if let Some((name, raw)) = value.split_once(['=', ':']) {
        let name = unquote(name);
        if [
            "authorization",
            "api_key",
            "apiKey",
            "OPENAI_API_KEY",
            "DASHSCOPE_API_KEY",
            "QWEN_API_KEY",
            "QWENCLOUD_TOKEN_PLAN_API_KEY",
        ]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
        {
            value = raw.trim();
        }
    }
    value = unquote(value);
    unquote(after_word(value, "Bearer ").unwrap_or(value))
}

pub fn invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{feff}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{00ad}'
    )
}

/// Reject pasted secrets in chat, replies, and drafts on both surfaces.
/// Check the exact supported prefix without including the key in errors.
pub fn contains_plan_key(input: &str) -> bool {
    if !input.is_ascii() && input.chars().any(invisible) {
        let cleaned = Zeroizing::new(input.chars().filter(|&c| !invisible(c)).collect::<String>());
        return contains_plan_key(&cleaned);
    }
    let bytes = input.as_bytes();
    bytes.iter().enumerate().any(|(index, &c)| {
        matches!(c, b's' | b'S')
            && PREFIXES.iter().any(|prefix| {
                bytes[index..]
                    .get(..prefix.len())
                    .is_some_and(|v| v.eq_ignore_ascii_case(prefix.as_bytes()))
            })
    })
}

pub fn parse(input: &str) -> Result<Zeroizing<String>, &'static str> {
    if input.len() > 8192 {
        return Err(TOO_LONG);
    }
    let mut clean = Zeroizing::new(String::with_capacity(input.len()));
    clean.extend(input.chars().filter(|&ch| !invisible(ch)));
    let value = unwrap_input(&clean);
    if value.is_empty() {
        return Err(EMPTY);
    }
    if value.contains(['*', '•', '●', '…', '＊']) || value.contains("...") {
        return Err(MASKED);
    }
    if value.starts_with("sk-ws-") {
        return Err(WORKSPACE);
    }
    let tail = PREFIXES
        .iter()
        .find_map(|prefix| value.strip_prefix(*prefix))
        .ok_or(OTHER)?;
    if contains_plan_key(tail) || tail.contains("sk-ws-") {
        return Err(MULTIPLE);
    }
    if tail.chars().any(char::is_whitespace) {
        return Err(BREAK);
    }
    if tail.is_empty() {
        return Err("只看到了套餐前缀，请复制完整密钥。");
    }
    if value.len() > 4096 {
        return Err(TOO_LONG);
    }
    // The API documents a prefix, not a fixed key length. Bearer tokens
    // may also include ~, +, / and trailing = (RFC 6750 section 2.1).
    let core = tail.trim_end_matches('=');
    if core.is_empty()
        || !core
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._~+/-".contains(&c))
    {
        return Err(BAD_CHAR);
    }
    Ok(Zeroizing::new(value.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = "sk-sp-Demo_A7/.r-~+z==";
    #[test]
    fn pasted_forms_preserve_exact_token_bytes() {
        for raw in [
            SAMPLE.to_owned(),
            format!("  \u{feff}{SAMPLE}\u{200b}\r\n"),
            format!("“{SAMPLE}”"),
            format!("authorization: Bearer {SAMPLE}"),
            format!("export QWENCLOUD_TOKEN_PLAN_API_KEY='{SAMPLE}'"),
            format!("\"apiKey\": \"{SAMPLE}\""),
            SAMPLE.replace("Demo", "D\u{200c}emo"),
            format!("`{SAMPLE}`"),
        ] {
            assert!(parse(&raw).unwrap().as_str() == SAMPLE);
        }
        let long = format!("sk-sp-{}", "a".repeat(400));
        assert!(parse(&long).unwrap().as_str() == long);
    }
    #[test]
    fn both_token_plan_prefixes_are_preserved_and_blocked_in_chat() {
        for prefix in ["sk-sp-", "sk-spd-"] {
            let raw = format!("{prefix}fixture.part_one.{}", "mock-9Z_".repeat(20));
            assert!(parse(&raw).unwrap().as_str() == raw);
            assert!(parse(&format!("Bearer '{raw}'")).unwrap().as_str() == raw);
            assert!(contains_plan_key(&format!("密钥{raw}")));
            assert!(contains_plan_key(&raw.replace("sk-", "sk-\u{200b}")));
            assert!(parse(prefix).is_err());
        }
        assert!(!contains_plan_key("Use the API key field"));
        assert!(parse("sk-spx-not-a-supported-format").is_err());
        assert_eq!(parse("sk-spd-one sk-sp-two").err(), Some(MULTIPLE));
    }

    #[test]
    fn errors_are_specific_and_never_echo_values() {
        for (raw, reason) in [
            ("sk-ws-synthetic-workspace", WORKSPACE),
            ("sk-another", OTHER),
            ("sk-sp-abc***xyz", MASKED),
            ("sk-sp-••••", MASKED),
            ("sk-sp-foo…bar", MASKED),
            ("sk-sp-first sk-sp-second", MULTIPLE),
            ("sk-sp-first\nmore", BREAK),
            ("sk-sp-left right", BREAK),
            ("sk-sp-literal\r\nheader: bad", BREAK),
            ("sk-sp-bad\u{0000}value", BAD_CHAR),
            ("sk-sp-not/allowed=here", BAD_CHAR),
        ] {
            assert_eq!(parse(raw).err(), Some(reason));
            assert!(!reason.contains(raw));
        }
        assert!(parse("sk-sp-").is_err());
        assert!(parse(&"x".repeat(9000)).is_err());
    }
}
