//! Native Rust MCP App server for Antigravity (stdio JSON-RPC 2.0).
//!
//! Security boundary:
//! - Host assistant tools (`qwen_open`, `qwen_draft`, `qwen_status`, `qwen_read`,
//!   `qwen_interrupt`, `qwen_models`) can NEVER send turns, enable YOLO, approve
//!   writes/commands, or read raw API keys.
//! - The interactive side-pane / global MCP App communicates strictly through
//!   the app-only `qwen_panel_rpc` tool (`_meta.ui.visibility = ["app"]`).
//!   Hosts may ignore that hint and show the tool to a model, so each call must
//!   also carry the token that only the served panel page contains.
use crate::{
    access::{Access, has_plan_key, redact},
    actions::excerpt::Excerpt,
    cloud::scrub_error,
    controller::Controller,
    model::{MODELS, Thinking},
    panel::Panel,
    storage::{Store, atomic_write},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError},
    thread,
    time::Duration,
};
use uuid::Uuid;
use zeroize::Zeroize;

pub const APP_URI: &str = "ui://light-qwen-cloud/app.html";
pub const APP_MIME: &str = "text/html;profile=mcp-app";
pub const SESSION_ID: &str = "antigravity";
const SUPPORTED_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The only protocol version with JSON-RPC batches. Later ones removed them.
const BATCH_VERSION: &str = "2025-03-26";
const MAX_LINE: usize = 2 * 1024 * 1024;
const EMBEDDED_APP_HTML: &str = include_str!("../antigravity/app/dist/app.html");
const TOKEN_SLOT: &str = "__LQC_PANEL_TOKEN__";
const TOKEN_FILE: &str = "panel-token";

/// Kept in the data folder, so that a page the host has cached still works
/// after this process restarts.
fn saved_token(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join(TOKEN_FILE)).ok()?;
    let token = text.trim();
    (token.len() == 32
        && token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    .then(|| token.to_owned())
}

/// Takes the same time wherever the first difference is.
fn same_token(expected: &str, given: &str) -> bool {
    expected.len() == given.len()
        && expected
            .bytes()
            .zip(given.bytes())
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn load_app_html() -> String {
    if let Ok(path) = std::env::var("LIGHT_QWEN_APP_HTML")
        && !path.trim().is_empty()
        && let Ok(html) = std::fs::read_to_string(path)
        && !html.trim().is_empty()
    {
        return html;
    }
    EMBEDDED_APP_HTML.to_owned()
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "qwen_open",
            "title": "Light QwenCloud",
            "description": "Open the interactive Light QwenCloud workspace in the Antigravity side pane or full page. Optionally bind a workspace folder or stage a draft (never auto-sends or enables YOLO).",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "workspace": { "type": "string", "description": "Optional absolute project directory path to bind when idle." },
                    "model": { "type": "string", "description": "Optional model id from the Individual Token Plan list." },
                    "draft": { "type": "string", "description": "Optional task text staged into the draft box for user review (never auto-sent)." },
                    "tab": { "type": "string", "enum": ["chat", "files", "git", "history", "usage", "settings"], "description": "Optional initial view tab." }
                }
            },
            "_meta": {
                "ui": { "resourceUri": APP_URI },
                "com.google.antigravity/ui": {
                    "entrypoints": [
                        { "type": "aux_pane", "title": "Light QwenCloud", "hideFloatingComposer": true },
                        { "type": "global", "title": "Light QwenCloud" }
                    ]
                }
            }
        },
        {
            "name": "qwen_draft",
            "title": "Stage QwenCloud draft",
            "description": "Stage a task prompt (plus optional project file excerpts) inside Light QwenCloud for the user to review and send manually. Never spends credits automatically.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["text"],
                "properties": {
                    "text": { "type": "string", "description": "Prompt draft for the user to review (must not contain API keys)." },
                    "workspace": { "type": "string", "description": "Optional absolute project path to bind first when idle." },
                    "files": {
                        "type": "array",
                        "maxItems": 8,
                        "description": "Optional project-relative file excerpts appended safely to the draft.",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["path"],
                            "properties": {
                                "path": { "type": "string" },
                                "startLine": { "type": "integer", "minimum": 1 },
                                "endLine": { "type": "integer", "minimum": 1 }
                            }
                        }
                    }
                }
            }
        },
        {
            "name": "qwen_status",
            "title": "QwenCloud status",
            "description": "Inspect the current Light QwenCloud project, model, reasoning effort, permission mode, busy state, usage, Git branch, pending approval, and transcript sharing status.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": { "type": "object", "additionalProperties": false, "properties": {} }
        },
        {
            "name": "qwen_read",
            "title": "Read shared QwenCloud transcript",
            "description": "Read the latest visible user/assistant turns from Light QwenCloud ONLY when the user has explicitly toggled '共享正文给 Antigravity' on inside the panel.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": { "type": "object", "additionalProperties": false, "properties": {} }
        },
        {
            "name": "qwen_interrupt",
            "title": "Stop QwenCloud turn",
            "description": "Stop an active Light QwenCloud turn safely.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": { "type": "object", "additionalProperties": false, "properties": {} }
        },
        {
            "name": "qwen_models",
            "title": "List QwenCloud models",
            "description": "List all 17 supported QwenCloud Individual Token Plan models, favorites, saved per-model reasoning effort, and distinct supported effort levels.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": { "type": "object", "additionalProperties": false, "properties": {} }
        },
        {
            "name": "qwen_panel_rpc",
            "title": "Light QwenCloud UI RPC",
            "description": "Internal bridge used exclusively by the Light QwenCloud MCP App UI. Not callable by assistants.",
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string" },
                    "panelToken": { "type": "string", "description": "Added by the panel page. Calls from anywhere else are rejected." }
                },
                "required": ["action"]
            },
            "_meta": {
                "ui": { "visibility": ["app"] }
            }
        }
    ])
}

