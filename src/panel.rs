//! Local DSH transport, one process per authenticated host. No listening
//! socket. The main chat can only propose a draft, never submit a turn.
use crate::{
    access::{has_plan_key, redact},
    controller::Controller,
    model::{MODELS, Mode, Role, Thinking, short},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

pub struct Panel {
    pub controller: Controller,
    session: String,
    shared: bool,
    draft: String,
    draft_id: String,
    open: u64,
    open_session: String,
}
impl Panel {
    pub fn new(controller: Controller) -> Self {
        Self {
            controller,
            session: String::new(),
            shared: false,
            draft: String::new(),
            draft_id: String::new(),
            open: 0,
            open_session: String::new(),
        }
    }
    fn clear_sharing(&mut self) {
        self.shared = false;
        self.draft.clear();
        self.draft_id.clear();
    }
    fn snapshot(&self) -> Value {
        let app = &self.controller;
        let chat = &app.chat;
        // Bound the payload copied over the plugin transport; the full
        // interaction remains available to the engine on disk.
        let mut size = 0;
        let mut messages = Vec::new();
        for m in chat.messages.iter().rev().take(250) {
            let mut view = m.clone();
            view.detail = short(&view.detail, 4000);
            view.text = redact(&short(&view.text, 65_536));
            size += view.text.len() + view.detail.len();
            if size > 450_000 {
                break;
            }
            messages.push(view);
        }
        if messages.len() < chat.messages.len() {
            messages.push(crate::model::Message::new(
                Role::Notice,
                "面板只显示最近的记录，完整上下文仍在本机。",
            ));
        }
        messages.reverse();
        let project = chat.project.as_deref().and_then(Path::to_str).unwrap_or("");
        let choices: Vec<_> = Thinking::options(&app.prefs.model).iter().map(|level| {
            json!({"value":level, "label":level.label(), "description":level.description(&app.prefs.model)})
        }).collect();
        json!({"ok":true,"snapshot":{
            "revision":app.revision,"project":project,"sessionId":self.session,
            "configured":app.access.configured(),"source":app.access.source,
            "models":MODELS,"model":app.prefs.model,"mode":app.prefs.mode,"thinking":app.prefs.thinking,"share":self.shared,
            "thinkingOptions":choices,"thinkingHint":Thinking::hint(&app.prefs.model),
            "busy":app.busy(),"status":app.status,"warning":app.warning,
            "conversationId":chat.id,"title":chat.title,"messages":messages,"usage":chat.usage,
            "history":&app.history[..app.history.len().min(200)],"draft":self.draft,"draftId":self.draft_id,
            "openSeq":self.open,"openSessionId":self.open_session,"approval":app.approval,
        }})
    }
    pub fn handle(&mut self, v: &Value) -> Result<Value> {
        self.controller.poll();
        let get = |field: &str| -> Result<&str> {
            v[field].as_str().context("请求缺少必要字段。")
        };
        let action = get("action")?;
        if !matches!(action, "state" | "workspace" | "tool") {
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
            "state" => {}
            "workspace" => {
                let session = get("sessionId")?;
                ensure!(session.len() <= 512, "Harness 会话编号无效。");
                let previous = self.controller.chat.project.clone();
                self.controller.project(Path::new(get("path")?))?;
                if self.session != session && previous == self.controller.chat.project {
                    self.controller.new_chat()?;
                }
                if self.session != session || previous != self.controller.chat.project {
                    self.clear_sharing();
                    self.session = session.into();
                    self.controller.touch();
                }
            }
            "key" => self.controller.key(get("value")?, false)?,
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
                let share = v
                    .get("share")
                    .map(|s| s.as_bool().context("共享设置无效。"))
                    .transpose()?;
                if share == Some(true) {
                    ensure!(!self.session.is_empty(), "请先跟随当前 Harness 项目。");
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
            "send" => {
                // A second window may have changed permissions on the same chat.
                let mode = self.controller.prefs.mode;
                if mode == Mode::Yolo || v.get("expectedMode").is_some() {
                    ensure!(
                        v["expectedMode"] == json!(mode),
                        "项目权限已改变，请先核对再发送。"
                    );
                }
                self.controller.send(get("text")?)?;
            }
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
    fn tool(&mut self, name: &str, session: &str, text: &str) -> Result<Value> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Store;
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
}
