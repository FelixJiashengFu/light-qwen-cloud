//! Allowlist-based packager. Uses Cargo, wasm-bindgen and the platform's
//! packaging tools. No JavaScript package manager or frontend toolchain.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};
use zip::{ZipWriter, write::SimpleFileOptions};

mod check;
#[cfg(target_os = "macos")]
mod macos;

const ID: &str = "dsh-light-qwen-cloud";
const ASSETS: &[&str] = &[
    "package.json",
    "cordis.patch.yml",
    "locale/zh.json",
    "locale/en.json",
    "README.md",
    "icon.svg",
];
const BINDGEN_VERSION: &str = "0.2.130";

fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("Cannot run {command:?}"))?;
    ensure!(status.success(), "{command:?} failed with {status}");
    Ok(())
}

fn bindgen() -> Result<PathBuf> {
    let bin = match env::var_os("WASM_BINDGEN") {
        Some(user) => {
            let path = PathBuf::from(user);
            ensure!(
                path.is_absolute(),
                "WASM_BINDGEN must point to an absolute executable path"
            );
            path
        }
        None => "wasm-bindgen".into(),
    };
    let v = Command::new(&bin)
        .arg("--version")
        .output()
        .context("Install wasm-bindgen-cli 0.2.130")?;
    ensure!(
        v.status.success()
            && String::from_utf8_lossy(&v.stdout).split_whitespace().nth(1)
                == Some(BINDGEN_VERSION),
        "Expected wasm-bindgen {BINDGEN_VERSION}. Set WASM_BINDGEN to its executable path."
    );
    Ok(bin)
}

fn compile(root: &Path, side: &str, bindgen: &Path, out: &Path) -> Result<()> {
    let manifest = root.join("harness").join(side);
    let target = manifest.join("target");
    let module = target.join(format!(
        "wasm32-unknown-unknown/release/light_qwen_cloud_{side}.wasm"
    ));
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(cargo);
    build
        .current_dir(&manifest)
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
        ])
        .arg(&target);
    run(&mut build)?;
    let mut codegen = Command::new(bindgen);
    codegen
        .args([
            "--no-typescript",
            "--remove-name-section",
            "--remove-producers-section",
            "--out-dir",
        ])
        .arg(out);
    if side == "client" {
        codegen.args([
            "--target",
            "no-modules",
            "--no-modules-global",
            "light_qwen_ui",
            "--out-name",
            "client",
        ]);
    } else {
        codegen.args(["--target", "nodejs", "--out-name", "index"]);
    }
    run(codegen.arg(&module))?;
    if side == "client" {
        let path = out.join("client.js");
        let wasm = fs::read(out.join("client_bg.wasm"))?;
        let bindings = fs::read_to_string(&path)?;
        // DSH loads a single script per UI extension. Embed the bytes to
        // avoid an additional route, dynamic import or cross-origin fetch.
        // The only generated startup call invokes bindgen's synchronous
        // initializer. #[wasm_bindgen(start)] in the client registers the UI.
        ensure!(
            bindings.contains("initSync"),
            "bindgen generated no synchronous loader"
        );
        let mut file = File::create(&path)?;
        writeln!(
            file,
            "// Generated wasm-bindgen {BINDGEN_VERSION} + embedded client.wasm"
        )?;
        writeln!(file, "(()=>{{\n{bindings}")?;
        writeln!(
            file,
            "light_qwen_ui.initSync({{module:Uint8Array.from(atob('{}'),c=>c.charCodeAt(0))}});\n}})();",
            STANDARD.encode(wasm)
        )?;
    }
    Ok(())
}

