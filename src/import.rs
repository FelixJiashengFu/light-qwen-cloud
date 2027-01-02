//! Read-only import of the selected project's Qwen Code transcripts.
//!
//! The two layouts differ in both their project names and message schemas.
//! Directory names are lossy, so they only locate candidates. We also verify
//! the recorded cwd and rebuild the active parent chain before displaying text.
//! https://github.com/QwenLM/qwen-code/blob/v0.32.0/packages/core/src/config/storage.ts
//! https://github.com/QwenLM/qwen-code/blob/v1.0.0-preview.2/packages/core/src/sessions/utils/session-utils.ts
use crate::{
    access::redact,
    model::{Conversation, MODELS, Message, Role, short},
};
use anyhow::{Context, Result, ensure};
use directories::BaseDirs;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    hash::{DefaultHasher, Hasher},
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use uuid::Uuid;

const MAX_LOG: u64 = 12 * 1024 * 1024;
const MAX_VISIBLE: usize = 3 * 1024 * 1024;
const MAX_SCAN: u64 = 128 * 1024 * 1024;
const MAX_MESSAGES: usize = 10_000;

#[derive(Clone, Debug)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub source: String,
    pub updated: i64,
    pub count: usize,
    pub preview: String,
    file: Transcript,
    project: PathBuf,
    fingerprint: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    Stable,
    Preview,
}

#[derive(Debug, Clone)]
struct Transcript {
    root: PathBuf,
    layout: Layout,
    name: String,
    id: Uuid,
}

fn current_project(project: &Path) -> Result<PathBuf> {
    ensure!(
        project.is_absolute() && project.is_dir(),
        "请先选择有效的本机项目目录。"
    );
    let path = dunce::canonicalize(project)?;
    ensure!(
        path.parent().is_some() && path.to_str().is_some(),
        "请指定具体的项目目录。"
    );
    Ok(path)
}

fn bucket(path: &str, layout: Layout) -> String {
    let name = if cfg!(windows) && layout == Layout::Stable {
        path.to_lowercase()
    } else {
        path.to_owned()
    };
    // JavaScript's non-unicode regexp replaces each UTF-16 code unit.
    let mut id: String = name
        .encode_utf16()
        .map(|c| {
            if c <= 127 && (c as u8).is_ascii_alphanumeric() {
                c as u8 as char
            } else {
                '-'
            }
        })
        .collect();
    if layout == Layout::Preview && id.len() > 200 {
        let hash = name
            .encode_utf16()
            .fold(5381_i32, |value, unit| value.wrapping_mul(33) ^ unit as i32);
        let mut n = hash.unsigned_abs();
        let mut suffix = Vec::new();
        loop {
            suffix.push(char::from_digit(n % 36, 36).unwrap());
            n /= 36;
            if n == 0 {
                break;
            }
        }
        id.truncate(200);
        id.push('-');
        id.extend(suffix.into_iter().rev());
    }
    id
}

fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.is_symlink()
}

fn location(root: &Path, project: &Path, layout: Layout) -> Result<PathBuf> {
    ensure!(root.is_absolute(), "配置目录必须是绝对路径。");
    let key = bucket(project.to_str().context("项目路径无法识别。")?, layout);
    let mut dir = root.to_path_buf();
    for piece in [
        "",
        "projects",
        key.as_str(),
        if layout == Layout::Stable {
            "chats"
        } else {
            ""
        },
    ] {
        if !piece.is_empty() {
            dir.push(piece)
        }
        let meta = fs::symlink_metadata(&dir)?;
        ensure!(plain(&meta) && meta.is_dir(), "跳过链接或非标准目录。");
    }
    ensure!(
        dunce::canonicalize(&dir)?.starts_with(dunce::canonicalize(root)?),
        "会话路径已改变。"
    );
    Ok(dir)
}

fn matching_cwd(cwd: &str, project: &Path) -> bool {
    // Never dereference paths supplied by a transcript, including UNC paths.
    let cwd = dunce::simplified(Path::new(cwd));
    cwd.is_absolute()
        && (cwd == project
            || (cfg!(windows) && cwd.as_os_str().eq_ignore_ascii_case(project.as_os_str())))
}