pub struct McpServer {
    data_dir: Option<PathBuf>,
    keychain_account: Option<String>,
    panel: Option<Panel>,
    init_error: Option<String>,
    token: String,
    protocol: &'static str,
    folder_dialog: fn(Option<PathBuf>) -> Value,
    folder_choice: Option<Receiver<Value>>,
}

impl McpServer {
    pub fn open(data_dir: Option<PathBuf>, keychain_account: Option<String>) -> Self {
        let mut server = Self {
            data_dir,
            keychain_account,
            panel: None,
            init_error: None,
            token: String::new(),
            protocol: SUPPORTED_VERSIONS[0],
            folder_dialog,
            folder_choice: None,
        };
        server.try_connect();
        let root = match (&server.panel, &server.data_dir) {
            (Some(panel), _) => Some(panel.controller.store.root.clone()),
            (None, Some(dir)) => Some(dir.clone()),
            (None, None) => crate::storage::data_path("antigravity").ok(),
        };
        server.choose_token(root.as_deref());
        server
    }

    pub fn from_panel(panel: Panel) -> Self {
        let root = panel.controller.store.root.clone();
        let mut server = Self {
            data_dir: Some(root.clone()),
            keychain_account: None,
            panel: Some(panel),
            init_error: None,
            token: String::new(),
            protocol: SUPPORTED_VERSIONS[0],
            folder_dialog,
            folder_choice: None,
        };
        server.choose_token(Some(&root));
        server
    }

    fn choose_token(&mut self, root: Option<&Path>) {
        self.token = root
            .and_then(saved_token)
            .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        self.keep_token();
    }

    /// Write the token only while the data folder is ours. If that fails, it
    /// simply lasts as long as this process.
    fn keep_token(&self) {
        if let Some(panel) = &self.panel {
            let root = &panel.controller.store.root;
            if saved_token(root).is_none() {
                let _ = atomic_write(&root.join(TOKEN_FILE), self.token.as_bytes());
            }
        }
    }

    fn app_html(&self) -> String {
        load_app_html().replacen(TOKEN_SLOT, &self.token, 1)
    }

    /// Take in finished work. Returns whether a turn is still running.
    pub fn poll(&mut self) -> bool {
        self.panel.as_mut().is_some_and(|panel| {
            panel.poll();
            panel.controller.busy()
        })
    }

    fn try_connect(&mut self) {
        let store_res = match &self.data_dir {
            Some(dir) => Store::at(dir.clone()),
            None => Store::open("antigravity"),
        };
        match store_res.and_then(|store| {
            let access = Access::load_with_store(&store.root, self.keychain_account.as_deref());
            let controller = Controller::open_or_warn(store, access, true)?;
            Ok(Panel::new_with_session(controller, SESSION_ID))
        }) {
            Ok(panel) => {
                self.panel = Some(panel);
                self.init_error = None;
            }
            Err(e) => {
                self.panel = None;
                self.init_error = Some(scrub_error(&e));
            }
        }
    }

    fn ensure_bound(&mut self, workspace: Option<&str>) -> Result<&mut Panel> {
        let panel = self.panel.as_mut().with_context(|| {
            self.init_error
                .clone()
                .unwrap_or_else(|| "本机存储尚未就绪。".to_owned())
        })?;
        // A turn that ended while the panel was closed must not count as running.
        panel.poll();
        if let Some(ws) = workspace.filter(|s| !s.trim().is_empty()) {
            panel.bind_session_workspace(SESSION_ID, Path::new(ws))?;
        } else if panel.session_id().is_empty()
            && let Some(project) = panel.controller.chat.project.clone()
        {
            panel.bind_session_workspace(SESSION_ID, &project)?;
        }
        Ok(panel)
    }

    /// The dialog stays open for as long as the user needs, which is longer
    /// than hosts wait for one call. `start` opens it on its own thread, and the
    /// panel then asks for the choice. Other requests are answered meanwhile.
    fn pick_folder(&mut self, start: bool) -> Value {
        let pending = json!({"ok": true, "pending": true});
        match self.folder_choice.as_ref().map(Receiver::try_recv) {
            Some(Err(TryRecvError::Empty)) => return pending,
            Some(Ok(choice)) if !start => {
                self.folder_choice = None;
                return choice;
            }
            _ => self.folder_choice = None,
        }
        if !start {
            return json!({"ok": true, "cancelled": true});
        }
        let (tx, rx) = mpsc::channel();
        let dialog = self.folder_dialog;
        let from = self
            .panel
            .as_ref()
            .and_then(|panel| panel.controller.chat.project.clone());
        let started = thread::Builder::new()
            .name("folder-dialog".into())
            .spawn(move || {
                let _ = tx.send(dialog(from));
            });
        if started.is_err() {
            return json!({"ok": false, "error": "无法打开系统目录选择框，请改用「浏览」选择目录。"});
        }
        self.folder_choice = Some(rx);
        pending
    }

    fn build_draft_with_files(
        panel: &Panel,
        text: &str,
        files: Option<&Vec<Value>>,
    ) -> Result<String> {
        let mut combined = text.trim().to_owned();
        ensure!(
            !combined.is_empty() && !has_plan_key(&combined),
            "草稿为空或含有疑似密钥。"
        );
        if let Some(items) = files
            && !items.is_empty()
        {
            let root = panel
                .controller
                .chat
                .project
                .as_deref()
                .context("引用文件前请先绑定项目目录。")?;
            for item in items.iter().take(8) {
                let rel = item["path"].as_str().context("file 缺少 path。")?;
                let excerpt = Excerpt::open(root, &root.join(rel))?;
                let total = excerpt.lines();
                let start = item["startLine"]
                    .as_u64()
                    .unwrap_or(1)
                    .clamp(1, total as u64) as usize;
                let end = item["endLine"]
                    .as_u64()
                    .unwrap_or(total.min(start + 119) as u64)
                    .clamp(start as u64, total.min(start + 499) as u64)
                    as usize;
                combined = excerpt.append(root, start, end, &combined)?;
            }
        }
        ensure!(
            combined.len() <= 32_000,
            "草稿与引用内容总长超过 32,000 字节。"
        );
        Ok(redact(&combined))
    }