fn zip_package(dir: &Path, files: &[&str], dest: &Path) -> Result<()> {
    let mut pending = tempfile::NamedTempFile::new_in(dest.parent().context("archive directory")?)?;
    {
        let mut zip = ZipWriter::new(pending.as_file_mut());
        for file in files {
            let path = dir.join(file);
            let meta = fs::symlink_metadata(&path)?;
            ensure!(meta.is_file() && meta.len() > 0, "Missing or empty {file}");
            let mode = if file.ends_with("qwen-panel") || file.ends_with("qwen-panel.exe") {
                0o755
            } else {
                0o644
            };
            zip.start_file(
                format!("{ID}/{file}"),
                SimpleFileOptions::default().unix_permissions(mode),
            )?;
            io::copy(&mut File::open(path)?, &mut zip)?;
        }
        zip.finish()?;
    }
    pending.as_file().sync_all()?;
    pending.persist(dest)?;
    Ok(())
}

fn antigravity(root: &Path, dist: &Path, version: &str) -> Result<()> {
    antigravity_with_stage(root, dist, version, None)
}

fn antigravity_with_stage(
    root: &Path,
    dist: &Path,
    version: &str,
    prebuilt_stage: Option<&Path>,
) -> Result<()> {
    let manifest_raw = fs::read(root.join(".antigravity-plugin/plugin.json"))?;
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_raw)?;
    ensure!(
        manifest["name"] == "light-qwen-cloud",
        "Unexpected Antigravity plugin id"
    );
    ensure!(
        manifest["version"].as_str() == Some(version),
        "Antigravity plugin.json version must match Cargo.toml ({version})"
    );
    let temp = tempfile::tempdir_in(dist)?;
    let stage = temp.path().join("light-qwen-cloud-antigravity");
    fs::create_dir_all(&stage)?;

    let mapping = [
        (".antigravity-plugin/plugin.json", "plugin.json"),
        ("mcp_config.json", "mcp_config.json"),
        ("antigravity/launch.sh", "antigravity/launch.sh"),
        ("assets/logo.svg", "assets/logo.svg"),
        (
            "skills/light-qwen-cloud/SKILL.md",
            "skills/light-qwen-cloud/SKILL.md",
        ),
        ("README.md", "README.md"),
        ("LICENSE", "LICENSE"),
        ("THIRD_PARTY_NOTICES.txt", "THIRD_PARTY_NOTICES.txt"),
    ];
    let mut files = Vec::new();
    for (src_rel, dest_rel) in mapping {
        let dest = stage.join(dest_rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(root.join(src_rel), &dest)
            .with_context(|| format!("Missing Antigravity plugin file {src_rel}"))?;
        files.push(dest_rel);
    }

    let bin_rel = if cfg!(windows) {
        "bin/light-qwen-mcp.exe"
    } else {
        "bin/light-qwen-mcp"
    };
    let bin_dest = stage.join(bin_rel);
    if let Some(parent) = bin_dest.parent() {
        fs::create_dir_all(parent)?;
    }
    #[cfg(target_os = "macos")]
    if let Some(prebuilt) = prebuilt_stage {
        macos::sign_mcp_from(prebuilt, &bin_dest)?;
    } else {
        macos::mcp(root, &bin_dest)?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = prebuilt_stage;
        let bin_name = if cfg!(windows) {
            "light-qwen-mcp.exe"
        } else {
            "light-qwen-mcp"
        };
        let built = root.join("target/release").join(bin_name);
        ensure!(
            built.is_file(),
            "Build light-qwen-mcp first: cargo build --locked --release --bin light-qwen-mcp"
        );
        fs::copy(&built, &bin_dest)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for rel in ["antigravity/launch.sh", "bin/light-qwen-mcp"] {
            fs::set_permissions(stage.join(rel), fs::Permissions::from_mode(0o755))?;
        }
    }
    files.push(bin_rel);

    check::mcp_server(&bin_dest)?;

    let os = match env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    };
    let arch = if cfg!(target_os = "macos") {
        "universal"
    } else {
        match env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            other => other,
        }
    };
    let prefix = "light-qwen-cloud";
    let archive = dist.join(format!(
        "antigravity-light-qwen-cloud-v{version}-{os}-{arch}.zip"
    ));
    let mut pending = tempfile::NamedTempFile::new_in(dist)?;
    {
        let mut zip = ZipWriter::new(pending.as_file_mut());
        for file in &files {
            let path = stage.join(file);
            let meta = fs::symlink_metadata(&path)?;
            ensure!(meta.is_file() && meta.len() > 0, "Missing or empty {file}");
            let mode = if file.ends_with("light-qwen-mcp")
                || file.ends_with("light-qwen-mcp.exe")
                || file.ends_with("launch.sh")
            {
                0o755
            } else {
                0o644
            };
            zip.start_file(
                format!("{prefix}/{file}"),
                SimpleFileOptions::default().unix_permissions(mode),
            )?;
            io::copy(&mut File::open(path)?, &mut zip)?;
        }
        zip.finish()?;
    }
    pending.as_file().sync_all()?;
    pending.persist(&archive)?;
    check::antigravity_archive(&stage, prefix, &files, &archive)?;

    let unpacked = dist.join("light-qwen-cloud-antigravity");
    if unpacked.exists() {
        fs::remove_dir_all(&unpacked)?;
    }
    fs::rename(&stage, &unpacked)?;
    println!(
        "Antigravity plugin verified: {} and {} ({} files).",
        unpacked.display(),
        archive.display(),
        files.len()
    );
    Ok(())
}

