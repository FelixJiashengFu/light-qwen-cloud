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
    const HEAD_MAX: usize = 12_000;
    const TAIL_MAX: usize = 24_000;
    let mut head = Vec::new();
    let mut tail = std::collections::VecDeque::new();
    let mut dropped = 0usize;
    let mut buf = [0u8; 8192];
    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        let mut slice = &buf[..n];
        if head.len() < HEAD_MAX {
            let take = slice.len().min(HEAD_MAX - head.len());
            head.extend_from_slice(&slice[..take]);
            slice = &slice[take..];
        }
        if !slice.is_empty() {
            for &b in slice {
                if tail.len() == TAIL_MAX {
                    tail.pop_front();
                    dropped += 1;
                }
                tail.push_back(b);
            }
        }
    }
    if dropped == 0 {
        head.extend(tail);
        return Ok(String::from_utf8_lossy(&head).into_owned());
    }
    let tail_bytes: Vec<u8> = tail.into_iter().collect();
    Ok(format!(
        "{}\n… [中间省略 {} 字节，已保留首尾输出] …\n{}",
        String::from_utf8_lossy(&head),
        dropped,
        String::from_utf8_lossy(&tail_bytes)
    ))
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
        "/opt/homebrew/sbin",
        "/usr/local/bin",
    ]
    .into_iter()
    .map(PathBuf::from)
    .chain(home.filter(|h| h.is_absolute()).into_iter().flat_map(|h| {
        [
            h.join(".cargo/bin"),
            h.join(".local/bin"),
            h.join(".deno/bin"),
        ]
    })) {
        if !paths.contains(&dir) && !dir.as_os_str().as_encoded_bytes().contains(&b':') {
            paths.push(dir);
        }
    }
    Ok(std::env::join_paths(paths)?)
}

pub async fn run_with_timeout(root: &Path, command: &str, timeout_secs: u32) -> Result<String> {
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
    collect(root, process, timeout_secs.clamp(30, 600)).await
}

pub(crate) async fn run_program(
    root: &Path,
    program: &str,
    args: &[&str],
    timeout_secs: u32,
) -> Result<String> {
    let mut p = Command::new(program);
    #[cfg(windows)]
    p.creation_flags(0x08000000);
    #[cfg(unix)]
    p.process_group(0);
    p.args(args);
    collect(root, p, timeout_secs.clamp(1, 60)).await
}

async fn collect(root: &Path, mut process: Command, timeout_secs: u32) -> Result<String> {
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
    let (status, out, err) =
        tokio::time::timeout(Duration::from_secs(timeout_secs as u64), async {
            tokio::try_join!(child.wait(), drain(stdout), drain(stderr))
        })
        .await
        .with_context(|| format!("命令超过 {timeout_secs} 秒，已停止。"))??;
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
            "/opt/homebrew/sbin",
            "/usr/local/bin",
            "/Users/Demo/.cargo/bin",
            "/Users/Demo/.deno/bin",
        ] {
            assert!(paths.contains(&dir.into()));
        }
        Ok(())
    }
    #[tokio::test]
    async fn drain_preserves_head_and_tail_on_large_output() -> Result<()> {
        let mut raw = Vec::with_capacity(50_000);
        raw.extend_from_slice(b"HEAD_MARKER_START\n");
        raw.extend(std::iter::repeat_n(b'x', 49_000));
        raw.extend_from_slice(b"\nTAIL_MARKER_ERROR");
        let text = drain(std::io::Cursor::new(raw)).await?;
        assert!(text.starts_with("HEAD_MARKER_START\n"));
        assert!(text.ends_with("\nTAIL_MARKER_ERROR"));
        assert!(text.contains("中间省略"));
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
        let out = collect(dir.path(), cmd, 30).await?;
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
        let v = run_with_timeout(d.path(), cmd, 120).await?;
        assert!(v.contains("test_中") && v.contains("example"));
        Ok(())
    }
}
