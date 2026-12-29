//! Each operation builds a validated proposal. Both review and YOLO use
//! the same path, content and write-time checks.
use crate::{
    access::{has_plan_key, redact},
    model::{Approval, Mode, short},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

pub mod excerpt;

const MAX_FILE: u64 = 1024 * 1024;
const MAX_VIEW: usize = 24_000;
const MAX_PREVIEW: usize = 80_000;
pub const MAX_TOOL_RESULT: usize = 24_000;
const SKIP: &[&str] = &[
    ".git",
    ".ds_store",
    ".svn",
    ".hg",
    "node_modules",
    "target",
    "__pycache__",
    ".venv",
    "venv",
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".qwen",
    ".codex",
    ".npmrc",
    ".netrc",
    ".cargo",
    "plan.dpapi",
    "id_rsa",
    "id_ed25519",
];

pub fn schemas(mode: Mode, has_project: bool) -> Vec<Value> {
    if mode == Mode::Chat || !has_project {
        return Vec::new();
    }
    fn arg(desc: &str) -> Value {
        json!({"type":"string","description":desc})
    }
    fn tool(name: &str, desc: &str, params: Value, required: &[&str]) -> Value {
        json!({"type":"function","function":{
            "name":name,"description":desc,
            "parameters":{"type":"object","properties":params,"required":required,"additionalProperties":false}
        }})
    }
    let path = arg("UTF-8 project-relative path, no .. segments");
    let mut tools = vec![
        tool(
            "list_directory",
            "List one project directory without traversing subdirectories.",
            json!({"path":arg("Directory relative to the project. Use . for root.")}),
            &["path"],
        ),
        tool(
            "read_file",
            "Read a range of lines in a project text file. Lines start at 1.",
            json!({"path":path,"start":{"type":"integer","minimum":1},"lines":{"type":"integer","minimum":1,"maximum":500}}),
            &["path"],
        ),
        tool(
            "search_text",
            "Find a literal, case-sensitive string in project text files. Bounded search.",
            json!({"query":arg("Nonempty literal substring"),"path":arg("Directory relative to project, default .")}),
            &["query"],
        ),
        tool(
            "ask_user",
            "Ask the user a short clarification and wait for a reply.",
            json!({"question":arg("Question for the user")}),
            &["question"],
        ),
    ];
    if mode.can_write() {
        tools.extend([
            tool("create_file","Create a new UTF-8 text file in the project (creates missing parent folders inside the project). Never overwrites.",
                json!({"path":path,"content":arg("Complete file content")}),&["path","content"]),
            tool("replace_text","Replace one exact unique substring of a UTF-8 file. Preserve line endings.",
                json!({"path":path,"before":arg("Exact unique original content"),"after":arg("Replacement")}),
                &["path","before","after"]),
            tool("multi_replace_text","Apply 1 to 20 exact unique substring replacements sequentially inside one UTF-8 file atomically.",
                json!({
                    "path":path,
                    "edits":{
                        "type":"array",
                        "minItems":1,
                        "maxItems":20,
                        "items":{
                            "type":"object",
                            "properties":{"before":arg("Exact unique original content"),"after":arg("Replacement")},
                            "required":["before","after"],
                            "additionalProperties":false
                        }
                    }
                }),
                &["path","edits"]),
            tool("run_command",if cfg!(windows){"Run one PowerShell command in the project under the active permission mode. No interactive input. Do not use for file edits."}else{"Run a /bin/sh command in the project under the active permission mode. No interactive input. Do not use for file edits."},
                json!({"command":arg("Full command. No hidden or encoded instructions.")}),&["command"]),
        ]);
    }
    tools.splice(
        1..1,
        [
            tool(
                "find_files",
                "Recursively list project files matching an optional glob (*, ?) or substring pattern.",
                json!({"pattern":arg("Optional glob or substring"),"path":arg("Directory relative to project, default ."),"max_results":{"type":"integer","minimum":1,"maximum":200}}),
                &[],
            ),
            tool(
                "git_inspect",
                "Read-only git status, diff, or recent log for the project (runs git directly without a shell).",
                json!({"kind":{"type":"string","enum":["status","diff","log"]},"path":path,"staged":{"type":"boolean"},"limit":{"type":"integer","minimum":1,"maximum":30}}),
                &["kind"],
            ),
        ],
    );
    // Upgrade search_text schema with optional regex, case-insensitivity, file glob, and context lines.
    if let Some(search_tool) = tools
        .iter_mut()
        .find(|t| t["function"]["name"] == "search_text")
    {
        search_tool["function"]["description"] = json!(
            "Search project text files (literal or regex, optional glob filter and context lines). Bounded search."
        );
        search_tool["function"]["parameters"]["properties"] = json!({
            "query":arg("Nonempty search text or regex pattern"),
            "path":arg("Directory relative to project, default ."),
            "regex":{"type":"boolean","description":"Interpret query as a Rust regex (default false)"},
            "case_insensitive":{"type":"boolean","description":"Match case-insensitively (default false)"},
            "file_glob":arg("Optional filename or relative path glob filter, e.g. *.rs"),
            "context_lines":{"type":"integer","minimum":0,"maximum":3,"description":"Lines of context around each match"}
        });
    }
    tools
}
fn blocked(s: &str) -> bool {
    let name = s.to_ascii_lowercase();
    name.starts_with(".env")
        || name.starts_with("._")
        || SKIP.contains(&name.as_str())
        || [".p12", ".pem", ".key", ".pfx", ".kdbx", ".jks"]
            .iter()
            .any(|x| name.ends_with(x))
        || matches!(
            name.as_str(),
            "credentials.json" | "secrets.json" | "credentials" | "auth.json"
        )
}

fn resolve_path(base: &Path, relative: &str, create: bool) -> Result<PathBuf> {
    let path = Path::new(relative);
    ensure!(
        !relative.is_empty()
            && relative.len() <= 1024
            && !relative.contains(['\0', ':'])
            && !path.is_absolute(),
        "必须使用项目内的相对路径。"
    );
    let mut out = base.to_owned();
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        match part {
            Component::CurDir => continue,
            Component::Normal(name) => {
                let s = name.to_str().context("文件名不是 UTF-8。")?;
                ensure!(
                    !blocked(s) && !s.ends_with([' ', '.']) && !s.chars().any(char::is_control),
                    "已阻止读取敏感文件或特殊路径。"
                );
                #[cfg(windows)]
                {
                    let stem = s.split('.').next().unwrap_or("").to_ascii_lowercase();
                    ensure!(
                        !matches!(
                            stem.as_str(),
                            "con" | "nul" | "prn" | "aux" | "conin$" | "conout$"
                        ) && !((stem.starts_with("lpt") || stem.starts_with("com"))
                            && stem.len() == 4),
                        "不支持设备路径。"
                    );
                }
                out.push(name);
            }
            _ => bail!("路径必须位于所选项目内。"),
        }
        if create && parts.peek().is_none() {
            ensure!(
                matches!(fs::symlink_metadata(&out),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                "目标已存在或无法访问。"
            );
            break;
        }
        if create {
            match fs::symlink_metadata(&out) {
                Ok(meta) => {
                    ensure!(!meta.is_symlink(), "不跟随符号链接。");
                    #[cfg(windows)]
                    {
                        use std::os::windows::fs::MetadataExt;
                        ensure!(
                            meta.file_attributes() & 0x400 == 0,
                            "不跟随目录联接或重解析点。"
                        );
                    }
                    ensure!(
                        meta.is_dir() && dunce::canonicalize(&out)?.starts_with(base),
                        "父路径无效或超出项目。"
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e).context("项目路径不存在。"),
            }
            continue;
        }
        let meta = fs::symlink_metadata(&out).context("项目路径不存在。")?;
        ensure!(!meta.is_symlink(), "不跟随符号链接。");
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "不跟随目录联接或重解析点。"
            );
        }
        ensure!(
            dunce::canonicalize(&out)?.starts_with(base),
            "路径超出项目。"
        );
    }
    if create {
        ensure!(out != base, "请指定文件名。")
    }
    Ok(out)
}
fn read(p: &Path) -> Result<String> {
    let m = fs::symlink_metadata(p)?;
    ensure!(
        m.is_file() && m.len() <= MAX_FILE,
        "仅支持 1 MiB 以内的 UTF-8 文本。"
    );
    let mut s = String::new();
    fs::File::open(p)?
        .take(MAX_FILE + 1)
        .read_to_string(&mut s)
        .context("文件不是 UTF-8 文本。")?;
    ensure!(
        s.len() <= MAX_FILE as usize && !s.contains('\0'),
        "文件过大或为二进制。"
    );
    Ok(s)
}
fn files_in(dir: &Path) -> Result<Vec<(String, bool)>> {
    ensure!(dir.is_dir(), "需要一个文件夹。");
    let mut items = Vec::new();
    for e in fs::read_dir(dir)?.take(1200).flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if blocked(&name) || name.chars().any(char::is_control) {
            continue;
        }
        let Ok(t) = e.file_type() else { continue };
        if !t.is_dir() && !t.is_file() {
            continue;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if e.metadata()
                .map_or(true, |m| m.file_attributes() & 0x400 != 0)
            {
                continue;
            }
        }
        items.push((name, t.is_dir()));
    }
    items.sort();
    Ok(items)
}
fn glob_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut match_idx) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi].eq_ignore_ascii_case(&t[ti])) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn matches_pattern(pattern: &str, rel: &str) -> bool {
    if pattern.is_empty() {
        return true;
    }
    if pattern.contains(['*', '?']) {
        let name = Path::new(rel)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(rel);
        glob_match(pattern, rel) || (!pattern.contains('/') && glob_match(pattern, name))
    } else {
        rel.to_lowercase().contains(&pattern.to_lowercase())
    }
}