fn visible_text(row: &Value, layout: Layout) -> Option<(Role, String)> {
    if row["isMeta"] == true
        || row["isCompactSummary"] == true
        || row["isSidechain"] == true
        || !row["agentId"].is_null()
        || !row["toolUseResult"].is_null()
    {
        return None;
    }
    // Qwen Code before 0.22 did not record where a message came from.
    let unmarked = row["provenance"].is_null()
        && row["subtype"].is_null()
        && !row["message"]["parts"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|p| p.get("functionResponse").is_some()));
    let msg = &row["message"];
    let who = match (row["type"].as_str()?, msg["role"].as_str()?, layout) {
        ("user", "user", Layout::Stable) if unmarked || row["provenance"] == "real_user" => {
            Role::User
        }
        ("assistant", "model", Layout::Stable)
            if unmarked || row["provenance"] == "assistant_output" =>
        {
            Role::Assistant
        }
        ("user", "user", Layout::Preview) if row["origin"]["kind"] == "human" => Role::User,
        ("assistant", "assistant", Layout::Preview) => Role::Assistant,
        _ => return None,
    };
    let payload = if layout == Layout::Stable {
        &msg["parts"]
    } else {
        &msg["content"]
    };
    let text = if who == Role::User
        && layout == Layout::Preview
        && row["humanInput"]["text"].is_string()
    {
        row["humanInput"]["text"].as_str()?.to_owned()
    } else if let Some(raw) = payload.as_str() {
        raw.to_owned()
    } else {
        payload
            .as_array()?
            .iter()
            .filter_map(|p| {
                if p["thought"] == true
                    || p["thinking"] == true
                    || p.get("functionCall").is_some()
                    || p.get("functionResponse").is_some()
                    || p.get("toolUse").is_some()
                    || p.get("toolResult").is_some()
                {
                    return None;
                }
                if !(p["type"] == "text" || (p["type"].is_null() && layout == Layout::Stable)) {
                    return None;
                }
                p["text"].as_str()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let text = text.trim();
    if text.is_empty() || text.starts_with("<system-reminder>") {
        return None;
    }
    Some((who, redact(text)))
}
struct Node {
    parent: Option<Uuid>,
    message: Option<Message>,
}

fn parse(bytes: &[u8], source: &Transcript, project: &Path, modified: i64) -> Result<Vec<Message>> {
    let mut chain = HashMap::new();
    let mut latest = None;
    let mut explicit = None;
    let mut total = 0;
    let mut torn = false;
    // Such a line can also end inside a character.
    let text = String::from_utf8_lossy(bytes);
    let lines = text.trim_start_matches('\u{feff}').lines();
    for line in lines.filter(|s| !s.trim().is_empty()) {
        // A session that was killed while writing ends in a torn line. Qwen
        // Code skips such lines as well.
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            torn = true;
            continue;
        };
        if let Some(sid) = row["sessionId"].as_str() {
            ensure!(Uuid::parse_str(sid)? == source.id, "记录编号不一致。")
        }
        if let Some(cwd) = row["cwd"].as_str() {
            ensure!(matching_cwd(cwd, project), "会话属于其他项目。")
        }
        if row["type"] == "workspace-directories" {
            if let Some(cwd) = row["directories"][0].as_str() {
                ensure!(matching_cwd(cwd, project), "初始工作区不匹配。")
            }
            continue;
        }
        if row["type"] == "active-leaf" {
            explicit = Some(row["leafUuid"].as_str().map(Uuid::parse_str).transpose()?);
            continue;
        }
        if row["isSidechain"] == true || !row["agentId"].is_null() {
            continue;
        }
        let Some(uid) = row["uuid"].as_str() else {
            continue;
        };
        let uid = Uuid::parse_str(uid)?;
        let parent = row["parentUuid"]
            .as_str()
            .map(Uuid::parse_str)
            .transpose()?;
        let message = if let Some((role, text)) = visible_text(&row, source.layout) {
            ensure!(
                row["cwd"].is_string() && row["sessionId"].is_string(),
                "记录缺少项目或会话编号。"
            );
            total += text.len();
            ensure!(total <= MAX_VISIBLE, "对话正文超过 3 MiB。");
            let timestamp = row["timestamp"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.timestamp_millis())
                .or(row["timestamp"].as_i64())
                .unwrap_or(modified);
            Some(Message {
                role,
                text,
                at: timestamp,
                detail: String::new(),
                reasoning: String::new(),
                reply: false,
            })
        } else {
            None
        };
        ensure!(
            chain.len() < 50_000 && chain.insert(uid, Node { parent, message }).is_none(),
            "消息索引无效。"
        );
        latest = Some(uid);
    }
    let mut cursor = explicit.unwrap_or(latest);
    let mut messages = Vec::new();
    let mut visited = HashSet::new();
    while let Some(id) = cursor {
        // Keep what follows a lost line; a loop is never valid.
        if torn && !visited.contains(&id) && !chain.contains_key(&id) {
            break;
        }
        visited.insert(id);
        let node = chain
            .remove(&id)
            .context("当前分支缺少父消息或存在循环。")?;
        if let Some(message) = node.message {
            ensure!(messages.len() < MAX_MESSAGES, "会话消息数超过 10,000。");
            messages.push(message)
        }
        cursor = node.parent;
    }
    messages.reverse();
    ensure!(
        messages.iter().any(|m| m.role == Role::User),
        "没有可导入的用户消息。"
    );
    Ok(messages)
}

fn read(file: &Transcript, project: &Path) -> Result<(u64, Vec<Message>)> {
    let path = location(&file.root, project, file.layout)?.join(&file.name);
    let meta = fs::symlink_metadata(&path)?;
    ensure!(
        meta.is_file() && plain(&meta) && meta.len() <= MAX_LOG,
        "会话文件无效或大于 12 MiB。"
    );
    let stamp = meta.modified()?.duration_since(UNIX_EPOCH)?.as_millis() as i64;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_LOG + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == meta.len(), "会话文件有变化，请刷新。");
    let mut fingerprint = DefaultHasher::new();
    fingerprint.write(&bytes);
    Ok((fingerprint.finish(), parse(&bytes, file, project, stamp)?))
}

