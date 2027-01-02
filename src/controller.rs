//! A single owner of session, credential, persistence and approval state.
//! The desktop and the DSH helper run separate instances of this type.
use crate::{
    access::{Access, has_plan_key, redact},
    agent::{Running, guard},
    cloud::scrub_error,
    context::{HistoryScope, MAX_PROMPT_BYTES},
    model::{
        Approval, Conversation, Decision, Event, MODELS, Message, Mode, Preferences, Role, Summary,
        TurnReport, now,
    },
    storage::{Store, workspace},
};
use anyhow::{Context, Result, bail, ensure};
use std::time::{Duration, Instant};
use std::{path::Path, sync::mpsc::TryRecvError};
use uuid::Uuid;

const CHECKPOINT: Duration = Duration::from_secs(2);
const RETRY_SAVE: Duration = Duration::from_secs(5);

pub struct Controller {
    pub store: Store,
    pub prefs: Preferences,
    pub access: Access,
    pub chat: Conversation,
    pub history: Vec<Summary>,
    pub status: String,
    pub approval: Option<Approval>,
    pub revision: u64,
    pub warning: Option<String>,
    edit_history: Vec<crate::actions::LastEdit>,
    git: crate::git::Watch,
    git_seen: u64,
    /// The last attempt to save this conversation failed.
    unsaved: bool,
    saved_at: Instant,
    active_turn: Option<(Instant, TurnReport)>,
    running: Option<Running>,
    streaming: bool,
    stopping: bool,
}

impl Controller {
    pub fn open(store: Store, restore: bool) -> Result<Self> {
        let access = Access::load(&store.root);
        Self::open_or_warn(store, access, restore)
    }

    /// Start without a key when the saved one cannot be read, and say so.
    pub fn open_or_warn(store: Store, access: Result<Access>, restore: bool) -> Result<Self> {
        let (access, problem) = match access {
            Ok(access) => (access, None),
            Err(e) => (Access::empty(&store.root), Some(scrub_error(&e))),
        };
        let mut app = Self::open_with_access(store, access, restore)?;
        app.warning = app.warning.take().or(problem);
        Ok(app)
    }