// Desktop and sidebar releases may move independently. Read the native
// version from its own manifest so a plugin-only fix never relabels an app.
fn desktop_version(root: &Path) -> Result<String> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let result = Command::new(cargo)
        .current_dir(root)
        .args(["metadata", "--locked", "--no-deps", "--format-version", "1"])
        .output()?;
    ensure!(result.status.success(), "Cannot read the desktop manifest");
    let metadata: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    metadata["packages"]
        .as_array()
        .and_then(|packages| packages.iter().find(|p| p["name"] == "light-qwen-cloud"))
        .and_then(|p| p["version"].as_str())
        .map(str::to_owned)
        .context("Desktop version missing")
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let option = match args.as_slice() {
        [] => "",
        [a, b]
            if (a == "--antigravity" && b == "--desktop")
                || (a == "--desktop" && b == "--antigravity") =>
        {
            "--antigravity-desktop"
        }
        [arg]
            if [
                "--client-only",
                "--host-only",
                "--debug-helper",
                "--archive-only",
                "--antigravity",
                "--desktop",
                "--macos",
            ]
            .contains(&arg.as_str()) =>
        {
            arg
        }
        _ => bail!(
            "Usage: cargo run --manifest-path harness/pack/Cargo.toml -- [--client-only | --host-only | --debug-helper | --archive-only | --antigravity | --desktop | --antigravity --desktop | --macos]"
        ),
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let package = root.join("harness/package");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(package.join("package.json"))?)?;
    ensure!(manifest["name"] == ID, "Unexpected package id");
    let version = manifest["version"].as_str().context("No version")?;
    ensure!(
        version == env!("CARGO_PKG_VERSION"),
        "Build and package versions differ"
    );
    let dist = root.join("dist");
    fs::create_dir_all(&dist)?;
    if option == "--antigravity-desktop" {
        let ver = desktop_version(root)?;
        #[cfg(target_os = "macos")]
        {
            let temp = tempfile::tempdir_in(&dist)?;
            macos::build_both(root, temp.path())?;
            antigravity_with_stage(root, &dist, &ver, Some(temp.path()))?;
            return macos::package_desktop_from(root, &dist, &ver, temp.path());
        }
        #[cfg(not(target_os = "macos"))]
        {
            antigravity(root, &dist, &ver)?;
            return desktop(root, &dist, &ver);
        }
    }
    if option == "--antigravity" {
        return antigravity(root, &dist, &desktop_version(root)?);
    }
    if option == "--macos" {
        #[cfg(target_os = "macos")]
        macos::desktop(root, &dist, &desktop_version(root)?, true)?;
        #[cfg(not(target_os = "macos"))]
        bail!("Build universal archives on macOS.");
    }
    if option == "--desktop" {
        #[cfg(target_os = "macos")]
        return macos::desktop(root, &dist, &desktop_version(root)?, false);
        #[cfg(not(target_os = "macos"))]
        return desktop(root, &dist, &desktop_version(root)?);
    }
    let temp = tempfile::tempdir_in(&dist)?;
    // A developer can have a live DSH profile linked to the unpacked
    // folder. The archive-only path never mutates that profile's binaries.
    let folder = if matches!(option, "--archive-only" | "--macos") {
        temp.path().join(ID)
    } else {
        dist.join(ID)
    };
    fs::create_dir_all(folder.join("lib"))?;
    let bindgen = bindgen()?;
    let mut files = ASSETS.to_vec();
    for side in ["host", "client"] {
        if option == "--client-only" && side == "host"
            || option == "--host-only" && side == "client"
        {
            continue;
        }
        let out = temp.path().join(side);
        fs::create_dir_all(&out)?;
        compile(root, side, &bindgen, &out)?;
        let generated: &[&str] = if side == "client" {
            &["lib/client.js"]
        } else {
            &["lib/index.js", "lib/index_bg.wasm"]
        };
        for name in generated {
            let src = out.join(name.strip_prefix("lib/").unwrap());
            fs::copy(&src, folder.join(name))
                .with_context(|| format!("Missing generated binding {name}"))?;
            files.push(name);
        }
    }
    if matches!(option, "--client-only" | "--host-only") {
        println!("Bindings written to {}", folder.join("lib").display());
        return Ok(());
    }
    for asset in ASSETS {
        let dest = folder.join(asset);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(package.join(asset), dest)
            .with_context(|| format!("Missing package asset {asset}"))?;
    }
    for file in ["LICENSE", "THIRD_PARTY_NOTICES.txt"] {
        fs::copy(root.join(file), folder.join(file))?;
        files.push(file);
    }
    let helper = if cfg!(windows) {
        "lib/qwen-panel.exe"
    } else {
        "lib/qwen-panel"
    };
    let profile = if option == "--debug-helper" {
        "debug"
    } else {
        "release"
    };
    if option == "--antigravity-desktop" {
        let ver = desktop_version(root)?;
        #[cfg(target_os = "macos")]
        {
            let temp = tempfile::tempdir_in(&dist)?;
            macos::build_both(root, temp.path())?;
            antigravity_with_stage(root, &dist, &ver, Some(temp.path()))?;
            return macos::package_desktop_from(root, &dist, &ver, temp.path());
        }
        #[cfg(not(target_os = "macos"))]
        {
            antigravity(root, &dist, &ver)?;
            return desktop(root, &dist, &ver);
        }
    }
    if option == "--antigravity" {
        return antigravity(root, &dist, &desktop_version(root)?);
    }
    if option == "--macos" {
        #[cfg(target_os = "macos")]
        macos::helper(root, &folder.join(helper))?;
    } else {
        let path = root.join("target").join(profile).join(&helper[4..]);
        ensure!(
            path.is_file(),
            "Build the Rust helper first: cargo build --bin qwen-panel {}",
            if profile == "release" {
                "--release"
            } else {
                ""
            }
        );
        fs::copy(&path, folder.join(helper)).context(
            "Close any running Harness windows using this build before replacing the helper.",
        )?;
    }
    check::helper(&folder.join(helper))?;
    files.push(helper);
    let os = match env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    };
    let arch = if option == "--macos" {
        "universal"
    } else {
        match env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            other => other,
        }
    };
    let tag = if option == "--debug-helper" {
        "-debug"
    } else {
        ""
    };
    let archive = dist.join(format!("{ID}-v{version}-{os}-{arch}{tag}.zip"));
    zip_package(&folder, &files, &archive)?;
    check::archive(&folder, &files, &archive)?;
    println!("Wrote {} ({} files).", archive.display(), files.len());
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn desktop(root: &Path, dist: &Path, version: &str) -> Result<()> {
    ensure!(
        cfg!(all(windows, target_arch = "x86_64")),
        "This desktop archive is for Windows x64."
    );
    let exe = root.join("target/release/light-qwen-cloud.exe");
    ensure!(exe.is_file(), "Build the desktop executable first.");
    let mut smoke = Command::new(&exe);
    smoke
        .arg("--smoke-test")
        .env_remove("QWENCLOUD_TOKEN_PLAN_API_KEY");
    run(&mut smoke)?;
    let name = "Light QwenCloud";
    let files = [
        ("Light QwenCloud.exe", "target/release/light-qwen-cloud.exe"),
        ("ReadMe.txt", "docs/quickstart.txt"),
        ("LICENSE", "LICENSE"),
        ("THIRD_PARTY_NOTICES.txt", "THIRD_PARTY_NOTICES.txt"),
        ("docs/user-guide.md", "docs/user-guide.md"),
        ("docs/images/welcome.png", "docs/images/welcome.png"),
        ("docs/images/usage.png", "docs/images/usage.png"),
        ("docs/images/mac-welcome.png", "docs/images/mac-welcome.png"),
        ("docs/images/effort.png", "docs/images/effort.png"),
        ("docs/images/yolo.png", "docs/images/yolo.png"),
        ("docs/images/approval.png", "docs/images/approval.png"),
        ("harness/package/README.md", "harness/package/README.md"),
    ];
    let dest = dist.join(format!("Light-QwenCloud-v{version}-Windows-x64.zip"));
    let mut pending = tempfile::NamedTempFile::new_in(dist)?;
    {
        let mut writer = ZipWriter::new(pending.as_file_mut());
        for (path, src) in &files {
            writer.start_file(format!("{name}/{path}"), SimpleFileOptions::default())?;
            io::copy(&mut File::open(root.join(src))?, &mut writer)?;
        }
        writer.finish()?;
    }
    pending.as_file().sync_all()?;
    {
        use std::io::Read;
        let mut read = zip::ZipArchive::new(File::open(pending.path())?)?;
        ensure!(read.len() == files.len(), "Unexpected files in desktop ZIP");
        for (path, src) in &files {
            let mut bytes = vec![];
            read.by_name(&format!("{name}/{path}"))?
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes == fs::read(root.join(src))?,
                "Re-read failed for {path}"
            );
        }
    }
    pending.persist(&dest)?;
    println!(
        "Desktop smoke and ZIP verification passed: {}",
        dest.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_version_follows_the_root_manifest() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let version = desktop_version(&root)?;
        assert!(
            fs::read_to_string(root.join("Cargo.toml"))?
                .lines()
                .any(|line| line == format!("version = \"{version}\""))
        );
        Ok(())
    }
    #[test]
    fn archive_has_only_explicit_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("out.zip");
        fs::write(temp.path().join("package.json"), "{}")?;
        fs::write(temp.path().join("ignore.local"), "local")?;
        zip_package(temp.path(), &["package.json"], &file)?;
        check::archive(temp.path(), &["package.json"], &file)?;
        let mut input = zip::ZipArchive::new(File::open(file)?)?;
        assert_eq!(input.len(), 1);
        assert_eq!(
            input.by_index(0)?.name(),
            "dsh-light-qwen-cloud/package.json"
        );
        Ok(())
    }

    #[test]
    #[ignore = "Build the debug qwen-panel first"]
    fn debug_helper_exchanges_messages() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug")
            .join(format!("qwen-panel{}", env::consts::EXE_SUFFIX));
        check::helper(&path)
    }
}
