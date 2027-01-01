//! QwenCloud Individual (Singapore) only. The endpoint cannot be set in a
//! project file or changed at runtime. See docs/protocol.md for our sources.
pub use crate::context::HistoryScope;
use anyhow::{Result, ensure};
use chrono::{Local, Utc};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
use uuid::Uuid;

pub const BASE: &str = "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1";
pub const KEY_PAGE: &str = "https://home.qwencloud.com/api-keys?region=ap-southeast-1";
pub const PLAN_PAGE: &str =
    "https://home.qwencloud.com/analytics/token-plan/individual?region=ap-southeast-1";
pub const PLAN_DOC: &str =
    "https://docs.qwencloud.com/token-plan/personal/token-plan-personal-overview";
pub const TOKEN_ENV: &str = "QWENCLOUD_TOKEN_PLAN_API_KEY";
pub const MODELS: &[&str] = &[
    "auto",
    "qwen4-max",
    "qwen4-35b-a3b",
    "qwen3.8-max",
    "qwen3.8-flash",
    "qwen3.7-max",
    "qwen3.7-plus",
    "qwen3.6-flash",
    "glm-5.4",
    "glm-5.3",
    "glm-5.2",
    "deepseek-v4-pro",
    "deepseek-v4-pro-0813",
    "deepseek-v4-flash-0731",
    "deepseek-v4.1-flash",
    "deepseek-v4.1-flash-1017",
    "deepseek-v4.1-flash-1214",
];

/// Monthly Credits of the individual plans. The key cannot tell which one it
/// belongs to. https://docs.qwencloud.com/token-plan/personal/token-plan-personal-overview
pub const PLANS: [(&str, u64); 4] = [
    ("Lite", 20_000),
    ("Essential", 45_000),
    ("Standard", 80_000),
    ("Pro", 200_000),
];

/// Largest answer that can be asked for in one request.
pub const MAX_OUTPUT: u32 = 131_072;

/// Keep a record readable when one field came from a newer version.
fn lenient<'de, D, T>(source: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(source)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

pub fn short(text: &str, n: usize) -> String {
    match text.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_owned(),
    }
}

pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, b) in s.bytes().enumerate() {
        if i != 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',')
        }
        out.push(b as char);
    }
    out
}

pub fn now() -> i64 {
    Utc::now().timestamp_millis()
}

pub fn local_time(stamp: i64) -> String {
    chrono::DateTime::from_timestamp_millis(stamp)
        .map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// No project tools are exposed to the model.
    Chat,
    /// Reading and searching still require a user decision.
    Read,
    /// Read-only inspection tools run automatically; writes and commands require review.
    AutoRead,
    #[default]
    Review,
    /// Explicit, temporary grant for one interactive conversation.
    Yolo,
}
impl Mode {
    pub fn can_write(self) -> bool {
        matches!(self, Self::Review | Self::AutoRead | Self::Yolo)
    }
    pub fn auto_read(self) -> bool {
        matches!(self, Self::AutoRead | Self::Yolo)
    }
    pub fn reset_yolo(&mut self) {
        if *self == Self::Yolo {
            *self = Self::Review;
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Chat => "仅对话",
            Self::Read => "只读分析",
            Self::AutoRead => "读自动 · 写确认",
            Self::Review => "逐项确认",
            Self::Yolo => "YOLO",
        }
    }
    pub fn note(self) -> &'static str {
        match self {
            Self::Chat => "只发送对话，不开放项目工具。",
            Self::Read => "仅提供目录、读文件与搜索工具，每次读取前确认。",
            Self::AutoRead => "自动读取、搜索与查看 Git 状态，修改文件与运行命令前仍需逐项确认。",
            Self::Review => "每次读写文件或运行命令前，由你确认。",
            Self::Yolo => "本次对话自动读写文件和执行命令，风险较高。",
        }
    }
}

pub use crate::thinking::Thinking;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PromptTemplate {
    pub id: String,
    pub name: String,
    pub text: String,
}