pub fn list_project_files(root: &Path, query: &str, limit: usize) -> Result<Vec<String>> {
    let base = dunce::canonicalize(root).context("找不到项目文件夹。")?;
    let cap = limit.clamp(1, 500);
    let mut stack = vec![(base.clone(), 0usize)];
    let mut scanned = 0usize;
    let mut out = Vec::new();
    let q = query.trim();
    while let Some((folder, depth)) = stack.pop() {
        if depth > 16 || scanned >= 4000 || out.len() >= cap {
            break;
        }
        let Some(rel_dir) = folder.strip_prefix(&base).ok().and_then(|p| p.to_str()) else {
            continue;
        };
        if !rel_dir.is_empty() && resolve_path(&base, rel_dir, false).is_err() {
            continue;
        }
        for (name, is_dir) in files_in(&folder).unwrap_or_default() {
            scanned += 1;
            if scanned >= 4000 || out.len() >= cap {
                break;
            }
            let p = folder.join(&name);
            if is_dir {
                stack.push((p, depth + 1));
                continue;
            }
            let Ok(rel) = p.strip_prefix(&base) else {
                continue;
            };
            let rel_s = rel.to_string_lossy().replace('\\', "/");
            if matches_pattern(q, &rel_s) {
                out.push(rel_s);
            }
        }
    }
    out.sort();
    Ok(out)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitSummary {
    pub branch: String,
    pub dirty: bool,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub changed_files: Vec<String>,
}

fn parse_git_status(output: &str) -> GitSummary {
    let mut branch = String::new();
    let (mut staged, mut unstaged, mut untracked) = (0usize, 0usize, 0usize);
    let mut changed_files = Vec::new();
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            branch = rest.split("...").next().unwrap_or(rest).trim().to_owned();
            continue;
        }
        if line.len() < 3 {
            continue;
        }
        let bytes = line.as_bytes();
        let (x, y) = (bytes[0], bytes[1]);
        if x == b'?' && y == b'?' {
            untracked += 1;
        } else {
            if x != b' ' {
                staged += 1;
            }
            if y != b' ' {
                unstaged += 1;
            }
        }
        let path = line[3..].trim();
        if !path.is_empty() && changed_files.len() < 80 {
            changed_files.push(path.to_owned());
        }
    }
    let dirty = staged > 0 || unstaged > 0 || untracked > 0;
    GitSummary {
        branch,
        dirty,
        staged,
        unstaged,
        untracked,
        changed_files,
    }
}

