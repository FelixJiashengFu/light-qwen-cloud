//! Local, explicit file selection. A preview may only be added to a draft.
use super::{invisible, read, resolve_path};
use crate::{
    access::{has_plan_key, redact},
    context::MAX_PROMPT_BYTES,
};
use anyhow::{Context, Result, ensure};
use std::path::{Component, Path, PathBuf};
use zeroize::Zeroizing;

/// Every project file a local finder can offer, and whether some were left
/// out. May take a few seconds on a slow drive.
pub fn index(root: &Path) -> Result<(Vec<String>, bool)> {
    let base = dunce::canonicalize(root).context("找不到项目文件夹。")?;
    std::fs::read_dir(&base).context("无法读取项目文件夹。")?;
    Ok(super::find_files(&base, &base, "", super::MAX_SCAN))
}

/// The same rules as the search the model uses.
pub fn matches(query: &str, file: &str) -> bool {
    super::matches_pattern(query, file)
}

pub struct Excerpt {
    root: PathBuf,
    relative: String,
    original: Zeroizing<String>,
    starts: Vec<usize>,
}

impl Excerpt {
    pub fn open(root: &Path, file: &Path) -> Result<Self> {
        ensure!(
            root.is_absolute() && dunce::canonicalize(root)? == root,
            "项目路径已变化，请重新选择。"
        );
        let relative = file
            .strip_prefix(root)
            .context("只能引用当前项目内的文本文件。")?;
        ensure!(
            relative
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
            "引用路径无效。"
        );
        let name = relative.to_str().context("文件名不是 UTF-8。")?;
        ensure!(
            !invisible(name) && !has_plan_key(name) && !name.contains('`'),
            "文件名含特殊字符或疑似密钥。"
        );
        let target = resolve_path(root, name, false)?;
        let original = Zeroizing::new(read(&target)?);
        ensure!(!original.is_empty(), "文件为空。");
        let mut starts = vec![0];
        starts.extend(
            original
                .match_indices('\n')
                .map(|(i, _)| i + 1)
                .filter(|i| *i < original.len()),
        );
        starts.push(original.len());
        Ok(Self {
            root: root.to_owned(),
            relative: name.to_owned(),
            original,
            starts,
        })
    }
    pub fn path(&self) -> &str {
        &self.relative
    }
    pub fn lines(&self) -> usize {
        self.starts.len() - 1
    }
    pub fn fragment(&self, first: usize, last: usize) -> Result<&str> {
        ensure!(
            first > 0 && first <= last && last <= self.lines(),
            "请选择有效的行号范围。"
        );
        ensure!(last - first < 500, "每次最多引用 500 行，请缩小范围。");
        let text = &self.original[self.starts[first - 1]..self.starts[last]];
        ensure!(
            text.len() <= MAX_PROMPT_BYTES,
            "片段超过 64 KiB，请缩小行号范围。"
        );
        ensure!(
            !invisible(text.trim_start_matches('\u{feff}')),
            "片段含隐藏控制字符，请检查源文件。"
        );
        ensure!(
            !has_plan_key(text) && redact(text) == text,
            "片段可能含有密钥，请更改行号范围。"
        );
        Ok(text)
    }
    pub fn append(&self, root: &Path, first: usize, last: usize, draft: &str) -> Result<String> {
        ensure!(
            root == self.root && dunce::canonicalize(root)? == self.root,
            "项目已切换，请重新选择文件。"
        );
        let target = resolve_path(root, &self.relative, false)?;
        let current = Zeroizing::new(read(&target)?);
        ensure!(*current == *self.original, "预览后文件有变化，请重新引用。");
        let text = self.fragment(first, last)?;
        let n = 3.max(
            text.split(|c| c != '`')
                .map(str::len)
                .max()
                .unwrap_or_default()
                + 1,
        );
        let fence = "`".repeat(n);
        let lang = Path::new(self.path())
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| s.len() < 20 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or_default();
        let sep = if draft.is_empty() { "" } else { "\n\n" };
        let newline = if text.ends_with('\n') { "" } else { "\n" };
        let result = format!(
            "{draft}{sep}项目文件 `{}` · 第 {first}–{last} 行\n{fence}{lang}\n{text}{newline}{fence}\n",
            self.path()
        );
        ensure!(
            result.len() <= MAX_PROMPT_BYTES,
            "加入后草稿将超过 64 KiB，请减少引用行数。"
        );
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn manual_selection_preserves_exact_range_and_rechecks_disk() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let file = root.join("能量.py");
        fs::write(&file, "# 数据\r\nx = 27.2\r\nprint(x)\r\n")?;
        let e = Excerpt::open(&root, &file)?;
        assert_eq!(e.lines(), 3);
        assert_eq!(e.fragment(2, 2)?, "x = 27.2\r\n");
        assert!(e.fragment(0, 2).is_err() && e.fragment(3, 2).is_err());
        let draft = e.append(&root, 2, 3, "检查")?;
        assert!(draft.contains("能量.py") && draft.contains("```py") && !draft.contains("数据"));
        fs::write(&file, "edited")?;
        assert!(e.append(&root, 2, 3, "").is_err());
        fs::write(&file, "```\n文档")?;
        assert!(
            Excerpt::open(&root, &file)?
                .append(&root, 1, 2, "")?
                .contains("````py")
        );
        Ok(())
    }
    #[test]
    fn invalid_paths_and_credentials_never_enter_a_draft() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = dunce::canonicalize(temp.path())?;
        let root = dir.join("project");
        fs::create_dir(&root)?;
        let outside = dir.join("other.txt");
        fs::write(&outside, "outside")?;
        fs::write(root.join(".env"), "secret")?;
        assert!(
            Excerpt::open(&root, &outside).is_err()
                && Excerpt::open(&root, &root.join(".env")).is_err()
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("alias"))?;
            assert!(Excerpt::open(&root, &root.join("alias")).is_err());
        }
        let file = root.join("input.txt");
        fs::write(&file, "public\nsk-spd-synthetic.no.service\n")?;
        let e = Excerpt::open(&root, &file)?;
        assert!(e.fragment(1, 2).is_err());
        assert!(e.append(&root, 1, 1, "")?.contains("public"));
        assert!(
            e.append(&root, 1, 1, &"x".repeat(MAX_PROMPT_BYTES))
                .is_err()
        );
        Ok(())
    }
}