fn discover_in(project: &Path, roots: Vec<PathBuf>) -> Result<Vec<Candidate>> {
    let project = current_project(project)?;
    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    for root in roots {
        for layout in [Layout::Stable, Layout::Preview] {
            let Ok(dir) = location(&root, &project, layout) else {
                continue;
            };
            if !seen.insert(dunce::canonicalize(&dir)?) {
                continue;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.take(4096).flatten() {
                let Ok(name) = e.file_name().into_string() else {
                    continue;
                };
                let Some(stem) = name.strip_suffix(".jsonl").filter(|s| s.len() == 36) else {
                    continue;
                };
                let Ok(id) = Uuid::parse_str(stem) else {
                    continue;
                };
                let Ok(m) = fs::symlink_metadata(e.path()) else {
                    continue;
                };
                if !plain(&m) || !m.is_file() || m.len() > MAX_LOG {
                    continue;
                }
                paths.push((
                    m.modified().unwrap_or(UNIX_EPOCH),
                    m.len(),
                    Transcript {
                        root: root.clone(),
                        layout,
                        name,
                        id,
                    },
                ));
            }
        }
    }
    paths.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    let mut budget = MAX_SCAN;
    let mut found = Vec::new();
    for (_, size, file) in paths.into_iter().take(512) {
        if size > budget {
            continue;
        }
        budget -= size;
        let Ok((fingerprint, messages)) = read(&file, &project) else {
            continue;
        };
        let title = messages
            .iter()
            .find(|m| m.role == Role::User)
            .unwrap()
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let last = messages.last().unwrap();
        found.push(Candidate {
            id: file.id.to_string(),
            title: short(&title, 46),
            source: match file.layout {
                Layout::Stable => "Qwen Code 0.32",
                Layout::Preview => "Qwen Code 1.0 预览版",
            }
            .into(),
            updated: last.at,
            count: messages.len(),
            preview: short(&last.text, 240),
            file,
            project: project.clone(),
            fingerprint,
        });
    }
    found.sort_by_key(|c| std::cmp::Reverse(c.updated));
    Ok(found)
}

/// Enumerate only when the user opens the Qwen Code import dialog.
pub fn discover(project: &Path) -> Result<Vec<Candidate>> {
    let mut roots = Vec::new();
    if let Some(dirs) = BaseDirs::new() {
        roots.push(dirs.home_dir().join(".qwen"))
    }
    if let Some(root) = env::var_os("QWEN_HOME") {
        roots.push(root.into())
    }
    #[cfg(windows)]
    if let Some(root) = env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(root).join("QwenCodeStable/profile"))
    }
    discover_in(project, roots)
}