pub fn git_summary(root: &Path) -> Option<GitSummary> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("git");
    cmd.current_dir(root)
        .args(["status", "--short", "--branch", "--porcelain=v1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Some(parse_git_status(&text))
}

#[derive(Clone)]
struct SearchOpts {
    query: String,
    regex: bool,
    case_insensitive: bool,
    file_glob: String,
    context_lines: usize,
}

fn search(base: &Path, dir: &Path, opts: &SearchOpts) -> Result<String> {
    let pattern = if opts.regex {
        opts.query.clone()
    } else {
        regex::escape(&opts.query)
    };
    let matcher = regex::RegexBuilder::new(&pattern)
        .size_limit(256 * 1024)
        .case_insensitive(opts.case_insensitive)
        .build()
        .context("搜索表达式无效或过于复杂。")?;
    let mut stack = vec![dir.to_owned()];
    let mut remaining = 2000;
    let mut budget = 32 * 1024 * 1024u64;
    let mut hits = Vec::new();
    let mut returned = 0;
    while let Some(folder) = stack.pop() {
        let Some(rel) = folder.strip_prefix(base)?.to_str() else {
            continue;
        };
        if !rel.is_empty() && resolve_path(base, rel, false).is_err() {
            continue;
        }
        for (name, is_dir) in files_in(&folder).unwrap_or_default() {
            if remaining == 0 || budget == 0 || hits.len() >= 100 || returned > MAX_VIEW {
                hits.push("（达到本机搜索限制，结果可能不完整）".into());
                return Ok(hits.join("\n"));
            }
            remaining -= 1;
            let p = folder.join(&name);
            if is_dir {
                stack.push(p);
                continue;
            }
            let Ok(rel_file) = p.strip_prefix(base) else {
                continue;
            };
            let rel_s = rel_file.to_string_lossy().replace('\\', "/");
            if !opts.file_glob.is_empty() && !matches_pattern(&opts.file_glob, &rel_s) {
                continue;
            }
            let Ok(m) = fs::symlink_metadata(&p) else {
                continue;
            };
            if !m.is_file() || m.len() > MAX_FILE {
                continue;
            }
            budget = budget.saturating_sub(m.len());
            let Ok(body) = read(&p) else { continue };
            let lines: Vec<&str> = body.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                if matcher.is_match(line) {
                    let hit = if opts.context_lines == 0 {
                        format!("{rel_s}:{}: {}", i + 1, short(line, 300))
                    } else {
                        let lo = i.saturating_sub(opts.context_lines);
                        let hi = (i + opts.context_lines + 1).min(lines.len());
                        let ctx = (lo..hi)
                            .map(|j| {
                                let sep = if j == i { ":" } else { "-" };
                                format!("{rel_s}{sep}{}: {}", j + 1, short(lines[j], 260))
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        format!("{ctx}\n--")
                    };
                    returned += hit.len();
                    hits.push(hit);
                    if hits.len() >= 100 || returned > MAX_VIEW {
                        break;
                    }
                }
            }
        }
    }
    if hits.is_empty() {
        Ok("未在扫描范围内找到匹配项。".into())
    } else {
        Ok(hits.join("\n"))
    }
}

pub fn git_diff_text(root: &Path, path: Option<&str>, staged: bool) -> Result<String> {
    let mut args = vec!["diff"];
    if staged {
        args.push("--cached");
    }
    let checked_path = if let Some(rel) = path.filter(|s| !s.trim().is_empty() && *s != ".") {
        let _ = resolve_path(root, rel, false)?;
        Some(rel.to_owned())
    } else {
        None
    };
    if let Some(ref p) = checked_path {
        args.push("--");
        args.push(p.as_str());
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let out = rt.block_on(crate::command::run_program(root, "git", &args, 15))?;
    Ok(short(&redact(&out), MAX_TOOL_RESULT))
}
// Keep only the latest reversible replacement in the active controller.
// Full file contents are never serializable and never part of a model reply.
pub struct LastEdit {
    root: PathBuf,
    relative: String,
    before: zeroize::Zeroizing<String>,
    after: zeroize::Zeroizing<String>,
    pub(crate) preview: Approval,
}

impl std::fmt::Debug for LastEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LastEdit")
            .field("id", &self.preview.id)
            .finish_non_exhaustive()
    }
}

impl LastEdit {
    pub(crate) fn restore(&self, root: &Path) -> Result<()> {
        ensure!(
            root == self.root && dunce::canonicalize(root)? == root,
            "项目已切换，无法撤销。"
        );
        let target = resolve_path(root, &self.relative, false)?;
        replace_if_unchanged(&target, &self.after, &self.before)
            .context("撤销失败。请检查文件是否已被修改、移动或设为只读。")
    }
}

fn replace_if_unchanged(path: &Path, expected: &str, replacement: &str) -> Result<()> {
    let mut pending = tempfile::NamedTempFile::new_in(path.parent().context("找不到目标目录。")?)?;
    pending.write_all(replacement.as_bytes())?;
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !meta.permissions().readonly(),
        "文件不可写，已取消。"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Preserve ordinary access and executable bits on the staged file.
        pending
            .as_file()
            .set_permissions(fs::Permissions::from_mode(
                meta.permissions().mode() & 0o777,
            ))?;
    }
    pending.as_file().sync_all()?;
    ensure!(
        read(path)? == expected,
        "文件在审批时已变化，取消写入。请重新读取。"
    );
    pending.persist(path)?;
    Ok(())
}

