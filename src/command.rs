//! Reviewed and YOLO commands execute with the current user's privileges.
//! No credential is copied into the environment. A process group/job owns
//! descendants and is dropped on timeout, cancellation or normal completion.
use crate::access::redact;
use anyhow::{Context, Result};
use std::{
    collections::VecDeque,
    path::Path,
    process::{ExitStatus, Stdio},
    sync::Mutex,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time::Instant,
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

const HEAD_MAX: usize = 12_000;
const TAIL_MAX: usize = 24_000;
/// Characters of combined output returned for one command. Stays below the
/// tool result limit so that nothing is cut from the end a second time.
const REPORT_MAX: usize = 22_000;
/// How long to keep reading after the command itself has ended.
const LINGER: Duration = Duration::from_secs(2);

/// The start and the end of one output stream. Shared with the reader, so
/// whatever arrived before a timeout is still available afterwards.
#[derive(Default)]
struct Capture {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    dropped: usize,
}
impl Capture {
    fn push(&mut self, mut bytes: &[u8]) {
        if self.head.len() < HEAD_MAX {
            let take = bytes.len().min(HEAD_MAX - self.head.len());
            self.head.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
        }
        self.tail.extend(bytes);
        let extra = self.tail.len().saturating_sub(TAIL_MAX);
        self.tail.drain(..extra);
        self.dropped += extra;
    }
    fn text(&self) -> String {
        let mut head = self.head.clone();
        let tail: Vec<u8> = self.tail.iter().copied().collect();
        if self.dropped == 0 {
            head.extend(tail);
            return String::from_utf8_lossy(&head).into_owned();
        }
        // Cut at line breaks. Half a line could hold half a credential,
        // which the redaction patterns would no longer recognize.
        let head_end = head.iter().rposition(|&b| b == b'\n').unwrap_or(head.len());
        let tail_start = tail.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
        let tail_start = if tail_start < tail.len() {
            tail_start
        } else {
            0
        };
        let dropped = self.dropped + (head.len() - head_end) + tail_start;
        format!(
            "{}\n… [中间省略 {dropped} 字节，已保留首尾输出] …\n{}",
            String::from_utf8_lossy(&head[..head_end]),
            String::from_utf8_lossy(&tail[tail_start..])
        )
    }
}

async fn drain(mut stream: impl AsyncRead + Unpin, out: &Mutex<Capture>) -> std::io::Result<()> {
    let mut buf = [0u8; 8192];
    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        out.lock().unwrap().push(&buf[..n]);
    }
}

/// Shorten the middle and keep both ends. Compilers and test runners print
/// their verdict last, so the end gets the larger share.
pub(crate) fn clip(text: &str, max: usize) -> String {
    let total = text.chars().count();
    if total <= max {
        return text.to_owned();
    }
    let at = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    let head = &text[..at(max / 3)];
    let tail = &text[at(total - (max - max / 3))..];
    let head = head.rfind('\n').map_or(head, |i| &head[..i]);
    let tail = match tail.find('\n') {
        Some(i) if i + 1 < tail.len() => &tail[i + 1..],
        _ => tail,
    };
    let omitted = total - head.chars().count() - tail.chars().count();
    format!("{head}\n… [中间省略 {omitted} 个字符] …\n{tail}")
}

pub(crate) struct Finished {
    /// None when the time limit stopped the command.
    pub status: Option<ExitStatus>,
    pub stdout: String,
    pub stderr: String,
    /// A background child still held the output when the command ended.
    lingering: bool,
}
impl Finished {
    pub fn success(&self) -> bool {
        self.status.is_some_and(|s| s.success())
    }
}

/// Text for the model, and a short remark for the operation title when the
/// command did not succeed.
pub(crate) struct Report {
    pub text: String,
    pub remark: Option<String>,
}

