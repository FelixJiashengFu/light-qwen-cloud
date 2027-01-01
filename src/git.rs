//! Read-only Git inspection, run directly without a shell.
//!
//! A copied folder can carry its own `.git/config`. Every setting there that
//! could start another program is overridden for each call, results are
//! limited to the chosen project folder, and the files that the file tools
//! refuse to open are left out of diffs as well.
use crate::{access::redact, actions::protected_pathspecs, command::run_program, model::short};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(15);
const SUMMARY_LIMIT: Duration = Duration::from_secs(5);
const FRESH: Duration = Duration::from_secs(4);

/// Fixed overrides. `/dev/null` is understood by Git on Windows too.
const SAFE_CONFIG: &[&str] = &[
    "core.fsmonitor=false",
    "core.hooksPath=/dev/null",
    "core.quotePath=false",
    "color.ui=false",
    "color.status=false",
    "status.relativePaths=true",
    "log.showSignature=false",
    "diff.noprefix=false",
];
const SAFE_ENV: &[(&str, &str)] = &[
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_PAGER", "cat"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Status,
    Diff,
    Log,
}
impl Kind {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "status" => Self::Status,
            "diff" => Self::Diff,
            "log" => Self::Log,
            _ => bail!("git_inspect 仅支持 status、diff 或 log。"),
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Diff => "diff",
            Self::Log => "log",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitSummary {
    pub branch: String,
    pub dirty: bool,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub changed_files: Vec<String>,
}

async fn git(root: &Path, args: &[String], limit: Duration) -> Result<String> {
    let run = run_program(root, "git", args, SAFE_ENV, limit)
        .await
        .context("未找到可用的 Git，请先安装并加入 PATH。")?;
    ensure!(
        run.status.is_some(),
        "Git 超过 {} 秒没有完成，已停止。",
        limit.as_secs()
    );
    if !run.success() {
        if run.stderr.contains("not a git repository") {
            bail!("当前项目不在 Git 仓库中。");
        }
        bail!("Git 返回错误：{}", short(run.stderr.trim(), 400));
    }
    Ok(run.stdout)
}

/// Options placed before the subcommand. Content filters named in the
/// repository's own settings are switched off; the user's global ones,
/// such as Git LFS, keep working.
async fn safe_options(root: &Path, limit: Duration) -> Result<Vec<String>> {
    let mut args = vec!["--no-pager".to_owned(), "--no-optional-locks".to_owned()];
    for item in SAFE_CONFIG {
        args.extend(["-c".to_owned(), (*item).to_owned()]);
    }
    let mut probe = args.clone();
    probe.extend(
        [
            "config",
            "--null",
            "--show-scope",
            "--name-only",
            "--get-regexp",
            r"^filter\..*\.(clean|smudge|process)$",
        ]
        .map(str::to_owned),
    );
    let run = run_program(root, "git", &probe, SAFE_ENV, limit)
        .await
        .context("未找到可用的 Git，请先安装并加入 PATH。")?;
    // Git exits with 1 when nothing matches.
    ensure!(
        run.status.is_some_and(|s| matches!(s.code(), Some(0 | 1))),
        "无法核对仓库的 Git 设置，已停止。{}",
        short(run.stderr.trim(), 300)
    );
    for driver in local_filters(&run.stdout)? {
        for setting in ["clean=", "smudge=", "process=", "required=false"] {
            args.extend(["-c".to_owned(), format!("filter.{driver}.{setting}")]);
        }
    }
    Ok(args)
}

fn local_filters(listing: &str) -> Result<Vec<String>> {
    let mut names = Vec::new();
    let mut fields = listing.split('\0');
    while let (Some(scope), Some(key)) = (fields.next(), fields.next()) {
        if !matches!(scope, "local" | "worktree") {
            continue;
        }
        let name = key
            .get("filter.".len()..)
            .and_then(|s| s.rsplit_once('.'))
            .map(|(name, _)| name.to_owned())
            .context("无法识别仓库的 Git 过滤设置。")?;
        ensure!(
            !name.contains(['=', '\n']),
            "仓库的 Git 过滤设置含有特殊字符，已停止。"
        );
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

/// The caller has already checked `path` for `..`, drive letters and
/// protected names. It may name a deleted file.
pub(crate) async fn inspect(
    root: &Path,
    kind: Kind,
    path: Option<&str>,
    staged: bool,
    limit: u32,
) -> Result<String> {
    let base = safe_options(root, LIMIT).await?;
    let mut args = base.clone();
    let mut scope = path.map(|p| format!(":(literal){}", p.replace('\\', "/")));
    match kind {
        Kind::Status => args.extend(
            [
                "status",
                "--short",
                "--branch",
                "--no-ahead-behind",
                "--ignore-submodules=dirty",
            ]
            .map(str::to_owned),
        ),
        Kind::Diff => {
            args.extend(
                [
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    "--relative",
                    "--ignore-submodules=dirty",
                    "--stat",
                    "--patch",
                ]
                .map(str::to_owned),
            );
            if staged {
                args.push("--cached".into());
            }
        }
        Kind::Log => {
            args.extend(
                ["log", "--no-show-signature", "--no-color", "--oneline"].map(str::to_owned),
            );
            args.push(format!("-n{}", limit.clamp(1, 30)));
            // `-- .` hides merge commits, so add it only inside a larger repository.
            if scope.is_none() {
                let mut ask = base;
                ask.extend(["rev-parse", "--show-prefix"].map(str::to_owned));
                if !git(root, &ask, LIMIT).await?.trim().is_empty() {
                    scope = Some(".".into());
                }
            }
        }
    }
    if kind == Kind::Log {
        if let Some(scope) = scope {
            args.extend(["--".to_owned(), scope]);
        }
    } else {
        args.extend(["--".to_owned(), scope.unwrap_or_else(|| ".".into())]);
        args.extend(protected_pathspecs());
    }
    let text = git(root, &args, LIMIT).await?;
    let text = text.trim_end();
    Ok(match kind {
        Kind::Status if text.lines().count() <= 1 => format!("{text}\n（工作区没有改动）"),
        Kind::Diff if text.is_empty() && staged => "（没有已暂存的改动）".into(),
        Kind::Diff if text.is_empty() => {
            "（没有未暂存的改动。已暂存的内容请用 staged=true，新文件请用 status 查看）".into()
        }
        _ => text.to_owned(),
    })
}

/// Run a short Git query from synchronous code, including inside a runtime.
fn wait<T: Send, F: Future<Output = Result<T>>>(task: impl FnOnce() -> F + Send) -> Result<T> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(task())
            })
            .join()
            .unwrap_or_else(|_| bail!("Git 查询意外中断。"))
    })
}