fn edit_preview(path: &Path, line: usize, column: usize, before: &str, after: &str) -> String {
    use std::fmt::Write as _;
    let mut out = format!(
        "{}\n第 {line} 行，第 {column} 列起  ·  原片段 {} 行  →  新片段 {} 行\n\n",
        path.display(),
        before.lines().count(),
        after.lines().count()
    );
    for (prefix, fragment) in [('-', before), ('+', after)] {
        for (i, row) in fragment.split_inclusive('\n').enumerate() {
            let number = line + i;
            let _ = write!(out, "{prefix} {number:>4}  │ {row}");
            if !row.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    // Don't reject a previously reviewable multi-line edit because of line numbers.
    if out.len() > MAX_PREVIEW {
        return format!(
            "{}\n\n- {}\n+ {}",
            path.display(),
            before.replace('\n', "\n- "),
            after.replace('\n', "\n+ ")
        );
    }
    out
}

enum Operation {
    List,
    FindFiles {
        pattern: String,
        max_results: usize,
    },
    Read(usize, usize),
    Search(SearchOpts),
    GitInspect {
        kind: String,
        path: Option<String>,
        staged: bool,
        limit: u32,
    },
    Create(String),
    Replace {
        before_file: String,
        after_file: String,
        reverse_preview: String,
    },
    Command(String),
    Question,
}

pub struct Proposal {
    pub approval: Approval,
    base: PathBuf,
    path: String,
    action: Operation,
}

impl Proposal {
    pub fn is_read_only(&self) -> bool {
        matches!(
            self.action,
            Operation::List
                | Operation::FindFiles { .. }
                | Operation::Read(_, _)
                | Operation::Search(_)
                | Operation::GitInspect { .. }
        )
    }
}

fn invisible(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200b}'|'\u{feff}')
            || (c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    })
}
impl Proposal {
    pub fn new(mode: Mode, base: &Path, name: &str, args: &str) -> Result<Self> {
        ensure!(mode != Mode::Chat, "此会话未开放项目工具。");
        ensure!(
            dunce::canonicalize(base)? == base,
            "项目目录已变化，请重新选择项目。"
        );
        let v: Value = serde_json::from_str(args).context("工具参数必须是 JSON。")?;
        let field =
            |key: &str| -> Result<&str> { v[key].as_str().context("缺少工具参数。") };
        let path = if matches!(name, "run_command" | "ask_user") {
            "."
        } else if matches!(name, "search_text" | "find_files" | "git_inspect") {
            v["path"].as_str().unwrap_or(".")
        } else {
            field("path")?
        };
        ensure!(
            !invisible(path) && !has_plan_key(args),
            "已阻止包含密钥或隐藏字符的操作。"
        );
        let target = resolve_path(base, path, name == "create_file")?;
        let (label, preview, action) = match name {
            "list_directory" => (
                format!("列出目录 · {path}"),
                format!("列出 {} 的第一层文件和文件夹。", target.display()),
                Operation::List,
            ),
            "find_files" => {
                let pattern = v["pattern"].as_str().unwrap_or("").trim().to_owned();
                let max_results = v["max_results"].as_u64().unwrap_or(100).clamp(1, 200) as usize;
                (
                    format!("查找文件 · {path}"),
                    if pattern.is_empty() {
                        format!(
                            "递归列出 {} 下的项目文件（最多 {max_results} 条）。",
                            target.display()
                        )
                    } else {
                        format!(
                            "在 {} 中查找匹配 {pattern} 的文件（最多 {max_results} 条）。",
                            target.display()
                        )
                    },
                    Operation::FindFiles {
                        pattern,
                        max_results,
                    },
                )
            }
            "git_inspect" => {
                let kind = field("kind")?.to_owned();
                ensure!(
                    matches!(kind.as_str(), "status" | "diff" | "log"),
                    "git_inspect 仅支持 status、diff 或 log。"
                );
                let staged = v["staged"].as_bool().unwrap_or(false);
                let limit = v["limit"].as_u64().unwrap_or(15).clamp(1, 30) as u32;
                let rel_path = (path != ".").then(|| path.to_owned());
                (
                    format!("Git {kind} · {path}"),
                    format!(
                        "只读查看 Git {kind}{}{}",
                        if staged && kind == "diff" {
                            "（已暂存）"
                        } else {
                            ""
                        },
                        rel_path
                            .as_deref()
                            .map(|p| format!("\n路径：{p}"))
                            .unwrap_or_default()
                    ),
                    Operation::GitInspect {
                        kind,
                        path: rel_path,
                        staged,
                        limit,
                    },
                )
            }
            "read_file" => {
                let start = v["start"].as_u64().unwrap_or(1).clamp(1, 1_000_000) as usize;
                let n = v["lines"].as_u64().unwrap_or(180).clamp(1, 500) as usize;
                (
                    format!("读取 · {path}"),
                    format!("{}\n第 {} 至 {} 行", target.display(), start, start + n - 1),
                    Operation::Read(start, n),
                )
            }
            "search_text" => {
                let q = field("query")?;
                ensure!(!q.trim().is_empty() && q.len() <= 500, "搜索词无效。");
                let is_regex = v["regex"].as_bool().unwrap_or(false);
                let case_insensitive = v["case_insensitive"].as_bool().unwrap_or(false);
                let file_glob = v["file_glob"].as_str().unwrap_or("").trim().to_owned();
                let context_lines = v["context_lines"].as_u64().unwrap_or(0).min(3) as usize;
                (
                    format!("搜索 · {path}"),
                    format!(
                        "在 {} 中查找{}{}\n{q}",
                        target.display(),
                        if is_regex { "（正则）" } else { "" },
                        if file_glob.is_empty() {
                            String::new()
                        } else {
                            format!(" · {file_glob}")
                        }
                    ),
                    Operation::Search(SearchOpts {
                        query: q.into(),
                        regex: is_regex,
                        case_insensitive,
                        file_glob,
                        context_lines,
                    }),
                )
            }
            "ask_user" => (
                "QwenCloud 有个问题".into(),
                field("question")?.to_string(),
                Operation::Question,
            ),
            "create_file" if mode.can_write() => {
                let content = field("content")?;
                (
                    format!("新建 · {path}"),
                    format!("{}\n\n{content}", target.display()),
                    Operation::Create(content.into()),
                )
            }
            "replace_text" if mode.can_write() => {
                let before = field("before")?;
                let after = field("after")?;
                let original = read(&target)?;
                let crlf =
                    original.contains("\r\n") && !original.replace("\r\n", "").contains('\n');
                let endings = |s: &str| {
                    if crlf {
                        s.replace("\r\n", "\n").replace('\n', "\r\n")
                    } else {
                        s.to_owned()
                    }
                };
                let normalized = (endings(before), endings(after));
                let (before, after) = (normalized.0.as_str(), normalized.1.as_str());
                ensure!(
                    !before.is_empty() && original.matches(before).count() == 1,
                    "替换内容必须在原文件中恰好出现一次。"
                );
                ensure!(before != after, "替换前后内容相同，无需修改。");
                let offset = original.find(before).context("找不到替换起点。")?;
                let prefix = &original[..offset];
                let line = 1 + prefix.bytes().filter(|&b| b == b'\n').count();
                let column = 1 + prefix
                    .rsplit('\n')
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .count();
                let updated = original.replacen(before, after, 1);
                ensure!(updated.len() <= MAX_FILE as usize, "目标文件过大。");
                let diff = edit_preview(&target, line, column, before, after);
                let reverse_preview = edit_preview(&target, line, column, after, before);
                (
                    format!("修改 · {path}"),
                    diff,
                    Operation::Replace {
                        before_file: original,
                        after_file: updated,
                        reverse_preview,
                    },
                )
            }
            "multi_replace_text" if mode.can_write() => {
                let edits = v["edits"].as_array().context("缺少 edits 数组。")?;
                ensure!(
                    !edits.is_empty() && edits.len() <= 20,
                    "edits 数量应在 1 到 20 之间。"
                );
                let original = read(&target)?;
                let crlf =
                    original.contains("\r\n") && !original.replace("\r\n", "").contains('\n');
                let endings = |s: &str| {
                    if crlf {
                        s.replace("\r\n", "\n").replace('\n', "\r\n")
                    } else {
                        s.to_owned()
                    }
                };
                let mut current = original.clone();
                let mut forward_parts = Vec::new();
                let mut reverse_parts = Vec::new();
                for (idx, item) in edits.iter().enumerate() {
                    let raw_before = item["before"].as_str().context("edit 缺少 before。")?;
                    let raw_after = item["after"].as_str().context("edit 缺少 after。")?;
                    let b = endings(raw_before);
                    let a = endings(raw_after);
                    ensure!(
                        !b.is_empty() && current.matches(&b).count() == 1,
                        "第 {} 处替换内容必须在当前文本中恰好出现一次。",
                        idx + 1
                    );
                    ensure!(b != a, "第 {} 处替换前后内容相同。", idx + 1);
                    let offset = current.find(&b).context("找不到替换起点。")?;
                    let prefix = &current[..offset];
                    let line = 1 + prefix.bytes().filter(|&x| x == b'\n').count();
                    let column = 1 + prefix
                        .rsplit('\n')
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .count();
                    forward_parts.push(edit_preview(&target, line, column, &b, &a));
                    reverse_parts.push(edit_preview(&target, line, column, &a, &b));
                    current = current.replacen(&b, &a, 1);
                    ensure!(current.len() <= MAX_FILE as usize, "目标文件过大。");
                }
                reverse_parts.reverse();
                (
                    format!("批量修改 ({} 处) · {path}", edits.len()),
                    forward_parts.join("\n"),
                    Operation::Replace {
                        before_file: original,
                        after_file: current,
                        reverse_preview: reverse_parts.join("\n"),
                    },
                )
            }
            "run_command" if mode.can_write() => {
                let cmd = field("command")?;
                ensure!(
                    !cmd.trim().is_empty()
                        && cmd.len() <= 8192
                        && !invisible(cmd)
                        && !cmd.contains('\r'),
                    "命令过长或含有隐藏字符。"
                );
                let interpreter = if cfg!(windows) {
                    "PowerShell"
                } else {
                    "/bin/sh"
                };
                (
                    format!("运行 {interpreter}"),
                    format!(
                        "{}\n\n{cmd}\n\n命令拥有当前用户的系统权限，可访问项目外文件和网络。",
                        base.display()
                    ),
                    Operation::Command(cmd.into()),
                )
            }
            _ => bail!("当前模式不支持此操作。"),
        };
        ensure!(!has_plan_key(&preview), "操作中包含密钥，已阻止。");
        ensure!(
            preview.len() <= MAX_PREVIEW && !invisible(&preview),
            "操作内容过大或含有不可见控制符，请拆分。"
        );
        let approval = Approval {
            id: Uuid::new_v4(),
            tool: name.to_string(),
            label,
            preview,
            question: matches!(action, Operation::Question),
            can_run: matches!(action, Operation::Command(_)),
        };
        Ok(Self {
            approval,
            base: base.into(),
            path: path.into(),
            action,
        })
    }