/// Read the approved transcript again. A changed log must be previewed anew.
/// The new conversation is independent and cannot write to the CLI transcript.
pub fn load(project: &Path, candidate: &Candidate, model: &str) -> Result<Conversation> {
    let project = current_project(project)?;
    ensure!(project == candidate.project, "项目已切换，请重新选择会话。");
    ensure!(MODELS.contains(&model), "请选择个人套餐支持的模型。");
    let (stamp, messages) = read(&candidate.file, &project)?;
    ensure!(
        stamp == candidate.fingerprint,
        "原会话已变化，请刷新后重新确认。"
    );
    let mut result = Conversation::new(Some(project), model);
    let first = messages
        .iter()
        .find(|m| m.role == Role::User)
        .context("没有可导入的用户消息。")?;
    result.heading(&first.text);
    result.imported_from = Some(candidate.file.id.to_string());
    result.messages = messages;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn layout(root: &Path, project: &Path, id: Uuid, fmt: Layout) -> Result<PathBuf> {
        let mut dir = root
            .join("projects")
            .join(bucket(project.to_str().unwrap(), fmt));
        if fmt == Layout::Stable {
            dir.push("chats")
        }
        fs::create_dir_all(&dir)?;
        Ok(dir.join(format!("{id}.jsonl")))
    }

    fn row(
        project: &Path,
        id: Uuid,
        uid: Uuid,
        parent: Option<Uuid>,
        ty: &str,
        body: Value,
    ) -> Value {
        let mut record = json!({"type":ty,"cwd":project,"sessionId":id,"uuid":uid,"parentUuid":parent,"timestamp":"2026-12-28T00:00:00Z"});
        record
            .as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        record
    }
    fn stable_user(project: &Path, id: Uuid, uid: Uuid) -> Value {
        row(
            project,
            id,
            uid,
            None,
            "user",
            json!({"provenance":"real_user","message":{"role":"user",
            "parts":[{"text":"说明项目 sk-sp-sample0000000000"},{"functionCall":{"name":"example"}}]}}),
        )
    }
    fn write_rows(path: &Path, rows: &[Value]) -> Result<Vec<u8>> {
        let mut file = fs::File::create(path)?;
        for row in rows {
            writeln!(file, "{row}")?
        }
        drop(file);
        Ok(fs::read(path)?)
    }

    #[test]
    fn stable_selects_visible_text_and_rechecks_preview() -> Result<()> {
        let d = tempfile::tempdir()?;
        let project = dunce::canonicalize(d.path())?;
        let profile = project.join("profile");
        let sid = Uuid::new_v4();
        let p = layout(&profile, &project, sid, Layout::Stable)?;
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let lines = [
            stable_user(&project, sid, a),
            row(
                &project,
                sid,
                b,
                Some(a),
                "system",
                json!({"provenance":"system","message":{"role":"user","parts":[{"text":"system!"}]}}),
            ),
            row(
                &project,
                sid,
                c,
                Some(b),
                "assistant",
                json!({"provenance":"assistant_output","message":{"role":"model",
               "parts":[{"text":"hidden","thought":true},{"text":"结果"},{"functionCall":{"name":"edit"}}]}}),
            ),
            row(
                &project,
                sid,
                Uuid::new_v4(),
                Some(c),
                "tool_result",
                json!({"provenance":"tool_result","message":{"role":"user","parts":[{"text":"private result"}]}}),
            ),
        ];
        let original = write_rows(&p, &lines)?;
        let items = discover_in(&project, vec![profile.clone(), profile])?;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "说明项目 [密钥已隐藏]");
        assert_eq!(items[0].preview, "结果");
        let imported = load(&project, &items[0], "auto")?;
        assert_ne!(imported.id, sid);
        assert_eq!(imported.imported_from, Some(sid.to_string()));
        assert_eq!(imported.messages.len(), 2);
        assert_eq!(imported.messages[0].role, Role::User);
        assert_eq!(imported.messages[1].text, "结果");
        assert_eq!(imported.usage.total(), 0);
        assert_eq!(fs::read(&p)?, original);
        let other = tempfile::tempdir()?;
        assert!(load(other.path(), &items[0], "auto").is_err());
        let mut changed = lines;
        changed[2]["message"]["parts"][1]["text"] = json!("变化");
        write_rows(&p, &changed)?;
        assert!(load(&project, &items[0], "auto").is_err());
        Ok(())
    }

    #[test]
    fn preview_uses_active_leaf_and_original_human_input() -> Result<()> {
        let d = tempfile::tempdir()?;
        let project = dunce::canonicalize(d.path())?;
        let profile = project.join("profile");
        let sid = Uuid::new_v4();
        let p = layout(&profile, &project, sid, Layout::Preview)?;
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let assistant = |uid, parent, text| {
            row(
                &project,
                sid,
                uid,
                Some(parent),
                "assistant",
                json!({"message":{"role":"assistant","content":[
            {"type":"thinking","text":"hidden"},{"type":"tool_use","name":"Write"},{"type":"text","text":text}]}}),
            )
        };
        let mut lines = vec![
            json!({"type":"workspace-directories","sessionId":sid,"directories":[project]}),
            row(
                &project,
                sid,
                a,
                None,
                "user",
                json!({"origin":{"kind":"human"},"humanInput":{"text":"最初的任务"},
                "message":{"role":"user","content":[{"type":"text","text":"expanded system material"}]}}),
            ),
            row(
                &project,
                sid,
                b,
                Some(a),
                "user",
                json!({"message":{"role":"user","content":[{"type":"tool_result","content":"discard"}]}}),
            ),
            assistant(c, b, "保留的回复"),
            assistant(Uuid::new_v4(), a, "discarded branch"),
            json!({"type":"active-leaf","sessionId":sid,"leafUuid":c}),
        ];
        let mut side = assistant(Uuid::new_v4(), c, "subagent");
        side["isSidechain"] = json!(true);
        lines.push(side);
        write_rows(&p, &lines)?;
        let items = discover_in(&project, vec![profile.clone()])?;
        assert_eq!(items.len(), 1);
        let imported = load(&project, &items[0], "qwen4-max")?;
        assert_eq!(imported.messages.len(), 2);
        assert_eq!(imported.messages[0].text, "最初的任务");
        assert_eq!(imported.messages[1].text, "保留的回复");
        lines[5]["leafUuid"] = Value::Null;
        write_rows(&p, &lines)?;
        assert!(discover_in(&project, vec![profile])?.is_empty());
        Ok(())
    }

    #[test]
    fn does_not_mix_project_collisions_or_trust_filename() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = dunce::canonicalize(d.path())?;
        let project = root.join("a.b");
        let other = root.join("a-b");
        let profile = root.join("profile");
        fs::create_dir(&project)?;
        fs::create_dir(&other)?;
        let sid = Uuid::new_v4();
        let p = layout(&profile, &project, sid, Layout::Stable)?;
        assert_eq!(layout(&profile, &other, sid, Layout::Stable)?, p);
        let uid = Uuid::new_v4();
        let valid = stable_user(&project, sid, uid);
        write_rows(&p, std::slice::from_ref(&valid))?;
        assert!(discover_in(&other, vec![profile.clone()])?.is_empty());
        assert_eq!(discover_in(&project, vec![profile.clone()])?.len(), 1);
        for (key, value) in [
            ("sessionId", json!(Uuid::new_v4())),
            ("parentUuid", json!(uid)),
            ("cwd", Value::Null),
            ("isMeta", json!(true)),
            ("isSidechain", json!(true)),
            ("provenance", json!("system")),
        ] {
            let mut bad = valid.clone();
            bad[key] = value;
            write_rows(&p, &[bad])?;
            assert!(
                discover_in(&project, vec![profile.clone()])?.is_empty(),
                "{key}"
            );
        }
        fs::write(&p, "{bad")?;
        assert!(discover_in(&project, vec![profile.clone()])?.is_empty());
        fs::File::create(&p)?.set_len(MAX_LOG + 1)?;
        assert!(discover_in(&project, vec![profile.clone()])?.is_empty());
        fs::remove_file(&p)?;
        write_rows(&p.with_file_name("not-a-session.jsonl"), &[valid])?;
        assert!(discover_in(&project, vec![profile])?.is_empty());
        Ok(())
    }

    #[test]
    fn older_and_interrupted_sessions_are_listed() -> Result<()> {
        let d = tempfile::tempdir()?;
        let project = dunce::canonicalize(d.path())?;
        let profile = project.join("profile");
        let sid = Uuid::new_v4();
        let p = layout(&profile, &project, sid, Layout::Stable)?;
        let [a, b, c, d] = [(); 4].map(|_| Uuid::new_v4());
        let mut user = stable_user(&project, sid, a);
        user.as_object_mut().unwrap().remove("provenance");
        let body = |role: &str, parts: Value| json!({"message":{"role":role,"parts":parts}});
        let rows = [
            user,
            row(
                &project,
                sid,
                b,
                Some(a),
                "assistant",
                body("model", json!([{"text":"旧版回复"}])),
            ),
            row(
                &project,
                sid,
                c,
                Some(b),
                "user",
                body(
                    "user",
                    json!([{"functionResponse":{"name":"edit"}},{"text":"private"}]),
                ),
            ),
            row(
                &project,
                sid,
                d,
                Some(c),
                "user",
                body("user", json!([{"text":"继续"}])),
            ),
        ];
        write_rows(&p, &rows)?;
        let text = |items: &[Candidate]| -> Result<Vec<String>> {
            Ok(load(&project, &items[0], "auto")?
                .messages
                .into_iter()
                .map(|m| m.text)
                .collect())
        };
        let items = discover_in(&project, vec![profile.clone()])?;
        assert_eq!(text(&items)?[1..], ["旧版回复", "继续"]);
        // A torn last line, and then a torn line in the middle of the chain.
        let mut raw = rows.iter().map(|r| format!("{r}\n")).collect::<String>();
        raw.push_str("{\"type\":\"assistant\",\"uu");
        // Once between two characters, and once inside one.
        for end in [&b""[..], "中".as_bytes().split_at(2).0] {
            fs::write(&p, [raw.as_bytes(), end].concat())?;
            assert_eq!(
                text(&discover_in(&project, vec![profile.clone()])?)?.len(),
                3
            );
        }
        fs::write(&p, raw.replacen("\"parts\":[{\"functionResponse", "x", 1))?;
        assert_eq!(text(&discover_in(&project, vec![profile])?)?, ["继续"]);
        Ok(())
    }

    #[test]
    fn utf16_bucket_matches_cli() {
        assert_eq!(bucket("X:/新💡", Layout::Preview), "X-----");
        let long = "a".repeat(201);
        assert!(bucket(&long, Layout::Preview).starts_with(&format!("{}-", "a".repeat(200))));
        assert_eq!(bucket(&long, Layout::Stable), long);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_linked_transcript() -> Result<()> {
        let d = tempfile::tempdir()?;
        let project = dunce::canonicalize(d.path())?;
        let profile = project.join("profile");
        let sid = Uuid::new_v4();
        let outside = project.join("original");
        write_rows(&outside, &[stable_user(&project, sid, Uuid::new_v4())])?;
        let p = layout(&profile, &project, sid, Layout::Stable)?;
        std::os::unix::fs::symlink(outside, p)?;
        assert!(discover_in(&project, vec![profile])?.is_empty());
        Ok(())
    }
}
