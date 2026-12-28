//! Universal app and helper, built with the installed macOS command-line tools.
//! Ad-hoc signing checks integrity locally. It is not Developer ID notarization.
use crate::run;
use anyhow::{Context, Result, ensure};
use std::{
    env,
    fs::{self, File},
    io::BufWriter,
    os::unix::fs::symlink,
    path::Path,
    process::Command,
};
#[path = "../../../src/mark.rs"]
mod mark;

const MIN_OS: &str = "13.0";
const ARCHES: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];

fn universal(root: &Path, bin: &str, output: &Path) -> Result<()> {
    let mut lipo = Command::new("/usr/bin/lipo");
    lipo.arg("-create");
    for target in ARCHES {
        lipo.arg(root.join("target").join(target).join("release").join(bin));
    }
    run(lipo.arg("-output").arg(output))?;
    let info = Command::new("/usr/bin/lipo")
        .arg("-archs")
        .arg(output)
        .output()?;
    let archs = std::str::from_utf8(&info.stdout)?
        .split_whitespace()
        .collect::<Vec<_>>();
    ensure!(
        info.status.success()
            && archs.len() == 2
            && archs.contains(&"arm64")
            && archs.contains(&"x86_64"),
        "Expected arm64 + x86_64, got {archs:?}"
    );
    Ok(())
}

fn sign(path: &Path, id: &str) -> Result<()> {
    run(Command::new("/usr/bin/codesign")
        .args([
            "--force",
            "--sign",
            "-",
            "--timestamp=none",
            "--identifier",
            id,
        ])
        .arg(path))?;
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "--all-architectures"])
        .arg(path))
}

pub fn helper(root: &Path, output: &Path) -> Result<()> {
    universal(root, "qwen-panel", output)?;
    sign(output, "com.JiashengFu.LightQwenCloud.panel")
}

// Reuse the project mark at every icon size with space for the Dock inset.
fn icon(dir: &Path, resources: &Path) -> Result<()> {
    let set = dir.join("AppIcon.iconset");
    fs::create_dir(&set)?;
    for pt in [16u32, 32, 128, 256, 512] {
        for scale in [1, 2] {
            let size = pt * scale;
            let pad = (size * 9 + 50) / 100;
            let side = size - pad * 2;
            let pixels = mark::rgba(side);
            let mut canvas = vec![0; (size * size * 4) as usize];
            for (y, row) in pixels.chunks_exact(4 * side as usize).enumerate() {
                let offset = 4 * ((y + pad as usize) * size as usize + pad as usize);
                canvas[offset..offset + row.len()].copy_from_slice(row);
            }
            let suffix = if scale == 2 { "@2x" } else { "" };
            let out = File::create(set.join(format!("icon_{pt}x{pt}{suffix}.png")))?;
            let mut enc = png::Encoder::new(BufWriter::new(out), size, size);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut png = enc.write_header()?;
            png.write_image_data(&canvas)?;
            png.finish()?;
        }
    }
    run(Command::new("/usr/bin/iconutil")
        .args(["-c", "icns", "-o"])
        .arg(resources.join("AppIcon.icns"))
        .arg(set))
}

pub fn desktop(root: &Path, dist: &Path, version: &str, with_panel: bool) -> Result<()> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(cargo);
    build
        .current_dir(root)
        .env("MACOSX_DEPLOYMENT_TARGET", MIN_OS)
        .args(["build", "--release", "--locked", "--target-dir"])
        .arg(root.join("target"));
    if with_panel {
        build.arg("--bins");
    } else {
        build.args(["--bin", "light-qwen-cloud"]);
    }
    for target in ARCHES {
        build.args(["--target", target]);
    }
    run(&mut build).context("Install aarch64-apple-darwin and x86_64-apple-darwin via rustup")?;

    let temp = tempfile::tempdir_in(dist)?;
    let stage = temp.path().join("install");
    let app = stage.join("Light QwenCloud.app");
    let contents = app.join("Contents");
    let resources = contents.join("Resources");
    fs::create_dir_all(contents.join("MacOS"))?;
    fs::create_dir(&resources)?;
    let exe = contents.join("MacOS/Light QwenCloud");
    universal(root, "light-qwen-cloud", &exe)?;
    icon(temp.path(), &resources)?;
    let plist = contents.join("Info.plist");
    fs::write(
        &plist,
        include_str!("../macos/Info.plist")
            .replace("@VERSION@", version)
            .replace("@MIN_OS@", MIN_OS),
    )?;
    run(Command::new("/usr/bin/plutil").arg("-lint").arg(&plist))?;
    for name in ["LICENSE", "THIRD_PARTY_NOTICES.txt"] {
        fs::copy(root.join(name), resources.join(name))?;
    }
    sign(&app, "com.JiashengFu.LightQwenCloud")?;
    let smoke = Command::new(&exe)
        .arg("--smoke-test")
        .env_remove("QWENCLOUD_TOKEN_PLAN_API_KEY")
        .output()?;
    ensure!(
        smoke.status.success()
            && String::from_utf8_lossy(&smoke.stdout)
                .lines()
                .any(|line| line == "LIGHT_QWENCLOUD_READY"),
        "Packaged window failed: {}",
        String::from_utf8_lossy(&smoke.stderr)
    );
    symlink("/Applications", stage.join("Applications"))?;
    fs::copy(
        root.join("docs/quickstart-macos.txt"),
        stage.join("安装与使用.txt"),
    )?;
    let name = format!("Light-QwenCloud-v{version}-macOS-universal.dmg");
    let dmg = temp.path().join(&name);
    run(Command::new("/usr/bin/hdiutil")
        .args([
            "create",
            "-quiet",
            "-fs",
            "HFS+",
            "-format",
            "UDZO",
            "-volname",
            "Light QwenCloud",
            "-srcfolder",
        ])
        .arg(&stage)
        .arg(&dmg))?;
    run(Command::new("/usr/bin/hdiutil")
        .args(["verify", "-quiet"])
        .arg(&dmg))?;
    let final_image = dist.join(name);
    fs::rename(dmg, &final_image)?;
    println!(
        "Universal app, signature, window and disk image verified: {}",
        final_image.display()
    );
    Ok(())
}
