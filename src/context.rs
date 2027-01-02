//! History selection is explicit, per conversation, and never deletes older turns.
use crate::{
    access::redact,
    model::{Conversation, Message, Role, short},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

pub const MAX_CONTEXT_BYTES: usize = 1_200_000;
pub const MAX_PROMPT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum HistoryScope {
    #[default]
    All,
    Recent12,
    Recent8,
    Recent4,
    Current,
}

impl HistoryScope {
    pub const CHOICES: [Self; 5] = [
        Self::All,
        Self::Recent12,
        Self::Recent8,
        Self::Recent4,
        Self::Current,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Recent12 => "近 12 轮",
            Self::Recent8 => "近 8 轮",
            Self::Recent4 => "近 4 轮",
            Self::Current => "仅本条",
        }
    }

    /// A turn starts at a user question. Keep all visible replies to a selected
    /// question together, including replies interleaved with tool events.
    pub fn start(self, history: &[Message]) -> usize {
        let rounds = match self {
            Self::All => return 0,
            Self::Current => return history.len(),
            Self::Recent12 => 12,
            Self::Recent8 => 8,
            Self::Recent4 => 4,
        };
        history
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, m)| m.is_question())
            .nth(rounds - 1)
            .map_or(0, |(i, _)| i)
    }
}

#[derive(Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContextInfo {
    pub start: usize,
    pub included: usize,
    pub available: usize,
    pub bytes: usize,
    #[serde(default)]
    pub est_tokens: usize,
}

impl ContextInfo {
    pub fn check(&self, prompt: &str) -> Result<()> {
        ensure!(
            self.bytes.saturating_add(prompt.len()) <= MAX_CONTEXT_BYTES,
            "所选上文与新消息超过 1,200,000 字节。请在「上下文」减少携带轮数，或另开对话。"
        );
        Ok(())
    }
}

impl Message {
    /// A message the user sent to start a turn.
    pub fn is_question(&self) -> bool {
        self.role == Role::User && !self.reply && !self.text.trim().is_empty()
    }
    pub fn is_dialogue(&self) -> bool {
        matches!(self.role, Role::User | Role::Assistant) && !self.text.trim().is_empty()
    }
}

impl Conversation {
    pub fn context_info(&self, scope: HistoryScope) -> ContextInfo {
        let start = scope.start(&self.messages);
        let mut info = ContextInfo {
            start,
            ..Default::default()
        };
        for (i, m) in self.messages.iter().enumerate() {
            if m.is_dialogue() {
                info.available += 1;
                if i >= start {
                    info.included += 1;
                    info.bytes += m.text.len();
                }
            }
        }
        info.est_tokens = info.bytes / 3;
        info
    }

    /// A user question is returned to the editor, never sent by creating a fork.
    /// An assistant selection includes the answer and starts with an empty editor.
    pub fn fork_at(&self, index: usize, model: &str) -> Result<(Self, String)> {
        let selected = self.messages.get(index).context("找不到这条消息。")?;
        ensure!(selected.is_dialogue(), "只能从问答正文创建分支。");
        let include = selected.role == Role::Assistant;
        let mut copy = Self::new(self.project.clone(), model);
        copy.title = format!(
            "分支 · {}",
            short(self.title.trim_start_matches("分支 · "), 45)
        );
        copy.branch_of = Some(self.id);
        copy.scope = self.scope;
        for m in self.messages[..index + usize::from(include)]
            .iter()
            .filter(|m| m.is_dialogue())
        {
            copy.messages.push(Message {
                role: m.role,
                at: m.at,
                text: redact(&m.text),
                detail: String::new(),
                reasoning: String::new(),
                reply: m.reply,
            });
        }
        let draft = if include {
            String::new()
        } else {
            redact(&selected.text)
        };
        Ok((copy, draft))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Usage;

    fn transcript() -> Conversation {
        let mut c = Conversation::new(None, "auto");
        for n in 0..16 {
            for (role, text) in [
                (Role::User, "问"),
                (Role::Tool, "内部"),
                (Role::Assistant, "答"),
                (Role::Notice, "通知"),
            ] {
                c.messages.push(Message::new(role, format!("{text}{n}")));
            }
        }
        c
    }

    #[test]
    fn boundaries_count_questions_and_exclude_non_dialogue() {
        let c = transcript();
        for (scope, begin, count) in [
            (HistoryScope::All, 0, 32),
            (HistoryScope::Recent12, 16, 24),
            (HistoryScope::Recent8, 32, 16),
            (HistoryScope::Recent4, 48, 8),
            (HistoryScope::Current, 64, 0),
        ] {
            let info = c.context_info(scope);
            assert_eq!(
                (info.start, info.included, info.available),
                (begin, count, 32)
            );
            assert_eq!(info.est_tokens, info.bytes / 3);
            assert_eq!(
                info.bytes,
                c.messages[begin..]
                    .iter()
                    .filter(|m| m.is_dialogue())
                    .map(|m| m.text.len())
                    .sum::<usize>()
            );
        }
        let mut limited = Conversation::new(None, "auto");
        limited
            .messages
            .push(Message::new(Role::User, "x".repeat(MAX_CONTEXT_BYTES)));
        assert!(
            limited
                .context_info(HistoryScope::All)
                .check("再问")
                .is_err()
        );
        limited
            .context_info(HistoryScope::Current)
            .check("再问")
            .unwrap();
    }

    #[test]
    fn forks_are_isolated_and_old_records_keep_all_history() -> Result<()> {
        let mut c = transcript();
        c.usage.input = 19;
        c.pinned = true;
        c.messages[2].detail = "private".into();
        let mut old = serde_json::to_value(&c)?;
        old.as_object_mut().unwrap().remove("scope");
        old.as_object_mut().unwrap().remove("branch_of");
        let original: Conversation = serde_json::from_value(old)?;
        assert_eq!(original.scope, HistoryScope::All);
        c.scope = HistoryScope::Recent4;
        let (fork, draft) = c.fork_at(4, "qwen4-max")?;
        assert_eq!(draft, "问1");
        assert_eq!(fork.messages.len(), 2);
        assert_eq!(fork.branch_of, Some(c.id));
        assert_ne!(fork.id, c.id);
        assert_eq!(fork.scope, c.scope);
        assert_eq!(fork.usage, Usage::default());
        assert!(!fork.pinned && fork.messages.iter().all(|m| m.detail.is_empty()));
        let (answer, empty) = c.fork_at(6, "auto")?;
        assert!(empty.is_empty() && answer.messages.len() == 4);
        assert!(c.fork_at(1, "auto").is_err() && c.fork_at(99, "auto").is_err());
        assert_eq!(c.messages.len(), 64);
        Ok(())
    }
}