fn report(run: Finished, timeout_secs: u32) -> Report {
    let (first, remark) = match run.status {
        None => (
            format!("命令超过 {timeout_secs} 秒，已停止。以下是停止前的输出，结果可能不完整。"),
            Some("已超时".to_owned()),
        ),
        Some(s) => match s.code() {
            Some(0) => ("退出码 0".to_owned(), None),
            Some(n) => (format!("退出码 {n}"), Some(format!("退出码 {n}"))),
            None => (format!("命令被系统终止：{s}"), Some("被终止".to_owned())),
        },
    };
    let out = redact(run.stdout.trim_end());
    let err = redact(run.stderr.trim_end());
    let (o, e) = (out.chars().count(), err.chars().count());
    let half = REPORT_MAX / 2;
    let out = clip(&out, half.max(REPORT_MAX.saturating_sub(e)));
    let err = clip(&err, half.max(REPORT_MAX.saturating_sub(o)));
    let mut text = first;
    if !out.is_empty() {
        text.push('\n');
        text.push_str(&out);
    }
    if !err.is_empty() {
        text.push_str("\n[stderr]\n");
        text.push_str(&err);
    }
    if out.is_empty() && err.is_empty() {
        text.push_str("\n（没有输出）");
    }
    if run.lingering {
        text.push_str("\n[命令启动的后台进程已随本次命令结束]");
    }
    Report { text, remark }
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

/// The command travels in an environment variable. Written after this text
/// on the command line, a syntax error would stop PowerShell before it
/// switches to UTF-8, and files written with `>` would be UTF-16.
///
/// The two core modules are loaded by path. Otherwise the first `Test-Path`
/// makes PowerShell read the exports of every installed module, which takes
/// many seconds next to something like the AWS module. It saves the result
/// only after the process has run for a while, so each command would pay.
#[cfg(windows)]
const PS_COMMAND: &str = "LIGHT_COMMAND";
#[cfg(windows)]
const PS_START: &str = "[Console]::OutputEncoding=$OutputEncoding=[Text.UTF8Encoding]::new($false);\
$ProgressPreference='SilentlyContinue';\
foreach($m in 'Management','Utility'){Import-Module \"$PSHOME\\Modules\\Microsoft.PowerShell.$m\"};\
foreach($c in 'Out-File','Set-Content','Add-Content'){$PSDefaultParameterValues[\"${c}:Encoding\"]='utf8'};\
try{$c=[ScriptBlock]::Create($env:LIGHT_COMMAND)}catch{[Console]::Error.WriteLine($_.Exception.InnerException.Message);exit 1};\
$env:LIGHT_COMMAND=$null;";
/// Windows PowerShell reports 1 for every failed native program. Return the
/// program's own code. Redirected stderr text alone is not a failure.
#[cfg(windows)]
const PS_EXIT: &str = "if($?){exit 0};if($LASTEXITCODE){exit $LASTEXITCODE};if($null -ne $LASTEXITCODE -and $Error.Count -and \"$($Error[0].FullyQualifiedErrorId)\" -like 'NativeCommandError*'){exit 0};exit 1";

pub(crate) async fn run_shell(root: &Path, command: &str, timeout_secs: u32) -> Result<Report> {
    let timeout_secs = timeout_secs.clamp(30, 600);
    let run = spawn(
        root,
        shell(command)?,
        Duration::from_secs(timeout_secs as u64),
    )
    .await?;
    Ok(report(run, timeout_secs))
}

/// npm, pnpm and similar tools install both `name.ps1` and `name.cmd`.
/// PowerShell picks the script, which the default execution policy blocks.
/// Point such names at the .cmd file instead of changing the policy.
#[cfg(windows)]
fn shim_aliases(path: &std::ffi::OsStr) -> String {
    let system = std::env::var_os("SystemRoot").map(std::path::PathBuf::from);
    let mut seen = std::collections::HashSet::new();
    let mut out = String::new();
    for dir in std::env::split_paths(path)
        .filter(|d| d.is_absolute() && !system.as_ref().is_some_and(|s| d.starts_with(s)))
    {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for name in entries
            .take(4000)
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
        {
            let Some(stem) = name.strip_suffix(".ps1") else {
                continue;
            };
            let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
            if out.len() < 4000
                && stem.chars().all(plain)
                && dir.join(format!("{stem}.cmd")).is_file()
                && seen.insert(stem.to_lowercase())
            {
                out.push_str(if out.is_empty() { "'" } else { ",'" });
                out.push_str(stem);
                out.push('\'');
            }
        }
    }
    if out.is_empty() {
        return out;
    }
    // Names that PowerShell already uses for something else stay as they are.
    format!("foreach($n in {out}){{if(!(Test-Path Alias:$n)){{Set-Alias $n \"$n.cmd\"}}}};")
}

fn shell(command: &str) -> Result<Command> {
    #[cfg(windows)]
    {
        let sys = std::env::var_os("SystemRoot").context("Windows 系统路径不可用。")?;
        let mut p =
            Command::new(Path::new(&sys).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
        let shims = shim_aliases(&std::env::var_os("PATH").unwrap_or_default());
        inherit_env(&mut p)?;
        p.env(PS_COMMAND, format!("{command}\n{PS_EXIT}"));
        p.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-OutputFormat",
            "Text",
            "-Command",
            &format!("{PS_START}{shims}. $c"),
        ]);
        Ok(p)
    }
    #[cfg(unix)]
    {
        let mut p = Command::new("/bin/sh");
        inherit_env(&mut p)?;
        p.args(["-c", command]);
        Ok(p)
    }
}