impl PromptTemplate {
    fn valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.len() <= 64
            && !self.name.trim().is_empty()
            && self.name.chars().count() <= 40
            && !self.text.trim().is_empty()
            && self.text.len() <= 8192
            && !crate::access::has_plan_key(&self.text)
            && !crate::access::has_plan_key(&self.name)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Preferences {
    pub model: String,
    pub mode: Mode,
    pub thinking: Thinking,
    /// Inactive model selections. Keep the active scalar for 0.1.x settings.
    pub thinking_by_model: BTreeMap<String, Thinking>,
    pub favorites: Vec<String>,
    pub max_rounds: u32,
    pub max_output: u32,
    pub token_stop: u64,
    pub command_timeout_secs: u32,
    /// Resend only what the service refused to start (429, 503, no connection).
    pub auto_retry: bool,
    pub load_project_instructions: bool,
    pub custom_instructions: String,
    pub templates: Vec<PromptTemplate>,
    pub dark: bool,
    pub projects: Vec<PathBuf>,
    pub without_project: bool,
    pub credit_used: Option<u64>,
    pub credit_limit: u64,
    pub credit_updated: i64,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            model: "auto".into(),
            mode: Mode::Review,
            thinking: Thinking::Default,
            thinking_by_model: BTreeMap::new(),
            favorites: Vec::new(),
            max_rounds: 12,
            max_output: 16_384,
            token_stop: 0,
            command_timeout_secs: 120,
            auto_retry: true,
            load_project_instructions: true,
            custom_instructions: String::new(),
            templates: Vec::new(),
            dark: false,
            projects: Vec::new(),
            without_project: false,
            credit_used: None,
            credit_limit: 200_000,
            credit_updated: 0,
        }
    }
}
impl Preferences {
    pub fn select_model(&mut self, model: &str) {
        if self.model == model {
            return;
        }
        if self.thinking != Thinking::Default {
            self.thinking_by_model
                .insert(self.model.clone(), self.thinking);
        }
        self.model = model.to_owned();
        self.thinking = self.thinking_by_model.remove(model).unwrap_or_default();
    }
    pub fn toggle_favorite(&mut self, model: &str) -> Result<()> {
        ensure!(
            model != "auto" && MODELS.contains(&model),
            "请收藏具体的套餐模型。"
        );
        if self.favorites.iter().any(|m| m == model) {
            self.favorites.retain(|m| m != model);
        } else {
            self.favorites.push(model.to_owned());
        }
        Ok(())
    }
    /// Read saved settings field by field. One value from another version, or
    /// a slip in a hand edit, must not reset everything else. The flag says
    /// that something had to be replaced.
    pub(crate) fn recover(bytes: &[u8]) -> (Self, bool) {
        use serde_json::Value;
        let Ok(Value::Object(saved)) = serde_json::from_slice(bytes) else {
            return (Self::default(), true);
        };
        let mut lost = false;
        let mut prefs = Self::default();
        if let Ok(all) = serde_json::from_value(Value::Object(saved.clone())) {
            prefs = all;
        } else if let Ok(Value::Object(mut good)) = serde_json::to_value(&prefs) {
            for (name, value) in saved {
                let old = good.insert(name.clone(), value);
                match serde_json::from_value(Value::Object(good.clone())) {
                    Ok(next) => prefs = next,
                    Err(_) => {
                        lost = true;
                        match old {
                            Some(old) => good.insert(name, old),
                            None => good.remove(&name),
                        };
                    }
                }
            }
        }
        lost |= prefs.repair();
        prefs.normalize_loaded();
        (prefs, lost)
    }
    /// Bring every field into the range that `validate` accepts.
    fn repair(&mut self) -> bool {
        let old = self.clone();
        if !MODELS.contains(&self.model.as_str()) {
            self.model = "auto".into();
            self.thinking = Thinking::Default;
        }
        self.max_rounds = self.max_rounds.clamp(1, 32);
        self.max_output = self.max_output.clamp(256, MAX_OUTPUT);
        self.token_stop = self.token_stop.min(100_000_000);
        self.credit_limit = self.credit_limit.clamp(1, 100_000_000);
        self.credit_used = self.credit_used.filter(|&n| n <= self.credit_limit);
        if self.custom_instructions.len() > 8192
            || crate::access::has_plan_key(&self.custom_instructions)
        {
            self.custom_instructions.clear();
        }
        self.templates.retain(PromptTemplate::valid);
        self.templates.truncate(24);
        *self != old
    }
    pub(crate) fn normalize_loaded(&mut self) {
        self.mode.reset_yolo();
        let mut seen = std::collections::HashSet::new();
        self.favorites
            .retain(|m| m != "auto" && MODELS.contains(&m.as_str()) && seen.insert(m.clone()));
        // Older clients allowed an invalid switch (e.g. Off on GLM-5.3).
        if !Thinking::options(&self.model).contains(&self.thinking) {
            self.thinking = Thinking::Default;
        }
        self.thinking_by_model.retain(|model, choice| {
            model != &self.model
                && MODELS.contains(&model.as_str())
                && Thinking::options(model).contains(choice)
        });
        if self.command_timeout_secs == 0 {
            self.command_timeout_secs = 120;
        }
        self.command_timeout_secs = self.command_timeout_secs.clamp(30, 600);
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            MODELS.contains(&self.model.as_str()),
            "请从个人套餐的模型列表中选择。"
        );
        ensure!(
            Thinking::options(&self.model).contains(&self.thinking),
            "此模型不支持该推理强度，请重新选择。"
        );
        ensure!(
            (1..=32).contains(&self.max_rounds),
            "每轮请求上限应在 1 到 32 之间。"
        );
        ensure!(
            (256..=MAX_OUTPUT).contains(&self.max_output),
            "单次输出上限应在 256 到 131,072 之间。"
        );
        ensure!(self.token_stop <= 100_000_000, "会话阈值过大。");
        ensure!(
            (30..=600).contains(&self.command_timeout_secs),
            "命令超时时间应在 30 到 600 秒之间。"
        );
        ensure!(
            self.custom_instructions.len() <= 8192,
            "自定义指令不能超过 8 KiB。"
        );
        ensure!(
            !crate::access::has_plan_key(&self.custom_instructions),
            "自定义指令中不能包含密钥。"
        );
        ensure!(self.templates.len() <= 24, "快捷模板最多保存 24 条。");
        ensure!(
            self.templates.iter().all(PromptTemplate::valid),
            "快捷模板内容无效或含有密钥。"
        );
        ensure!(
            (1..=100_000_000).contains(&self.credit_limit)
                && self.credit_used.unwrap_or(0) <= self.credit_limit,
            "已用 Credits 应在 0 和总额度之间。"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    pub requests: u64,
    /// Requests without complete usage data from the service.
    pub unreported: u64,
    /// Such requests that the user has checked and accepted.
    #[serde(skip_serializing_if = "is_zero")]
    pub acknowledged: u64,
}
fn is_zero(n: &u64) -> bool {
    *n == 0
}
impl Usage {
    pub fn total(self) -> u64 {
        self.input.saturating_add(self.output)
    }
    pub fn add(&mut self, u: Self) {
        self.input = self.input.saturating_add(u.input);
        self.output = self.output.saturating_add(u.output);
        self.cached = self.cached.saturating_add(u.cached);
        self.requests = self.requests.saturating_add(u.requests);
        self.unreported = self.unreported.saturating_add(u.unreported);
        self.acknowledged = self.acknowledged.saturating_add(u.acknowledged);
    }
}

/// Most recent turn only. No prompt, file contents or reasoning is stored here.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TurnReport {
    pub elapsed_ms: u64,
    pub usage: Usage,
    pub tools: u32,
    pub thinking: Thinking,
    pub completed: bool,
    pub stopped: bool,
}

