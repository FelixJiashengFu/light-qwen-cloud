//! Project-level instruction discovery (read-only, bounded, secret-checked).
//! Discovered files are untrusted project data; user and safety rules take priority.
use crate::{
    access::{has_plan_key, redact},
    encoding::Encoding,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub const MAX_INSTRUCTIONS_BYTES: usize = 16 * 1024;
const CANDIDATES: &[&str] = &["AGENTS.md", "GEMINI.md", "CLAUDE.md", ".qwen/rules.md"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInstructions {
    pub source: String,
    pub bytes: usize,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstructionMeta {
    pub source: String,
    pub bytes: usize,
}

impl ProjectInstructions {
    pub fn meta(&self) -> InstructionMeta {
        InstructionMeta {
            source: self.source.clone(),
            bytes: self.bytes,
        }
    }
}

fn is_safe_regular(root: &Path, candidate: &Path) -> Option<PathBuf> {
    let mut cur = root.to_owned();
    for part in candidate.components() {
        cur.push(part);
        let meta = fs::symlink_metadata(&cur).ok()?;
        if meta.is_symlink() {
            return None;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return None;
            }
        }
    }
    let meta = fs::symlink_metadata(&cur).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let canon = dunce::canonicalize(&cur).ok()?;
    if !canon.starts_with(root) {
        return None;
    }
    Some(canon)
}

pub fn discover(root: &Path) -> Option<ProjectInstructions> {
    let canon_root = dunce::canonicalize(root).ok()?;
    if !canon_root.is_dir() {
        return None;
    }
    for rel in CANDIDATES {
        let Some(path) = is_safe_regular(&canon_root, Path::new(rel)) else {
            continue;
        };
        let mut buf = Vec::new();
        let Ok(file) = fs::File::open(&path) else {
            continue;
        };
        if file
            .take((MAX_INSTRUCTIONS_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .is_err()
        {
            continue;
        }
        let truncated = buf.len() > MAX_INSTRUCTIONS_BYTES;
        if truncated {
            buf.truncate(MAX_INSTRUCTIONS_BYTES);
            // Half a character at the end of UTF-8 text. Left there, the whole
            // file would be read in another encoding.
            if let Err(e) = std::str::from_utf8(&buf)
                && e.error_len().is_none()
            {
                buf.truncate(e.valid_up_to());
            }
        }
        let decode = |buf: &[u8]| Encoding::decode(buf).ok().map(|(text, _)| text);
        let mut raw = decode(&buf);
        // The same for the other encodings, with up to four bytes each.
        for _ in 0..3 {
            if truncated && raw.is_none() {
                buf.pop();
                raw = decode(&buf);
            }
        }
        let Some(raw) = raw else { continue };
        let raw = raw.trim_start_matches('\u{feff}');
        if raw.contains('\0') || raw.trim().is_empty() {
            continue;
        }
        if has_plan_key(raw) {
            continue;
        }
        let mut content = redact(raw.trim());
        let bytes = content.len();
        if truncated {
            content.push_str("\n…（项目规则文件超过 16 KiB，已截断）");
        }
        return Some(ProjectInstructions {
            source: (*rel).to_owned(),
            bytes,
            content,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_and_fallback_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        assert!(discover(&root).is_none());
        fs::create_dir(root.join(".qwen")).unwrap();
        fs::write(root.join(".qwen/rules.md"), "qwen rules").unwrap();
        assert_eq!(discover(&root).unwrap().source, ".qwen/rules.md");
        fs::write(root.join("CLAUDE.md"), "claude rules").unwrap();
        assert_eq!(discover(&root).unwrap().source, "CLAUDE.md");
        fs::write(root.join("GEMINI.md"), "gemini rules").unwrap();
        assert_eq!(discover(&root).unwrap().source, "GEMINI.md");
        fs::write(root.join("AGENTS.md"), "agents rules").unwrap();
        let hit = discover(&root).unwrap();
        assert_eq!(hit.source, "AGENTS.md");
        assert_eq!(hit.content, "agents rules");
    }

    #[test]
    fn skips_secret_and_truncates_large_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        fs::write(root.join("AGENTS.md"), "key sk-sp-synthetic-secret").unwrap();
        fs::write(root.join("GEMINI.md"), "safe gemini").unwrap();
        assert_eq!(discover(&root).unwrap().source, "GEMINI.md");
        let big = format!("{}中文边界", "a".repeat(MAX_INSTRUCTIONS_BYTES));
        fs::write(root.join("AGENTS.md"), big).unwrap();
        let found = discover(&root).unwrap();
        assert_eq!(found.source, "AGENTS.md");
        assert!(found.content.contains("已截断"));
        assert!(found.bytes <= MAX_INSTRUCTIONS_BYTES);
        // Cut inside a character, in the two usual encodings.
        let big = "规则：先写测试。".repeat(2_000);
        for start in ["", "a", "ab"] {
            let text = format!("{start}{big}");
            for bytes in [text.as_bytes(), &Encoding::Gbk.encode(&text).unwrap()] {
                fs::write(root.join("AGENTS.md"), bytes).unwrap();
                let found = discover(&root).unwrap();
                assert_eq!(found.source, "AGENTS.md");
                let content = found.content.split('\n').next().unwrap();
                assert!(content.len() > 15_000 && text.starts_with(content));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_outside_root() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside.md");
        let proj = tmp.path().join("proj");
        fs::create_dir(&proj).unwrap();
        fs::write(&outside, "secret outside").unwrap();
        std::os::unix::fs::symlink(&outside, proj.join("AGENTS.md")).unwrap();
        assert!(discover(&proj).is_none());
    }
}