    /// None for a tool that does not exist.
    fn call_tool(&mut self, name: &str, args: &Value) -> Option<Value> {
        Some(match name {
            "qwen_open" => {
                let tab = args["tab"]
                    .as_str()
                    .filter(|t| {
                        matches!(
                            *t,
                            "chat" | "files" | "git" | "history" | "usage" | "settings"
                        )
                    })
                    .unwrap_or("chat")
                    .to_owned();
                let res: Result<Value> = (|| {
                    let panel = self.ensure_bound(args["workspace"].as_str())?;
                    if let Some(model) = args["model"].as_str().filter(|m| !m.is_empty())
                        && !panel.controller.busy()
                    {
                        let mut p = panel.controller.prefs.clone();
                        p.select_model(model);
                        panel.controller.settings(p)?;
                    }
                    if let Some(draft) = args["draft"].as_str().filter(|s| !s.trim().is_empty()) {
                        let _ = panel.tool("qwen_draft", SESSION_ID, draft)?;
                    } else {
                        let _ = panel.tool("qwen_open", SESSION_ID, "")?;
                    }
                    let project = panel
                        .controller
                        .chat
                        .project
                        .as_deref()
                        .and_then(Path::to_str)
                        .unwrap_or("")
                        .to_owned();
                    let structured = json!({
                        "tab": tab,
                        "workspace": project,
                        "configured": panel.controller.access.configured(),
                        "model": panel.controller.prefs.model,
                        "mode": panel.controller.prefs.mode.label(),
                        "status": panel.controller.status,
                        "hasDraft": panel.has_draft(),
                        "openSeq": panel.open_seq(),
                    });
                    Ok(json!({
                        "content": [{
                            "type": "text",
                            "text": format!(
                                "已打开 Light QwenCloud（{} · 模型 {} · 模式 {} · {}）。草稿与发送均需用户在面板中手动确认。",
                                if project.is_empty() { "未绑定项目" } else { &project },
                                panel.controller.prefs.model,
                                panel.controller.prefs.mode.label(),
                                if panel.controller.access.configured() { "已配置密钥" } else { "未配置密钥" }
                            )
                        }],
                        "structuredContent": structured,
                    }))
                })();
                match res {
                    Ok(v) => v,
                    Err(e) => {
                        let msg = scrub_error(&e);
                        json!({
                            "content": [{ "type": "text", "text": msg }],
                            "structuredContent": { "tab": tab, "error": msg },
                        })
                    }
                }
            }
            "qwen_draft" => {
                let res: Result<Value> = (|| {
                    let text = args["text"].as_str().context("缺少 text 参数。")?;
                    let panel = self.ensure_bound(args["workspace"].as_str())?;
                    ensure!(
                        panel.session_id() == SESSION_ID,
                        "请先在 Light QwenCloud 面板中选择项目目录。"
                    );
                    let draft =
                        Self::build_draft_with_files(panel, text, args["files"].as_array())?;
                    let reply = panel.tool("qwen_draft", SESSION_ID, &draft)?;
                    Ok(json!({
                        "content": [{ "type": "text", "text": reply["text"].as_str().unwrap_or("已准备草稿。") }],
                        "structuredContent": { "ok": true, "hasDraft": true, "bytes": draft.len() }
                    }))
                })();
                match res {
                    Ok(v) => v,
                    Err(e) => {
                        json!({ "isError": true, "content": [{ "type": "text", "text": scrub_error(&e) }] })
                    }
                }
            }
            "qwen_status" => {
                let Some(panel) = self.panel.as_mut() else {
                    let msg = self
                        .init_error
                        .as_deref()
                        .unwrap_or("Light QwenCloud 未就绪。");
                    return Some(
                        json!({ "isError": true, "content": [{ "type": "text", "text": msg }] }),
                    );
                };
                panel.poll();
                let app = &panel.controller;
                let project = app
                    .chat
                    .project
                    .as_deref()
                    .and_then(Path::to_str)
                    .unwrap_or("")
                    .to_owned();
                let git = app.chat.project.as_deref().and_then(crate::git::summary);
                let sc = json!({
                    "project": project,
                    "configured": app.access.configured(),
                    "source": app.access.source,
                    "model": app.prefs.model,
                    "thinking": app.prefs.thinking,
                    "mode": app.prefs.mode,
                    "busy": app.busy(),
                    "status": app.status,
                    "usage": app.chat.usage,
                    "gitBranch": git.as_ref().map(|g| g.branch.clone()),
                    "gitDirty": git.as_ref().map(|g| g.dirty),
                    "shareEnabled": panel.is_shared(),
                    "pendingApproval": app.approval.as_ref().map(|a| a.label.clone()),
                    "undoCount": app.undo_count(),
                    "hasDraft": panel.has_draft(),
                });
                let summary = format!(
                    "项目：{} | 模型：{} ({}) | 模式：{} | 状态：{} | 密钥：{} | 用量：{} tok | 共享：{} | 撤销栈：{}",
                    if project.is_empty() {
                        "未绑定"
                    } else {
                        &project
                    },
                    app.prefs.model,
                    app.prefs.thinking.label(),
                    app.prefs.mode.label(),
                    app.status,
                    if app.access.configured() {
                        app.access.source
                    } else {
                        "未设置"
                    },
                    app.chat.usage.total(),
                    if panel.is_shared() {
                        "已开启"
                    } else {
                        "未开启"
                    },
                    app.undo_count(),
                );
                json!({
                    "content": [{ "type": "text", "text": summary }],
                    "structuredContent": sc,
                })
            }
            "qwen_read" => {
                let res: Result<Value> = (|| {
                    let panel = self.panel.as_mut().with_context(|| {
                        self.init_error
                            .clone()
                            .unwrap_or_else(|| "未就绪。".to_owned())
                    })?;
                    panel.poll();
                    let reply = panel.tool("qwen_read", SESSION_ID, "")?;
                    let text = reply["text"].as_str().unwrap_or("").to_owned();
                    Ok(json!({
                        "content": [{ "type": "text", "text": text }],
                        "structuredContent": { "ok": true, "text": text }
                    }))
                })();
                match res {
                    Ok(v) => v,
                    Err(e) => {
                        json!({ "isError": true, "content": [{ "type": "text", "text": scrub_error(&e) }] })
                    }
                }
            }
            "qwen_interrupt" => {
                let res: Result<Value> = (|| {
                    let panel = self.panel.as_mut().with_context(|| {
                        self.init_error
                            .clone()
                            .unwrap_or_else(|| "未就绪。".to_owned())
                    })?;
                    let reply = panel.tool("qwen_interrupt", SESSION_ID, "")?;
                    Ok(json!({
                        "content": [{ "type": "text", "text": reply["text"].as_str().unwrap_or("正在停止。") }]
                    }))
                })();
                match res {
                    Ok(v) => v,
                    Err(e) => {
                        json!({ "isError": true, "content": [{ "type": "text", "text": scrub_error(&e) }] })
                    }
                }
            }
            "qwen_models" => {
                let (current, favorites, saved) = match &self.panel {
                    Some(panel) => {
                        let p = &panel.controller.prefs;
                        // The map is updated when another model is chosen.
                        let mut saved = p.thinking_by_model.clone();
                        saved.insert(p.model.clone(), p.thinking);
                        (p.model.clone(), p.favorites.clone(), saved)
                    }
                    None => ("auto".into(), Vec::new(), Default::default()),
                };
                let models: Vec<Value> = MODELS
                    .iter()
                    .map(|&m| {
                        let effort = saved.get(m).copied().unwrap_or_default();
                        let opts: Vec<Value> = Thinking::options(m)
                            .iter()
                            .map(|t| json!({"value": t, "label": t.label()}))
                            .collect();
                        json!({
                            "id": m,
                            "favorite": favorites.iter().any(|f| f == m),
                            "savedThinking": effort,
                            "thinkingOptions": opts,
                        })
                    })
                    .collect();
                let sc = json!({
                    "current": current,
                    "favorites": favorites,
                    "models": models,
                });
                json!({
                    "content": [{ "type": "text", "text": format!("共 {} 个可用模型（当前：{current}，收藏：{} 个）。", MODELS.len(), favorites.len()) }],
                    "structuredContent": sc,
                })
            }
            "qwen_panel_rpc" => {
                if !same_token(&self.token, args["panelToken"].as_str().unwrap_or("")) {
                    let msg = "此操作只能在 Light QwenCloud 面板中进行。请关闭面板后重新打开。";
                    return Some(json!({
                        "isError": true,
                        "content": [{ "type": "text", "text": msg }],
                        "structuredContent": { "ok": false, "error": msg },
                    }));
                }
                let mut args = args.clone();
                if let Some(map) = args.as_object_mut() {
                    map.remove("panelToken");
                }
                let action = args["action"].as_str().unwrap_or("");
                let result = match action {
                    "pick_folder" => self.pick_folder(args["start"] == true),
                    "reconnect" => {
                        // Opening the store again would fail on our own lock and
                        // end a running turn.
                        if self.panel.is_none() {
                            self.try_connect();
                            self.keep_token();
                        }
                        self.poll();
                        match &mut self.panel {
                            Some(panel) => {
                                if panel.session_id().is_empty()
                                    && let Some(project) = panel.controller.chat.project.clone()
                                {
                                    let _ = panel.bind_session_workspace(SESSION_ID, &project);
                                }
                                panel.snapshot()
                            }
                            None => json!({
                                "ok": false,
                                "error": self.init_error.as_deref().unwrap_or("无法连接本机存储。")
                            }),
                        }
                    }
                    "tool" => json!({"ok": false, "error": "面板无权直接调用宿主工具。"}),
                    _ => {
                        if let Some(panel) = self.panel.as_mut() {
                            let mut payload = args.clone();
                            if action == "workspace" {
                                payload["sessionId"] = json!(SESSION_ID);
                            }
                            // Auto-attach active restored project on first state poll.
                            if action == "state"
                                && panel.session_id().is_empty()
                                && let Some(project) = panel.controller.chat.project.clone()
                            {
                                let _ = panel.bind_session_workspace(SESSION_ID, &project);
                            }
                            panel
                                .handle(&payload)
                                .unwrap_or_else(|e| json!({"ok": false, "error": scrub_error(&e)}))
                        } else {
                            json!({
                                "ok": false,
                                "error": self.init_error.as_deref().unwrap_or("本机存储被占用或不可用。")
                            })
                        }
                    }
                };
                json!({
                    "content": [{ "type": "text", "text": if result["ok"] == true { "ok" } else { result["error"].as_str().unwrap_or("error") } }],
                    "structuredContent": result,
                })
            }
            _ => return None,
        })
    }