impl TurnReport {
    pub fn label(&self) -> String {
        let status = if self.completed {
            "已完成"
        } else if self.stopped {
            "已停止"
        } else {
            "未完成"
        };
        let warning = if self.usage.unreported > 0 {
            "（用量不完整）"
        } else {
            ""
        };
        let cached_note = if self.usage.cached > 0 {
            format!("（含缓存 {}）", count(self.usage.cached))
        } else {
            String::new()
        };
        format!(
            "上轮{status}  ·  {}  ·  {:.1} 秒（含等待）
输入 {}{cached_note}  ·  输出 {} tokens{warning}
{} 次请求  ·  {} 条工具记录",
            self.thinking.label(),
            self.elapsed_ms as f64 / 1000.,
            count(self.usage.input),
            count(self.usage.output),
            self.usage.requests,
            self.tools
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    Tool,
    Notice,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub role: Role,
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    /// The user's answer to a question asked during a turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reply: bool,
    pub at: i64,
}
impl Message {
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Self {
            role,
            text: text.into(),
            detail: String::new(),
            reasoning: String::new(),
            reply: false,
            at: now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Conversation {
    pub id: Uuid,
    pub title: String,
    pub project: Option<PathBuf>,
    pub model: String,
    pub updated: i64,
    pub pinned: bool,
    pub messages: Vec<Message>,
    pub usage: Usage,
    #[serde(default)]
    pub imported_from: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub scope: HistoryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_of: Option<Uuid>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub last_turn: Option<TurnReport>,
    /// Set while a turn runs. Still set after a restart means that the
    /// program ended in the middle of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unfinished: bool,
}
impl Conversation {
    pub fn new(project: Option<PathBuf>, model: &str) -> Self {
        Self {
            id: Uuid::new_v4(),
            title: "新对话".into(),
            project,
            model: model.into(),
            updated: now(),
            pinned: false,
            messages: Vec::new(),
            usage: Usage::default(),
            imported_from: None,
            scope: HistoryScope::All,
            branch_of: None,
            last_turn: None,
            unfinished: false,
        }
    }
    pub fn heading(&mut self, prompt: &str) {
        if self.messages.is_empty() {
            let prefix = if self.branch_of.is_some() {
                "分支 · "
            } else {
                ""
            };
            self.title = format!(
                "{prefix}{}",
                short(&prompt.split_whitespace().collect::<Vec<_>>().join(" "), 46)
            );
        }
    }
    pub fn summary(&self) -> Summary {
        Summary {
            id: self.id,
            title: self.title.clone(),
            updated: self.updated,
            model: self.model.clone(),
            pinned: self.pinned,
            total: self.usage.total(),
            messages: self.messages.len(),
            snippet: short(
                self.messages
                    .iter()
                    .rev()
                    .find(|m| matches!(m.role, Role::Assistant | Role::User))
                    .map(|m| m.text.as_str())
                    .unwrap_or(""),
                128,
            ),
        }
    }
    pub fn markdown(&self) -> String {
        let mut text = format!(
            "# {}\n\nLight QwenCloud · {} · {}  \n输入 {} · 输出 {} tokens\n\n",
            self.title,
            self.model,
            local_time(self.updated),
            self.usage.input,
            self.usage.output
        );
        for m in &self.messages {
            let title = match m.role {
                Role::User => "我",
                Role::Assistant => "QwenCloud",
                Role::Tool | Role::Notice => continue,
            };
            text.push_str(&format!(
                "## {} · {}\n\n{}\n\n",
                title,
                local_time(m.at),
                m.text
            ));
        }
        text
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Summary {
    pub id: Uuid,
    pub title: String,
    pub updated: i64,
    pub model: String,
    pub pinned: bool,
    pub total: u64,
    pub messages: usize,
    pub snippet: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Approval {
    pub id: Uuid,
    pub tool: String,
    pub label: String,
    pub preview: String,
    pub question: bool,
    pub can_run: bool,
}
#[derive(Debug)]
pub struct Decision {
    pub id: Uuid,
    pub allow: bool,
    pub answer: String,
}
#[derive(Debug)]
pub enum Event {
    Status(String),
    Reasoning(String),
    Text(String),
    EndText,
    Usage(Usage),
    Ask(Approval),
    Edited(Box<crate::actions::LastEdit>),
    /// A question the model asked during the turn, with the user's answer.
    Answered {
        question: String,
        answer: String,
    },
    Tool {
        label: String,
        detail: String,
    },
    End(Result<()>),
}
