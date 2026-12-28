//! Optional isolated entry for the vendor's stable CLI on Windows.
//! Compile with rustc --edition 2024 -O tools/qwen-stable.rs.
//! This helper does not load or pass the Light QwenCloud key store.
use std::{
    env, io,
    path::PathBuf,
    process::{Command, exit},
};

fn run() -> io::Result<i32> {
    let local = PathBuf::from(env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?);
    let root = local.join("Programs/QwenCodeStable/0.32.0");
    let profile = local.join("QwenCodeStable/profile");
    std::fs::create_dir_all(&profile)?;
    let status = Command::new(root.join("node/node.exe"))
        .arg(root.join("lib/cli-entry.js"))
        .args(env::args_os().skip(1))
        .env("QWEN_HOME", &profile)
        .env("QWEN_RUNTIME_DIR", &profile)
        .env("QWEN_CODE_LAUNCHER_PATH", root.join("bin/qwen.cmd"))
        .status()?;
    Ok(status.code().unwrap_or(1))
}
fn main() {
    match run() {
        Ok(code) => exit(code),
        Err(error) => {
            eprintln!("Unable to launch Qwen Code stable: {error}");
            exit(1)
        }
    }
}
