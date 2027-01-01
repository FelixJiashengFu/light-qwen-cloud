//! Native Rust MCP App server for Antigravity (stdio JSON-RPC 2.0).
//!
//! Security boundary:
//! - Host assistant tools (`qwen_open`, `qwen_draft`, `qwen_status`, `qwen_read`,
//!   `qwen_interrupt`, `qwen_models`) can NEVER send turns, enable YOLO, approve
//!   writes/commands, or read raw API keys.
//! - The interactive side-pane / global MCP App communicates strictly through
//!   the app-only `qwen_panel_rpc` tool (`_meta.ui.visibility = ["app"]`).
use crate::{
    access::{Access, has_plan_key, redact},
    actions::excerpt::Excerpt,
    cloud::scrub_error,
    controller::Controller,
    model::{MODELS, Thinking},
    panel::Panel,
    storage::Store,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};

pub const APP_URI: &str = "ui://light-qwen-cloud/app.html";
pub const APP_MIME: &str = "text/html;profile=mcp-app";
pub const SESSION_ID: &str = "antigravity";
const SUPPORTED_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const EMBEDDED_APP_HTML: &str = include_str!("../antigravity/app/dist/app.html");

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
            "description": "Internal bridge used exclusively by the Light QwenCloud MCP App UI.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string" }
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
}

impl McpServer {
    pub fn open(data_dir: Option<PathBuf>, keychain_account: Option<String>) -> Self {
        let mut server = Self {
            data_dir,
            keychain_account,
            panel: None,
            init_error: None,
        };
        server.try_connect();
        server
    }

    pub fn from_panel(panel: Panel) -> Self {
        Self {
            data_dir: Some(panel.controller.store.root.clone()),
            keychain_account: None,
            panel: Some(panel),
            init_error: None,
        }
    }

    fn try_connect(&mut self) {
        let store_res = match &self.data_dir {
            Some(dir) => Store::at(dir.clone()),
            None => Store::open("antigravity"),
        };
        match store_res.and_then(|store| {
            let access = Access::load_with_store(&store.root, self.keychain_account.as_deref())
                .unwrap_or_else(|_| Access::empty(&store.root));
            let controller = Controller::open_with_access(store, access, true)?;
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
        if let Some(ws) = workspace.filter(|s| !s.trim().is_empty()) {
            panel.bind_session_workspace(SESSION_ID, Path::new(ws))?;
        } else if panel.session_id().is_empty()
            && let Some(project) = panel.controller.chat.project.clone()
        {
            panel.bind_session_workspace(SESSION_ID, &project)?;
        }
        Ok(panel)
    }

    fn pick_folder() -> Value {
        #[cfg(target_os = "macos")]
        {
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
        #[cfg(not(target_os = "macos"))]
        {
            json!({"ok": false, "error": "请点击「浏览」使用内置目录浏览器选择项目文件夹。"})
        }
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

    fn call_tool(&mut self, name: &str, args: &Value) -> Value {
        match name {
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
                    panel.controller.poll();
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
                    return json!({ "isError": true, "content": [{ "type": "text", "text": msg }] });
                };
                panel.controller.poll();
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
                    panel.controller.poll();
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
                    Some(panel) => (
                        panel.controller.prefs.model.clone(),
                        panel.controller.prefs.favorites.clone(),
                        panel.controller.prefs.thinking_by_model.clone(),
                    ),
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
                let action = args["action"].as_str().unwrap_or("");
                let result = match action {
                    "pick_folder" => Self::pick_folder(),
                    "reconnect" => {
                        self.try_connect();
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
            _ => {
                json!({ "isError": true, "content": [{ "type": "text", "text": format!("未知工具：{name}") }] })
            }
        }
    }

    pub fn handle_message(&mut self, msg: &Value) -> Option<Value> {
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
                let protocol = if SUPPORTED_VERSIONS.contains(&requested) {
                    requested
                } else {
                    SUPPORTED_VERSIONS[0]
                };
                ok(json!({
                    "protocolVersion": protocol,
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
                ok(self.call_tool(name, &args))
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
                        "text": load_app_html(),
                        "_meta": { "ui": { "prefersBorder": false } }
                    }]
                }))
            }
            _ => err(-32601, &format!("Method not found: {method}")),
        }
    }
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
        let initial_state = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":10,"method":"tools/call",
                "params":{"name":"qwen_panel_rpc","arguments":{"action":"state"}}
            }))
            .unwrap();
        let initial_snap = &initial_state["result"]["structuredContent"]["snapshot"];
        assert_eq!(initial_snap["sessionId"], SESSION_ID);
        let cid = initial_snap["conversationId"].clone();
        let dirs = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":11,"method":"tools/call",
                "params":{"name":"qwen_panel_rpc","arguments":{"action":"browse_dirs","path":dir.path()}}
            }))
            .unwrap();
        assert_eq!(dirs["result"]["structuredContent"]["ok"], true);
        let pre_key = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":12,"method":"tools/call",
                "params":{"name":"qwen_panel_rpc","arguments":{
                    "action":"key",
                    "value":"sk-sp-test-only-value",
                    "save":false,
                    "expectedSessionId":SESSION_ID,
                    "expectedConversationId":cid
                }}
            }))
            .unwrap();
        assert_eq!(pre_key["result"]["structuredContent"]["ok"], true);
        assert_eq!(
            pre_key["result"]["structuredContent"]["snapshot"]["configured"],
            true
        );
        assert!(!pre_key.to_string().contains("sk-sp-"));
        let clear_key = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":13,"method":"tools/call",
                "params":{"name":"qwen_panel_rpc","arguments":{
                    "action":"key",
                    "value":"",
                    "save":false,
                    "expectedSessionId":SESSION_ID,
                    "expectedConversationId":cid
                }}
            }))
            .unwrap();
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

        let state = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":3,"method":"tools/call",
                "params":{"name":"qwen_panel_rpc","arguments":{"action":"state"}}
            }))
            .unwrap();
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
        let tool_blocked = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":6,"method":"tools/call",
                "params":{"name":"qwen_panel_rpc","arguments":{"action":"tool","name":"qwen_read"}}
            }))
            .unwrap();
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
    }
}