    /// Answer one line of input: a single message or a batch.
    pub fn handle_line(&mut self, line: &[u8]) -> Option<Value> {
        // Also rejects text that is not valid UTF-8.
        let Ok(msg) = serde_json::from_slice::<Value>(line) else {
            return Some(reject(-32700, "Parse error"));
        };
        let Value::Array(batch) = msg else {
            return self.handle_message(&msg);
        };
        if self.protocol != BATCH_VERSION {
            return Some(reject(
                -32600,
                "Batches are only part of protocol version 2025-03-26",
            ));
        }
        if batch.is_empty() {
            return Some(reject(-32600, "Invalid Request: empty batch"));
        }
        let replies: Vec<Value> = batch
            .iter()
            .filter_map(|msg| match msg["method"].as_str() {
                Some("initialize") => Some(reject(-32600, "initialize cannot be part of a batch")),
                _ => self.handle_message(msg),
            })
            .collect();
        (!replies.is_empty()).then_some(Value::Array(replies))
    }

    pub fn handle_message(&mut self, msg: &Value) -> Option<Value> {
        if !msg.is_object() {
            return Some(reject(-32600, "Invalid Request"));
        }
        let id = msg.get("id");
        let is_notification = id.is_none() || id == Some(&Value::Null);
        let method = msg["method"].as_str().unwrap_or("");
        let params = &msg["params"];

        let ok = |result: Value| -> Option<Value> {
            if is_notification {
                None
            } else {
                Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
            }
        };
        let err = |code: i64, message: &str| -> Option<Value> {
            if is_notification {
                None
            } else {
                Some(
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
                )
            }
        };

        match method {
            "initialize" => {
                let requested = params["protocolVersion"].as_str().unwrap_or("");
                self.protocol = SUPPORTED_VERSIONS
                    .iter()
                    .copied()
                    .find(|v| *v == requested)
                    .unwrap_or(SUPPORTED_VERSIONS[0]);
                ok(json!({
                    "protocolVersion": self.protocol,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "light-qwen-cloud",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "Light QwenCloud provides an interactive QwenCloud Individual Token Plan coding workspace in Antigravity. Use qwen_open to show the panel, qwen_draft to stage prompts for human review, qwen_status/qwen_models to inspect state, qwen_read only after the user enables transcript sharing, and qwen_interrupt to stop a turn."
                }))
            }
            "notifications/initialized" | "notifications/cancelled" => None,
            "ping" => ok(json!({})),
            "tools/list" => ok(json!({ "tools": tool_definitions() })),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("");
                let args = params
                    .get("arguments")
                    .filter(|v| v.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match self.call_tool(name, &args) {
                    Some(result) => ok(result),
                    None => err(-32602, &format!("Unknown tool: {name}")),
                }
            }
            "resources/list" => ok(json!({
                "resources": [{
                    "uri": APP_URI,
                    "name": "Light QwenCloud",
                    "description": "Interactive QwenCloud Individual Token Plan coding workspace (side pane & full page).",
                    "mimeType": APP_MIME,
                    "_meta": { "ui": { "prefersBorder": false } }
                }]
            })),
            "resources/read" => {
                let uri = params["uri"].as_str().unwrap_or("");
                if uri != APP_URI {
                    return err(-32002, &format!("Resource not found: {uri}"));
                }
                ok(json!({
                    "contents": [{
                        "uri": APP_URI,
                        "mimeType": APP_MIME,
                        "text": self.app_html(),
                        "_meta": { "ui": { "prefersBorder": false } }
                    }]
                }))
            }
            _ => err(-32601, &format!("Method not found: {method}")),
        }
    }
}