/// Run one program directly, without a shell.
pub(crate) async fn run_program(
    root: &Path,
    program: &str,
    args: &[String],
    env: &[(&str, &str)],
    limit: Duration,
) -> Result<Finished> {
    let mut p = Command::new(program);
    p.args(args);
    inherit_env(&mut p)?;
    for (k, v) in env {
        p.env(k, v);
    }
    spawn(root, p, limit).await
}

/// Only these variables reach a command. Anything that looks like a token,
/// proxy login or cloud profile stays in this process.
const ENV_NAMES: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "TMPDIR",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "USERNAME",
    "HOMEDRIVE",
    "HOMEPATH",
    "PUBLIC",
    "ALLUSERSPROFILE",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "COMMONPROGRAMFILES",
    "COMMONPROGRAMFILES(X86)",
    "COMMONPROGRAMW6432",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "JAVA_HOME",
    "GOPATH",
    "GOROOT",
    "VIRTUAL_ENV",
    "CONDA_PREFIX",
    "DOTNET_ROOT",
    "ANDROID_HOME",
    "NVM_HOME",
    "NVM_SYMLINK",
    "NVM_DIR",
    "PNPM_HOME",
    "VCPKG_ROOT",
];

/// Needed behind a proxy by git, npm, pip and cargo. An address that
/// contains a login is not passed on.
const PROXY_NAMES: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

fn inherit_env(process: &mut Command) -> Result<()> {
    process.env_clear();
    for name in ENV_NAMES {
        if let Some(v) = std::env::var_os(name) {
            process.env(name, v);
        }
    }
    for name in PROXY_NAMES {
        if let Ok(v) = std::env::var(name)
            && !v.contains('@')
        {
            process.env(name, v);
        }
    }
    // Python otherwise writes in the system code page, which is not UTF-8 on
    // Chinese Windows, and fails on characters outside it.
    process.env("PYTHONUTF8", "1");
    process.env("PYTHONIOENCODING", "utf-8");
    #[cfg(target_os = "macos")]
    process.env(
        "PATH",
        mac_path(
            &std::env::var_os("PATH").unwrap_or_default(),
            std::env::var_os("HOME").as_deref().map(Path::new),
        )?,
    );
    Ok(())
}

