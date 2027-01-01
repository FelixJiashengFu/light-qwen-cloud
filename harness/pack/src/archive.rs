//! Writes a ZIP from an explicit file list and reads it back.
use crate::pe;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

/// Programs and scripts keep their permission to run after unpacking.
fn runs(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    name.ends_with(".exe") || ["qwen-panel", "light-qwen-mcp", "launch.sh"].contains(&name)
}

/// Packs `files` from `dir` below the folder `prefix`. The archive gets its
/// final name only after every check has passed.
pub fn write(dir: &Path, prefix: &str, files: &[&str], dest: &Path) -> Result<()> {
    let mut pending = tempfile::NamedTempFile::new_in(dest.parent().context("archive directory")?)?;
    let mut zip = ZipWriter::new(pending.as_file_mut());
    for file in files {
        let path = dir.join(file);
        let meta = fs::symlink_metadata(&path).with_context(|| format!("Missing {file}"))?;
        ensure!(meta.is_file() && meta.len() > 0, "Missing or empty {file}");
        if file.ends_with(".exe") {
            pe::standalone(&path)?;
        }
        let mode = if runs(file) { 0o755 } else { 0o644 };
        zip.start_file(
            format!("{prefix}/{file}"),
            SimpleFileOptions::default().unix_permissions(mode),
        )?;
        io::copy(&mut File::open(path)?, &mut zip)?;
    }
    zip.finish()?;
    pending.as_file().sync_all()?;
    verify(dir, prefix, files, pending.path())?;
    pending.persist(dest)?;
    Ok(())
}

fn verify(dir: &Path, prefix: &str, files: &[&str], zip: &Path) -> Result<()> {
    let mut archive = ZipArchive::new(File::open(zip)?)?;
    ensure!(
        archive.len() == files.len(),
        "Wrong number of packaged files"
    );
    for &file in files {
        let mut entry = archive.by_name(&format!("{prefix}/{file}"))?;
        ensure!(
            !runs(file) || entry.unix_mode().is_some_and(|mode| mode & 0o111 == 0o111),
            "Missing executable permissions on {file}"
        );
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        ensure!(
            data == fs::read(dir.join(file))?,
            "Content mismatch for {file}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_has_only_explicit_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let zip = temp.path().join("out.zip");
        fs::create_dir(temp.path().join("lib"))?;
        fs::write(temp.path().join("package.json"), "{}")?;
        fs::write(temp.path().join("lib/qwen-panel"), "program")?;
        fs::write(temp.path().join("ignore.local"), "local")?;
        let files = ["package.json", "lib/qwen-panel"];
        write(temp.path(), "sample", &files, &zip)?;
        let mut input = ZipArchive::new(File::open(&zip)?)?;
        assert_eq!(input.len(), 2);
        for (index, (name, mode)) in [
            ("sample/package.json", 0o644),
            ("sample/lib/qwen-panel", 0o755),
        ]
        .into_iter()
        .enumerate()
        {
            let entry = input.by_index(index)?;
            assert_eq!(entry.name(), name);
            assert_eq!(entry.unix_mode().map(|m| m & 0o777), Some(mode));
        }
        Ok(())
    }

    #[test]
    fn a_failed_check_leaves_no_archive() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let zip = temp.path().join("out.zip");
        fs::write(temp.path().join("app.exe"), "not a program")?;
        assert!(write(temp.path(), "sample", &["app.exe"], &zip).is_err());
        assert!(write(temp.path(), "sample", &["absent.txt"], &zip).is_err());
        assert!(!zip.exists());
        Ok(())
    }
}