    pub async fn run(self, answer: &str) -> Result<String> {
        Ok(self.execute(answer).await?.0)
    }

    pub(crate) async fn execute(self, answer: &str) -> Result<(String, Option<LastEdit>)> {
        self.execute_with_timeout(answer, 120).await
    }

    pub(crate) async fn execute_with_timeout(
        self,
        answer: &str,
        command_timeout_secs: u32,
    ) -> Result<(String, Option<LastEdit>)> {
        let mut undo = None;
        ensure!(
            dunce::canonicalize(&self.base)? == self.base,
            "工作区已改变。"
        );
        let dest = resolve_path(
            &self.base,
            &self.path,
            matches!(self.action, Operation::Create(_)),
        )?;
        let result = match self.action {
            Operation::List => {
                let entries = files_in(&dest)?;
                let mut lines = entries
                    .iter()
                    .map(|(s, dir)| if *dir { format!("{s}/") } else { s.clone() })
                    .collect::<Vec<_>>();
                if lines.is_empty() {
                    lines.push("（空目录或内容已过滤）".into())
                }
                lines.join("\n")
            }
            Operation::FindFiles {
                pattern,
                max_results,
            } => {
                let files = list_project_files(&dest, &pattern, max_results)?;
                if files.is_empty() {
                    "未找到匹配文件。".into()
                } else {
                    files.join("\n")
                }
            }
            Operation::GitInspect {
                kind,
                path,
                staged,
                limit,
            } => {
                let limit_s = format!("-n{limit}");
                let mut args: Vec<&str> = match kind.as_str() {
                    "status" => vec!["status", "--short", "--branch"],
                    "log" => vec!["log", "--oneline", limit_s.as_str()],
                    _ => {
                        if staged {
                            vec!["diff", "--cached"]
                        } else {
                            vec!["diff"]
                        }
                    }
                };
                if let Some(ref p) = path {
                    args.push("--");
                    args.push(p.as_str());
                }
                crate::command::run_program(&self.base, "git", &args, 15).await?
            }
            Operation::Read(start, n) => read(&dest)?
                .lines()
                .enumerate()
                .skip(start - 1)
                .take(n)
                .map(|(i, x)| format!("{}  {}", i + 1, short(x, 4000)))
                .collect::<Vec<_>>()
                .join("\n"),
            Operation::Search(opts) => search(&self.base, &dest, &opts)?,
            Operation::Create(text) => {
                let parent = dest.parent().context("缺少目录")?;
                if !parent.exists() {
                    fs::create_dir_all(parent).context("无法创建父目录。")?;
                }
                let mut f = tempfile::NamedTempFile::new_in(parent)?;
                f.write_all(text.as_bytes())?;
                f.as_file().sync_all()?;
                f.persist_noclobber(dest)
                    .context("该路径已有文件，未覆盖。")?;
                format!("已创建 {}。", self.path)
            }
            Operation::Replace {
                before_file,
                after_file,
                reverse_preview,
            } => {
                replace_if_unchanged(&dest, &before_file, &after_file)?;
                undo = Some(LastEdit {
                    root: self.base,
                    relative: self.path.clone(),
                    before: zeroize::Zeroizing::new(before_file),
                    after: zeroize::Zeroizing::new(after_file),
                    preview: Approval {
                        id: Uuid::new_v4(),
                        tool: "undo_edit".into(),
                        label: format!("撤销修改 · {}", self.path),
                        preview: reverse_preview,
                        question: false,
                        can_run: false,
                    },
                });
                format!("已更新 {}。", self.path)
            }
            Operation::Command(cmd) => {
                crate::command::run_with_timeout(&self.base, &cmd, command_timeout_secs).await?
            }
            Operation::Question => {
                ensure!(
                    !answer.trim().is_empty() && answer.len() <= 8192 && !has_plan_key(answer),
                    "回复为空、过长或含有密钥。"
                );
                answer.trim().to_owned()
            }
        };
        Ok((short(&redact(&result), MAX_TOOL_RESULT), undo))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn windows_multiline_edits_preserve_crlf() -> Result<()> {
        let d = tempfile::tempdir()?;
        let base = dunce::canonicalize(d.path())?;
        let target = base.join("note.md");
        fs::write(&target, "one\r\ntwo\r\n")?;
        let args = json!({"path":"note.md","before":"one\ntwo","after":"1\n2"});
        let p = Proposal::new(Mode::Review, &base, "replace_text", &args.to_string())?;
        p.run("").await?;
        assert_eq!(read(&target)?, "1\r\n2\r\n");
        Ok(())
    }
    #[tokio::test]
    async fn scope_and_stale_approval() -> Result<()> {
        let d = tempfile::tempdir()?;
        let base = dunce::canonicalize(d.path())?;
        for invalid in [
            "../outside",
            ".env.local",
            ".git/config",
            "dir/../../x",
            "C:/system",
            "foo:bar",
        ] {
            assert!(resolve_path(&base, invalid, false).is_err());
        }
        let create = r#"{"path":"a.rs","content":"before"}"#;
        assert!(Proposal::new(Mode::Read, &base, "create_file", create).is_err());
        let p = Proposal::new(Mode::Review, &base, "create_file", create)?;
        assert!(!base.join("a.rs").exists());
        p.run("").await?;
        assert!(Proposal::new(Mode::Review, &base, "create_file", create).is_err());
        let edit = r#"{"path":"a.rs","before":"before","after":"after"}"#;
        let p = Proposal::new(Mode::Review, &base, "replace_text", edit)?;
        fs::write(base.join("a.rs"), "edited by user")?;
        assert!(p.run("").await.is_err());
        assert_eq!(read(&base.join("a.rs"))?, "edited by user");
        let result = Proposal::new(Mode::Read, &base, "search_text", r#"{"query":"edited"}"#)?
            .run("")
            .await?;
        assert!(result.contains("a.rs:1: edited by user"));
        assert!(Proposal::new(Mode::Read, &base, "run_command", r#"{"command":"echo"}"#).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn find_files_regex_search_nested_create_and_multi_replace() -> Result<()> {
        let d = tempfile::tempdir()?;
        let base = dunce::canonicalize(d.path())?;
        // Nested directory creation inside project root works and stays guarded.
        let nested =
            json!({"path":"src/deep/demo.rs","content":"alpha = 1\nbeta = 2\ngamma = 3\n"});
        let create = Proposal::new(Mode::AutoRead, &base, "create_file", &nested.to_string())?;
        assert!(!create.is_read_only());
        create.run("").await?;
        assert!(
            Proposal::new(
                Mode::AutoRead,
                &base,
                "create_file",
                &json!({"path":"../escape/x.rs","content":"no"}).to_string()
            )
            .is_err()
        );

        let find = Proposal::new(
            Mode::AutoRead,
            &base,
            "find_files",
            &json!({"pattern":"*.rs"}).to_string(),
        )?;
        assert!(find.is_read_only());
        let found = find.run("").await?;
        assert!(found.contains("src/deep/demo.rs"));

        let s = Proposal::new(
            Mode::AutoRead,
            &base,
            "search_text",
            &json!({"query":"BETA\\s*=\\s*\\d","regex":true,"case_insensitive":true,"file_glob":"*.rs","context_lines":1}).to_string(),
        )?;
        assert!(s.is_read_only());
        let search_out = s.run("").await?;
        assert!(
            search_out.contains("alpha = 1")
                && search_out.contains("beta = 2")
                && search_out.contains("gamma = 3")
        );

        let multi = Proposal::new(
            Mode::Review,
            &base,
            "multi_replace_text",
            &json!({"path":"src/deep/demo.rs","edits":[{"before":"alpha = 1","after":"alpha = 10"},{"before":"gamma = 3","after":"gamma = 30"}]}).to_string(),
        )?;
        assert!(!multi.is_read_only());
        let (_, receipt) = multi.execute("").await?;
        assert_eq!(
            read(&base.join("src/deep/demo.rs"))?,
            "alpha = 10\nbeta = 2\ngamma = 30\n"
        );
        receipt.unwrap().restore(&base)?;
        assert_eq!(
            read(&base.join("src/deep/demo.rs"))?,
            "alpha = 1\nbeta = 2\ngamma = 3\n"
        );

        let git = Proposal::new(
            Mode::AutoRead,
            &base,
            "git_inspect",
            &json!({"kind":"status"}).to_string(),
        )?;
        assert!(git.is_read_only());
        let parsed =
            parse_git_status("## main...origin/main\nM  src/a.rs\n M src/b.rs\n?? new.txt\n");
        assert_eq!(parsed.branch, "main");
        assert_eq!(
            (
                parsed.staged,
                parsed.unstaged,
                parsed.untracked,
                parsed.dirty
            ),
            (1, 1, 1, true)
        );
        Ok(())
    }
}
