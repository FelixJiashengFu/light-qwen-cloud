//! The portable Windows x64 archive.
use crate::{archive, cargo, check, version};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

/// Folder with a software OpenGL (Mesa's opengl32.dll and its companions) for
/// machines without a graphics driver. It serves the window test only.
const TEST_GL: &str = "LIGHT_QWEN_TEST_GL";

const DOCUMENTS: &[&str] = &[
    "LICENSE",
    "THIRD_PARTY_NOTICES.txt",
    "docs/user-guide.md",
    "docs/antigravity.md",
    "docs/images/welcome.png",
    "docs/images/usage.png",
    "docs/images/mac-welcome.png",
    "docs/images/effort.png",
    "docs/images/yolo.png",
    "docs/images/approval.png",
    "docs/images/templates.png",
    "harness/package/README.md",
];

pub fn desktop(root: &Path, dist: &Path, version: &str) -> Result<()> {
    ensure!(
        cfg!(all(windows, target_arch = "x86_64")),
        "This desktop archive is for Windows x64."
    );
    let built = cargo::build(root, "light-qwen-cloud", true)?;
    let temp = tempfile::tempdir_in(dist)?;
    let program = "Light QwenCloud.exe";
    fs::copy(&built, temp.path().join(program))?;
    smoke(
        &temp.path().join(program),
        env::var_os(TEST_GL).as_deref().map(Path::new),
    )?;
    fs::write(
        temp.path().join("ReadMe.txt"),
        version::quickstart(root, "docs/quickstart.txt", version)?,
    )?;
    for file in DOCUMENTS {
        let dest = temp.path().join(file);
        fs::create_dir_all(dest.parent().context("document folder")?)?;
        fs::copy(root.join(file), dest).with_context(|| format!("Missing {file}"))?;
    }
    let mut files = vec![program, "ReadMe.txt"];
    files.extend(DOCUMENTS);
    let dest = dist.join(format!("Light-QwenCloud-v{version}-Windows-x64.zip"));
    archive::write(temp.path(), "Light QwenCloud", &files, &dest)?;
    println!(
        "Desktop window and ZIP verified: {} ({} files).",
        dest.display(),
        files.len()
    );
    Ok(())
}

/// Opens the real window off screen. Servers without a graphics driver offer
/// OpenGL 1.1 only, which egui refuses. Just in that case the test runs again
/// with a software renderer, in a folder of its own that is never packed.
fn smoke(program: &Path, software_gl: Option<&Path>) -> Result<()> {
    let Err(report) = open_window(&mut Command::new(program)) else {
        return Ok(());
    };
    ensure!(lacks_opengl(&report), "The window test failed. {report}");
    let folder = software_gl.with_context(|| {
        format!("This machine has no OpenGL 2.0. Set {TEST_GL} to a folder with Mesa for Windows to run the window test. {report}")
    })?;
    println!("No OpenGL 2.0 here. Repeating the window test with {TEST_GL}.");
    let temp = tempfile::tempdir()?;
    let copy = temp.path().join("window-test.exe");
    fs::copy(program, &copy)?;
    for entry in fs::read_dir(folder).with_context(|| format!("Cannot read {TEST_GL}"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "dll") {
            fs::copy(&path, temp.path().join(path.file_name().unwrap()))?;
        }
    }
    ensure!(
        temp.path().join("opengl32.dll").is_file(),
        "{TEST_GL} has no opengl32.dll"
    );
    open_window(Command::new(copy).env("GALLIUM_DRIVER", "llvmpipe")).map_err(|report| {
        anyhow::anyhow!("The window test failed with the software renderer. {report}")
    })
}

/// The error is the program's own report.
fn open_window(program: &mut Command) -> std::result::Result<(), String> {
    let run = || -> Result<_> {
        let mut child = program
            .arg("--smoke-test")
            .env_remove("QWENCLOUD_TOKEN_PLAN_API_KEY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        check::wait(&mut child, Duration::from_secs(60), "The window test")?;
        Ok(child.wait_with_output()?)
    };
    let output = { run }().map_err(|error| format!("{error:#}"))?;
    let ready = String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line == "LIGHT_QWENCLOUD_READY");
    if output.status.success() && ready {
        return Ok(());
    }
    Err(format!(
        "{} {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

/// The messages eframe has for a missing or too old OpenGL.
fn lacks_opengl(report: &str) -> bool {
    ["requires opengl", "glutin"]
        .iter()
        .any(|reason| report.contains(reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_opengl_allows_the_software_renderer() {
        for report in [
            "exit code: 1 窗口启动失败。egui_glow: egui_glow requires opengl 2.0+. ",
            "exit code: 1 窗口启动失败。glutin error: the requested resource is missing",
            "exit code: 1 窗口启动失败。Found no glutin configs matching the template: {}",
        ] {
            assert!(lacks_opengl(report), "{report}");
        }
        for report in [
            "exit code: 1 窗口启动失败。app creation error: 本地应用目录不可用。",
            "exit code: 0xc0000135",
            "The window test did not end within 60 seconds",
        ] {
            assert!(!lacks_opengl(report), "{report}");
        }
    }

    /// Stands in for the app on a machine without a graphics driver.
    #[test]
    fn software_renderer_stays_out_of_the_package() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let name = "pack-test-window";
        cargo::sample(
            root,
            name,
            r#"fn main() {
                let program = std::env::current_exe().unwrap();
                let software = program.with_file_name("opengl32.dll").exists()
                    && std::env::var("GALLIUM_DRIVER").as_deref() == Ok("llvmpipe");
                if !software {
                    eprintln!("egui_glow requires opengl 2.0+.");
                    std::process::exit(1);
                }
                println!("LIGHT_QWENCLOUD_READY");
            }"#,
        )?;
        let program = cargo::build(root, name, false)?;
        let mesa = root.join("mesa");
        fs::create_dir(&mesa)?;

        let error = smoke(&program, None).unwrap_err().to_string();
        assert!(error.contains(TEST_GL), "{error}");
        let error = smoke(&program, Some(&mesa)).unwrap_err().to_string();
        assert!(error.contains("no opengl32.dll"), "{error}");

        fs::write(mesa.join("opengl32.dll"), "library")?;
        smoke(&program, Some(&mesa))?;
        assert!(!program.with_file_name("opengl32.dll").exists());

        // Any other failure is final, with or without the renderer.
        cargo::sample(root, name, "fn main() { std::process::exit(3) }")?;
        let program = cargo::build(root, name, false)?;
        let error = smoke(&program, Some(&mesa)).unwrap_err().to_string();
        assert!(error.starts_with("The window test failed."), "{error}");
        Ok(())
    }

    #[test]
    fn the_guide_finds_its_pages_and_pictures() -> Result<()> {
        let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
        for guide in ["user-guide.md", "antigravity.md"] {
            let text = fs::read_to_string(docs.join(guide))?;
            for link in text.split("](").skip(1) {
                let link = link.split([')', '#']).next().unwrap_or_default();
                if link.is_empty() || link.contains("://") {
                    continue;
                }
                let path = match link.strip_prefix("../") {
                    Some(path) => path.to_owned(),
                    None => format!("docs/{link}"),
                };
                assert!(
                    DOCUMENTS.contains(&path.as_str()),
                    "{guide} links to {path}, which the desktop archive lacks"
                );
            }
        }
        Ok(())
    }
}
