//! Each operation builds a validated proposal. Both review and YOLO use
//! the same path, content and write-time checks.
use crate::{
    access::{has_plan_key, redact},
    encoding::Encoding,
    git,
    model::{Approval, Mode, short},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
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
    ".stepcode",
    ".step-harness",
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
    let path = arg("Project-relative path, no .. segments");
    let mut tools = vec![
        tool(
            "list_directory",
            "List one project directory without traversing subdirectories.",
            json!({"path":arg("Directory relative to the project. Use . for root.")}),
            &["path"],
        ),
        tool(
            "read_file",
            "Read a range of lines in a project text file. Lines start at 1. The last row tells where to continue.",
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
            tool("replace_text","Replace one exact unique substring of a text file. Preserve line endings. The file keeps its encoding.",
                json!({"path":path,"before":arg("Exact unique original content"),"after":arg("Replacement")}),
                &["path","before","after"]),
            tool("multi_replace_text","Apply 1 to 20 exact unique substring replacements sequentially inside one text file atomically.",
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
            tool("run_command",if cfg!(windows){"Run one Windows PowerShell 5.1 command in the project under the active permission mode. Separate commands with ; because && and || are not available. No interactive input. Background processes end with the command. Do not use for file edits."}else{"Run a /bin/sh command in the project under the active permission mode. No interactive input. Background processes end with the command. Do not use for file edits."},
                json!({"command":arg("Full command. No hidden or encoded instructions.")}),&["command"]),
        ]);
    }
    tools.splice(
        1..1,
        [
            tool(
                "find_files",
                "Recursively list project files matching an optional glob (*, ?, **, {a,b}) or substring pattern. Results are project-relative.",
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
            "Search project text files (literal or regex, optional glob filter and context lines). The path may also be one file. Bounded search."
        );
        search_tool["function"]["parameters"]["properties"] = json!({
            "query":arg("Nonempty search text or regex pattern"),
            "path":arg("Directory or file relative to project, default ."),
            "regex":{"type":"boolean","description":"Interpret query as a Rust regex (default false)"},
            "case_insensitive":{"type":"boolean","description":"Match case-insensitively (default false)"},
            "file_glob":arg("Optional filename or relative path glob filter, e.g. *.rs"),
            "context_lines":{"type":"integer","minimum":0,"maximum":3,"description":"Lines of context around each match"}
        });
    }
    tools
}
/// The same protected names, in the form Git uses to leave paths out.
pub(crate) fn protected_pathspecs() -> Vec<String> {
    let names = [".env*", "._*"]
        .into_iter()
        .chain(SKIP.iter().copied())
        .chain(SECRET_FILES.iter().copied())
        .map(str::to_owned)
        .chain(SECRET_ENDINGS.iter().map(|end| format!("*{end}")));
    names
        .flat_map(|name| {
            [
                format!(":(exclude,icase,glob)**/{name}"),
                format!(":(exclude,icase,glob)**/{name}/**"),
            ]
        })
        .collect()
}
const SECRET_ENDINGS: &[&str] = &[".p12", ".pem", ".key", ".pfx", ".kdbx", ".jks"];
const SECRET_FILES: &[&str] = &[
    "credentials.json",
    ".credentials.json",
    "secrets.json",
    "credentials",
    "auth.json",
];
fn blocked(s: &str) -> bool {
    let name = s.to_ascii_lowercase();
    name.starts_with(".env")
        || name.starts_with("._")
        || SKIP.contains(&name.as_str())
        || SECRET_ENDINGS.iter().any(|x| name.ends_with(x))
        || SECRET_FILES.contains(&name.as_str())
}

/// Windows reserves COM1 to COM9 and LPT1 to LPT9, not every four-letter
/// name that starts like them: `comp.py` is an ordinary file.
#[cfg(any(windows, test))]
fn device_name(s: &str) -> bool {
    let stem = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "con" | "nul" | "prn" | "aux" | "conin$" | "conout$"
    ) || ["com", "lpt"].iter().any(|port| {
        stem.strip_prefix(port)
            .and_then(|n| n.parse::<char>().ok())
            .is_some_and(|n| matches!(n, '0'..='9' | '¹' | '²' | '³'))
    })
}

fn check_component(s: &str) -> Result<()> {
    ensure!(
        !blocked(s) && !s.ends_with([' ', '.']) && !s.chars().any(char::is_control),
        "已阻止读取敏感文件或特殊路径。"
    );
    #[cfg(windows)]
    ensure!(!device_name(s), "不支持设备路径。");
    Ok(())
}

