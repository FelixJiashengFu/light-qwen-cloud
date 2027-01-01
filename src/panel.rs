//! Local DSH transport, one process per authenticated host. No listening
//! socket. The main chat can only propose a draft, never submit a turn.
use crate::{
    access::{has_plan_key, redact},
    actions::{excerpt::Excerpt, list_project_files},
    cloud::scrub_error,
    controller::Controller,
    model::{HistoryScope, MAX_OUTPUT, MODELS, Mode, PLANS, Role, Thinking, now, short},
    storage::workspace,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// Where unsent text belongs. A conversation without messages is not listed
/// anywhere, so its text waits for the next new one in the same project.
#[derive(PartialEq, Eq, Hash)]
enum Place {
    Chat(Uuid),
    New(Option<PathBuf>),
}

pub struct Panel {
    pub controller: Controller,
    instance: Uuid,
    /// Revision after the last poll, and the oldest one that differs from it
    /// only by a newer Git summary.
    polled: u64,
    same_since: u64,
    session: String,
    shared: bool,
    draft: String,
    draft_id: String,
    open: u64,
    open_session: String,
    editor_drafts: HashMap<Place, String>,
    import_cache: Vec<crate::import::Candidate>,
}
impl Panel {
    pub fn new(controller: Controller) -> Self {
        Self::new_with_session(controller, String::new())
    }
    pub fn new_with_session(controller: Controller, session: impl Into<String>) -> Self {
        Self {
            polled: controller.revision,
            same_since: controller.revision,
            controller,
            instance: Uuid::new_v4(),
            session: session.into(),
            shared: false,
            draft: String::new(),
            draft_id: String::new(),
            open: 0,
            open_session: String::new(),
            editor_drafts: HashMap::new(),
            import_cache: Vec::new(),
        }
    }
    pub fn session_id(&self) -> &str {
        &self.session
    }
    pub fn is_shared(&self) -> bool {
        self.shared
    }
    pub fn open_seq(&self) -> u64 {
        self.open
    }
    pub fn has_draft(&self) -> bool {
        !self.draft.is_empty()
    }
    pub fn bind_session_workspace(&mut self, session: &str, path: &Path) -> Result<()> {
        ensure!(session.len() <= 512, "会话编号无效。");
        let previous = self.controller.chat.project.clone();
        // Naming the project that is already open must work during a turn too.
        if self.session == session && previous.is_some() && previous == Some(workspace(path)?) {
            return Ok(());
        }
        self.controller.project(path)?;
        if self.session != session && previous == self.controller.chat.project {
            self.controller.new_chat()?;
        }
        if self.session != session || previous != self.controller.chat.project {
            self.clear_sharing();
            self.import_cache.clear();
            self.session = session.into();
            self.controller.touch();
        }
        Ok(())
    }
    fn clear_sharing(&mut self) {
        self.shared = false;
        self.draft.clear();
        self.draft_id.clear();
    }
    fn place(&self) -> Place {
        let chat = &self.controller.chat;
        // A branch from the first question has its own text to edit.
        if chat.messages.is_empty() && chat.branch_of.is_none() {
            Place::New(chat.project.clone())
        } else {
            Place::Chat(chat.id)
        }
    }
    pub(crate) fn version(&self) -> String {
        format!("{}-{}", self.instance, self.controller.revision)
    }
    /// Take in finished work and background answers.
    pub fn poll(&mut self) {
        let before = self.controller.revision;
        let running = self.controller.busy();
        self.controller.poll();
        let after = self.controller.revision;
        if running && after != before {
            self.same_since = after;
        } else if before != self.polled {
            self.same_since = before;
        }
        self.polled = after;
    }
    /// Whether the user saw this conversation as it is now. Git answers arrive
    /// in the background a moment after a turn ends, just when the next
    /// question is sent. They change nothing that is sent or approved.
    fn seen(&self, version: &str) -> bool {
        version
            .strip_prefix(&format!("{}-", self.instance))
            .and_then(|n| n.parse().ok())
            .is_some_and(|n: u64| (self.same_since..=self.controller.revision).contains(&n))
    }
    pub fn snapshot(&self) -> Value {
        let app = &self.controller;
        let chat = &app.chat;
        // Bound the payload copied over the plugin transport; the full
        // interaction remains available to the engine on disk.
        let mut size = 0;
        let mut messages = Vec::new();
        for (index, m) in chat.messages.iter().enumerate().rev().take(250) {
            let detail = redact(&short(&m.detail, 4000));
            let text = redact(&short(&m.text, 65_536));
            let reasoning = redact(&short(&m.reasoning, 16_000));
            size += text.len() + detail.len() + reasoning.len();
            if size > 450_000 {
                break;
            }
            messages.push(json!({
                "index": index,
                "role": m.role,
                "text": text,
                "at": m.at,
                "detail": detail,
                "reasoning": reasoning,
                "reply": m.reply,
            }));
        }
        if messages.len() < chat.messages.len() {
            messages.push(json!({"role":Role::Notice,"text":"面板只显示最近的记录，完整对话仍在本机。","at":0}));
        }
        messages.reverse();
        let project = chat.project.as_deref().and_then(Path::to_str).unwrap_or("");
        let choices: Vec<_> = Thinking::options(&app.prefs.model).iter().map(|level| {
            json!({"value":level, "label":level.label(), "description":level.description(&app.prefs.model)})
        }).collect();
        let projects: Vec<String> = app
            .prefs
            .projects
            .iter()
            .filter_map(|p| p.to_str().map(str::to_owned))
            .collect();
        let inst_meta = app.project_instructions().map(|i| i.meta());
        let git = app.git_summary();
        let saved_draft = self
            .editor_drafts
            .get(&self.place())
            .cloned()
            .unwrap_or_default();
        let thinking_by_model = &app.prefs.thinking_by_model;
        let mut snapshot = json!({
            "version":self.version(),"revision":app.revision,"project":project,"projects":projects,"sessionId":self.session,
            "configured":app.access.configured(),"source":app.access.source,"canPersistKey":app.access.can_persist(),
            "models":MODELS,"model":app.prefs.model,"mode":app.prefs.mode,"thinking":app.prefs.thinking,"thinkingByModel":thinking_by_model,"share":self.shared,
            "scope":chat.scope,"context":chat.context_info(chat.scope),"favorites":app.prefs.favorites,
            "branchOf":chat.branch_of,
            "turnReport":chat.last_turn.as_ref().map(|r| format!("{}\n{}", chat.model, r.label())),
            "thinkingOptions":choices,"thinkingHint":Thinking::hint(&app.prefs.model),
            "busy":app.busy(),"status":app.status,"warning":app.warning,
            "conversationId":chat.id,"title":chat.title,"messages":messages,"usage":chat.usage,
            "history":&app.history[..app.history.len().min(200)],"draft":self.draft,"draftId":self.draft_id,
            "savedDraft":saved_draft,
            "openSeq":self.open,"openSessionId":self.open_session,"approval":app.approval,
        });
        if let Some(map) = snapshot.as_object_mut() {
            map.insert("undo".into(), json!(app.undo_preview()));
            map.insert("undoCount".into(), json!(app.undo_count()));
            map.insert(
                "commandTimeoutSecs".into(),
                json!(app.prefs.command_timeout_secs),
            );
            map.insert("autoRetry".into(), json!(app.prefs.auto_retry));
            map.insert("maxRounds".into(), json!(app.prefs.max_rounds));
            map.insert("maxOutput".into(), json!(app.prefs.max_output));
            map.insert("maxOutputLimit".into(), json!(MAX_OUTPUT));
            map.insert("tokenStop".into(), json!(app.prefs.token_stop));
            map.insert(
                "loadProjectInstructions".into(),
                json!(app.prefs.load_project_instructions),
            );
            map.insert(
                "customInstructions".into(),
                json!(app.prefs.custom_instructions),
            );
            map.insert("creditUsed".into(), json!(app.prefs.credit_used));
            map.insert("creditLimit".into(), json!(app.prefs.credit_limit));
            map.insert("plans".into(), json!(PLANS));
            map.insert("creditUpdated".into(), json!(app.prefs.credit_updated));
            map.insert("templates".into(), json!(app.prefs.templates));
            map.insert("projectInstructions".into(), json!(inst_meta));
            map.insert("git".into(), json!(git));
            map.insert(
                "lastPrompt".into(),
                json!(app.last_user_prompt().map(|s| redact(&short(s, 4000)))),
            );
        }
        json!({"ok":true,"snapshot":snapshot})
    }
    pub fn handle(&mut self, v: &Value) -> Result<Value> {
        self.poll();
        let get = |field: &str| -> Result<&str> {
            v[field].as_str().context("请求缺少必要字段。")
        };
        let action = get("action")?;
        if !matches!(action, "state" | "workspace" | "tool" | "browse_dirs") {
            ensure!(
                v["expectedSessionId"].as_str() == Some(self.session.as_str())
                    && v["expectedConversationId"]
                        .as_str()
                        .and_then(|s| Uuid::parse_str(s).ok())
                        == Some(self.controller.chat.id),
                "另一窗口已切换会话，请核对项目后重试。"
            );
        }
        match action {
            // Poll the worker first. An unchanged reply must never mask a
            // streaming chunk, approval, workspace switch or helper restart.
            "state" if v["ifVersion"].as_str().is_some_and(|t| t == self.version()) => {
                return Ok(json!({"ok":true,"unchanged":true}));
            }
            "state" => {}
            "workspace" => {
                let session = get("sessionId")?;
                self.bind_session_workspace(session, Path::new(get("path")?))?;
            }
            "detach_project" => {
                self.controller.detach_project()?;
                self.clear_sharing();
                self.import_cache.clear();
            }
            "key" => {
                let save = v["save"].as_bool().unwrap_or(false);
                if save && !self.controller.access.can_persist() {
                    bail!("当前宿主不支持持久化保存密钥，请取消勾选仅在本次运行中使用。");
                }
                self.controller.key(get("value")?, save)?;
            }
            "scope" => {
                let scope: HistoryScope =
                    serde_json::from_value(v["scope"].clone()).context("未知上下文范围。")?;
                self.controller.set_scope(scope)?;
            }
            "favorite" => {
                let mut p = self.controller.prefs.clone();
                p.toggle_favorite(get("model")?)?;
                self.controller.settings(p)?;
            }
            "fork" => {
                ensure!(
                    self.seen(get("expectedVersion")?),
                    "对话已更新，请重新选择分支起点。"
                );
                let index = usize::try_from(v["index"].as_u64().context("请选择分支起点。")?)?;
                let draft = self.controller.fork(self.controller.chat.id, index)?;
                self.clear_sharing();
                // Send the editable question only in this action response. No
                // panel poll or main-chat tool can retrieve an unsent draft.
                let mut reply = self.snapshot();
                reply["editorText"] = json!(draft);
                return Ok(reply);
            }
            "pin" => self
                .controller
                .pin(Uuid::parse_str(get("conversationId")?)?)?,
            "rename" => self
                .controller
                .rename(Uuid::parse_str(get("conversationId")?)?, get("title")?)?,
            "delete" => {
                let del_id = Uuid::parse_str(get("conversationId")?)?;
                self.controller.remove(del_id)?;
                self.editor_drafts.remove(&Place::Chat(del_id));
            }
            "export_markdown" => {
                let exp_id = v["conversationId"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .unwrap_or(self.controller.chat.id);
                let chat = if exp_id == self.controller.chat.id {
                    self.controller.chat.clone()
                } else {
                    self.controller
                        .store
                        .get(exp_id, self.controller.chat.project.as_deref())?
                };
                let filename = format!(
                    "QwenCloud-{}-{}.md",
                    chrono::Local::now().format("%Y%m%d-%H%M"),
                    &exp_id.to_string()[..8]
                );
                return Ok(json!({
                    "ok": true,
                    "filename": filename,
                    "markdown": redact(&chat.markdown()),
                }));
            }
            "import_list" => {
                let project = self
                    .controller
                    .chat
                    .project
                    .as_deref()
                    .context("请先选择项目文件夹。")?;
                let list = crate::import::discover(project)?;
                let items: Vec<Value> = list
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        json!({
                            "index": i,
                            "id": c.id,
                            "title": c.title,
                            "source": c.source,
                            "updated": c.updated,
                            "count": c.count,
                            "preview": redact(&short(&c.preview, 800)),
                        })
                    })
                    .collect();
                self.import_cache = list;
                return Ok(json!({"ok": true, "items": items}));
            }
            "import_run" => {
                let project = self
                    .controller
                    .chat
                    .project
                    .as_deref()
                    .context("请先选择项目文件夹。")?;
                let idx = usize::try_from(v["index"].as_u64().context("请选择要导入的会话。")?)?;
                let candidate = self
                    .import_cache
                    .get(idx)
                    .context("导入列表已过期，请刷新后重试。")?
                    .clone();
                let imported =
                    crate::import::load(project, &candidate, &self.controller.prefs.model)?;
                self.controller.import(imported)?;
                self.import_cache.clear();
                self.clear_sharing();
            }
            "browse_files" => {
                let project = self
                    .controller
                    .chat
                    .project
                    .as_deref()
                    .context("请先选择项目文件夹。")?;
                let query = v["query"].as_str().unwrap_or("");
                let limit = v["limit"].as_u64().unwrap_or(200).clamp(1, 500) as usize;
                let files = list_project_files(project, query, limit)?;
                return Ok(json!({"ok": true, "files": files}));
            }
            "file_preview" => {
                let project = self
                    .controller
                    .chat
                    .project
                    .as_deref()
                    .context("请先选择项目文件夹。")?;
                let rel = get("path")?;
                let full = project.join(rel);
                let excerpt = Excerpt::open(project, &full)?;
                let total_lines = excerpt.lines();
                let first = v["first"]
                    .as_u64()
                    .unwrap_or(1)
                    .clamp(1, total_lines as u64) as usize;
                let last = v["last"]
                    .as_u64()
                    .unwrap_or(total_lines.min(120) as u64)
                    .clamp(first as u64, total_lines.min(first + 499) as u64)
                    as usize;
                let content = excerpt.fragment(first, last)?;
                return Ok(json!({
                    "ok": true,
                    "path": excerpt.path(),
                    "totalLines": total_lines,
                    "first": first,
                    "last": last,
                    "content": content,
                }));
            }
            "file_excerpt" => {
                let project = self
                    .controller
                    .chat
                    .project
                    .as_deref()
                    .context("请先选择项目文件夹。")?;
                let rel = get("path")?;
                let full = project.join(rel);
                let excerpt = Excerpt::open(project, &full)?;
                let total_lines = excerpt.lines();
                let first = v["first"]
                    .as_u64()
                    .unwrap_or(1)
                    .clamp(1, total_lines as u64) as usize;
                let last = v["last"]
                    .as_u64()
                    .unwrap_or(total_lines.min(80) as u64)
                    .clamp(first as u64, total_lines.min(first + 499) as u64)
                    as usize;
                let draft = v["draft"].as_str().unwrap_or("");
                let text = excerpt.append(project, first, last, draft)?;
                return Ok(json!({"ok": true, "text": text, "path": excerpt.path()}));
            }
            "git_status" => {
                let project = self
                    .controller
                    .chat
                    .project
                    .as_deref()
                    .context("请先选择项目文件夹。")?;
                let git = crate::git::summary(project);
                let staged = v["staged"].as_bool().unwrap_or(false);
                let (diff, error) =
                    if git.is_some() || project.ancestors().any(|dir| dir.join(".git").exists()) {
                        match crate::git::diff_text(project, v["path"].as_str(), staged) {
                            // A note for the model, in brackets, instead of a diff.
                            Ok(text) if text.starts_with('（') => (String::new(), None),
                            Ok(text) => (text, None),
                            Err(e) => (String::new(), Some(scrub_error(&e))),
                        }
                    } else {
                        (String::new(), None)
                    };
                return Ok(json!({"ok": true, "git": git, "diff": diff, "diffError": error}));
            }
            "browse_dirs" => {
                return Ok(browse_dirs(v["path"].as_str(), v["typed"] == true));
            }
            "save_draft" => {
                let text = v["text"].as_str().unwrap_or("");
                let place = self.place();
                if text.is_empty() || has_plan_key(text) || text.len() > 64 * 1024 {
                    self.editor_drafts.remove(&place);
                } else if self.editor_drafts.len() < 64 || self.editor_drafts.contains_key(&place) {
                    self.editor_drafts.insert(place, text.to_owned());
                }
                return Ok(json!({"ok": true}));
            }
            "template_save" => {
                self.controller
                    .set_template(v["id"].as_str(), get("name")?, get("text")?)?;
            }
            "template_delete" => {
                self.controller.remove_template(get("id")?)?;
            }
            "configure" => {
                let mut p = self.controller.prefs.clone();
                if let Some(model) = v.get("model") {
                    p.select_model(model.as_str().context("模型名称无效。")?);
                }
                if let Some(mode) = v.get("mode") {
                    p.mode = serde_json::from_value(mode.clone()).context("未知操作模式。")?;
                    ensure!(p.mode != Mode::Yolo, "请先在侧栏确认 YOLO 风险。");
                }
                if let Some(t) = v.get("thinking") {
                    p.thinking = serde_json::from_value(t.clone()).context("未知思考模式。")?;
                }
                if let Some(n) = v.get("maxRounds").and_then(Value::as_u64) {
                    p.max_rounds = n.min(u32::MAX as u64) as u32;
                }
                if let Some(n) = v.get("maxOutput").and_then(Value::as_u64) {
                    p.max_output = n.min(u32::MAX as u64) as u32;
                }
                if let Some(n) = v.get("tokenStop").and_then(Value::as_u64) {
                    p.token_stop = n;
                }
                if let Some(n) = v.get("commandTimeoutSecs").and_then(Value::as_u64) {
                    p.command_timeout_secs = n.min(u32::MAX as u64) as u32;
                }
                if let Some(b) = v.get("autoRetry").and_then(Value::as_bool) {
                    p.auto_retry = b;
                }
                if let Some(b) = v.get("loadProjectInstructions").and_then(Value::as_bool) {
                    p.load_project_instructions = b;
                }
                if let Some(s) = v.get("customInstructions").and_then(Value::as_str) {
                    p.custom_instructions = s.to_owned();
                }
                if let Some(used_val) = v.get("creditUsed") {
                    if used_val.is_null() {
                        p.credit_used = None;
                    } else if let Some(n) = used_val.as_u64() {
                        p.credit_used = Some(n);
                    }
                    p.credit_updated = now();
                }
                if let Some(limit_val) = v.get("creditLimit").and_then(Value::as_u64) {
                    p.credit_limit = limit_val;
                    p.credit_updated = now();
                }
                let share = v
                    .get("share")
                    .map(|s| s.as_bool().context("共享设置无效。"))
                    .transpose()?;
                if share == Some(true) {
                    ensure!(!self.session.is_empty(), "请先跟随当前项目。");
                }
                self.controller.settings(p)?;
                if let Some(b) = share {
                    self.shared = b;
                }
            }
            "enable_yolo" => {
                ensure!(
                    !self.session.is_empty() && v["confirmed"] == true,
                    "请在已绑定的项目确认 YOLO 风险。"
                );
                self.controller.enable_yolo(self.controller.chat.id)?;
            }
            "new" => {
                self.controller.new_chat()?;
                self.clear_sharing();
            }
            "resume" => {
                self.controller
                    .resume(Uuid::parse_str(get("conversationId")?)?)?;
                self.clear_sharing();
            }
            "send" | "retry" => {
                // A second window may have changed permissions on the same chat.
                let mode = self.controller.prefs.mode;
                if let Some(scope) = v.get("expectedScope") {
                    ensure!(
                        scope == &json!(self.controller.chat.scope),
                        "上下文范围已改变，请核对后再发送。"
                    );
                }
                if mode == Mode::Yolo || v.get("expectedMode").is_some() {
                    ensure!(
                        v["expectedMode"] == json!(mode),
                        "项目权限已改变，请先核对再发送。"
                    );
                }
                if let Some(expected) = v.get("expectedVersion") {
                    ensure!(
                        expected.as_str().is_some_and(|s| self.seen(s)),
                        "对话或设置已更新，请核对模型与当前消息后再发送。"
                    );
                }
                if action == "retry" {
                    self.controller.retry_last()?;
                } else {
                    let place = self.place();
                    self.controller.send(get("text")?)?;
                    self.editor_drafts.remove(&place);
                }
            }
            "undo_edit" => {
                ensure!(v["confirmed"] == true, "请确认撤销这次修改。");
                self.controller
                    .undo_edit(Uuid::parse_str(get("editId")?)?)?;
            }
            "acknowledge_usage" => self.controller.acknowledge_usage()?,
            "interrupt" => self.controller.stop()?,
            "decide" => self.controller.decide(
                Uuid::parse_str(get("approvalId")?)?,
                v["allow"].as_bool().context("需要明确决定。")?,
                v["answer"].as_str().unwrap_or(""),
            )?,
            "clear_draft" => {
                ensure!(
                    get("draftId")? == self.draft_id,
                    "有更新的草稿，请重新查看。"
                );
                self.draft.clear();
                self.draft_id.clear();
                self.controller.touch();
            }
            "tool" => {
                return self.tool(
                    get("name")?,
                    v["sessionId"].as_str().unwrap_or(""),
                    v["text"].as_str().unwrap_or(""),
                );
            }
            _ => bail!("不支持此操作。"),
        }
        Ok(self.snapshot())
    }
    pub fn tool(&mut self, name: &str, session: &str, text: &str) -> Result<Value> {
        let attached = !session.is_empty() && session == self.session;
        let message = match name {
            "qwen_open" => {
                self.open_session = session.into();
                self.open = self.open.wrapping_add(1);
                self.controller.touch();
                "已请求打开 Qwen 侧栏。请在面板核对项目和套餐设置。".to_owned()
            }
            "qwen_status" => {
                if attached {
                    format!(
                        "{} · {} · {} tokens · {}",
                        self.controller.prefs.model,
                        self.controller.status,
                        self.controller.chat.usage.total(),
                        if self.shared {
                            "已允许当前主聊天读取对话正文"
                        } else {
                            "对话正文未共享"
                        }
                    )
                } else {
                    "当前主聊天未绑定 Qwen 侧栏，请在面板选择跟随项目。".into()
                }
            }
            "qwen_draft" => {
                ensure!(attached, "请先在侧栏跟随此 Harness 会话的项目。");
                ensure!(self.draft.is_empty(), "侧栏有一条草稿等待用户处理。");
                ensure!(
                    !text.trim().is_empty() && text.len() <= 32_000 && !has_plan_key(text),
                    "草稿为空、过长或含有密钥。"
                );
                self.draft = redact(text.trim());
                self.draft_id = Uuid::new_v4().to_string();
                self.open_session = session.into();
                self.open = self.open.wrapping_add(1);
                self.controller.touch();
                "已准备草稿，等待本人在 Qwen 侧栏确认并发送。".to_owned()
            }
            "qwen_interrupt" => {
                ensure!(attached, "仅绑定的会话可以停止任务。");
                self.controller.stop()?;
                "正在停止。".to_owned()
            }
            "qwen_read" => {
                ensure!(
                    attached && self.shared,
                    "请本人在侧栏开启当前对话的正文共享。"
                );
                let mut rows = self
                    .controller
                    .chat
                    .messages
                    .iter()
                    .rev()
                    .filter(|m| matches!(m.role, Role::User | Role::Assistant))
                    .take(10)
                    .map(|m| {
                        format!(
                            "{}  {}",
                            if m.role == Role::User {
                                "用户"
                            } else {
                                "QwenCloud"
                            },
                            short(&m.text, 2000)
                        )
                    })
                    .collect::<Vec<_>>();
                rows.reverse();
                if rows.is_empty() {
                    "当前对话为空。".into()
                } else {
                    redact(&rows.join("\n\n"))
                }
            }
            _ => bail!("未知聊天工具。"),
        };
        Ok(json!({"ok":true,"text":message}))
    }
}