fn reject(code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": null, "error": { "code": code, "message": message } })
}

#[cfg(target_os = "macos")]
fn folder_dialog(_from: Option<PathBuf>) -> Value {
    use std::process::{Command, Stdio};
    let output = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "POSIX path of (choose folder with prompt \"选择 Light QwenCloud 项目文件夹\")",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let raw = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if raw.is_empty() {
                json!({"ok": true, "cancelled": true})
            } else {
                json!({"ok": true, "path": raw.trim_end_matches('/')})
            }
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr);
            if err.contains("-128") || err.to_lowercase().contains("cancel") {
                json!({"ok": true, "cancelled": true})
            } else {
                json!({"ok": false, "error": "无法打开系统目录选择框，请改用「浏览」选择目录。"})
            }
        }
        Err(_) => {
            json!({"ok": false, "error": "无法调用 osascript，请改用「浏览」选择目录。"})
        }
    }
}

#[cfg(windows)]
fn folder_dialog(from: Option<PathBuf>) -> Value {
    let mut dialog = rfd::FileDialog::new().set_title("选择 Light QwenCloud 项目文件夹");
    if let Some(dir) = from {
        dialog = dialog.set_directory(dir);
    }
    match dialog.pick_folder() {
        Some(path) => match path.to_str() {
            Some(path) => json!({"ok": true, "path": path}),
            None => {
                json!({"ok": false, "error": "文件夹名称含有无法识别的字符，请换一个文件夹。"})
            }
        },
        None => json!({"ok": true, "cancelled": true}),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn folder_dialog(_from: Option<PathBuf>) -> Value {
    json!({"ok": false, "error": "请点击「浏览」使用内置目录浏览器选择项目文件夹。"})
}

#[derive(Debug, PartialEq)]
enum Line {
    Text(Vec<u8>),
    TooLong,
}

/// Read one line. An overlong one is skipped without being kept in memory.
fn next_line(input: &mut impl BufRead) -> io::Result<Option<Line>> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let chunk = match input.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() && line.is_empty() && !too_long {
            return Ok(None);
        }
        let end = chunk.iter().position(|&b| b == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        if line.len() + part.len() > MAX_LINE {
            too_long = true;
            line.zeroize();
        } else if !too_long {
            line.extend_from_slice(part);
        }
        let done = end.is_some() || chunk.is_empty();
        let used = end.map_or(chunk.len(), |i| i + 1);
        input.consume(used);
        if done {
            return Ok(Some(if too_long {
                Line::TooLong
            } else {
                Line::Text(line)
            }));
        }
    }
}

/// JSON may hold these separators as they are, but some hosts end a line at
/// them (Node's readline does) and would then see half a message. They occur
/// only inside strings, where the escaped form means the same.
fn one_line(reply: &Value) -> String {
    reply
        .to_string()
        .replace('\u{85}', "\\u0085")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Serve newline-delimited JSON-RPC until the input ends. Input is read on its
/// own thread, so a turn that ends while the host is silent is saved at once.
pub fn serve(
    mut server: McpServer,
    mut input: impl BufRead + Send + 'static,
    mut output: impl Write,
) -> io::Result<()> {
    let (tx, lines) = mpsc::sync_channel(8);
    thread::Builder::new()
        .name("mcp-input".into())
        .spawn(move || {
            while let Ok(Some(line)) = next_line(&mut input) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        })?;
    loop {
        let line = if server.poll() {
            match lines.recv_timeout(Duration::from_millis(500)) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match lines.recv() {
                Ok(line) => line,
                Err(_) => break,
            }
        };
        let reply = match line {
            Line::TooLong => Some(reject(-32600, "Request exceeds 2 MiB limit")),
            Line::Text(mut text) => {
                let reply = if text.trim_ascii().is_empty() {
                    None
                } else {
                    server.handle_line(&text)
                };
                text.zeroize();
                reply
            }
        };
        if let Some(reply) = reply {
            writeln!(output, "{}", one_line(&reply))?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn make_server() -> (tempfile::TempDir, McpServer) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("store")).unwrap();
        let access = Access::empty(&store.root);
        let controller = Controller::open_with_access(store, access, false).unwrap();
        (
            dir,
            McpServer::from_panel(Panel::new_with_session(controller, SESSION_ID)),
        )
    }

    fn call(srv: &mut McpServer, name: &str, args: Value) -> Value {
        srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }))
        .unwrap()
    }

    /// What the panel page does: the token travels with every call.
    fn rpc(srv: &mut McpServer, mut args: Value) -> Value {
        args["panelToken"] = json!(srv.token);
        call(srv, "qwen_panel_rpc", args)
    }

    fn served_page(srv: &mut McpServer) -> String {
        srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "resources/read", "params": { "uri": APP_URI }
        }))
        .unwrap()["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn handshake_tools_and_resources_contract() {
        let (_dir, mut srv) = make_server();
        let init = srv
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-06-18" }
            }))
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(init["result"]["capabilities"]["resources"].is_object());

        let tools = srv
            .handle_message(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
            .unwrap();
        let list = tools["result"]["tools"].as_array().unwrap();
        assert_eq!(list.len(), 7);
        let open = list.iter().find(|t| t["name"] == "qwen_open").unwrap();
        assert_eq!(open["_meta"]["ui"]["resourceUri"], APP_URI);
        assert_eq!(
            open["_meta"]["com.google.antigravity/ui"]["entrypoints"][0]["hideFloatingComposer"],
            true
        );
        let rpc = list.iter().find(|t| t["name"] == "qwen_panel_rpc").unwrap();
        assert_eq!(rpc["_meta"]["ui"]["visibility"], json!(["app"]));
        // It can send turns and approve commands, so the hints must say so.
        assert_eq!(rpc["annotations"]["destructiveHint"], true);
        assert_eq!(rpc["annotations"]["openWorldHint"], true);

        let html = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":APP_URI}
            }))
            .unwrap();
        assert_eq!(html["result"]["contents"][0]["mimeType"], APP_MIME);
        assert!(
            html["result"]["contents"][0]["text"]
                .as_str()
                .unwrap()
                .contains("ui/initialize")
        );
    }

    #[test]
    fn draft_with_files_share_gate_and_rpc_safety() {
        let (dir, mut srv) = make_server();
        let proj = dir.path().join("proj");
        fs::create_dir(&proj).unwrap();
        fs::write(proj.join("lib.rs"), "pub fn hi() -> i32 {\n    42\n}\n").unwrap();

        let opened = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":"qwen_open","arguments":{}}
            }))
            .unwrap();
        assert_eq!(opened["result"]["structuredContent"]["tab"], "chat");

        // Welcome-screen RPCs work before binding a project.
        let initial_state = rpc(&mut srv, json!({"action":"state"}));
        let initial_snap = &initial_state["result"]["structuredContent"]["snapshot"];
        assert_eq!(initial_snap["sessionId"], SESSION_ID);
        let cid = initial_snap["conversationId"].clone();
        let dirs = rpc(&mut srv, json!({"action":"browse_dirs","path":dir.path()}));
        assert_eq!(dirs["result"]["structuredContent"]["ok"], true);
        let pre_key = rpc(
            &mut srv,
            json!({
                "action":"key",
                "value":"sk-sp-test-only-value",
                "save":false,
                "expectedSessionId":SESSION_ID,
                "expectedConversationId":cid
            }),
        );
        assert_eq!(pre_key["result"]["structuredContent"]["ok"], true);
        assert_eq!(
            pre_key["result"]["structuredContent"]["snapshot"]["configured"],
            true
        );
        assert!(!pre_key.to_string().contains("sk-sp-"));
        let clear_key = rpc(
            &mut srv,
            json!({
                "action":"key",
                "value":"",
                "save":false,
                "expectedSessionId":SESSION_ID,
                "expectedConversationId":cid
            }),
        );
        assert_eq!(clear_key["result"]["structuredContent"]["ok"], true);

        let drafted = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":2,"method":"tools/call",
                "params":{"name":"qwen_draft","arguments":{
                    "workspace": proj,
                    "text": "Review hi()",
                    "files": [{"path":"lib.rs","startLine":1,"endLine":3}]
                }}
            }))
            .unwrap();
        assert!(drafted["result"]["isError"].is_null());

        let state = rpc(&mut srv, json!({"action":"state"}));
        let snap = &state["result"]["structuredContent"]["snapshot"];
        assert!(snap["draft"].as_str().unwrap().contains("42"));
        assert_eq!(snap["busy"], false);

        // Secret rejected in draft.
        let bad_draft = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":4,"method":"tools/call",
                "params":{"name":"qwen_draft","arguments":{"text":"sk-sp-secret-token"}}
            }))
            .unwrap();
        assert_eq!(bad_draft["result"]["isError"], true);

        // Read blocked until user toggles share explicitly.
        let read_blocked = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":5,"method":"tools/call",
                "params":{"name":"qwen_read","arguments":{}}
            }))
            .unwrap();
        assert_eq!(read_blocked["result"]["isError"], true);

        // Panel cannot call action:"tool".
        let tool_blocked = rpc(&mut srv, json!({"action":"tool","name":"qwen_read"}));
        assert_eq!(tool_blocked["result"]["structuredContent"]["ok"], false);

        // Models & status work cleanly.
        let models = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":7,"method":"tools/call",
                "params":{"name":"qwen_models","arguments":{}}
            }))
            .unwrap();
        assert_eq!(
            models["result"]["structuredContent"]["models"]
                .as_array()
                .unwrap()
                .len(),
            MODELS.len()
        );
        let status = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":8,"method":"tools/call",
                "params":{"name":"qwen_status","arguments":{}}
            }))
            .unwrap();
        assert_eq!(status["result"]["structuredContent"]["shareEnabled"], false);

        // Unknown method returns JSON-RPC -32601.
        let unknown = srv
            .handle_message(&json!({"jsonrpc":"2.0","id":9,"method":"bogus/method"}))
            .unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
        let tool = call(&mut srv, "qwen_send", json!({}));
        assert_eq!(tool["error"]["code"], -32602);
    }

    #[test]
    fn panel_calls_need_the_token_of_the_served_page() {
        let (_dir, mut srv) = make_server();
        let token = srv.token.clone();
        let page = served_page(&mut srv);
        assert_eq!(token.len(), 32);
        assert!(page.contains(&format!("data-panel-token=\"{token}\"")));
        assert!(!page.contains(TOKEN_SLOT));

        let wrong = format!(
            "{}{}",
            &token[..31],
            if token.ends_with('0') { '1' } else { '0' }
        );
        for given in [
            Value::Null,
            json!(""),
            json!(wrong),
            json!(&token[..31]),
            json!(format!("{token}0")),
            json!([token]),
        ] {
            for action in [
                "state",
                "configure",
                "enable_yolo",
                "pick_folder",
                "reconnect",
            ] {
                let reply = call(
                    &mut srv,
                    "qwen_panel_rpc",
                    json!({
                        "action": action, "panelToken": given, "share": true, "start": true,
                        "confirmed": true, "expectedSessionId": SESSION_ID
                    }),
                );
                assert_eq!(reply["result"]["isError"], true);
                assert_eq!(reply["result"]["structuredContent"]["ok"], false);
                let text = reply["result"]["content"][0]["text"].as_str().unwrap();
                assert!(text.contains("重新打开"), "{text}");
                assert!(!reply.to_string().contains(&token[..31]));
            }
        }
        assert!(srv.folder_choice.is_none());
        assert!(!srv.panel.as_ref().unwrap().is_shared());

        let state = rpc(&mut srv, json!({"action":"state"}));
        assert_eq!(state["result"]["structuredContent"]["ok"], true);
        for reply in [
            state,
            call(&mut srv, "qwen_status", json!({})),
            call(&mut srv, "qwen_open", json!({})),
            srv.handle_message(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
                .unwrap(),
        ] {
            assert!(!reply.to_string().contains(&token));
        }
    }

    #[test]
    fn token_belongs_to_the_data_folder_and_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let open = || McpServer::open(Some(root.clone()), None);
        let mut first = open();
        let token = first.token.clone();
        assert_eq!(saved_token(&root).as_deref(), Some(token.as_str()));
        // A second process cannot use the store, but serves the same page and
        // takes over as soon as the first one has closed.
        let mut second = open();
        assert!(second.panel.is_none());
        assert_eq!(second.token, token);
        let busy = rpc(&mut second, json!({"action":"reconnect"}));
        assert_eq!(busy["result"]["structuredContent"]["ok"], false);
        assert!(served_page(&mut first).contains(&token));
        drop(first);
        let back = rpc(&mut second, json!({"action":"reconnect"}));
        assert_eq!(back["result"]["structuredContent"]["ok"], true);
        drop(second);
        // A damaged file is replaced rather than trusted.
        fs::write(root.join(TOKEN_FILE), "short").unwrap();
        let third = open();
        assert_eq!(third.token.len(), 32);
        assert_ne!(third.token, token);
        assert_eq!(saved_token(&root), Some(third.token.clone()));
    }

    #[test]
    fn reconnect_keeps_a_working_panel_and_its_turn() {
        let (dir, mut srv) = make_server();
        start_turn(&mut srv, dir.path());
        let id = srv.panel.as_ref().unwrap().controller.chat.id;
        let reply = rpc(&mut srv, json!({"action":"reconnect"}));
        let result = &reply["result"]["structuredContent"];
        assert_eq!(result["ok"], true);
        assert_eq!(result["snapshot"]["conversationId"], json!(id));
        assert_eq!(result["snapshot"]["messages"][0]["text"], "hello");
        let status = call(&mut srv, "qwen_status", json!({}));
        assert!(status["result"]["isError"].is_null());
    }

    /// In unit tests a turn ends by itself at once, because the client refuses
    /// every address but a local one. Nobody has polled for that result yet.
    fn start_turn(srv: &mut McpServer, dir: &Path) {
        let project = dir.join("running");
        fs::create_dir(&project).unwrap();
        let bound = rpc(
            srv,
            json!({"action":"workspace","path":project,"sessionId":SESSION_ID}),
        );
        let id = &bound["result"]["structuredContent"]["snapshot"]["conversationId"];
        for extra in [
            json!({"action":"key","value":"sk-sp-test-only-value"}),
            json!({"action":"send","text":"hello"}),
        ] {
            let mut args = extra;
            args["expectedSessionId"] = json!(SESSION_ID);
            args["expectedConversationId"] = id.clone();
            let reply = rpc(srv, args);
            assert_eq!(reply["result"]["structuredContent"]["ok"], true, "{reply}");
        }
        assert!(srv.panel.as_ref().unwrap().controller.busy());
    }

    #[test]
    fn a_turn_that_has_ended_does_not_block_host_tools() {
        let (dir, mut srv) = make_server();
        start_turn(&mut srv, dir.path());
        let other = dir.path().join("other");
        fs::create_dir(&other).unwrap();
        // While it counts as running, naming the open project is fine.
        let panel = srv.panel.as_mut().unwrap();
        let running = panel.controller.chat.project.clone().unwrap();
        panel.bind_session_workspace(SESSION_ID, &running).unwrap();
        assert!(panel.bind_session_workspace(SESSION_ID, &other).is_err());
        assert!(panel.controller.busy());
        // No panel is open to poll. The tools have to notice the end themselves.
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let reply = call(
                &mut srv,
                "qwen_draft",
                json!({"text":"next","workspace":other}),
            );
            if reply["result"]["isError"].is_null() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{reply}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn folder_dialog_does_not_hold_up_other_requests() {
        fn slow(_: Option<PathBuf>) -> Value {
            thread::sleep(Duration::from_millis(300));
            json!({"ok": true, "path": "/picked"})
        }
        let (_dir, mut srv) = make_server();
        srv.folder_dialog = slow;
        let ask = |srv: &mut McpServer, start: bool| {
            rpc(srv, json!({"action":"pick_folder","start":start}))["result"]["structuredContent"]
                .clone()
        };
        assert_eq!(ask(&mut srv, false)["cancelled"], true);
        assert_eq!(ask(&mut srv, true)["pending"], true);
        let state = rpc(&mut srv, json!({"action":"state"}));
        assert_eq!(state["result"]["structuredContent"]["ok"], true);
        // A second click does not open a second dialog.
        assert_eq!(ask(&mut srv, true)["pending"], true);
        let choice = loop {
            let reply = ask(&mut srv, false);
            if reply["pending"] != true {
                break reply;
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(choice["path"], "/picked");
        assert_eq!(ask(&mut srv, false)["cancelled"], true);
    }

    fn exchange(srv: McpServer, input: Vec<u8>) -> Vec<Value> {
        let mut output = Vec::new();
        serve(srv, io::Cursor::new(input), &mut output).unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn damaged_input_is_answered_and_does_not_end_the_server() {
        let (_dir, srv) = make_server();
        let mut input = b"\xff\xfe{}\n{\"a\":\"\xe4\xb8\"}\n\n  \r\n{oops\n5\n".to_vec();
        input.extend(vec![b'x'; MAX_LINE + 1]);
        input.extend(b"\n{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\r\n");
        // The last line may come without a newline.
        input.extend(b"{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"ping\"}");
        let replies = exchange(srv, input);
        let codes: Vec<_> = replies
            .iter()
            .map(|r| r["error"]["code"].as_i64())
            .collect();
        assert_eq!(
            codes,
            [
                Some(-32700),
                Some(-32700),
                Some(-32700),
                Some(-32600),
                Some(-32600),
                None,
                None
            ]
        );
        assert_eq!(
            (&replies[5]["id"], &replies[6]["id"]),
            (&json!(7), &json!(8))
        );
    }

    #[test]
    fn a_reply_is_one_line_for_every_reader() {
        let reply = json!({ "a\u{2028}": "1\u{2029}2\u{85}3\n4\r5 \\u2028 中文" });
        let line = one_line(&reply);
        assert!(!line.contains(['\u{2028}', '\u{2029}', '\u{85}', '\n', '\r']));
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), reply);
    }

    #[test]
    fn lines_up_to_the_limit_are_kept_whole() {
        let mut input = vec![b'a'; MAX_LINE];
        input.extend(b"\n");
        input.extend(vec![b'b'; 3 * MAX_LINE]);
        input.extend(b"\n\nlast");
        let mut reader = io::BufReader::with_capacity(4096, io::Cursor::new(input));
        let mut next = || next_line(&mut reader).unwrap();
        assert_eq!(next(), Some(Line::Text(vec![b'a'; MAX_LINE])));
        assert_eq!(next(), Some(Line::TooLong));
        assert_eq!(next(), Some(Line::Text(Vec::new())));
        assert_eq!(next(), Some(Line::Text(b"last".to_vec())));
        assert_eq!(next(), None);
    }

    #[test]
    fn batches_follow_the_negotiated_version() {
        let batch = br#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},3,{"jsonrpc":"2.0","id":2,"method":"initialize"},{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"qwen_panel_rpc","arguments":{"action":"state"}}}]"#;
        let (_dir, mut srv) = make_server();
        let refused = srv.handle_line(batch).unwrap();
        assert_eq!(refused["error"]["code"], -32600);
        let hello = br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#;
        let init = srv.handle_line(hello).unwrap();
        assert_eq!(init["result"]["protocolVersion"], BATCH_VERSION);
        let replies = srv.handle_line(batch).unwrap();
        let replies = replies.as_array().unwrap();
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["result"], json!({}));
        assert_eq!(replies[1]["error"]["code"], -32600);
        assert_eq!(replies[2]["error"]["code"], -32600);
        // A batch is no way around the panel token.
        assert_eq!(replies[3]["result"]["isError"], true);
        assert_eq!(srv.handle_line(b"[]").unwrap()["error"]["code"], -32600);
        let quiet = br#"[{"jsonrpc":"2.0","method":"notifications/initialized"}]"#;
        assert!(srv.handle_line(quiet).is_none());
    }

    #[test]
    fn a_turn_is_saved_while_the_host_is_silent() {
        let (dir, mut srv) = make_server();
        start_turn(&mut srv, dir.path());
        let sessions = srv.data_dir.clone().unwrap().join("sessions");
        // Listing the folder does not open the file. An open file could not be
        // replaced on Windows, so reading it here would disturb the server.
        let record = || {
            fs::read_dir(&sessions)
                .unwrap()
                .flatten()
                .find(|file| file.path().extension().is_some_and(|e| e == "json"))
                .unwrap()
        };
        let before = record().metadata().unwrap().len();
        let (input, mut host) = io::pipe().unwrap();
        let server = thread::spawn(move || serve(srv, io::BufReader::new(input), io::sink()));
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while record().metadata().unwrap().len() == before {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(30));
        }
        let text = fs::read_to_string(record().path()).unwrap();
        assert!(text.contains(r#""role":"notice""#), "{text}");
        writeln!(host).unwrap();
        drop(host);
        server.join().unwrap().unwrap();
    }
}
