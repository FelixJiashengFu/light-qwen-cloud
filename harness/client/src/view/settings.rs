//! Fields that are saved with a button. They follow the helper until the
//! user types, and a save button is enabled only while something differs.
use super::*;
use crate::model::{after_saving, count, follows};
use serde_json::Value;

const LIMITS: [(&str, &str, &str); 4] = [
    ("max_rounds", "maxRounds", "每轮最多请求"),
    ("max_output", "maxOutput", "单次输出上限"),
    ("token_stop", "tokenStop", "会话暂停阈值"),
    ("timeout", "commandTimeoutSecs", "命令超时"),
];
const CUSTOM: (&str, &str) = ("custom", "customInstructions");
const USED: (&str, &str) = ("credit_used", "creditUsed");
const TOTAL: (&str, &str) = ("credit_limit", "creditLimit");

impl View {
    fn follow(&self, cache: &mut Cache, key: &'static str, value: String) {
        let known = cache.fields.get(key);
        if known == Some(&value) {
            return;
        }
        if follows(known.map(String::as_str), &self.field(key)) {
            self.set_value(key, &value);
        }
        cache.fields.insert(key, value);
    }
    fn changed(&self, cache: &Cache, key: &str) -> bool {
        cache
            .fields
            .get(key)
            .is_some_and(|known| *known != self.field(key))
    }
    /// Saved fields show what was stored, unless the user typed on meanwhile.
    pub(super) fn saved_settings(&self, sent: &Value) {
        let mut cache = self.last.borrow_mut();
        let pairs = LIMITS.iter().map(|(key, name, _)| (*key, *name));
        for (key, name) in pairs.chain([CUSTOM, USED, TOTAL]) {
            let Some(value) = sent.get(name) else {
                continue;
            };
            match after_saving(value, &self.field(key)) {
                Some(known) => cache.fields.insert(key, known),
                None => cache.fields.remove(key),
            };
        }
    }

    pub(super) fn render_settings(&self, s: &Snapshot, cache: &mut Cache, blocked: bool) {
        for (key, value) in [
            ("max_rounds", s.max_rounds),
            ("max_output", s.max_output),
            ("token_stop", s.token_stop),
            ("timeout", s.command_timeout_secs),
            (TOTAL.0, s.credit_limit),
        ] {
            self.follow(cache, key, value.to_string());
        }
        self.follow(
            cache,
            USED.0,
            s.credit_used.map(|n| n.to_string()).unwrap_or_default(),
        );
        self.follow(cache, CUSTOM.0, s.custom_instructions.clone());
        for (key, on) in [
            ("auto_retry", s.auto_retry),
            ("load_rules", s.load_project_instructions),
        ] {
            if let Some(el) = self.input(key) {
                if !blocked {
                    el.set_checked(on);
                }
                el.set_disabled(blocked);
            }
        }
        self.txt(
            "rules_note",
            &match &s.project_instructions {
                Some(rules) => format!("已检测到 {}（{} 字节）", rules.source, rules.bytes),
                None if s.load_project_instructions => {
                    "当前项目没有可加载的规则文件，例如 AGENTS.md。".into()
                }
                None => String::new(),
            },
        );
        self.txt(
            "credit_note",
            &match s.credit_used {
                Some(used) if s.credit_updated > 0 => format!(
                    "{} 记录剩余 {} Credits",
                    short_time(s.credit_updated),
                    grouped(s.credit_limit.saturating_sub(used))
                ),
                _ => String::new(),
            },
        );
        self.txt(
            "project_path",
            if s.project.is_empty() {
                "未绑定项目"
            } else {
                &s.project
            },
        );
        self.btn("detach", blocked || s.project.is_empty());
        self.hide("save_key_row", !s.can_persist_key);
        self.gate_settings(cache, blocked);
    }
    pub(super) fn gate_settings(&self, cache: &Cache, blocked: bool) {
        let limits = LIMITS.iter().any(|(key, ..)| self.changed(cache, key));
        self.btn("save_limits", blocked || !limits);
        self.btn("save_custom", blocked || !self.changed(cache, CUSTOM.0));
        self.btn(
            "save_credits",
            blocked || !(self.changed(cache, USED.0) || self.changed(cache, TOTAL.0)),
        );
        let keep = self.keeps_key();
        self.txt(
            "key_note",
            if keep {
                "加密保存后，下次启动自动使用。请勿在主聊天发送密钥。"
            } else {
                "仅本次运行有效。请勿在主聊天发送密钥。"
            },
        );
        if let Some(btn) = self.button("save") {
            let label = if keep {
                "保存并使用"
            } else {
                "本次使用"
            };
            if btn.text_content().as_deref() != Some(label) {
                btn.set_text_content(Some(label));
            }
        }
    }
    /// The box is only offered where the helper has protected storage.
    pub(super) fn keeps_key(&self) -> bool {
        self.el("save_key_row")
            .is_some_and(|row| !row.has_attribute("hidden"))
            && self.input("save_key").is_some_and(|el| el.checked())
    }

    pub(super) fn save_settings(self: &Rc<Self>, app: &Rc<Runtime>, action: &str) {
        let mut request = json!({"action":"configure"});
        let result = match action {
            "save_limits" => LIMITS.iter().try_for_each(|(key, name, label)| {
                // Send only what changed: another window may own the rest.
                if self.changed(&self.last.borrow(), key) {
                    request[*name] = json!(count(&self.value(key), label)?);
                }
                Ok(())
            }),
            "save_credits" => (|| {
                let used = self.value(USED.0);
                request[USED.1] = if used.trim().is_empty() {
                    Value::Null
                } else {
                    json!(count(&used, "已用 Credits ")?)
                };
                request[TOTAL.1] = json!(count(&self.value(TOTAL.0), "总额度")?);
                Ok(())
            })(),
            _ => {
                let text = self.text(CUSTOM.0);
                if text.len() > 8192 {
                    Err("自定义指令超过 8 KiB，请精简后再保存。".to_owned())
                } else if crate::plan_key::contains_plan_key(&text) {
                    Err("请勿在自定义指令中保存套餐密钥。".to_owned())
                } else {
                    request[CUSTOM.1] = json!(text);
                    Ok(())
                }
            }
        };
        match result {
            Ok(()) => app.act(self, request),
            Err(reason) => app.fail(&reason),
        }
    }
}