async fn spawn(root: &Path, mut process: Command, limit: Duration) -> Result<Finished> {
    #[cfg(windows)]
    process.creation_flags(0x08000000);
    #[cfg(unix)]
    process.process_group(0);
    let deadline = Instant::now() + limit;
    let mut child = process
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("无法启动本机命令。")?;
    #[cfg(windows)]
    let group = windows_job::Job::new(&child).context("无法建立命令进程组，已停止。")?;
    #[cfg(unix)]
    let group = Group(child.id().context("无法读取进程号。")? as i32);
    let stdout = child.stdout.take().context("标准输出不可用")?;
    let stderr = child.stderr.take().context("错误输出不可用")?;
    let (out, err) = (
        Mutex::new(Capture::default()),
        Mutex::new(Capture::default()),
    );
    let mut lingering = false;
    let status = {
        let readers = async { tokio::try_join!(drain(stdout, &out), drain(stderr, &err)) };
        tokio::pin!(readers);
        let mut closed = false;
        let status = loop {
            tokio::select! {
                status = child.wait() => break Some(status?),
                read = &mut readers, if !closed => {
                    read?;
                    closed = true;
                }
                _ = tokio::time::sleep_until(deadline) => break None,
            }
        };
        if !closed {
            // A server or watcher left in the background keeps the pipes open.
            // Do not wait for it until the time limit.
            let wait = LINGER.min(deadline.saturating_duration_since(Instant::now()));
            lingering = status.is_some() && tokio::time::timeout(wait, &mut readers).await.is_err();
            if status.is_none() || lingering {
                drop(group);
                let _ = tokio::time::timeout(Duration::from_millis(500), &mut readers).await;
            }
        }
        status
    };
    Ok(Finished {
        status,
        stdout: out.into_inner().unwrap().text(),
        stderr: err.into_inner().unwrap().text(),
        lingering,
    })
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
    async fn large_output_keeps_its_head_and_its_verdict() -> Result<()> {
        let mut raw = Vec::with_capacity(50_000);
        raw.extend_from_slice(b"HEAD_MARKER_START\n");
        raw.extend(std::iter::repeat_n(b'x', 49_000));
        raw.extend_from_slice(b"\nTAIL_MARKER_ERROR");
        let out = Mutex::new(Capture::default());
        drain(std::io::Cursor::new(raw), &out).await?;
        let text = out.into_inner().unwrap().text();
        assert!(text.starts_with("HEAD_MARKER_START\n"));
        assert!(text.ends_with("\nTAIL_MARKER_ERROR"));
        assert!(text.contains("中间省略"));
        Ok(())
    }
    #[test]
    fn report_never_drops_the_end_or_stderr() {
        let run = |stdout: String, stderr: String| {
            let text = report(
                Finished {
                    status: None,
                    stdout,
                    stderr,
                    lingering: false,
                },
                30,
            )
            .text;
            assert!(text.chars().count() < crate::actions::MAX_TOOL_RESULT);
            text
        };
        let long = (0..4000)
            .map(|i| format!("第 {i} 行\n"))
            .collect::<String>();
        let text = run(
            format!("{long}test result: FAILED"),
            "error: 测试失败".into(),
        );
        assert!(text.contains("第 0 行") && text.contains("test result: FAILED"));
        assert!(text.ends_with("[stderr]\nerror: 测试失败"));
        let text = run(format!("{long}OUT_END"), format!("{long}ERR_END"));
        assert!(text.contains("OUT_END") && text.ends_with("ERR_END"));
        let text = run("ok".into(), format!("{long}ERR_END"));
        assert!(text.contains("\nok\n") && text.ends_with("ERR_END"));
        let text = run("a sk-sp-synthetic-output b".into(), String::new());
        assert!(!text.contains("synthetic"));
    }
    /// Exercise job setup and both pipes independently of PowerShell startup.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_job_collects_both_pipes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = std::env::var_os("SystemRoot").context("no system directory")?;
        let mut cmd = Command::new(Path::new(&root).join(r"System32\cmd.exe"));
        cmd.args(["/D", "/C"])
            .raw_arg("echo test-stdout & echo test-stderr 1>&2");
        inherit_env(&mut cmd)?;
        let out = spawn(dir.path(), cmd, Duration::from_secs(30)).await?;
        assert!(out.success());
        assert!(out.stdout.contains("test-stdout") && out.stderr.contains("test-stderr"));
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
        let v = run_shell(d.path(), cmd, 120).await?;
        assert!(v.remark.is_none() && v.text.starts_with("退出码 0\n"));
        assert!(v.text.contains("test_中") && v.text.contains("example"));
        Ok(())
    }

    #[tokio::test]
    async fn native_exit_codes_reach_the_report() -> Result<()> {
        let d = tempfile::tempdir()?;
        let cases: &[(&str, i32)] = if cfg!(windows) {
            &[
                ("cmd /c exit 7", 7),
                ("cmd /c exit 7 # trailing comment", 7),
                ("cmd /c exit 3; Write-Output ok", 0),
                ("Get-Item .\\missing-file", 1),
                ("cmd /c 'echo notice 1>&2' 2>&1", 0),
                ("exit 5", 5),
                ("throw 'broken'", 1),
                ("cmd /c exit 7 | Select-Object -First 1", 7),
            ]
        } else {
            &[
                ("exit 7", 7),
                ("false; echo ok", 0),
                ("cat missing-file", 1),
            ]
        };
        for (cmd, code) in cases {
            let v = run_shell(d.path(), cmd, 60).await?;
            assert!(
                v.text.starts_with(&format!("退出码 {code}\n")),
                "{cmd} returned {}",
                v.text
            );
            assert_eq!(v.remark.is_none(), *code == 0);
            assert!(!v.text.contains("CLIXML"));
        }
        Ok(())
    }

    /// Text must survive in both directions, also in syntax errors.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_text_is_utf8_everywhere() -> Result<()> {
        let d = tempfile::tempdir()?;
        let v = run_shell(d.path(), "Write-Output 一 && Write-Output 二", 60).await?;
        assert!(v.text.starts_with("退出码 1\n"), "{}", v.text);
        assert!(
            v.text.contains("&&") && !v.text.contains('\u{fffd}'),
            "{}",
            v.text
        );
        let v = run_shell(
            d.path(),
            "'中文' | findstr .; '内容' > a.txt; Set-Content b.txt '内容'; \"[$env:LIGHT_COMMAND]\"",
            60,
        )
        .await?;
        assert!(
            v.text.contains("中文") && v.text.contains("[]"),
            "{}",
            v.text
        );
        // Both core modules are there before the command asks for one of them.
        let v = run_shell(d.path(), "(Get-Module).Name", 60).await?;
        for name in ["Management", "Utility"] {
            assert!(
                v.text.contains(&format!("Microsoft.PowerShell.{name}")),
                "{}",
                v.text
            );
        }
        for name in ["a.txt", "b.txt"] {
            let text = std::fs::read_to_string(d.path().join(name))?;
            assert_eq!(text.trim_start_matches('\u{feff}').trim(), "内容");
        }
        Ok(())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn blocked_script_shims_use_their_cmd_twin() -> Result<()> {
        let d = tempfile::tempdir()?;
        for name in [
            "demo-tool.ps1",
            "demo-tool.cmd",
            "only.ps1",
            "bad'name.ps1",
            "bad'name.cmd",
        ] {
            std::fs::write(d.path().join(name), "@echo from-cmd %*")?;
        }
        let aliases = shim_aliases(d.path().as_os_str());
        assert!(
            aliases.starts_with("foreach($n in 'demo-tool'){"),
            "{aliases}"
        );
        let mut p = shell("demo-tool 参数")?;
        p.env("PATH", d.path());
        let args: Vec<_> = p
            .as_std()
            .get_args()
            .map(|a| {
                a.to_string_lossy()
                    .replacen(". $c", &format!("{aliases}. $c"), 1)
            })
            .collect();
        let mut q = Command::new(p.as_std().get_program());
        q.args(args);
        for (k, v) in p.as_std().get_envs() {
            q.env(k, v.unwrap_or_default());
        }
        let out = spawn(d.path(), q, Duration::from_secs(40)).await?;
        assert!(
            out.stdout.contains("from-cmd") && out.stderr.is_empty(),
            "{} {}",
            out.stdout,
            out.stderr
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_timeout_keeps_partial_output_and_ends_the_process_tree() -> Result<()> {
        let d = tempfile::tempdir()?;
        let cmd = if cfg!(windows) {
            "Write-Output 'BEFORE_TIMEOUT'; cmd /c 'ping -n 61 127.0.0.1 >nul & echo late>late.txt'"
        } else {
            "echo BEFORE_TIMEOUT; (sleep 60; echo late > late.txt)"
        };
        // On a busy machine PowerShell may need the first limit just to start.
        let mut limits = [5, 30].into_iter();
        let run = loop {
            let limit = Duration::from_secs(limits.next().unwrap());
            let start = std::time::Instant::now();
            let run = spawn(d.path(), shell(cmd)?, limit).await?;
            // Left alone, the command would run for a minute.
            assert!(run.status.is_none() && start.elapsed() < limit + Duration::from_secs(20));
            if !run.stdout.is_empty() {
                break run;
            }
        };
        let v = report(run, 8);
        assert!(v.text.contains("BEFORE_TIMEOUT") && v.text.contains("已停止"));
        assert_eq!(v.remark.as_deref(), Some("已超时"));
        assert!(!d.path().join("late.txt").exists());
        Ok(())
    }

    /// A dev server left behind must not hold the turn until the time limit.
    #[tokio::test]
    async fn background_children_do_not_stall_a_finished_command() -> Result<()> {
        let d = tempfile::tempdir()?;
        let cmd = if cfg!(windows) {
            "Write-Output 'STARTED'; Start-Process -NoNewWindow ping -ArgumentList '-n','40','127.0.0.1'"
        } else {
            "echo STARTED; sleep 40 &"
        };
        let start = std::time::Instant::now();
        let run = spawn(d.path(), shell(cmd)?, Duration::from_secs(35)).await?;
        assert!(start.elapsed() < Duration::from_secs(20));
        assert!(run.success() && run.stdout.contains("STARTED"));
        Ok(())
    }
}