fn check_shape(relative: &str) -> Result<()> {
    ensure!(
        !relative.is_empty()
            && relative.len() <= 1024
            && !relative.contains(['\0', ':'])
            && !Path::new(relative).is_absolute(),
        "必须使用项目内的相对路径。"
    );
    Ok(())
}

/// Check a name without requiring the file to exist, for deleted files.
pub(crate) fn check_name(relative: &str) -> Result<()> {
    check_shape(relative)?;
    for part in Path::new(relative).components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => {
                check_component(name.to_str().context("文件名不是 UTF-8。")?)?
            }
            _ => bail!("路径必须位于所选项目内。"),
        }
    }
    Ok(())
}

/// Resolve links and Windows short names (`GIT~1`), then check again.
fn check_real(base: &Path, path: &Path) -> Result<()> {
    let real = dunce::canonicalize(path)?;
    let inside = real.strip_prefix(base).ok().context("路径超出项目。")?;
    ensure!(
        !inside
            .components()
            .any(|c| blocked(&c.as_os_str().to_string_lossy())),
        "已阻止读取敏感文件或特殊路径。"
    );
    Ok(())
}

fn resolve_path(base: &Path, relative: &str, create: bool) -> Result<PathBuf> {
    check_shape(relative)?;
    let mut out = base.to_owned();
    let mut parts = Path::new(relative).components().peekable();
    while let Some(part) = parts.next() {
        match part {
            Component::CurDir => continue,
            Component::Normal(name) => {
                check_component(name.to_str().context("文件名不是 UTF-8。")?)?;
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
                    ensure!(meta.is_dir(), "父路径不是文件夹。");
                    check_real(base, &out)?;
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
        check_real(base, &out)?;
    }
    if create {
        ensure!(out != base, "请指定文件名。")
    }
    Ok(out)
}
fn read(p: &Path) -> Result<String> {
    Ok(open(p)?.0)
}
fn open(p: &Path) -> Result<(String, Encoding)> {
    let m = fs::symlink_metadata(p)?;
    ensure!(
        m.is_file() && m.len() <= MAX_FILE,
        "仅支持 1 MiB 以内的文本文件。"
    );
    let mut bytes = Vec::new();
    fs::File::open(p)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_FILE as usize,
        "仅支持 1 MiB 以内的文本文件。"
    );
    Encoding::decode(&bytes)
}

/// Where a fragment stands, if it stands there only once. The reasons tell
/// the model how to correct its next attempt.
fn locate(text: &str, fragment: &str) -> Result<usize> {
    ensure!(!fragment.is_empty(), "被替换的片段不能为空。");
    let mut found = text.match_indices(fragment).map(|(at, _)| at);
    if let Some(at) = found.next() {
        let more = found.count();
        ensure!(
            more == 0,
            "该片段在文件中出现了 {} 次。请加入前后几行，使它只出现一次。",
            more + 1
        );
        return Ok(at);
    }
    let plain = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let first = plain(fragment.trim().lines().next().unwrap_or_default());
    match text
        .lines()
        .position(|l| !first.is_empty() && plain(l).contains(&first))
    {
        Some(i) => bail!(
            "没有找到完全相同的片段。第 {} 行的内容接近，请重新读取并核对空格、缩进和换行。",
            i + 1
        ),
        None => bail!("文件中没有该片段。文件可能已经改变，请重新读取。"),
    }
}

/// Apply exact edits in order. Returns the new text and a preview of the
/// change and of its reversal.
fn replace_in(path: &Path, original: &str, edits: &[(&str, &str)]) -> Result<[String; 3]> {
    let crlf = original.contains("\r\n") && !original.replace("\r\n", "").contains('\n');
    let endings = |s: &str| {
        if crlf {
            s.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            s.to_owned()
        }
    };
    let mut text = original.to_owned();
    let (mut forward, mut reverse) = (Vec::new(), Vec::new());
    for (i, (before, after)) in edits.iter().enumerate() {
        let (before, after) = (endings(before), endings(after));
        let step = || {
            let at = locate(&text, &before)?;
            ensure!(before != after, "替换前后内容相同，无需修改。");
            let prefix = &text[..at];
            let line = 1 + prefix.bytes().filter(|&b| b == b'\n').count();
            let column = 1 + prefix
                .rsplit('\n')
                .next()
                .unwrap_or_default()
                .chars()
                .count();
            let next = [prefix, &after, &text[at + before.len()..]].concat();
            ensure!(next.len() <= MAX_FILE as usize, "目标文件过大。");
            Ok((next, line, column))
        };
        let (next, line, column) = step().map_err(|e: anyhow::Error| {
            if edits.len() > 1 {
                anyhow::anyhow!("第 {} 处修改：{e}", i + 1)
            } else {
                e
            }
        })?;
        forward.push(edit_preview(path, line, column, &before, &after));
        reverse.push(edit_preview(path, line, column, &after, &before));
        text = next;
    }
    reverse.reverse();
    Ok([text, forward.join("\n"), reverse.join("\n")])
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

/// Expand one or more `{a,b}` groups. Models often write `*.{ts,tsx}`.
fn alternatives(pattern: &str) -> Vec<String> {
    let mut done = Vec::new();
    let mut open = vec![pattern.to_owned()];
    while let Some(p) = open.pop() {
        let group = p
            .find('{')
            .and_then(|a| p[a..].find('}').map(|n| (a, a + n)))
            .filter(|(a, b)| p[*a..*b].contains(','));
        match group {
            Some((a, b)) if open.len() + done.len() < 32 => {
                for part in p[a + 1..b].split(',') {
                    open.push(format!("{}{}{}", &p[..a], part.trim(), &p[b + 1..]));
                }
            }
            _ => done.push(p),
        }
    }
    done
}

fn matches_pattern(pattern: &str, rel: &str) -> bool {
    if pattern.is_empty() {
        return true;
    }
    if pattern.contains('{') {
        return alternatives(pattern)
            .iter()
            .any(|p| !p.contains('{') && matches_pattern(p, rel));
    }
    // `src/**/x.rs` also covers `src/x.rs`.
    if pattern.contains("**/") && matches_pattern(&pattern.replace("**/", ""), rel) {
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

/// Bounds for one recursive walk. Large dependency folders are skipped by
/// name; the clock also covers slow network drives.
const MAX_SCAN: usize = 20_000;
const MAX_DEPTH: usize = 24;
const SCAN_TIME: Duration = Duration::from_secs(4);

struct Walk {
    base: PathBuf,
    stack: Vec<(PathBuf, usize)>,
    queue: std::vec::IntoIter<(String, bool)>,
    folder: PathBuf,
    depth: usize,
    scanned: usize,
    until: Instant,
    /// Some files were not visited.
    partial: bool,
}
impl Walk {
    fn new(base: &Path, dir: &Path) -> Self {
        Self {
            base: base.to_owned(),
            stack: vec![(dir.to_owned(), 0)],
            queue: Vec::new().into_iter(),
            folder: dir.to_owned(),
            depth: 0,
            scanned: 0,
            until: Instant::now() + SCAN_TIME,
            partial: false,
        }
    }
}
impl Iterator for Walk {
    /// Full path and the `/`-separated path relative to the project.
    type Item = (PathBuf, String);
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            for (name, is_dir) in self.queue.by_ref() {
                self.scanned += 1;
                let path = self.folder.join(&name);
                if is_dir {
                    if self.depth < MAX_DEPTH {
                        self.stack.push((path, self.depth + 1));
                    } else {
                        self.partial = true;
                    }
                    continue;
                }
                if let Ok(rel) = path.strip_prefix(&self.base) {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    return Some((path, rel));
                }
            }
            if self.stack.is_empty() {
                return None;
            }
            if self.scanned >= MAX_SCAN || Instant::now() > self.until {
                self.partial = true;
                return None;
            }
            let (folder, depth) = self.stack.pop()?;
            let rel = folder.strip_prefix(&self.base).ok().and_then(Path::to_str);
            if !rel.is_some_and(|r| r.is_empty() || resolve_path(&self.base, r, false).is_ok()) {
                continue;
            }
            self.queue = files_in(&folder).unwrap_or_default().into_iter();
            (self.folder, self.depth) = (folder, depth);
        }
    }
}

/// Matching files below `dir`, relative to the project, and whether more exist.
fn find_files(base: &Path, dir: &Path, query: &str, limit: usize) -> (Vec<String>, bool) {
    let mut walk = Walk::new(base, dir);
    let mut out = Vec::new();
    let mut more = false;
    for (_, rel) in walk.by_ref() {
        if matches_pattern(query, &rel) {
            if out.len() == limit {
                more = true;
                break;
            }
            out.push(rel);
        }
    }
    out.sort();
    (out, more || walk.partial)
}

pub fn list_project_files(root: &Path, query: &str, limit: usize) -> Result<Vec<String>> {
    let base = dunce::canonicalize(root).context("找不到项目文件夹。")?;
    Ok(find_files(&base, &base, query.trim(), limit.clamp(1, 500)).0)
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
    let mut budget = 64 * 1024 * 1024u64;
    let mut hits = Vec::new();
    let mut returned = 0;
    let mut scan = |path: &Path, rel: &str| -> bool {
        let size = match fs::symlink_metadata(path) {
            Ok(m) if m.is_file() && m.len() <= MAX_FILE => m.len(),
            _ => return true,
        };
        budget = budget.saturating_sub(size);
        let Ok(body) = read(path) else { return true };
        let lines: Vec<&str> = body.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !matcher.is_match(line) {
                continue;
            }
            let hit = if opts.context_lines == 0 {
                format!("{rel}:{}: {}", i + 1, short(line, 300))
            } else {
                let lo = i.saturating_sub(opts.context_lines);
                let hi = (i + opts.context_lines + 1).min(lines.len());
                let ctx = (lo..hi)
                    .map(|j| {
                        let sep = if j == i { ":" } else { "-" };
                        format!("{rel}{sep}{}{sep} {}", j + 1, short(lines[j], 260))
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("{ctx}\n--")
            };
            returned += hit.chars().count() + 1;
            if hits.len() >= 100 || returned > MAX_VIEW {
                return false;
            }
            hits.push(hit);
        }
        budget > 0
    };
    let complete = if dir.is_file() {
        let rel = dir.strip_prefix(base)?.to_string_lossy().replace('\\', "/");
        scan(dir, &rel)
    } else {
        let mut walk = Walk::new(base, dir);
        let all = walk.by_ref().all(|(path, rel)| {
            (!opts.file_glob.is_empty() && !matches_pattern(&opts.file_glob, &rel))
                || scan(&path, &rel)
        });
        all && !walk.partial
    };
    if hits.is_empty() && complete {
        return Ok("未找到匹配项。".into());
    }
    if !complete {
        hits.push("（达到本机搜索限制，结果不完整。请缩小 path 或 file_glob 后再搜索）".into());
    }
    Ok(hits.join("\n"))
}

/// Numbered lines, and where to continue when the file goes on.
fn read_lines(text: &str, start: usize, count: usize) -> String {
    let total = text.lines().count();
    if total == 0 {
        return "（空文件）".into();
    }
    if start > total {
        return format!("（文件共 {total} 行，起始行 {start} 超出范围）");
    }
    let mut out = String::new();
    let mut size = 0;
    let mut last = start - 1;
    for (i, line) in text.lines().enumerate().skip(start - 1).take(count) {
        let row = format!("{}  {}\n", i + 1, short(line, 4000));
        size += row.chars().count();
        if size > MAX_VIEW - 200 && last >= start {
            break;
        }
        out.push_str(&row);
        last = i + 1;
    }
    if last < total {
        out.push_str(&format!(
            "（第 {start}–{last} 行，共 {total} 行。继续读取请用 start={}）",
            last + 1
        ));
    } else if start > 1 {
        out.push_str(&format!("（第 {start}–{last} 行，已到文件末尾）"));
    }
    out.trim_end().to_owned()
}

// Keep only the latest reversible replacement in the active controller.
// Full file contents are never serializable and never part of a model reply.
pub struct LastEdit {
    root: PathBuf,
    relative: String,
    /// None for a file that did not exist before.
    before: Option<zeroize::Zeroizing<String>>,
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
    fn new(
        root: PathBuf,
        relative: &str,
        before: Option<String>,
        after: String,
        preview: String,
    ) -> Self {
        let label = if before.is_some() {
            format!("撤销修改 · {relative}")
        } else {
            format!("撤销新建 · {relative}")
        };
        Self {
            root,
            relative: relative.to_owned(),
            before: before.map(zeroize::Zeroizing::new),
            after: zeroize::Zeroizing::new(after),
            preview: Approval {
                id: Uuid::new_v4(),
                tool: "undo_edit".into(),
                label,
                preview,
                question: false,
                can_run: false,
            },
        }
    }
    pub(crate) fn restore(&self, root: &Path) -> Result<()> {
        ensure!(
            root == self.root && dunce::canonicalize(root)? == root,
            "项目已切换，无法撤销。"
        );
        let target = resolve_path(root, &self.relative, false)?;
        match &self.before {
            Some(before) => replace_if_unchanged(&target, &self.after, before),
            None => read(&target).and_then(|now| {
                ensure!(now == *self.after, "文件已有新的改动。");
                Ok(fs::remove_file(&target)?)
            }),
        }
        .context("撤销失败。请检查文件是否已被修改、移动或设为只读。")
    }
}

fn replace_if_unchanged(path: &Path, expected: &str, replacement: &str) -> Result<()> {
    let encoding = open(path)?.1;
    let bytes = encoding.encode(replacement)?;
    // Larger files cannot be read back, and so not undone either. In UTF-16
    // the file takes twice the space of the text.
    ensure!(
        bytes.len() as u64 <= MAX_FILE,
        "修改后的文件超过 1 MiB，已取消。"
    );
    let mut pending = tempfile::NamedTempFile::new_in(path.parent().context("找不到目标目录。")?)?;
    pending.write_all(&bytes)?;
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
        open(path)? == (expected.to_owned(), encoding),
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
        kind: git::Kind,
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

pub(crate) struct Outcome {
    pub text: String,
    /// Shown next to the title, for example a nonzero exit code.
    pub remark: Option<String>,
    pub undo: Option<LastEdit>,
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
        let target = if name == "git_inspect" {
            check_name(path)?;
            base.join(path)
        } else {
            resolve_path(base, path, name == "create_file")?
        };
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
                let kind = git::Kind::parse(field("kind")?)?;
                let staged = v["staged"].as_bool().unwrap_or(false);
                let limit = v["limit"].as_u64().unwrap_or(15).clamp(1, 30) as u32;
                let rel_path = (path != ".").then(|| path.to_owned());
                (
                    format!("Git {} · {path}", kind.name()),
                    format!(
                        "只读查看 Git {}{}{}",
                        kind.name(),
                        if staged && kind == git::Kind::Diff {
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
                let original = read(&target)?;
                let [updated, diff, reverse_preview] =
                    replace_in(&target, &original, &[(field("before")?, field("after")?)])?;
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
                let edits = edits
                    .iter()
                    .map(|item| {
                        Ok((
                            item["before"].as_str().context("edit 缺少 before。")?,
                            item["after"].as_str().context("edit 缺少 after。")?,
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let original = read(&target)?;
                let [updated, diff, reverse_preview] = replace_in(&target, &original, &edits)?;
                (
                    format!("批量修改 ({} 处) · {path}", edits.len()),
                    diff,
                    Operation::Replace {
                        before_file: original,
                        after_file: updated,
                        reverse_preview,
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
        Ok(self.execute(answer, 120).await?.text)
    }

    pub(crate) async fn execute(self, answer: &str, command_timeout_secs: u32) -> Result<Outcome> {
        let mut undo = None;
        let mut remark = None;
        ensure!(
            dunce::canonicalize(&self.base)? == self.base,
            "工作区已改变。"
        );
        let dest = match self.action {
            Operation::GitInspect { .. } => {
                check_name(&self.path)?;
                self.base.join(&self.path)
            }
            Operation::Create(_) => resolve_path(&self.base, &self.path, true)?,
            _ => resolve_path(&self.base, &self.path, false)?,
        };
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
                ensure!(dest.is_dir(), "需要一个文件夹。");
                let (mut files, more) = find_files(&self.base, &dest, &pattern, max_results);
                if files.is_empty() && !more {
                    files.push("未找到匹配文件。".into());
                }
                if more {
                    files.push("（还有未列出的文件，请缩小 path 或 pattern）".into());
                }
                files.join("\n")
            }
            Operation::GitInspect {
                kind,
                path,
                staged,
                limit,
            } => {
                let text = git::inspect(&self.base, kind, path.as_deref(), staged, limit).await?;
                crate::command::clip(&redact(&text), MAX_TOOL_RESULT)
            }
            Operation::Read(start, n) => {
                let (text, encoding) = open(&dest)?;
                let mut view = read_lines(&text, start, n);
                if let Some(name) = encoding.note() {
                    view.push_str(&format!("\n（文件编码为 {name}，修改时保持不变）"));
                }
                view
            }
            Operation::Search(opts) => search(&self.base, &dest, &opts)?,
            Operation::Create(text) => {
                let parent = dest.parent().context("缺少目录")?;
                if !parent.exists() {
                    fs::create_dir_all(parent).context("无法创建父目录。")?;
                }
                let mut f = tempfile::NamedTempFile::new_in(parent)?;
                f.write_all(text.as_bytes())?;
                f.as_file().sync_all()?;
                f.persist_noclobber(&dest)
                    .context("该路径已有文件，未覆盖。")?;
                let preview = format!(
                    "{}\n\n删除本轮新建的文件（{} 行）。文件已有其他改动时不会删除。",
                    dest.display(),
                    text.lines().count()
                );
                undo = Some(LastEdit::new(self.base, &self.path, None, text, preview));
                format!("已创建 {}。", self.path)
            }
            Operation::Replace {
                before_file,
                after_file,
                reverse_preview,
            } => {
                replace_if_unchanged(&dest, &before_file, &after_file)?;
                undo = Some(LastEdit::new(
                    self.base,
                    &self.path,
                    Some(before_file),
                    after_file,
                    reverse_preview,
                ));
                format!("已更新 {}。", self.path)
            }
            Operation::Command(cmd) => {
                let report =
                    crate::command::run_shell(&self.base, &cmd, command_timeout_secs).await?;
                remark = report.remark;
                report.text
            }
            Operation::Question => {
                ensure!(
                    !answer.trim().is_empty() && answer.len() <= 8192 && !has_plan_key(answer),
                    "回复为空、过长或含有密钥。"
                );
                answer.trim().to_owned()
            }
        };
        Ok(Outcome {
            text: short(&redact(&result), MAX_TOOL_RESULT),
            remark,
            undo,
        })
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
        let receipt = multi.execute("", 60).await?.undo;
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
        Ok(())
    }

    #[tokio::test]
    async fn results_are_project_relative_and_say_when_they_are_partial() -> Result<()> {
        let d = tempfile::tempdir()?;
        let base = dunce::canonicalize(d.path())?;
        fs::create_dir_all(base.join("web/src/ui"))?;
        for name in ["a.ts", "b.tsx", "c.css"] {
            fs::write(base.join("web/src/ui").join(name), "needle\n")?;
        }
        fs::write(base.join("web/src/main.ts"), "first\nneedle\n")?;
        let long = (1..=450).map(|i| format!("row {i}\n")).collect::<String>();
        fs::write(base.join("long.txt"), long)?;
        let run = async |name: &str, args: Value| {
            Proposal::new(Mode::AutoRead, &base, name, &args.to_string())?
                .run("")
                .await
        };
        // Paths can be passed straight to read_file.
        let found = run(
            "find_files",
            json!({"path":"web/src","pattern":"**/*.{ts,tsx}"}),
        )
        .await?;
        assert_eq!(found, "web/src/main.ts\nweb/src/ui/a.ts\nweb/src/ui/b.tsx");
        let some = run("find_files", json!({"pattern":"web/","max_results":2})).await?;
        assert!(some.lines().count() == 3 && some.contains("未列出"));
        let one = run(
            "search_text",
            json!({"path":"web/src/main.ts","query":"needle"}),
        )
        .await?;
        assert_eq!(one, "web/src/main.ts:2: needle");
        let glob = run("search_text", json!({"query":"needle","file_glob":"*.css"})).await?;
        assert_eq!(glob, "web/src/ui/c.css:1: needle");
        let page = run("read_file", json!({"path":"long.txt"})).await?;
        assert!(page.starts_with("1  row 1\n") && page.contains("共 450 行"));
        assert!(page.ends_with("start=181）"));
        let end = run("read_file", json!({"path":"long.txt","start":449})).await?;
        assert!(end.contains("450  row 450") && end.contains("末尾"));
        let past = run("read_file", json!({"path":"long.txt","start":900})).await?;
        assert!(past.contains("共 450 行") && past.contains("超出范围"));
        Ok(())
    }

    #[test]
    fn wide_lines_page_instead_of_being_cut() {
        let text = (1..=40)
            .map(|i| format!("{i}:{}\n", "宽".repeat(1500)))
            .collect::<String>();
        let page = read_lines(&text, 1, 500);
        assert!(page.chars().count() <= MAX_TOOL_RESULT);
        let next = page.rsplit("start=").next().unwrap();
        let next: usize = next.trim_end_matches('）').parse().unwrap();
        assert!(next > 2 && read_lines(&text, next, 500).contains(&format!("{next}  {next}:")));
    }

    #[test]
    fn only_real_device_names_are_reserved() {
        for name in ["com1", "COM9.txt", "lpt3", "nul", "Aux.c", "con"] {
            assert!(device_name(name), "{name}");
        }
        for name in [
            "comp.py",
            "comm.rs",
            "command",
            "lpta",
            "console.log",
            "com10",
        ] {
            assert!(!device_name(name), "{name}");
        }
    }

    /// `.git` may also be reachable as `GIT~1`.
    #[test]
    fn links_and_short_names_cannot_reach_protected_files() -> Result<()> {
        let d = tempfile::tempdir()?;
        let base = dunce::canonicalize(d.path())?;
        fs::create_dir(base.join(".git"))?;
        fs::write(base.join(".git/config"), "x")?;
        assert!(check_real(&base, &base.join(".git/config")).is_err());
        assert!(check_real(&base, &base).is_ok());
        assert!(check_real(&base.join(".git"), &base).is_err());
        #[cfg(windows)]
        if base.join("GIT~1").exists() {
            assert!(resolve_path(&base, "GIT~1/config", false).is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn gbk_files_are_found_read_and_edited_in_place() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = dunce::canonicalize(tmp.path())?;
        let file = base.join("旧项目.c");
        let old = Encoding::Gbk.encode("// 能量单位\r\nint 数 = 1;\r\n")?;
        fs::write(&file, &old)?;
        let run =
            |name: &str, args: Value| Proposal::new(Mode::Yolo, &base, name, &args.to_string());
        let text = run("search_text", json!({"query":"能量"}))?.run("").await?;
        assert!(text.contains("旧项目.c:1"));
        let text = run("read_file", json!({"path":"旧项目.c"}))?
            .run("")
            .await?;
        assert!(text.contains("能量单位") && text.contains("GBK"));
        let edit = json!({"path":"旧项目.c","before":"数 = 1","after":"数 = 2"});
        let undo = run("replace_text", edit)?.execute("", 30).await?.undo;
        let new = Encoding::Gbk.encode("// 能量单位\r\nint 数 = 2;\r\n")?;
        assert_eq!(fs::read(&file)?, new);
        undo.unwrap().restore(&base)?;
        assert_eq!(fs::read(&file)?, old);
        Ok(())
    }

    /// The size limit counts bytes on disk, and a larger file could not be
    /// read again for the undo.
    #[test]
    fn an_edit_may_not_grow_a_file_beyond_what_can_be_read() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("wide.txt");
        let text = format!("\u{feff}{}END", "a".repeat(520_000));
        let old = Encoding::Utf16Le.encode(&text)?;
        fs::write(&file, &old)?;
        let fits = text.replace("END", "ENDE");
        let large = text.replace("END", &"b".repeat(5_000));
        let error = replace_if_unchanged(&file, &text, &large).unwrap_err();
        assert!(error.to_string().contains("1 MiB"));
        assert_eq!(fs::read(&file)?, old);
        replace_if_unchanged(&file, &text, &fits)?;
        assert_eq!(read(&file)?, fits);
        Ok(())
    }

    #[tokio::test]
    async fn a_created_file_can_be_undone_until_it_changes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = dunce::canonicalize(tmp.path())?;
        let file = base.join("new.txt");
        let args = json!({"path":"new.txt","content":"one\n"}).to_string();
        let create = || Proposal::new(Mode::Yolo, &base, "create_file", &args);
        let undo = create()?.execute("", 30).await?.undo.unwrap();
        assert!(undo.preview.label.contains("撤销新建"));
        fs::write(&file, "one\ntwo\n")?;
        assert!(undo.restore(&base).is_err() && file.exists());
        fs::write(&file, "one\n")?;
        undo.restore(&base)?;
        assert!(!file.exists());
        Ok(())
    }

    #[test]
    fn failed_replacements_explain_what_to_correct() {
        let text = "fn a() {\n    let x = 1;\n}\nlet x = 1;\n";
        let why = |fragment| locate(text, fragment).unwrap_err().to_string();
        assert!(why("let x = 1;").contains("2 次"));
        assert!(why("\tlet  x = 1;\n}").contains("第 2 行"));
        assert!(why("missing").contains("重新读取"));
        assert_eq!(locate(text, "fn a()").unwrap(), 0);
    }
}
