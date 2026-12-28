//! A single owner of session, credential, persistence and approval state.
//! The desktop and the DSH helper run separate instances of this type.
use crate::{
    access::{Access, has_plan_key, redact},
    agent::{Running, guard},
    cloud::scrub_error,
    model::{
        Approval, Conversation, Decision, Event, MODELS, Message, Mode, Preferences, Role, Summary,
        now,
    },
    storage::{Store, workspace},
};
use anyhow::{Context, Result, bail, ensure};
use std::{path::Path, sync::mpsc::TryRecvError};
use uuid::Uuid;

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
    running: Option<Running>,
    streaming: bool,
    stopping: bool,
}

impl Controller {
    pub fn open(store: Store, restore: bool) -> Result<Self> {
        let mut warning = None;
        let mut prefs = match store.preferences() {
            Ok(p) => p,
            Err(e) => {
                warning = Some(scrub_error(&e));
                Preferences::default()
            }
        };
        prefs.projects.retain(|p| p.is_absolute());
        prefs.projects.truncate(12);
        let access = match Access::load(&store.root) {
            Ok(a) => a,
            Err(e) => {
                warning = Some(scrub_error(&e));
                Access::empty(&store.root)
            }
        };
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
    pub fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1)
    }
    pub fn project(&mut self, p: &Path) -> Result<()> {
        self.idle()?;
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
        self.chat = Conversation::new(Some(path), &self.prefs.model);
        self.history = history;
        self.touch();
        Ok(())
    }
    pub fn detach_project(&mut self) -> Result<()> {
        self.idle()?;
        let mut prefs = self.prefs.clone();
        prefs.mode = Mode::Chat;
        prefs.without_project = true;
        let history = self.store.list(None)?;
        self.store.save_preferences(&prefs)?;
        self.prefs = prefs;
        if self.chat.project.is_some() {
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
        self.idle()?;
        self.prefs.mode.reset_yolo();
        self.chat = Conversation::new(self.chat.project.clone(), &self.prefs.model);
        self.touch();
        Ok(())
    }
    pub fn resume(&mut self, id: Uuid) -> Result<()> {
        self.idle()?;
        if id == self.chat.id {
            return Ok(());
        }
        let c = self.store.get(id, self.chat.project.as_deref())?;
        if MODELS.contains(&c.model.as_str()) {
            self.prefs.select_model(&c.model);
        }
        self.prefs.mode.reset_yolo();
        self.chat = c;
        self.touch();
        Ok(())
    }
    pub fn import(&mut self, c: Conversation) -> Result<()> {
        self.idle()?;
        ensure!(
            c.project == self.chat.project && c.project.is_some(),
            "记录和所选项目不匹配。"
        );
        self.store.save(&c)?;
        self.prefs.mode.reset_yolo();
        self.chat = c;
        self.refresh()
    }
    pub fn remove(&mut self, id: Uuid) -> Result<()> {
        self.idle()?;
        self.store.delete(id, self.chat.project.as_deref())?;
        if self.chat.id == id {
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
    fn persist(&mut self) -> Result<()> {
        self.chat.updated = now();
        self.store.save(&self.chat)?;
        self.history.retain(|s| s.id != self.chat.id);
        self.history.push(self.chat.summary());
        self.history
            .sort_by_key(|s| std::cmp::Reverse((s.pinned, s.updated)));
        Ok(())
    }

    pub fn send(&mut self, text: &str) -> Result<()> {
        self.idle()?;
        let text = text.trim();
        ensure!(
            !text.is_empty() && text.len() <= 64 * 1024,
            "请输入任务，长度不要超过 64 KiB。"
        );
        ensure!(
            !has_plan_key(text),
            "请在密钥设置中输入专属密钥，不能发送到对话。"
        );
        self.prefs.validate()?;
        guard(&self.prefs, self.chat.usage)?;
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
        let mut chat = self.chat.clone();
        let prompt = redact(text);
        chat.heading(&prompt);
        chat.messages.push(Message::new(Role::User, prompt));
        chat.model.clone_from(&self.prefs.model);
        chat.updated = now();
        // Fail closed if we cannot keep a durable record of the user's turn.
        self.store.save(&chat)?;
        let running = Running::start(self.prefs.clone(), chat.clone(), secret)?;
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
        if pending.question && allow {
            ensure!(
                !answer.trim().is_empty() && answer.len() <= 8192 && !has_plan_key(answer),
                "请填写简短回复，不要包含密钥。"
            );
        }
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
        }
        self.streaming = false;
    }
    fn handle(&mut self, event: Event) {
        self.touch();
        match event {
            Event::Status(s) => {
                if !self.stopping {
                    self.status = s
                }
            }
            Event::Text(s) => {
                if !self.streaming {
                    self.chat.messages.push(Message::new(Role::Assistant, ""));
                    self.streaming = true;
                    if !self.stopping {
                        self.status = "正在回复".into();
                    }
                }
                self.chat.messages.last_mut().unwrap().text.push_str(&s);
            }
            Event::EndText => self.finish_text(),
            Event::Usage(u) => self.chat.usage.add(u),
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
                let mut msg = Message::new(Role::Tool, label);
                msg.detail = detail;
                self.chat.messages.push(msg);
            }
            Event::End(res) => {
                self.finish_text();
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
            self.chat
                .messages
                .push(Message::new(Role::Notice, "上轮在窗口关闭时中止。"));
            let _ = self.persist();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Usage;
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
