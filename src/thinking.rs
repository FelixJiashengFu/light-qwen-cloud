//! A single capability table for the desktop, sidebar and wire format.
//! Only expose distinct levels, not aliases that the service rounds.
//! https://docs.qwencloud.com/api-reference/chat/openai-chat
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Thinking {
    #[default]
    Default,
    On,
    Off,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl Thinking {
    pub fn options(model: &str) -> &'static [Self] {
        use Thinking::*;
        match model {
            "qwen4-max" | "qwen4-35b-a3b" => &[Default, Off, On, Low, High, XHigh],
            "qwen3.8-max" | "qwen3.8-flash" | "qwen3.6-flash" => {
                &[Default, Off, On, Low, Medium, XHigh]
            }
            "qwen3.7-max" | "qwen3.7-plus" => &[Default, Off, On, Low, Medium, High, Max],
            "glm-5.4" | "glm-5.3" => &[Default, Low, High, Max],
            "glm-5.2" | "deepseek-v4-pro" => &[Default, Off, On, High, Max],
            "deepseek-v4-pro-0813"
            | "deepseek-v4-flash-0731"
            | "deepseek-v4.1-flash"
            | "deepseek-v4.1-flash-1017"
            | "deepseek-v4.1-flash-1214" => &[Default, Off, On, Low, High, Max],
            _ => &[Default],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "跟随模型",
            Self::On => "开启思考",
            Self::Off => "关闭思考",
            Self::Low => "低",
            Self::Medium => "中",
            Self::High => "高",
            Self::XHigh => "超高",
            Self::Max => "最高",
        }
    }

    fn effort(self) -> Option<&'static str> {
        match self {
            Self::Low => Some("low"),
            Self::Medium => Some("medium"),
            Self::High => Some("high"),
            Self::XHigh => Some("xhigh"),
            Self::Max => Some("max"),
            _ => None,
        }
    }

    // Qwen3.7 supports thinking_budget, with no documented effort levels.
    // These are client-selected caps. They do not change max_tokens.
    fn budget(self, model: &str) -> Option<u32> {
        if !matches!(model, "qwen3.7-max" | "qwen3.7-plus") {
            return None;
        }
        match self {
            Self::Low => Some(4_096),
            Self::Medium => Some(16_384),
            Self::High => Some(65_536),
            Self::Max => Some(262_144),
            _ => None,
        }
    }

    /// `max_tokens` for an answer of up to `answer` tokens. On most models the
    /// limit covers reasoning and answer together, so leave room for both;
    /// otherwise a hard question ends before the answer begins.
    /// https://docs.qwencloud.com/api-reference/chat/openai-chat
    pub fn output_limit(self, model: &str, answer: u32) -> u32 {
        let off = self == Self::Off;
        let (shared, most) = match model {
            "qwen4-max" | "qwen4-35b-a3b" => (true, if off { 131_072 } else { 262_144 }),
            "glm-5.4" | "glm-5.3" | "glm-5.2" => (true, 131_072),
            // Routed by the service; stay below the smallest documented limit.
            "auto" => (true, 65_536),
            "qwen3.6-flash" => (false, 65_536),
            m if m.starts_with("deepseek-") => (true, 393_216),
            _ => (false, 131_072),
        };
        let room = match self {
            _ if !shared || off => 0,
            Self::Low => 16_384,
            Self::Medium => 32_768,
            Self::XHigh | Self::Max => 131_072,
            _ => 65_536,
        };
        answer.saturating_add(room).min(most)
    }

    pub fn description(self, model: &str) -> String {
        if let Some(n) = self.budget(model) {
            format!("思考预算上限 {} tokens", crate::model::count(n.into()))
        } else if let Some(level) = self.effort() {
            format!("reasoning_effort = {level}")
        } else {
            match self {
                Self::On => "开启思考，由模型决定强度",
                Self::Off => "关闭思考，直接生成回复",
                _ => "使用服务端默认设置",
            }
            .into()
        }
    }

    pub fn hint(model: &str) -> &'static str {
        match model {
            "auto" => "Auto 由平台路由。请先选择具体模型，再调节推理强度。",
            "qwen3.7-max" | "qwen3.7-plus" => {
                "此模型按思考预算分档。数字是客户端设置的 token 上限，实际用量可能更低。"
            }
            "glm-5.4" | "glm-5.3" => "此模型始终开启思考。可调节强度，无法关闭。",
            _ => "只列出有区别的推理档位。较高强度可能增加耗时与用量。",
        }
    }

    pub(crate) fn apply(self, model: &str, body: &mut Value) {
        if self == Self::Default || !Self::options(model).contains(&self) {
            return;
        }
        body["enable_thinking"] = json!(self != Self::Off);
        if let Some(n) = self.budget(model) {
            body["thinking_budget"] = json!(n);
        } else if let Some(effort) = self.effort() {
            body["reasoning_effort"] = json!(effort);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cloud::request_body,
        model::{MODELS, Preferences},
    };

    #[test]
    fn every_model_exposes_only_distinct_supported_levels() {
        use Thinking::*;
        assert_eq!(MODELS.len(), 17);
        for &model in MODELS {
            let choices = Thinking::options(model);
            assert_eq!(choices.first(), Some(&Default));
            let efforts: &[Thinking] = match model {
                "auto" => &[],
                "qwen4-max" | "qwen4-35b-a3b" => &[Low, High, XHigh],
                "qwen3.8-max" | "qwen3.8-flash" | "qwen3.6-flash" => &[Low, Medium, XHigh],
                "qwen3.7-max" | "qwen3.7-plus" => &[Low, Medium, High, Max],
                "glm-5.2" | "deepseek-v4-pro" => &[High, Max],
                _ => &[Low, High, Max],
            };
            let levels: Vec<_> = choices
                .iter()
                .copied()
                .filter(|level| level.effort().is_some())
                .collect();
            assert_eq!(levels, efforts, "{model}");
            assert_eq!(
                choices.contains(&Off),
                !matches!(model, "auto" | "glm-5.3" | "glm-5.4")
            );
            for level in [Default, On, Off, Low, Medium, High, XHigh, Max] {
                let p = Preferences {
                    model: model.into(),
                    thinking: level,
                    ..Preferences::default()
                };
                let body = request_body(&p, &[], &[]);
                assert_eq!(
                    p.validate().is_ok(),
                    choices.contains(&level),
                    "{model} {level:?}"
                );
                let limit = body["max_tokens"].as_u64().unwrap();
                if matches!(level, Off) || model.starts_with("qwen3.") {
                    assert_eq!(limit, u64::from(p.max_output));
                } else {
                    // Reasoning must not use up the room for the answer.
                    assert!(
                        limit >= u64::from(p.max_output) + 16_384,
                        "{model} {level:?}"
                    );
                }
                let most = Preferences {
                    max_output: 131_072,
                    ..p.clone()
                };
                let limit = request_body(&most, &[], &[])["max_tokens"]
                    .as_u64()
                    .unwrap();
                assert!(
                    limit
                        <= if model.starts_with("deepseek-") {
                            393_216
                        } else {
                            262_144
                        }
                );
                if !choices.contains(&level) || level == Default {
                    for field in ["reasoning_effort", "enable_thinking", "thinking_budget"] {
                        assert!(body.get(field).is_none(), "{model} {level:?}");
                    }
                    continue;
                }
                assert_eq!(body["enable_thinking"], level != Off);
                if let Some(effort) = level.effort() {
                    if model.starts_with("qwen3.7-") {
                        let n = match level {
                            Low => 4096,
                            Medium => 16384,
                            High => 65536,
                            Max => 262144,
                            _ => unreachable!(),
                        };
                        assert_eq!(body["thinking_budget"], n);
                        assert!(body.get("reasoning_effort").is_none());
                    } else {
                        assert_eq!(body["reasoning_effort"], effort);
                        assert!(body.get("thinking_budget").is_none());
                    }
                } else {
                    assert!(
                        body.get("reasoning_effort").is_none()
                            && body.get("thinking_budget").is_none()
                    );
                }
            }
        }
    }

    #[test]
    fn old_settings_and_per_model_effort_survive_restart() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = crate::storage::Store::at(tmp.path().into())?;
        std::fs::write(
            store.root.join("settings.json"),
            r#"{"model":"glm-5.3","thinking":"Off","mode":"Yolo","dark":true}"#,
        )?;
        let (mut p, warning) = store.preferences();
        assert!(warning.is_none());
        assert_eq!(p.thinking, Thinking::Default);
        assert_eq!(p.mode, crate::model::Mode::Review);
        assert!(p.dark);
        p.thinking = Thinking::Max;
        p.select_model("qwen3.8-max");
        p.thinking = Thinking::Medium;
        p.select_model("auto");
        assert_eq!(p.thinking, Thinking::Default);
        store.save_preferences(&p)?;
        let (mut p, warning) = store.preferences();
        assert!(warning.is_none());
        p.select_model("glm-5.3");
        assert_eq!(p.thinking, Thinking::Max);
        p.select_model("qwen3.8-max");
        assert_eq!(p.thinking, Thinking::Medium);
        p.thinking = Thinking::Default;
        p.select_model("auto");
        p.select_model("qwen3.8-max");
        assert_eq!(p.thinking, Thinking::Default);
        Ok(())
    }
}
