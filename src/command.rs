//! Reviewed and YOLO commands execute with the current user's privileges.
//! No credential is copied into the environment. A process group/job owns
//! descendants and is dropped on timeout, cancellation or normal completion.
use anyhow::{Context, Result};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

#[cfg(windows)]
mod windows_job {
    use anyhow::Result;
    use std::ptr::null;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::*,
    };
    pub struct Job(HANDLE);
    impl Job {
        pub fn new(child: &tokio::process::Child) -> Result<Self> {
            // SAFETY: the child handle is borrowed only for assignment. This
            // struct exclusively owns the job, even when a later call fails.
            unsafe {
                let h = CreateJobObjectW(null(), null());
                if h.is_null() {
                    return Err(std::io::Error::last_os_error().into());
                }
                let job = Self(h);
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let process = child
                    .raw_handle()
                    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
                if SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of_val(&info) as u32,
                ) == 0
                    || AssignProcessToJobObject(h, process) == 0
                {
                    return Err(std::io::Error::last_os_error().into());
                }
                Ok(job)
            }
        }
    }
    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
#[cfg(unix)]
struct Group(i32);
#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        if self.0 > 1 {
            // SAFETY: the process group is owned by this child.
            unsafe {
                libc::kill(-self.0, libc::SIGKILL);
            }
        }
    }
}

async fn drain(mut stream: impl AsyncRead + Unpin) -> std::io::Result<String> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    let mut cut = false;
    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        let take = n.min(36_000 - kept.len());
        kept.extend_from_slice(&buf[..take]);
        if take < n {
            cut = true
        }
    }
    let mut text = String::from_utf8_lossy(&kept).into_owned();
    if cut {
        text.push_str("\n… 输出已截断")
    }
    Ok(text)
}

// Finder-started apps often inherit only the system PATH. Append common
// install locations without sourcing login scripts or forwarding other env vars.
#[cfg(target_os = "macos")]
fn mac_path(path: &std::ffi::OsStr, home: Option<&Path>) -> Result<std::ffi::OsString> {
    use std::path::PathBuf;
    let mut paths: Vec<_> = std::env::split_paths(path)
        .filter(|p| p.is_absolute())
        .collect();
    for dir in [
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
        "/opt/homebrew/bin",
        "/usr/local/bin",
    ]
    .into_iter()
    .map(PathBuf::from)
    .chain(
        home.filter(|h| h.is_absolute())
            .into_iter()
            .flat_map(|h| [h.join(".cargo/bin"), h.join(".local/bin")]),
    ) {
        if !paths.contains(&dir) && !dir.as_os_str().as_encoded_bytes().contains(&b':') {
            paths.push(dir);
        }
    }
    Ok(std::env::join_paths(paths)?)
}

pub async fn run(root: &Path, command: &str) -> Result<String> {
    #[cfg(windows)]
    let process = {
        let sys = std::env::var_os("SystemRoot").context("Windows 系统路径不可用。")?;
        let mut p =
            Command::new(Path::new(&sys).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
        p.creation_flags(0x08000000);
        p.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false);\n{command}"
            ),
        ]);
        p
    };
    #[cfg(unix)]
    let process = {
        let mut p = Command::new("/bin/sh");
        p.process_group(0);
        p.args(["-c", command]);
        p
    };
    collect(root, process).await
}

async fn collect(root: &Path, mut process: Command) -> Result<String> {
    process.env_clear();
    for name in [
        "PATH",
        "HOME",
        "USERPROFILE",
        "USER",
        "USERNAME",
        "LANG",
        "LC_ALL",
        "TEMP",
        "TMP",
        "TMPDIR",
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PROGRAMDATA",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
        "OS",
        "CARGO_HOME",
        "RUSTUP_HOME",
    ] {
        if let Some(v) = std::env::var_os(name) {
            process.env(name, v);
        }
    }
    #[cfg(target_os = "macos")]
    process.env(
        "PATH",
        mac_path(
            &std::env::var_os("PATH").unwrap_or_default(),
            std::env::var_os("HOME").as_deref().map(Path::new),
        )?,
    );
    let mut child = process
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("无法启动本机命令。")?;
    #[cfg(windows)]
    let _job = windows_job::Job::new(&child).context("无法建立命令进程组，已停止。")?;
    #[cfg(unix)]
    let _group = Group(child.id().context("无法读取进程号。")? as i32);
    let stdout = child.stdout.take().context("标准输出不可用")?;
    let stderr = child.stderr.take().context("错误输出不可用")?;
    let (status, out, err) = tokio::time::timeout(Duration::from_secs(120), async {
        tokio::try_join!(child.wait(), drain(stdout), drain(stderr))
    })
    .await
    .context("命令超过 120 秒，已停止。")??;
    Ok(format!(
        "退出状态 {status}\n{out}{}",
        if err.is_empty() {
            String::new()
        } else {
            format!("\n[stderr]\n{err}")
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_gui_commands_keep_absolute_paths_and_find_developer_tools() -> Result<()> {
        let path = mac_path(
            "/custom/bin::.:/bin".as_ref(),
            Some(Path::new("/Users/Demo")),
        )?;
        let paths = std::env::split_paths(&path).collect::<Vec<_>>();
        assert_eq!(paths[0], Path::new("/custom/bin"));
        assert!(paths.iter().all(|p| p.is_absolute()));
        assert_eq!(
            paths
                .iter()
                .filter(|p| p.as_path() == Path::new("/bin"))
                .count(),
            1
        );
        for dir in [
            "/usr/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/Users/Demo/.cargo/bin",
        ] {
            assert!(paths.contains(&dir.into()));
        }
        Ok(())
    }
    /// Exercise job setup and both pipes independently of PowerShell startup.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_job_collects_both_pipes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = std::env::var_os("SystemRoot").context("no system directory")?;
        let mut cmd = Command::new(Path::new(&root).join(r"System32\cmd.exe"));
        cmd.creation_flags(0x08000000)
            .args(["/D", "/C"])
            .raw_arg("echo test-stdout & echo test-stderr 1>&2");
        let out = collect(dir.path(), cmd).await?;
        assert!(
            out.contains("test-stdout") && out.contains("[stderr]") && out.contains("test-stderr")
        );
        Ok(())
    }

    #[tokio::test]
    async fn command_outputs_are_collected() -> Result<()> {
        let d = tempfile::tempdir()?;
        let cmd = if cfg!(windows) {
            "Write-Output 'test_中'; [Console]::Error.WriteLine('example')"
        } else {
            "echo test_中; echo example >&2"
        };
        let v = run(d.path(), cmd).await?;
        assert!(v.contains("test_中") && v.contains("example"));
        Ok(())
    }
}