    pub fn open_with_access(store: Store, access: Access, restore: bool) -> Result<Self> {
        let (mut prefs, warning) = store.preferences();
        prefs.projects.retain(|p| p.is_absolute());
        prefs.projects.truncate(12);
        let project = if restore && !prefs.without_project {
            prefs
                .projects
                .first()
                .and_then(|p| workspace(p).ok().filter(|dir| dir == p))
        } else {
            None
        };
        let history = store.list(project.as_deref())?;
        let chat = Conversation::new(project, &prefs.model);
        Ok(Self {
            store,
            prefs,
            access,
            chat,
            history,
            status: "就绪".into(),
            approval: None,
            revision: 1,
            warning,
            edit_history: Vec::new(),
            git: Default::default(),
            git_seen: 0,
            unsaved: false,
            saved_at: Instant::now(),
            active_turn: None,
            running: None,
            streaming: false,
            stopping: false,
        })
    }
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }
    pub fn stopping(&self) -> bool {
        self.stopping
    }
    pub fn idle(&self) -> Result<()> {
        ensure!(!self.busy(), "请先停止当前回合，或等待本轮结束。");
        Ok(())
    }
    /// Before another conversation replaces this one.
    fn leave(&mut self) -> Result<()> {
        self.idle()?;
        if self.unsaved
            && let Err(e) = self.persist()
        {
            // Report it once. The user may decide to go on without it.
            self.unsaved = false;
            bail!("{e} 当前对话尚未保存，可先导出。再次操作将直接切换。");
        }
        Ok(())
    }
    pub fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1)
    }
    pub fn project(&mut self, p: &Path) -> Result<()> {
        self.leave()?;
        let path = workspace(p)?;
        if self.chat.project.as_ref() == Some(&path) {
            return Ok(());
        }
        let history = self.store.list(Some(&path))?;
        let mut prefs = self.prefs.clone();
        prefs.projects.retain(|dir| dir != &path);
        prefs.projects.insert(0, path.clone());
        prefs.without_project = false;
        prefs.mode.reset_yolo();
        prefs.projects.truncate(12);
        self.store.save_preferences(&prefs)?;
        self.prefs = prefs;
        self.edit_history.clear();
        self.chat = Conversation::new(Some(path), &self.prefs.model);
        self.history = history;
        self.touch();
        Ok(())
    }
    pub fn detach_project(&mut self) -> Result<()> {
        self.leave()?;
        let mut prefs = self.prefs.clone();
        prefs.mode = Mode::Chat;
        prefs.without_project = true;
        let history = self.store.list(None)?;
        self.store.save_preferences(&prefs)?;
        self.prefs = prefs;
        if self.chat.project.is_some() {
            self.edit_history.clear();
            self.chat = Conversation::new(None, &self.prefs.model);
            self.history = history;
        }
        self.touch();
        Ok(())
    }
    pub fn enable_yolo(&mut self, conversation: Uuid) -> Result<()> {
        self.idle()?;
        ensure!(self.chat.id == conversation, "对话已切换，请重新确认。");
        let project = self
            .chat
            .project
            .as_deref()
            .context("请先选择可信任的项目文件夹。")?;
        ensure!(workspace(project)? == project, "项目已变化，请重新选择。");
        let mut prefs = self.prefs.clone();
        prefs.mode = Mode::Yolo;
        self.store.save_preferences(&prefs)?;
        self.prefs = prefs;
        self.touch();
        Ok(())
    }
    pub fn settings(&mut self, mut prefs: Preferences) -> Result<()> {
        self.idle()?;
        ensure!(
            prefs.mode != Mode::Yolo || self.prefs.mode == Mode::Yolo,
            "请在当前对话单独确认开启 YOLO。"
        );
        prefs.projects.clone_from(&self.prefs.projects);
        self.store.save_preferences(&prefs)?;
        self.prefs = prefs;
        self.touch();
        Ok(())
    }
    pub fn key(&mut self, key: &str, save: bool) -> Result<()> {
        self.idle()?;
        if key.is_empty() {
            self.access.forget()?
        } else {
            self.access.change(key, save)?
        }
        self.touch();
        Ok(())
    }
    pub fn new_chat(&mut self) -> Result<()> {
        self.leave()?;
        self.prefs.mode.reset_yolo();
        self.edit_history.clear();
        self.chat = Conversation::new(self.chat.project.clone(), &self.prefs.model);
        self.touch();
        Ok(())
    }
    pub fn set_scope(&mut self, scope: HistoryScope) -> Result<()> {
        self.idle()?;
        if scope == self.chat.scope {
            return Ok(());
        }
        let old = self.chat.scope;
        self.chat.scope = scope;
        if !self.chat.messages.is_empty()
            && let Err(e) = self.store.save(&self.chat)
        {
            self.chat.scope = old;
            return Err(e);
        }
        self.touch();
        Ok(())
    }
    pub fn fork(&mut self, id: Uuid, index: usize) -> Result<String> {
        self.leave()?;
        ensure!(self.chat.id == id, "对话已切换，请重新选择消息。");
        let (copy, draft) = self.chat.fork_at(index, &self.prefs.model)?;
        if !copy.messages.is_empty() {
            self.store.save(&copy)?;
            self.history.push(copy.summary());
            self.history
                .sort_by_key(|s| std::cmp::Reverse((s.pinned, s.updated, s.id)));
        }
        self.edit_history.clear();
        self.chat = copy;
        self.prefs.mode.reset_yolo();
        self.touch();
        Ok(draft)
    }
    pub fn resume(&mut self, id: Uuid) -> Result<()> {
        self.idle()?;
        if id == self.chat.id {
            return Ok(());
        }
        self.leave()?;
        let mut c = self.store.get(id, self.chat.project.as_deref())?;
        if c.unfinished {
            // Only one instance can open this folder, so nobody else runs it.
            c.unfinished = false;
            c.messages.push(Message::new(
                Role::Notice,
                "上轮没有正常结束，之后的内容可能缺失。请核对已执行的操作。",
            ));
            self.store.save(&c)?;
        }
        if MODELS.contains(&c.model.as_str()) {
            self.prefs.select_model(&c.model);
        }
        self.prefs.mode.reset_yolo();
        self.edit_history.clear();
        self.chat = c;
        self.touch();
        Ok(())
    }
    pub fn import(&mut self, c: Conversation) -> Result<()> {
        self.leave()?;
        ensure!(
            c.project == self.chat.project && c.project.is_some(),
            "记录和所选项目不匹配。"
        );
        self.store.save(&c)?;
        self.prefs.mode.reset_yolo();
        self.edit_history.clear();
        self.chat = c;
        self.refresh()
    }
    pub fn remove(&mut self, id: Uuid) -> Result<()> {
        self.idle()?;
        self.store.delete(id, self.chat.project.as_deref())?;
        if self.chat.id == id {
            self.unsaved = false;
            self.new_chat()?
        }
        self.refresh()
    }
    pub fn pin(&mut self, id: Uuid) -> Result<()> {
        self.idle()?;
        self.store.pin(id, self.chat.project.as_deref())?;
        if self.chat.id == id {
            self.chat.pinned = !self.chat.pinned;
        }
        self.refresh()
    }
    pub fn rename(&mut self, id: Uuid, title: &str) -> Result<()> {
        self.idle()?;
        self.store.rename(id, self.chat.project.as_deref(), title)?;
        if self.chat.id == id {
            self.chat.title = redact(title.trim());
        }
        self.refresh()
    }
    fn refresh(&mut self) -> Result<()> {
        self.history = self.store.list(self.chat.project.as_deref())?;
        self.touch();
        Ok(())
    }
    /// Save the finished parts of a running turn now and then, so that a crash
    /// or a power cut does not lose them.
    fn checkpoint(&mut self) {
        // A reply that is still arriving has not been checked for keys.
        if self.running.is_some() && !self.streaming && self.saved_at.elapsed() > CHECKPOINT {
            let _ = self.persist();
        }
    }
    fn persist(&mut self) -> Result<()> {
        self.saved_at = Instant::now();
        self.chat.updated = now();
        self.unsaved = true;
        self.store.save(&self.chat)?;
        self.unsaved = false;
        self.history.retain(|s| s.id != self.chat.id);
        self.history.push(self.chat.summary());
        self.history
            .sort_by_key(|s| std::cmp::Reverse((s.pinned, s.updated, s.id)));
        Ok(())
    }

    pub fn send(&mut self, text: &str) -> Result<()> {
        self.idle()?;
        let text = text.trim();
        ensure!(
            !text.is_empty() && text.len() <= MAX_PROMPT_BYTES,
            "请输入任务，长度不要超过 64 KiB。"
        );
        ensure!(
            !has_plan_key(text),
            "请在密钥设置中输入专属密钥，不能发送到对话。"
        );
        let prompt = redact(text);
        let mut chat = self.chat.clone();
        chat.heading(&prompt);
        chat.messages.push(Message::new(Role::User, prompt));
        self.begin(chat)
    }

    /// Ask the last question again without touching anything being drafted.
    /// If the failed turn left only notices, they are replaced; otherwise the
    /// partial reply and finished operations stay and the question is repeated.
    pub fn retry_last(&mut self) -> Result<()> {
        self.idle()?;
        let mut chat = self.chat.clone();
        let at = chat
            .messages
            .iter()
            .rposition(Message::is_question)
            .context("没有可重试的消息。")?;
        let nothing_done = chat.messages[at + 1..].iter().all(|m| {
            m.role == Role::Notice || m.role == Role::Assistant && m.text.trim().is_empty()
        });
        if nothing_done {
            chat.messages.truncate(at + 1);
            chat.messages[at].at = now();
        } else {
            let text = chat.messages[at].text.clone();
            chat.messages.push(Message::new(Role::User, text));
        }
        self.begin(chat)
    }

    /// Start a turn. The last message of `chat` is the question to send.
    fn begin(&mut self, mut chat: Conversation) -> Result<()> {
        self.prefs.validate()?;
        guard(&self.prefs, chat.usage)?;
        let secret = self.access.credential()?;
        if self.prefs.mode != Mode::Chat {
            let project = self
                .chat
                .project
                .as_deref()
                .context("请先选择项目文件夹，或切换到「仅对话」。")?;
            ensure!(
                workspace(project)? == project,
                "原项目目录已变化，请重新选择。"
            );
        }
        let question = chat.messages.pop().context("请输入任务。")?;
        chat.context_info(chat.scope).check(&question.text)?;
        chat.messages.push(question);
        chat.model.clone_from(&self.prefs.model);
        chat.last_turn = None;
        chat.unfinished = true;
        chat.updated = now();
        // Fail closed if we cannot keep a durable record of the user's turn.
        self.store.save(&chat)?;
        let start = Instant::now();
        let running = Running::start(self.prefs.clone(), chat.clone(), secret)?;
        self.saved_at = start;
        self.unsaved = false;
        self.active_turn = Some((
            start,
            TurnReport {
                thinking: self.prefs.thinking,
                ..Default::default()
            },
        ));
        self.chat = chat;
        self.status = "正在连接".into();
        self.streaming = false;
        self.stopping = false;
        self.running = Some(running);
        self.touch();
        Ok(())
    }
    pub fn decide(&mut self, id: Uuid, allow: bool, answer: &str) -> Result<()> {
        let pending = self.approval.as_ref().context("当前没有待审批操作。")?;
        ensure!(id == pending.id && !self.stopping, "审批已过期。");
        // A rejection may carry a reason, which the model receives.
        ensure!(
            answer.len() <= 8192 && !has_plan_key(answer),
            "请填写简短回复，不要包含密钥。"
        );
        ensure!(
            !pending.question || !allow || !answer.trim().is_empty(),
            "请填写简短回复，不要包含密钥。"
        );
        self.running
            .as_ref()
            .context("本轮已结束。")?
            .decide(Decision {
                id,
                allow,
                answer: answer.to_owned(),
            })?;
        self.approval = None;
        self.status = "正在继续".into();
        self.touch();
        Ok(())
    }
    /// The user has checked requests whose usage the service did not report.
    /// The count is kept, but no longer pauses a conversation with a limit.
    pub fn acknowledge_usage(&mut self) -> Result<()> {
        self.idle()?;
        let usage = &mut self.chat.usage;
        usage.acknowledged = usage.acknowledged.saturating_add(usage.unreported);
        usage.unreported = 0;
        self.persist()?;
        self.touch();
        Ok(())
    }
    pub fn undo_preview(&self) -> Option<&Approval> {
        self.edit_history.last().map(|edit| &edit.preview)
    }

    pub fn undo_count(&self) -> usize {
        self.edit_history.len()
    }

    pub fn last_user_prompt(&self) -> Option<&str> {
        self.chat
            .messages
            .iter()
            .rev()
            .find(|m| m.is_question())
            .map(|m| m.text.as_str())
    }

    pub fn project_instructions(&self) -> Option<crate::instructions::ProjectInstructions> {
        self.chat
            .project
            .as_deref()
            .and_then(crate::instructions::discover)
    }

    /// The latest known state. Never waits for Git; a newer answer raises
    /// `revision` at the next poll.
    pub fn git_summary(&self) -> Option<crate::git::GitSummary> {
        self.git.read(self.chat.project.as_deref()?)
    }
    pub fn git_loading(&self) -> bool {
        self.git.loading()
    }

    pub fn set_template(&mut self, id: Option<&str>, name: &str, text: &str) -> Result<()> {
        self.idle()?;
        let mut p = self.prefs.clone();
        let clean_name = name.trim();
        let clean_text = text.trim();
        ensure!(
            !clean_name.is_empty() && !clean_text.is_empty(),
            "模板名称和内容不能为空。"
        );
        let tpl_id = id
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        if let Some(existing) = p.templates.iter_mut().find(|t| t.id == tpl_id) {
            existing.name = clean_name.to_owned();
            existing.text = clean_text.to_owned();
        } else {
            p.templates.push(crate::model::PromptTemplate {
                id: tpl_id,
                name: clean_name.to_owned(),
                text: clean_text.to_owned(),
            });
        }
        p.validate()?;
        self.settings(p)
    }

    pub fn remove_template(&mut self, id: &str) -> Result<()> {
        self.idle()?;
        let mut p = self.prefs.clone();
        p.templates.retain(|t| t.id != id);
        self.settings(p)
    }

    /// Called only from a dedicated local confirmation, never from a model tool.
    pub fn undo_edit(&mut self, id: Uuid) -> Result<()> {
        self.idle()?;
        ensure!(
            self.prefs.mode.can_write(),
            "当前权限不允许写入，请先切换到逐项确认。"
        );
        let edit = self
            .edit_history
            .last()
            .context("此对话没有可撤销的替换。")?;
        ensure!(edit.preview.id == id, "撤销预览已过期，请重新确认。");
        let project = self.chat.project.as_deref().context("请先选择项目。")?;
        edit.restore(project)?;
        let label = format!("已{}", edit.preview.label);
        self.edit_history.pop();
        self.git.expire();
        self.chat.messages.push(Message::new(Role::Tool, label));
        if let Err(err) = self.persist() {
            self.warning = Some(scrub_error(&err));
        }
        self.touch();
        Ok(())
    }

    pub fn stop(&mut self) -> Result<()> {
        let Some(task) = &mut self.running else {
            bail!("当前没有正在进行的任务。")
        };
        task.cancel();
        self.stopping = true;
        self.status = "正在停止".into();
        self.approval = None;
        self.touch();
        Ok(())
    }
    fn finish_text(&mut self) {
        if self.streaming
            && let Some(last) = self.chat.messages.last_mut()
        {
            last.text = redact(&last.text);
            if !last.reasoning.is_empty() {
                last.reasoning = redact(&last.reasoning);
            }
        }
        self.streaming = false;
    }
    pub(crate) fn handle(&mut self, event: Event) {
        self.touch();
        match event {
            Event::Status(s) => {
                if !self.stopping {
                    self.status = s
                }
            }
            Event::Reasoning(s) => {
                if !self.streaming {
                    self.chat.messages.push(Message::new(Role::Assistant, ""));
                    self.streaming = true;
                }
                if let Some(last) = self.chat.messages.last_mut()
                    && last.reasoning.len() < 64_000
                {
                    last.reasoning.push_str(&s);
                }
            }
            Event::Text(s) => {
                if !self.streaming {
                    self.chat.messages.push(Message::new(Role::Assistant, ""));
                    self.streaming = true;
                }
                let last = self.chat.messages.last_mut().unwrap();
                // The message may exist already, from the reasoning before it.
                if last.text.is_empty() && !self.stopping {
                    self.status = "正在回复".into();
                }
                last.text.push_str(&s);
            }
            Event::EndText => self.finish_text(),
            Event::Usage(u) => {
                self.chat.usage.add(u);
                if let Some((_, report)) = &mut self.active_turn {
                    report.usage.add(u);
                }
                self.checkpoint();
            }
            Event::Answered { question, answer } => {
                if let Some((_, report)) = &mut self.active_turn {
                    report.tools = report.tools.saturating_add(1);
                }
                self.chat
                    .messages
                    .push(Message::new(Role::Assistant, redact(&question)));
                let mut reply = Message::new(Role::User, redact(&answer));
                reply.reply = true;
                self.chat.messages.push(reply);
                self.checkpoint();
            }
            Event::Edited(edit) => {
                if self.edit_history.len() >= 16 {
                    self.edit_history.remove(0);
                }
                self.edit_history.push(*edit);
            }
            Event::Ask(card) => {
                if !self.stopping {
                    self.status = if card.question {
                        "等待回答"
                    } else {
                        "等待审批"
                    }
                    .into();
                    self.approval = Some(card);
                }
            }
            Event::Tool { label, detail } => {
                if let Some((_, report)) = &mut self.active_turn {
                    report.tools = report.tools.saturating_add(1);
                }
                let mut msg = Message::new(Role::Tool, label);
                msg.detail = detail;
                self.chat.messages.push(msg);
                self.checkpoint();
            }
            Event::End(res) => {
                if let Some((start, mut report)) = self.active_turn.take() {
                    report.elapsed_ms = start.elapsed().as_millis() as u64;
                    report.completed = res.is_ok();
                    report.stopped = self.stopping && res.is_err();
                    self.chat.last_turn = Some(report);
                }
                self.finish_text();
                self.git.expire();
                self.chat.unfinished = false;
                self.running = None;
                self.status = "就绪".into();
                self.approval = None;
                self.stopping = false;
                if let Err(e) = res {
                    self.chat
                        .messages
                        .push(Message::new(Role::Notice, scrub_error(&e)));
                }
                if let Err(e) = self.persist() {
                    self.warning = Some(scrub_error(&e))
                }
            }
        }
    }

    pub fn poll(&mut self) {
        let seen = self.git.changes();
        if self.git_seen != seen {
            self.git_seen = seen;
            self.touch();
        }
        if self.unsaved && self.running.is_none() && self.saved_at.elapsed() > RETRY_SAVE {
            let _ = self.persist();
        }
        for _ in 0..512 {
            let Some(task) = &self.running else { break };
            match task.events.try_recv() {
                Ok(event) => self.handle(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.handle(Event::End(Err(anyhow::anyhow!("本轮意外中断。"))))
                }
            }
        }
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        if let Some(mut run) = self.running.take() {
            run.cancel();
            // Consume any final usage checkpoint before closing the journal.
            while let Ok(event) = run.events.recv() {
                match event {
                    Event::End(result) => {
                        self.handle(Event::End(result));
                        return;
                    }
                    other => self.handle(other),
                }
            }
            self.finish_text();
            self.chat.unfinished = false;
            self.chat
                .messages
                .push(Message::new(Role::Notice, "上轮在窗口关闭时中止。"));
            let _ = self.persist();
        } else if self.unsaved {
            let _ = self.persist();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Usage;

    #[test]
    fn latest_turn_is_independent_of_chat_totals_and_does_not_follow_branches() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut app = Controller::open(Store::at(temp.path().join("test"))?, false)?;
        app.chat.usage.input = 500;
        app.chat.messages.push(Message::new(Role::User, "demo"));
        app.active_turn = Some((
            Instant::now(),
            TurnReport {
                thinking: crate::model::Thinking::XHigh,
                ..Default::default()
            },
        ));
        for _ in 0..2 {
            app.handle(Event::Usage(Usage {
                input: 10,
                output: 3,
                requests: 1,
                ..Default::default()
            }));
        }
        app.handle(Event::Tool {
            label: "test".into(),
            detail: "transient".into(),
        });
        app.handle(Event::Text("answer".into()));
        app.handle(Event::End(Ok(())));
        let id = app.chat.id;
        let saved = app.store.get(id, None)?;
        let report = saved.last_turn.as_ref().unwrap();
        assert!(report.completed && report.label().contains("超高"));
        assert_eq!(
            (report.usage.total(), report.usage.requests, report.tools),
            (26, 2, 1)
        );
        assert_eq!(saved.usage.total(), 526);
        assert!(!saved.markdown().contains("上轮"));
        app.fork(id, 2)?;
        assert!(app.chat.last_turn.is_none());
        app.active_turn = Some((Instant::now(), TurnReport::default()));
        app.stopping = true;
        app.handle(Event::End(Err(anyhow::anyhow!("cancelled"))));
        let stopped = app.chat.last_turn.as_ref().unwrap();
        assert!(stopped.stopped && !stopped.completed);
        Ok(())
    }
    /// A running turn is saved in between, without the reply that is still
    /// arriving, and reopening the conversation says that it was cut short.
    #[test]
    fn a_crash_keeps_finished_steps_and_answers() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let data = temp.path().join("test");
        let mut app = Controller::open(Store::at(data.clone())?, false)?;
        let id = app.chat.id;
        app.chat.messages.push(Message::new(Role::User, "整理数据"));
        app.chat.unfinished = true;
        app.running = Some(Running::idle());
        app.active_turn = Some((Instant::now(), TurnReport::default()));
        let old = Instant::now() - CHECKPOINT * 2;
        app.saved_at = old;
        app.handle(Event::Text("part of a reply".into()));
        app.handle(Event::Usage(Usage {
            input: 9,
            requests: 1,
            ..Default::default()
        }));
        assert!(app.store.get(id, None).is_err(), "saved an unchecked reply");
        app.handle(Event::EndText);
        app.handle(Event::Answered {
            question: "哪种格式？".into(),
            answer: "只用 CSV".into(),
        });
        let saved = app.store.get(id, None)?;
        assert!(saved.unfinished && saved.usage.input == 9);
        let roles: Vec<_> = saved.messages.iter().map(|m| (m.role, m.reply)).collect();
        assert_eq!(
            roles,
            [
                (Role::User, false),
                (Role::Assistant, false),
                (Role::Assistant, false),
                (Role::User, true)
            ]
        );
        app.saved_at = old;
        app.handle(Event::Tool {
            label: "修改 · a.csv".into(),
            detail: String::new(),
        });
        // The process ends here without an End event.
        let crashed = std::fs::read(data.join("sessions").join(format!("{id}.json")))?;
        drop(app);
        std::fs::write(data.join("sessions").join(format!("{id}.json")), crashed)?;
        let mut app = Controller::open(Store::at(data)?, false)?;
        app.resume(id)?;
        let last = app.chat.messages.last().unwrap();
        assert!(last.role == Role::Notice && last.text.contains("没有正常结束"));
        assert!(app.chat.messages.iter().any(|m| m.text.contains("a.csv")));
        let count = app.chat.messages.len();
        app.new_chat()?;
        app.resume(id)?;
        assert_eq!(app.chat.messages.len(), count);
        Ok(())
    }

    #[test]
    fn unreported_usage_can_be_checked_and_accepted() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut app = Controller::open(Store::at(temp.path().join("test"))?, false)?;
        app.chat.messages.push(Message::new(Role::User, "demo"));
        app.chat.usage.unreported = 2;
        let prefs = Preferences {
            token_stop: 1000,
            ..Default::default()
        };
        assert!(crate::agent::guard(&prefs, app.chat.usage).is_err());
        app.acknowledge_usage()?;
        assert!(crate::agent::guard(&prefs, app.chat.usage).is_ok());
        let saved = app.store.get(app.chat.id, None)?;
        assert_eq!((saved.usage.unreported, saved.usage.acknowledged), (0, 2));
        Ok(())
    }

    #[tokio::test]
    async fn local_undo_restores_exact_bytes_and_rejects_stale_or_foreign_changes() -> Result<()> {
        use crate::actions::Proposal;
        use std::fs;
        let tmp = tempfile::tempdir()?;
        let base = dunce::canonicalize(tmp.path())?;
        let mut app = Controller::open(Store::at(base.join("db"))?, false)?;
        app.project(&base)?;
        let file = base.join("script.py");
        let old = "注释\r\n能量 = 27.2\r\n# unchanged content\r\n";
        fs::write(&file, old)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o750))?;
        }
        let replacement =
            serde_json::json!({"path":"script.py","before":"27.2","after":"27.2114"}).to_string();
        let apply = || Proposal::new(Mode::Yolo, &base, "replace_text", &replacement);
        let proposal = apply()?;
        assert!(proposal.approval.preview.contains("第 2 行，第 6 列起"));
        assert!(!proposal.approval.preview.contains("unchanged content"));
        let receipt = proposal.execute("", 60).await?.undo;
        let receipt = receipt.unwrap();
        assert!(!format!("{receipt:?}").contains("27.2"));
        app.handle(Event::Edited(Box::new(receipt)));
        let id = app.undo_preview().unwrap().id;
        assert!(app.undo_edit(Uuid::new_v4()).is_err());
        assert!(fs::read_to_string(&file)?.contains("27.2114"));
        app.prefs.mode = Mode::Read;
        assert!(app.undo_edit(id).is_err());
        app.prefs.mode = Mode::Review;
        app.undo_edit(id)?;
        assert_eq!(fs::read_to_string(&file)?, old);
        assert!(!app.busy() && app.undo_preview().is_none());
        assert!(app.undo_edit(id).is_err());
        assert_eq!(app.chat.usage.requests, 0);
        assert!(!app.chat.markdown().contains("27.2"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o750);
        }
        let receipt = apply()?.execute("", 60).await?.undo;
        app.handle(Event::Edited(Box::new(receipt.unwrap())));
        let id = app.undo_preview().unwrap().id;
        fs::write(&file, "user changed the file")?;
        assert!(app.undo_edit(id).is_err());
        assert_eq!(fs::read_to_string(&file)?, "user changed the file");
        app.new_chat()?;
        assert!(app.undo_preview().is_none());
        assert!(app.undo_edit(id).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn undo_via_panel_requires_confirmation_and_returns_only_diff() -> Result<()> {
        use crate::{actions::Proposal, panel::Panel};
        use serde_json::json;
        use std::fs;
        let dir = tempfile::tempdir()?;
        let root = dunce::canonicalize(dir.path())?;
        let mut app = Controller::open(Store::at(root.join("store"))?, false)?;
        app.project(&root)?;
        let file = root.join("example.txt");
        fs::write(&file, "other line\ncurrent\n")?;
        let args = json!({"path":"example.txt","before":"current","after":"updated"});
        let change = Proposal::new(Mode::Review, &root, "replace_text", &args.to_string())?;
        let receipt = change.execute("", 60).await?.undo;
        app.handle(Event::Edited(Box::new(receipt.unwrap())));
        let mut panel = Panel::new(app);
        let state = panel.handle(&json!({"action":"state"}))?;
        let view = &state["snapshot"];
        assert!(
            view["undo"]["preview"]
                .as_str()
                .unwrap()
                .contains("updated")
        );
        assert!(!state.to_string().contains("other line"));
        let mut request = json!({"action":"undo_edit","editId":view["undo"]["id"],
            "expectedConversationId":view["conversationId"], "expectedSessionId":""});
        assert!(panel.handle(&request).is_err());
        assert!(fs::read_to_string(&file)?.contains("updated"));
        request["confirmed"] = json!(true);
        let done = panel.handle(&request)?;
        assert!(done["snapshot"]["undo"].is_null());
        assert!(panel.handle(&request).is_err());
        assert_eq!(fs::read_to_string(&file)?, "other line\ncurrent\n");
        assert_eq!(done["snapshot"]["usage"]["requests"], 0);
        Ok(())
    }

    #[test]
    fn conversations_without_a_folder_remain_reachable() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let data = tmp.path().join("store");
        let mut app = Controller::open(Store::at(data.clone())?, true)?;
        app.detach_project()?;
        app.chat
            .messages
            .push(Message::new(Role::User, "plain text"));
        app.persist()?;
        let id = app.chat.id;
        app.project(tmp.path())?;
        assert!(app.history.is_empty());
        app.detach_project()?;
        assert_eq!(app.history[0].id, id);
        drop(app);
        let app = Controller::open(Store::at(data)?, true)?;
        assert!(app.chat.project.is_none());
        assert_eq!(app.history[0].id, id);
        Ok(())
    }
    /// Without a word the user would take the key for lost, or never saved.
    #[cfg(windows)]
    #[test]
    fn a_saved_key_that_cannot_be_read_is_reported() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::at(tmp.path().join("store"))?;
        std::fs::write(store.root.join("plan.dpapi"), b"from another account")?;
        let app = Controller::open(store, false)?;
        assert!(!app.access.configured());
        assert!(app.warning.as_ref().is_some_and(|s| s.contains("密钥")));
        Ok(())
    }

    /// Some models send their reasoning first, which opens the message.
    #[test]
    fn the_status_follows_the_reply_after_its_reasoning() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut app = Controller::open(Store::at(tmp.path().join("store"))?, false)?;
        app.handle(Event::Status("正在思考".into()));
        app.handle(Event::Reasoning("先想".into()));
        assert_eq!(app.status, "正在思考");
        app.handle(Event::Text("答".into()));
        assert_eq!(app.status, "正在回复");
        assert_eq!(app.chat.messages.len(), 1);
        Ok(())
    }

    #[test]
    fn yolo_is_never_saved_or_carried_to_another_conversation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let data = tmp.path().join("store");
        let mut app = Controller::open(Store::at(data.clone())?, true)?;
        assert!(app.enable_yolo(app.chat.id).is_err());
        app.project(tmp.path())?;
        let stale = app.chat.id;
        app.persist()?;
        app.new_chat()?;
        assert!(app.enable_yolo(stale).is_err());
        let mut forced = app.prefs.clone();
        forced.mode = Mode::Yolo;
        assert!(app.settings(forced).is_err());
        app.enable_yolo(app.chat.id)?;
        let mut changed = app.prefs.clone();
        changed.select_model("qwen4-max");
        app.settings(changed)?;
        assert_eq!(app.prefs.mode, Mode::Yolo);
        assert!(!std::fs::read_to_string(data.join("settings.json"))?.contains("Yolo"));
        app.resume(stale)?;
        assert_eq!(app.prefs.mode, Mode::Review);
        app.enable_yolo(app.chat.id)?;
        app.import(Conversation::new(app.chat.project.clone(), "auto"))?;
        assert_eq!(app.prefs.mode, Mode::Review);
        app.enable_yolo(app.chat.id)?;
        let other = tmp.path().join("another");
        std::fs::create_dir(&other)?;
        app.project(&other)?;
        assert_eq!(app.prefs.mode, Mode::Review);
        app.enable_yolo(app.chat.id)?;
        drop(app);
        let app = Controller::open(Store::at(data)?, true)?;
        assert_eq!(app.prefs.mode, Mode::Review);
        Ok(())
    }
    #[test]
    fn restart_uses_saved_project_and_messages() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let data = tmp.path().join("store");
        let id = {
            let mut app = Controller::open(Store::at(data.clone())?, true)?;
            app.access = Access::empty(&app.store.root);
            app.project(tmp.path())?;
            assert!(app.send("sk-sp-example00000000").is_err());
            assert!(
                app.send("sk-spd-synthetic.part_one.part-two")
                    .unwrap_err()
                    .to_string()
                    .contains("密钥设置")
            );
            assert!(app.send("no key").is_err());
            app.chat
                .messages
                .push(Message::new(Role::User, "最初的问题"));
            app.handle(Event::Text("答".into()));
            app.handle(Event::Text("案".into()));
            app.handle(Event::Tool {
                label: "列目录".into(),
                detail: "PRIVATE TOOL BODY".into(),
            });
            app.handle(Event::Usage(Usage {
                input: 9,
                output: 2,
                ..Default::default()
            }));
            app.handle(Event::End(Ok(())));
            app.chat.id
        };
        let mut app = Controller::open(Store::at(data)?, true)?;
        assert_eq!(app.history.len(), 1);
        app.resume(id)?;
        assert_eq!(app.chat.usage.total(), 11);
        assert_eq!(app.chat.messages[1].text, "答案");
        assert_eq!(app.chat.messages[2].detail, "");
        assert!(!app.chat.markdown().contains("PRIVATE TOOL BODY"));
        Ok(())
    }
}
