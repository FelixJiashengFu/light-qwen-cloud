//! Allowlist-based packager. Uses Cargo, wasm-bindgen and the platform's
//! packaging tools. No JavaScript package manager or frontend toolchain.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

mod archive;
mod cargo;
mod check;
#[cfg(target_os = "macos")]
mod macos;
mod pe;
mod version;
#[cfg(not(target_os = "macos"))]
mod windows;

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
    let mut build = cargo::command(&manifest);
    build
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

fn antigravity(root: &Path, dist: &Path, version: &str) -> Result<()> {
    antigravity_with_stage(root, dist, version, None)
}

fn antigravity_with_stage(
    root: &Path,
    dist: &Path,
    version: &str,
    prebuilt_stage: Option<&Path>,
) -> Result<()> {
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join(".antigravity-plugin/plugin.json"))?)?;
    ensure!(
        manifest["name"] == "light-qwen-cloud",
        "Unexpected Antigravity plugin id"
    );
    let temp = tempfile::tempdir_in(dist)?;
    let stage = temp.path().join("light-qwen-cloud-antigravity");
    fs::create_dir_all(&stage)?;

    // Windows has no /bin/sh, so its config starts the program directly.
    let (config, script, bin) = if cfg!(windows) {
        (
            "antigravity/mcp_config.windows.json",
            None,
            "bin/light-qwen-mcp.exe",
        )
    } else {
        (
            "mcp_config.json",
            Some("antigravity/launch.sh"),
            "bin/light-qwen-mcp",
        )
    };
    let mut mapping = vec![
        (".antigravity-plugin/plugin.json", "plugin.json"),
        (config, "mcp_config.json"),
        // The project's own README shows pictures that are not in the archive.
        ("docs/antigravity.md", "README.md"),
    ];
    mapping.extend(script.map(|file| (file, file)));
    mapping.extend(
        [
            "assets/logo.svg",
            "skills/light-qwen-cloud/SKILL.md",
            "LICENSE",
            "THIRD_PARTY_NOTICES.txt",
        ]
        .map(|file| (file, file)),
    );
    let mut files = Vec::new();
    for (src_rel, dest_rel) in mapping {
        let dest = stage.join(dest_rel);
        fs::create_dir_all(dest.parent().context("plugin folder")?)?;
        fs::copy(root.join(src_rel), &dest)
            .with_context(|| format!("Missing Antigravity plugin file {src_rel}"))?;
        files.push(dest_rel);
    }

    let bin_dest = stage.join(bin);
    fs::create_dir_all(bin_dest.parent().context("program folder")?)?;
    #[cfg(target_os = "macos")]
    if let Some(prebuilt) = prebuilt_stage {
        macos::sign_mcp_from(prebuilt, &bin_dest)?;
    } else {
        macos::mcp(root, &bin_dest)?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = prebuilt_stage;
        fs::copy(cargo::build(root, "light-qwen-mcp", true)?, &bin_dest)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for rel in script.into_iter().chain([bin]) {
            fs::set_permissions(stage.join(rel), fs::Permissions::from_mode(0o755))?;
        }
    }
    files.push(bin);

    check::mcp_server(&stage, version)?;

    let archive = dist.join(format!(
        "antigravity-light-qwen-cloud-v{version}-{}.zip",
        platform(cfg!(target_os = "macos"))
    ));
    archive::write(&stage, "light-qwen-cloud", &files, &archive)?;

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

/// The system and processor part of an archive name.
fn platform(universal: bool) -> String {
    let os = match env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    };
    let arch = match env::consts::ARCH {
        _ if universal => "universal",
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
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
                "--check-version",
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
            "Usage: cargo run --manifest-path harness/pack/Cargo.toml -- [--check-version | --client-only | --host-only | --debug-helper | --archive-only | --antigravity | --desktop | --antigravity --desktop | --macos]"
        ),
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    // A package never mixes versions, so this runs before every build too.
    let version = &version::check(root)?;
    if option == "--check-version" {
        println!("Version {version} is the same everywhere.");
        return Ok(());
    }
    let dist = root.join("dist");
    fs::create_dir_all(&dist)?;
    if option == "--antigravity-desktop" {
        #[cfg(target_os = "macos")]
        {
            let temp = tempfile::tempdir_in(&dist)?;
            macos::build_both(root, temp.path())?;
            antigravity_with_stage(root, &dist, version, Some(temp.path()))?;
            return macos::package_desktop_from(root, &dist, version, temp.path());
        }
        #[cfg(not(target_os = "macos"))]
        {
            antigravity(root, &dist, version)?;
            return windows::desktop(root, &dist, version);
        }
    }
    if option == "--antigravity" {
        return antigravity(root, &dist, version);
    }
    if option == "--macos" {
        #[cfg(target_os = "macos")]
        macos::desktop(root, &dist, version, true)?;
        #[cfg(not(target_os = "macos"))]
        bail!("Build universal archives on macOS.");
    }
    if option == "--desktop" {
        #[cfg(target_os = "macos")]
        return macos::desktop(root, &dist, version, false);
        #[cfg(not(target_os = "macos"))]
        return windows::desktop(root, &dist, version);
    }
    let package = root.join("harness/package");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(package.join("package.json"))?)?;
    ensure!(manifest["name"] == ID, "Unexpected package id");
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
    if option == "--macos" {
        #[cfg(target_os = "macos")]
        macos::helper(root, &folder.join(helper))?;
    } else {
        let built = cargo::build(root, "qwen-panel", option != "--debug-helper")?;
        fs::copy(built, folder.join(helper)).context(
            "Close any running Harness windows using this build before replacing the helper.",
        )?;
    }
    check::helper(&folder.join(helper))?;
    files.push(helper);
    let tag = if option == "--debug-helper" {
        "-debug"
    } else {
        ""
    };
    let archive = dist.join(format!(
        "{ID}-v{version}-{}{tag}.zip",
        platform(option == "--macos")
    ));
    archive::write(&folder, ID, &files, &archive)?;
    println!("Wrote {} ({} files).", archive.display(), files.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Build the debug qwen-panel first"]
    fn debug_helper_exchanges_messages() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug")
            .join(format!("qwen-panel{}", env::consts::EXE_SUFFIX));
        check::helper(&path)
    }
}