pub fn diff_text(root: &Path, path: Option<&str>, staged: bool) -> Result<String> {
    let path = path.filter(|s| !s.trim().is_empty() && *s != ".");
    if let Some(p) = path {
        crate::actions::check_name(p)?;
    }
    let text = wait(|| inspect(root, Kind::Diff, path, staged, 1))?;
    Ok(crate::command::clip(
        &redact(&text),
        crate::actions::MAX_TOOL_RESULT,
    ))
}

/// Blocks for up to a few seconds. Interfaces use [`Watch`] instead.
pub fn summary(root: &Path) -> Option<GitSummary> {
    // Most chat folders are not repositories. Skip starting a process.
    if !root.ancestors().any(|p| p.join(".git").exists()) {
        return None;
    }
    wait(|| async {
        let mut args = safe_options(root, SUMMARY_LIMIT).await?;
        args.extend(
            [
                "status",
                "--short",
                "--branch",
                "--no-ahead-behind",
                "--ignore-submodules=dirty",
                "--",
                ".",
            ]
            .map(str::to_owned),
        );
        Ok(parse_status(&git(root, &args, SUMMARY_LIMIT).await?))
    })
    .ok()
}

fn parse_status(output: &str) -> GitSummary {
    let mut branch = String::new();
    let (mut staged, mut unstaged, mut untracked) = (0usize, 0usize, 0usize);
    let mut changed_files = Vec::new();
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            let rest = rest.strip_prefix("No commits yet on ").unwrap_or(rest);
            branch = rest.split("...").next().unwrap_or(rest).trim().to_owned();
            if branch == "HEAD (no branch)" {
                branch = "游离 HEAD".into();
            }
            continue;
        }
        let (Some(&[x, y, b' ']), Some(path)) = (line.as_bytes().first_chunk::<3>(), line.get(3..))
        else {
            continue;
        };
        if x == b'?' && y == b'?' {
            untracked += 1;
        } else {
            staged += usize::from(x != b' ');
            unstaged += usize::from(y != b' ');
        }
        // `R  old -> new`: the new name is the one that can be opened.
        let path = match path.split_once(" -> ") {
            Some((_, new)) if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') => new,
            _ => path,
        };
        // Names with spaces arrive in quotes.
        let path = path
            .strip_prefix('"')
            .and_then(|p| p.strip_suffix('"'))
            .filter(|p| !p.contains('\\'))
            .unwrap_or(path);
        if !path.is_empty() && changed_files.len() < 80 {
            changed_files.push(path.to_owned());
        }
    }
    GitSummary {
        dirty: staged + unstaged + untracked > 0,
        branch,
        staged,
        unstaged,
        untracked,
        changed_files,
    }
}

