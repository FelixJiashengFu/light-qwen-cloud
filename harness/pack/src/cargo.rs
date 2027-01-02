//! Runs Cargo for the programs in a package. Each one is built right before
//! it is packed, so a forgotten rebuild cannot ship an older program.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub fn command(dir: &Path) -> Command {
    let mut cargo = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cargo.current_dir(dir);
    cargo
}

/// Builds one program and returns the file Cargo reports for it. Asking Cargo
/// covers CARGO_TARGET_DIR and every other setting that moves the output.
pub fn build(root: &Path, bin: &str, release: bool) -> Result<PathBuf> {
    let mut build = command(root);
    build.args([
        "build",
        "--locked",
        "--message-format=json-render-diagnostics",
        "--bin",
        bin,
    ]);
    if release {
        build.arg("--release");
    }
    // Progress and compiler errors still reach the terminal through stderr.
    let output = build
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .with_context(|| format!("Cannot run {build:?}"))?;
    ensure!(
        output.status.success(),
        "{build:?} failed with {}",
        output.status
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == bin)
        .and_then(|m| m["executable"].as_str().map(PathBuf::from))
        .with_context(|| format!("Cargo reported no program for {bin}"))
}

/// Writes a small crate with one program for the tests. Every test needs its
/// own name: with CARGO_TARGET_DIR set, all programs land in one folder.
#[cfg(test)]
pub fn sample(root: &Path, name: &str, main: &str) -> Result<()> {
    use std::fs;
    fs::create_dir_all(root.join("src"))?;
    fs::write(
        root.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nedition = \"2024\"\n[workspace]\n"
        ),
    )?;
    fs::write(
        root.join("Cargo.lock"),
        format!("version = 4\n\n[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\n"),
    )?;
    fs::write(root.join("src/main.rs"), main)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn packs_the_current_source_from_any_target_folder() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join(".cargo"))?;
        fs::write(
            root.join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"elsewhere\"\n",
        )?;
        for text in ["first", "second"] {
            let main = format!("fn main() {{ print!(\"{text}\") }}");
            sample(root, "pack-test-rebuild", &main)?;
            let program = build(root, "pack-test-rebuild", false)?;
            let out = Command::new(program).output()?;
            assert_eq!(String::from_utf8_lossy(&out.stdout), text);
        }
        assert!(build(root, "missing", false).is_err());
        Ok(())
    }
}