/// Stands for the list of drives, one level above `C:\`.
#[cfg(windows)]
const DRIVES: &str = "::drives";
const MAX_FOLDERS: usize = 400;

/// Only asks which letters are in use. Opening a disconnected network drive
/// could take many seconds.
#[cfg(windows)]
fn drives() -> Vec<Value> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        safe fn GetLogicalDrives() -> u32;
    }
    let used = GetLogicalDrives();
    ('A'..='Z')
        .enumerate()
        .filter(|(bit, _)| used & (1 << bit) != 0)
        .map(|(_, letter)| format!("{letter}:\\"))
        .map(|path| json!({"name": path, "path": path}))
        .collect()
}

/// Folders of the system itself, such as the recycle bin.
fn system_folder(entry: &std::fs::DirEntry, name: &str) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN_AND_SYSTEM: u32 = 0x2 | 0x4;
        name.starts_with('$')
            || entry
                .metadata()
                .is_ok_and(|m| m.file_attributes() & HIDDEN_AND_SYSTEM == HIDDEN_AND_SYSTEM)
    }
    #[cfg(not(windows))]
    {
        let _ = (entry, name);
        false
    }
}

/// A `typed` path that does not exist is an error. Otherwise, for example when
/// the last project was moved, browsing starts in the home folder.
fn browse_dirs(start: Option<&str>, typed: bool) -> Value {
    // Explorer copies paths in quotes.
    let start = start
        .map(|s| s.trim().trim_matches('"'))
        .filter(|s| !s.is_empty());
    #[cfg(windows)]
    if start == Some(DRIVES) {
        return json!({
            "ok": true,
            "current": "",
            "parent": null,
            "selectable": false,
            "entries": drives(),
            "more": false,
        });
    }
    let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let wanted = match start {
        None => home.clone(),
        Some(s) => match s.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                home.join(rest.trim_start_matches(['/', '\\']))
            }
            // `D:` alone would mean the working directory on that drive.
            _ if cfg!(windows) && s.len() == 2 && s.ends_with(':') => {
                PathBuf::from(format!("{s}\\"))
            }
            _ => PathBuf::from(s),
        },
    };
    let open = |path: &Path| {
        dunce::canonicalize(path)
            .ok()
            .filter(|p| path.is_absolute() && p.is_dir())
    };
    let current = match open(&wanted) {
        Some(path) => path,
        None if typed => {
            return json!({"ok": false, "error": "找不到这个文件夹，请检查路径。"});
        }
        None => match open(&home) {
            Some(path) => path,
            None => return json!({"ok": false, "error": "无法读取目录。"}),
        },
    };
    let parent = current.parent().and_then(Path::to_str).map(str::to_owned);
    // A whole drive cannot be a project, so its root is only a way through.
    let selectable = parent.is_some();
    #[cfg(windows)]
    let parent = parent.or_else(|| Some(DRIVES.to_owned()));
    let mut entries = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(&current) {
        for entry in read_dir.take(20_000).flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with('.')
                || name.chars().any(char::is_control)
                || system_folder(&entry, &name)
            {
                continue;
            }
            if let Some(full) = entry.path().to_str() {
                entries.push((name.to_lowercase(), name, full.to_owned()));
            }
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let more = entries.len() > MAX_FOLDERS;
    let out: Vec<Value> = entries
        .into_iter()
        .take(MAX_FOLDERS)
        .map(|(_, name, path)| json!({"name": name, "path": path}))
        .collect();
    json!({
        "ok": true,
        "current": current.to_str().unwrap_or(""),
        "parent": parent,
        "selectable": selectable,
        "entries": out,
        "more": more,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::Conversation, storage::Store};
    #[test]
    fn panel_enforces_per_model_options_and_conversation_bound_yolo() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut panel = Panel::new(Controller::open(
            Store::at(tmp.path().join("data"))?,
            false,
        )?);
        panel.handle(&json!({"action":"workspace","path":tmp.path(),"sessionId":"s"}))?;
        let id = panel.controller.chat.id;
        let bind = |mut data: Value| {
            data["expectedConversationId"] = json!(id);
            data["expectedSessionId"] = json!("s");
            data
        };
        let p = panel.handle(&bind(
            json!({"action":"configure","model":"glm-5.4","thinking":"Max"}),
        ))?;
        assert_eq!(
            p["snapshot"]["thinkingOptions"].as_array().unwrap().len(),
            4
        );
        assert!(
            panel
                .handle(&bind(json!({"action":"configure","thinking":"Off"})))
                .is_err()
        );
        let p = panel.handle(&bind(json!({"action":"configure","model":"auto"})))?;
        assert_eq!(p["snapshot"]["thinking"], "Default");
        let p = panel.handle(&bind(json!({"action":"configure","model":"glm-5.4"})))?;
        assert_eq!(p["snapshot"]["thinking"], "Max");
        for req in [
            json!({"action":"configure","mode":"Yolo"}),
            json!({"action":"enable_yolo"}),
            json!({"action":"enable_yolo","confirmed":false}),
        ] {
            assert!(panel.handle(&bind(req)).is_err());
        }
        let grant = bind(json!({"action":"enable_yolo","confirmed":true}));
        let p = panel.handle(&grant)?;
        assert_eq!(p["snapshot"]["mode"], "Yolo");
        let err = panel
            .handle(&bind(
                json!({"action":"send","text":"test","expectedMode":"Review"}),
            ))
            .unwrap_err();
        assert!(err.to_string().contains("权限"));
        assert!(!panel.controller.busy());
        let p =
            panel.handle(&json!({"action":"workspace","path":tmp.path(),"sessionId":"other"}))?;
        assert_eq!(p["snapshot"]["mode"], "Review");
        assert!(panel.handle(&grant).is_err());
        Ok(())
    }
    #[test]
    fn forking_is_guarded_clears_grants_and_does_not_send() -> Result<()> {
        use crate::model::Message;
        let d = tempfile::tempdir()?;
        let mut panel = Panel::new(Controller::open(Store::at(d.path().join("store"))?, false)?);
        panel.handle(&json!({"action":"workspace","path":d.path(),"sessionId":"abc"}))?;
        let id = panel.controller.chat.id;
        panel.controller.chat.messages = vec![
            Message::new(Role::User, "original"),
            Message::new(Role::Assistant, "first"),
            Message::new(Role::User, "edit me"),
        ];
        panel.controller.store.save(&panel.controller.chat)?;
        let req = |mut v: Value| {
            v["expectedConversationId"] = json!(id);
            v["expectedSessionId"] = json!("abc");
            v
        };
        panel.handle(&req(json!({"action":"configure","share":true})))?;
        panel.handle(&req(json!({"action":"enable_yolo","confirmed":true})))?;
        let before = panel.version();
        panel.handle(&req(json!({"action":"scope","scope":"Recent4"})))?;
        let err = panel
            .handle(&req(
                json!({"action":"send","text":"test","expectedMode":"Yolo","expectedScope":"All"}),
            ))
            .unwrap_err();
        assert!(err.to_string().contains("上下文"));
        panel.handle(&req(json!({"action":"favorite","model":"qwen4-max"})))?;
        assert!(
            panel
                .handle(&req(
                    json!({"action":"fork","index":2,"expectedVersion":before})
                ))
                .is_err()
        );
        let stale = panel.handle(&req(
            json!({"action":"send","text":"stale","expectedMode":"Yolo","expectedScope":"Recent4","expectedVersion":before}),
        )).unwrap_err();
        assert!(stale.to_string().contains("已更新") && !panel.controller.busy());
        let result = panel.handle(&req(
            json!({"action":"fork","index":2,"expectedVersion":panel.version()}),
        ))?;
        let s = &result["snapshot"];
        assert_eq!(s["branchOf"], json!(id));
        assert_eq!(s["messages"].as_array().unwrap().len(), 2);
        assert_eq!(s["scope"], "Recent4");
        assert_eq!(s["mode"], "Review");
        assert_eq!(s["share"], false);
        assert_eq!(s["usage"]["requests"], 0);
        assert_eq!(result["editorText"], "edit me");
        assert_eq!(s["favorites"], json!(["qwen4-max"]));
        assert!(
            !panel
                .handle(&json!({"action":"state"}))?
                .to_string()
                .contains("edit me")
        );
        assert!(panel.handle(&req(json!({"action":"new"}))).is_err());
        let original = panel
            .controller
            .store
            .get(id, panel.controller.chat.project.as_deref())?;
        assert_eq!(original.messages.len(), 3);
        Ok(())
    }

    #[test]
    fn unchanged_polls_skip_snapshots_and_expire_on_restart_or_mutation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let open = || -> Result<Panel> {
            Ok(Panel::new(Controller::open(
                Store::at(tmp.path().join("state"))?,
                false,
            )?))
        };
        let mut panel = open()?;
        let s = panel.handle(&json!({"action":"state"}))?;
        let probe = json!({"action":"state","ifVersion":s["snapshot"]["version"]});
        assert_eq!(panel.handle(&probe)?, json!({"ok":true,"unchanged":true}));
        panel.handle(&json!({"action":"workspace","path":tmp.path(),"sessionId":"abc"}))?;
        let updated = panel.handle(&probe)?;
        assert_eq!(updated["snapshot"]["sessionId"], "abc");
        assert_ne!(updated["snapshot"]["version"], s["snapshot"]["version"]);
        drop(panel);
        let mut restarted = open()?;
        assert!(restarted.handle(&probe)?["snapshot"].is_object());
        Ok(())
    }

    #[test]
    fn no_automatic_spending_or_transcript_leakage() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let c = Controller::open(Store::at(dir.path().join("data"))?, false)?;
        let mut panel = Panel::new(c);
        let v = panel.handle(&json!({"action":"workspace","path":dir.path(),"sessionId":"one"}))?;
        assert_eq!(v["snapshot"]["sessionId"], "one");
        let id = panel.controller.chat.id;
        let s=panel.handle(&json!({"action":"key","value":"sk-sp-test-only-value","expectedSessionId":"one","expectedConversationId":id}))?;
        assert!(!s.to_string().contains("sk-sp-"));
        let updated=panel.handle(&json!({"action":"key","value":"sk-spd-synthetic.part_one.part-two","expectedSessionId":"one","expectedConversationId":id}))?;
        assert_eq!(updated["snapshot"]["configured"], true);
        assert!(!updated.to_string().contains("synthetic"));
        assert!(panel.handle(&json!({"action":"tool","name":"qwen_draft","text":"sk-spd-synthetic.part_one.part-two","sessionId":"one"})).is_err());
        let draft =
            json!({"action":"tool","name":"qwen_draft","text":"check tests","sessionId":"one"});
        panel.handle(&draft)?;
        assert!(!panel.controller.busy());
        assert!(panel.controller.chat.messages.is_empty());
        let read = json!({"action":"tool","name":"qwen_read","sessionId":"one"});
        assert!(panel.handle(&read).is_err());
        panel.handle(&json!({"action":"configure","share":true,"expectedSessionId":"one","expectedConversationId":id}))?;
        assert!(panel.handle(&read)?.get("text").is_some());
        assert!(
            panel
                .handle(&json!({"action":"tool","name":"qwen_read","sessionId":"two"}))
                .is_err()
        );
        panel.handle(
            &json!({"action":"new","expectedSessionId":"one","expectedConversationId":id}),
        )?;
        assert!(panel.handle(&json!({"action":"send","text":"stale","expectedSessionId":"one","expectedConversationId":id})).is_err());
        assert!(!panel.controller.busy());
        assert!(panel.handle(&read).is_err());
        assert!(
            panel
                .handle(&json!({"action":"tool","name":"send","sessionId":"one"}))
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn v04_actions_autoread_multi_undo_files_templates_and_drafts() -> Result<()> {
        use crate::actions::Proposal;
        use crate::model::Event;
        use std::fs;
        let dir = tempfile::tempdir()?;
        let root = dunce::canonicalize(dir.path())?;
        fs::write(root.join("sample.rs"), "fn a() {}\nfn b() {}\nfn c() {}\n")?;
        let mut panel = Panel::new(Controller::open(Store::at(root.join("db"))?, false)?);
        let ws = panel.handle(&json!({"action":"workspace","path":root,"sessionId":"ag"}))?;
        let id = ws["snapshot"]["conversationId"].clone();
        let bind = |mut v: Value| {
            v["expectedSessionId"] = json!("ag");
            v["expectedConversationId"] = id.clone();
            v
        };
        // AutoRead allowed via configure; YOLO still blocked.
        let cfg = panel.handle(&bind(json!({
            "action":"configure",
            "mode":"AutoRead",
            "commandTimeoutSecs":240,
            "customInstructions":"Be concise"
        })))?;
        assert_eq!(cfg["snapshot"]["mode"], "AutoRead");
        assert_eq!(cfg["snapshot"]["commandTimeoutSecs"], 240);
        // Saving is refused only where the system offers no protected storage.
        let can_persist = panel.controller.access.can_persist();
        let saved = panel.handle(&bind(
            json!({"action":"key","value":"sk-sp-test-only-1234","save":true}),
        ));
        assert_eq!(saved.is_ok(), can_persist);
        panel.handle(&bind(json!({"action":"key","value":"","save":false})))?;
        // File browse / preview / excerpt.
        let files = panel.handle(&bind(json!({"action":"browse_files","query":"*.rs"})))?;
        assert!(
            files["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x == "sample.rs")
        );
        let prev = panel.handle(&bind(
            json!({"action":"file_preview","path":"sample.rs","first":1,"last":2}),
        ))?;
        assert_eq!(prev["totalLines"], 3);
        let exc = panel.handle(&bind(
            json!({"action":"file_excerpt","path":"sample.rs","first":2,"last":2,"draft":"check"}),
        ))?;
        assert!(exc["text"].as_str().unwrap().contains("fn b() {}"));
        // Templates.
        let tpl = panel.handle(&bind(
            json!({"action":"template_save","name":"审查","text":"请审查改动"}),
        ))?;
        let tid = tpl["snapshot"]["templates"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let tpl_del = panel.handle(&bind(json!({"action":"template_delete","id":tid})))?;
        assert!(
            tpl_del["snapshot"]["templates"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        // Saved draft round-trip and secret rejection.
        panel.handle(&bind(json!({"action":"save_draft","text":"draft content"})))?;
        assert_eq!(
            panel.handle(&json!({"action":"state"}))?["snapshot"]["savedDraft"],
            "draft content"
        );
        panel.handle(&bind(
            json!({"action":"save_draft","text":"sk-sp-secret-must-drop"}),
        ))?;
        assert_eq!(
            panel.handle(&json!({"action":"state"}))?["snapshot"]["savedDraft"],
            ""
        );
        // Multi-step undo stack (LIFO).
        let p1 = Proposal::new(
            Mode::Review,
            &root,
            "replace_text",
            &json!({"path":"sample.rs","before":"fn a()","after":"fn a1()"}).to_string(),
        )?;
        let r1 = p1.execute("", 60).await?.undo;
        let p2 = Proposal::new(
            Mode::Review,
            &root,
            "replace_text",
            &json!({"path":"sample.rs","before":"fn b()","after":"fn b1()"}).to_string(),
        )?;
        let r2 = p2.execute("", 60).await?.undo;
        let r1 = r1.unwrap();
        let r2 = r2.unwrap();
        let id1 = r1.preview.id;
        let id2 = r2.preview.id;
        panel.controller.handle(Event::Edited(Box::new(r1)));
        panel.controller.handle(Event::Edited(Box::new(r2)));
        let st = panel.handle(&json!({"action":"state"}))?;
        assert_eq!(st["snapshot"]["undoCount"], 2);
        let u1 = panel.handle(&bind(
            json!({"action":"undo_edit","editId":id2,"confirmed":true}),
        ))?;
        assert_eq!(u1["snapshot"]["undoCount"], 1);
        assert!(fs::read_to_string(root.join("sample.rs"))?.contains("fn a1()"));
        assert!(fs::read_to_string(root.join("sample.rs"))?.contains("fn b()"));
        let u2 = panel.handle(&bind(
            json!({"action":"undo_edit","editId":id1,"confirmed":true}),
        ))?;
        assert_eq!(u2["snapshot"]["undoCount"], 0);
        assert!(fs::read_to_string(root.join("sample.rs"))?.contains("fn a()"));
        // Export markdown & browse_dirs & delete.
        let exp = panel.handle(&bind(json!({"action":"export_markdown"})))?;
        assert!(exp["filename"].as_str().unwrap().ends_with(".md"));
        let dirs = panel.handle(&bind(json!({"action":"browse_dirs","path":root})))?;
        assert_eq!(dirs["ok"], true);
        let _ = Event::EndText;
        Ok(())
    }

    #[test]
    fn folders_can_be_typed_and_browsed_across_drives() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = dunce::canonicalize(tmp.path())?;
        for name in ["beta", "Alpha", "$RECYCLE.BIN", ".hidden"] {
            std::fs::create_dir(root.join(name))?;
        }
        std::fs::write(root.join("file.txt"), "")?;
        let text = root.to_str().unwrap();
        let names = |v: &Value| -> Vec<String> {
            v["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["name"].as_str().unwrap().to_owned())
                .collect()
        };
        for typed in [text.to_owned(), format!("  \"{text}\" ")] {
            let v = browse_dirs(Some(&typed), true);
            assert_eq!((&v["ok"], &v["current"]), (&json!(true), &json!(text)));
            assert_eq!(
                (&v["selectable"], &v["more"]),
                (&json!(true), &json!(false))
            );
            let mut expected = vec!["Alpha", "beta"];
            if !cfg!(windows) {
                expected.insert(0, "$RECYCLE.BIN");
            }
            assert_eq!(names(&v), expected);
        }
        let missing = root.join("missing");
        for bad in [missing.to_str().unwrap(), "beta", "./beta"] {
            let typed = browse_dirs(Some(bad), true);
            assert!(typed["error"].as_str().unwrap().contains("找不到"));
            // A project that was moved away still leaves a place to start from.
            assert_eq!(browse_dirs(Some(bad), false)["ok"], true);
        }
        assert_eq!(browse_dirs(Some("~"), true), browse_dirs(None, false));

        // Going up from any folder reaches a root that cannot be a project.
        let mut at = browse_dirs(Some(text), false);
        for _ in 0..40 {
            if at["selectable"] == false {
                break;
            }
            at = browse_dirs(at["parent"].as_str(), false);
        }
        assert_eq!(at["selectable"], false);
        if cfg!(windows) {
            assert!(names(&at).iter().all(|n| !n.starts_with('$')));
            let drive = at["current"].clone();
            let list = browse_dirs(at["parent"].as_str(), false);
            assert_eq!(
                (&list["selectable"], &list["parent"]),
                (&json!(false), &Value::Null)
            );
            let entries = list["entries"].as_array().unwrap();
            assert!(entries.iter().any(|e| e["path"] == drive), "{list} {drive}");
            let short = drive.as_str().unwrap().trim_end_matches('\\');
            assert_eq!(browse_dirs(Some(short), true)["current"], drive);
        } else {
            assert_eq!(at["parent"], Value::Null);
        }
        Ok(())
    }

    #[test]
    fn git_problems_are_reported_apart_from_the_diff() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = dunce::canonicalize(tmp.path())?;
        let project = root.join("项目");
        std::fs::create_dir(&project)?;
        let mut panel = Panel::new(Controller::open(Store::at(root.join("db"))?, false)?);
        panel.handle(&json!({"action":"workspace","path":project,"sessionId":"g"}))?;
        let id = panel.controller.chat.id;
        let mut status = |staged: bool, path: &str| {
            panel.handle(&json!({
                "action":"git_status","staged":staged,"path":path,
                "expectedSessionId":"g","expectedConversationId":id
            }))
        };
        // Most chat folders are not repositories. That is not an error.
        let plain = status(false, "")?;
        assert_eq!(
            plain,
            json!({"ok":true,"git":null,"diff":"","diffError":null})
        );

        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&project)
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
            assert!(out.status.success(), "{args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(project.join("a.txt"), "one\n")?;
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);
        // Nothing to show must not look like a diff line.
        let clean = status(false, "")?;
        assert_eq!(
            (&clean["diff"], &clean["diffError"]),
            (&json!(""), &Value::Null)
        );
        assert_eq!(clean["git"]["branch"], "main");
        std::fs::write(project.join("a.txt"), "two\n")?;
        let changed = status(false, "")?;
        assert!(changed["diff"].as_str().unwrap().contains("+two"));
        assert_eq!(status(true, "")?["diff"], "");
        // One refused file leaves the summary in place.
        let refused = status(false, ".env")?;
        assert_eq!(
            (&refused["diff"], &refused["git"]["branch"]),
            (&json!(""), &json!("main"))
        );
        assert!(!refused["diffError"].as_str().unwrap().is_empty());
        // A folder Git cannot read is not reported as "no repository".
        std::fs::write(project.join(".git/config"), "[broken\n")?;
        let broken = status(false, "")?;
        assert_eq!(broken["git"], Value::Null);
        assert!(!broken["diffError"].as_str().unwrap().is_empty());
        Ok(())
    }

    #[test]
    fn a_git_answer_does_not_get_in_the_way_of_sending() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = dunce::canonicalize(tmp.path())?;
        let project = root.join("项目");
        std::fs::create_dir(&project)?;
        let git = std::process::Command::new("git")
            .current_dir(&project)
            .args(["init", "-q", "-b", "main"])
            .output()?;
        assert!(git.status.success());
        let store = Store::at(root.join("db"))?;
        let access = crate::access::Access::empty(&store.root);
        let mut panel = Panel::new(Controller::open_with_access(store, access, false)?);
        let id = panel.controller.chat.id;
        let keyed = panel.handle(&json!({
            "action":"key","value":"sk-sp-test-only-value",
            "expectedSessionId":"","expectedConversationId":id
        }))?;
        // The page shows this state while Git is still being asked.
        let shown = panel.handle(&json!({"action":"workspace","path":project,"sessionId":"g"}))?;
        let shown = &shown["snapshot"];
        while panel.controller.git_loading() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let request = |mut fields: Value| {
            fields["expectedSessionId"] = json!("g");
            fields["expectedConversationId"] = shown["conversationId"].clone();
            fields
        };
        let send = |version: &Value| {
            request(json!({
                "action":"send","text":"hello","expectedMode":shown["mode"],
                "expectedScope":shown["scope"],"expectedVersion":version
            }))
        };
        panel.handle(&request(json!({"action":"save_draft","text":"hello"})))?;
        assert_ne!(shown["version"], panel.version());
        // What the user has not seen still refuses the message.
        let instance = panel.instance;
        for stale in [
            keyed["snapshot"]["version"].clone(),
            json!(""),
            json!(format!("{instance}-")),
            json!(format!("{instance}-{}", panel.controller.revision + 1)),
            json!(format!("{}-{}", Uuid::nil(), panel.controller.revision)),
        ] {
            let error = panel.handle(&send(&stale)).unwrap_err().to_string();
            assert!(error.contains("已更新"), "{error}");
        }
        let sent = panel.handle(&send(&shown["version"]))?;
        assert_eq!(sent["snapshot"]["busy"], true);
        // The project is still a repository during the turn.
        assert_eq!(sent["snapshot"]["git"]["branch"], "main");
        // The end of the turn is news for whoever sends the next message.
        while panel.controller.busy() {
            std::thread::sleep(std::time::Duration::from_millis(5));
            panel.poll();
        }
        assert!(!panel.seen(sent["snapshot"]["version"].as_str().unwrap()));
        assert!(panel.seen(&panel.version()));
        Ok(())
    }

    #[test]
    fn unsent_text_of_a_new_conversation_is_not_lost() -> Result<()> {
        use crate::model::Message;
        let tmp = tempfile::tempdir()?;
        let root = dunce::canonicalize(tmp.path())?;
        for name in ["one", "two"] {
            std::fs::create_dir(root.join(name))?;
        }
        let store = Store::at(root.join("db"))?;
        let mut old = Conversation::new(Some(root.join("one")), "auto");
        old.messages.push(Message::new(Role::User, "old question"));
        store.save(&old)?;
        let access = crate::access::Access::empty(&store.root);
        let mut panel = Panel::new(Controller::open_with_access(store, access, false)?);
        // Returns the text that the composer shows after the action.
        let run = |panel: &mut Panel, mut request: Value| -> Result<Value> {
            request["expectedSessionId"] = json!(panel.session);
            request["expectedConversationId"] = json!(panel.controller.chat.id);
            Ok(panel.handle(&request)?["snapshot"]["savedDraft"].clone())
        };
        let open =
            |name: &str| json!({"action":"workspace","path":root.join(name),"sessionId":"s"});
        let save = |text: &str| json!({"action":"save_draft","text":text});
        let resume = json!({"action":"resume","conversationId":old.id});
        let new = json!({"action":"new"});

        run(&mut panel, open("one"))?;
        run(&mut panel, save("long new text"))?;
        assert_eq!(run(&mut panel, resume.clone())?, "");
        run(&mut panel, save("reply to the old one"))?;
        assert_eq!(run(&mut panel, new.clone())?, "long new text");
        assert_eq!(run(&mut panel, open("two"))?, "");
        assert_eq!(run(&mut panel, open("one"))?, "long new text");
        assert_eq!(run(&mut panel, resume.clone())?, "reply to the old one");
        // A branch without messages does not take the text of a new conversation.
        let fork = json!({"action":"fork","index":0,"expectedVersion":panel.version()});
        assert_eq!(run(&mut panel, fork)?, "");
        run(&mut panel, save("edited question"))?;
        assert_eq!(run(&mut panel, new.clone())?, "long new text");
        // Sent text is gone for good.
        run(
            &mut panel,
            json!({"action":"key","value":"sk-sp-test-only-value"}),
        )?;
        run(&mut panel, json!({"action":"send","text":"long new text"}))?;
        while panel.controller.busy() {
            std::thread::sleep(std::time::Duration::from_millis(5));
            panel.poll();
        }
        assert_eq!(run(&mut panel, json!({"action":"state"}))?, "");
        assert_eq!(run(&mut panel, new)?, "");
        Ok(())
    }
}