#[derive(Default)]
struct Latest {
    root: PathBuf,
    value: Option<GitSummary>,
    checked: Option<Instant>,
    loading: bool,
    changes: u64,
}

/// The most recent summary of one project. Reading it never waits: a stale
/// value starts one background query and the next read sees its result.
#[derive(Clone, Default)]
pub struct Watch(Arc<Mutex<Latest>>);

impl Watch {
    pub fn read(&self, root: &Path) -> Option<GitSummary> {
        let mut now = self.0.lock().unwrap();
        if now.root != root {
            now.root = root.to_owned();
            now.value = None;
            now.checked = None;
        }
        if !now.loading && now.checked.is_none_or(|t| t.elapsed() > FRESH) {
            now.loading = true;
            let (shared, root) = (self.0.clone(), root.to_owned());
            let started = std::thread::Builder::new()
                .name("git-status".into())
                .spawn(move || {
                    let value = summary(&root);
                    let mut now = shared.lock().unwrap();
                    now.loading = false;
                    // The project may have changed in the meantime.
                    if now.root == root {
                        now.checked = Some(Instant::now());
                        if now.value != value {
                            now.value = value;
                            now.changes += 1;
                        }
                    }
                });
            if started.is_err() {
                now.loading = false;
            }
        }
        now.value.clone()
    }
    /// Ask again at the next read, for example after a turn edited files.
    pub fn expire(&self) {
        self.0.lock().unwrap().checked = None;
    }
    pub fn loading(&self) -> bool {
        self.0.lock().unwrap().loading
    }
    /// Increases each time a background query found something different.
    pub fn changes(&self) -> u64 {
        self.0.lock().unwrap().changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A repository whose project folder is one level below its root.
    fn nested() -> Result<(tempfile::TempDir, PathBuf)> {
        let tmp = tempfile::tempdir()?;
        let repo = dunce::canonicalize(tmp.path())?;
        let project = repo.join("项目");
        fs::create_dir(&project)?;
        run(&repo, &["init", "-q", "-b", "main"]);
        fs::write(repo.join("outside.txt"), "one\n")?;
        fs::write(project.join("中文 名.txt"), "one\n")?;
        fs::write(project.join("gone.txt"), "GONE_LINE\n")?;
        fs::write(project.join(".env"), "TOKEN=one\n")?;
        fs::create_dir(project.join(".aws"))?;
        fs::write(project.join(".aws/config"), "one\n")?;
        run(&repo, &["add", "-A", "-f"]);
        run(&repo, &["commit", "-q", "-m", "initial import"]);
        Ok((tmp, project))
    }

    #[tokio::test]
    async fn output_stays_in_the_project_and_leaves_out_protected_files() -> Result<()> {
        let (_tmp, project) = nested()?;
        fs::write(project.join("../outside.txt"), "OUTSIDE_CHANGE\n")?;
        fs::write(project.join("中文 名.txt"), "VISIBLE_CHANGE\n")?;
        fs::write(project.join(".env"), "TOKEN=SECRET_CHANGE\n")?;
        fs::write(project.join(".aws/config"), "SECRET_CHANGE\n")?;
        fs::remove_file(project.join("gone.txt"))?;
        let diff = inspect(&project, Kind::Diff, None, false, 1).await?;
        assert!(diff.contains("VISIBLE_CHANGE") && diff.contains("GONE_LINE"));
        assert!(diff.contains("a/中文 名.txt"), "{diff}");
        assert!(!diff.contains("OUTSIDE_CHANGE") && !diff.contains("SECRET_CHANGE"));
        let one = inspect(&project, Kind::Diff, Some("gone.txt"), false, 1).await?;
        assert!(one.contains("GONE_LINE") && !one.contains("VISIBLE_CHANGE"));
        let status = inspect(&project, Kind::Status, None, false, 1).await?;
        assert!(status.contains("中文 名.txt") && !status.contains("outside"));
        assert!(!status.contains(".env") && !status.contains(".aws"));
        let log = inspect(&project, Kind::Log, None, false, 5).await?;
        assert!(log.contains("initial import"));
        let staged = inspect(&project, Kind::Diff, None, true, 1).await?;
        assert!(staged.contains("没有已暂存"));
        // Callable from inside a runtime, as the panels do.
        let view = summary(&project).context("summary")?;
        assert_eq!((view.branch.as_str(), view.untracked), ("main", 0));
        assert!(view.dirty && view.changed_files.iter().any(|f| f == "中文 名.txt"));
        assert!(diff_text(&project, Some("gone.txt"), false)?.contains("GONE_LINE"));
        for bad in [".env", "../outside.txt", "C:/x", ".aws/config"] {
            assert!(diff_text(&project, Some(bad), false).is_err());
        }
        Ok(())
    }

    /// Settings inside the folder must not start programs, also in AutoRead.
    #[tokio::test]
    async fn repository_settings_cannot_start_programs() -> Result<()> {
        let (tmp, project) = nested()?;
        let repo = dunce::canonicalize(tmp.path())?;
        let mark = |name: &str| format!("touch {name}.ran; cat");
        for (key, name) in [
            ("filter.evil.clean", "clean"),
            ("filter.evil.smudge", "smudge"),
            ("diff.external", "external"),
            ("diff.evil.textconv", "textconv"),
            ("core.fsmonitor", "fsmonitor"),
            ("core.pager", "pager"),
            ("gpg.program", "gpg"),
        ] {
            run(&repo, &["config", key, &mark(name)]);
        }
        run(&repo, &["config", "filter.evil.required", "true"]);
        run(&repo, &["config", "log.showSignature", "true"]);
        fs::write(repo.join(".gitattributes"), "*.txt filter=evil diff=evil\n")?;
        fs::write(project.join("gone.txt"), "VISIBLE_CHANGE\n")?;
        let diff = inspect(&project, Kind::Diff, None, false, 1).await?;
        assert!(diff.contains("VISIBLE_CHANGE"));
        inspect(&project, Kind::Status, None, false, 1).await?;
        inspect(&project, Kind::Log, None, false, 5).await?;
        assert!(summary(&project).is_some());
        let started = || -> Vec<String> {
            [&repo, &project]
                .into_iter()
                .flat_map(|d| fs::read_dir(d).unwrap().flatten())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".ran"))
                .collect()
        };
        assert!(started().is_empty(), "started {:?}", started());
        // The same folder does start programs when Git runs without the
        // overrides, so the check above is meaningful.
        let _ = std::process::Command::new("git")
            .current_dir(&project)
            .args(["diff", "--textconv"])
            .output()?;
        assert!(!started().is_empty());
        Ok(())
    }

    #[test]
    fn status_lines_are_counted_and_names_can_be_opened() {
        let s = parse_status(
            "## main...origin/main\nM  src/a.rs\n M src/b.rs\nR  old.rs -> \"new name.rs\"\n?? new.txt\n",
        );
        assert_eq!(s.branch, "main");
        assert_eq!(
            (s.staged, s.unstaged, s.untracked, s.dirty),
            (2, 1, 1, true)
        );
        assert_eq!(
            s.changed_files,
            ["src/a.rs", "src/b.rs", "new name.rs", "new.txt"]
        );
        assert_eq!(parse_status("## No commits yet on dev\n").branch, "dev");
        assert!(!parse_status("## main\n").dirty);
    }

    #[test]
    fn local_filters_ignore_the_users_global_setup() -> Result<()> {
        let listing =
            "global\0filter.lfs.clean\0local\0filter.a.b.clean\0worktree\0filter.a.b.process\0";
        assert_eq!(local_filters(listing)?, ["a.b"]);
        assert!(local_filters("local\0filter.a=b.clean\0").is_err());
        assert!(local_filters("")?.is_empty());
        Ok(())
    }

    #[test]
    fn watch_answers_at_once_and_updates_in_the_background() -> Result<()> {
        let (_tmp, project) = nested()?;
        let watch = Watch::default();
        assert!(watch.read(&project).is_none());
        let deadline = Instant::now() + Duration::from_secs(20);
        while watch.loading() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(watch.read(&project).context("no summary")?.branch, "main");
        assert_eq!(watch.changes(), 1);
        // Another folder must not inherit the previous answer.
        let other = tempfile::tempdir()?;
        assert!(watch.read(other.path()).is_none());
        Ok(())
    }
}
