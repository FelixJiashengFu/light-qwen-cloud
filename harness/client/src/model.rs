use serde::Deserialize;
use serde_json::Value;

/// This is the public UI subset of docs/harness-rpc.md. No raw key is
/// present in this structure, not even when a key is loaded.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Snapshot {
    pub revision: u64,
    pub version: String,
    pub project: String,
    pub session_id: String,
    pub configured: bool,
    pub source: String,
    pub models: Vec<String>,
    pub model: String,
    pub favorites: Vec<String>,
    pub scope: String,
    pub context: ContextInfo,
    pub branch_of: Option<String>,
    pub mode: String,
    pub thinking: String,
    pub thinking_options: Vec<ThinkingOption>,
    pub thinking_hint: String,
    pub share: bool,
    pub busy: bool,
    pub status: String,
    pub warning: Option<String>,
    pub conversation_id: String,
    pub title: String,
    pub messages: Vec<Message>,
    pub usage: Usage,
    pub turn_report: Option<String>,
    pub history: Vec<Summary>,
    pub draft: String,
    pub draft_id: String,
    pub open_seq: u64,
    pub open_session_id: String,
    pub approval: Option<Approval>,
    pub undo: Option<Approval>,
    pub undo_count: usize,
    pub can_persist_key: bool,
    pub saved_draft: String,
    pub last_prompt: Option<String>,
    pub git: Option<Git>,
    pub templates: Vec<Template>,
    pub max_rounds: u64,
    pub max_output: u64,
    pub token_stop: u64,
    pub command_timeout_secs: u64,
    pub auto_retry: bool,
    pub load_project_instructions: bool,
    pub project_instructions: Option<Rules>,
    pub custom_instructions: String,
    pub credit_used: Option<u64>,
    pub credit_limit: u64,
    pub credit_updated: i64,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Git {
    pub branch: String,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub changed_files: Vec<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Template {
    pub id: String,
    pub name: String,
    pub text: String,
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub source: String,
    pub bytes: u64,
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Import {
    pub index: u64,
    pub title: String,
    pub source: String,
    pub updated: i64,
    pub count: usize,
    pub preview: String,
}
#[derive(Deserialize)]
pub struct ThinkingOption {
    pub value: String,
    pub label: String,
    pub description: String,
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct ContextInfo {
    pub start: usize,
    pub included: usize,
    pub available: usize,
    pub bytes: usize,
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Message {
    pub index: Option<usize>,
    pub role: String,
    pub text: String,
    pub detail: String,
    pub reasoning: String,
    pub at: i64,
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    pub requests: u64,
    pub unreported: u64,
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub updated: i64,
    pub pinned: bool,
    pub model: String,
    pub messages: usize,
    pub total: u64,
    pub snippet: String,
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Approval {
    pub id: String,
    pub tool: String,
    pub label: String,
    pub preview: String,
    pub question: bool,
    pub can_run: bool,
}

impl Snapshot {
    pub fn foreign(&self, session: &str) -> bool {
        !self.session_id.is_empty() && self.session_id != session
    }

    pub fn total(&self) -> u64 {
        self.usage.input.saturating_add(self.usage.output)
    }

    /// Only a turn that ended with a notice can be repeated. After a complete
    /// answer the same request would just spend quota again.
    pub fn can_retry(&self) -> bool {
        !self.busy
            && self.configured
            && self.last_prompt.is_some()
            && self
                .messages
                .last()
                .is_some_and(|m| m.role == "notice" && m.index.is_some())
    }
    pub fn can_reference(&self) -> bool {
        !self.project.is_empty() && self.mode != "Chat"
    }

    // A stale page must never apply a change to a replacement conversation,
    // even when two browser windows belong to the same local owner.
    pub fn bind(&self, payload: &mut serde_json::Value) {
        if payload["action"] == "send" || payload["action"] == "retry" {
            payload["expectedMode"] = self.mode.clone().into();
            payload["expectedScope"] = self.scope.clone().into();
            if !self.version.is_empty() {
                payload["expectedVersion"] = self.version.clone().into();
            }
        }
        if !matches!(payload["action"].as_str(), Some("workspace" | "state")) {
            payload["expectedConversationId"] = self.conversation_id.clone().into();
            payload["expectedSessionId"] = self.session_id.clone().into();
        }
    }
}

impl Git {
    pub fn changes(&self) -> usize {
        self.staged + self.unstaged + self.untracked
    }
    pub fn name(&self) -> &str {
        if self.branch.is_empty() {
            "HEAD"
        } else {
            &self.branch
        }
    }
    pub fn counts(&self) -> String {
        if self.changes() == 0 {
            "工作区没有改动".into()
        } else {
            format!(
                "暂存 {} · 未暂存 {} · 未跟踪 {}",
                self.staged, self.unstaged, self.untracked
            )
        }
    }
}

/// Most actions answer with a snapshot. Lookups answer with their own fields.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Reply {
    pub ok: bool,
    pub unchanged: bool,
    pub editor_text: Option<String>,
    pub error: String,
    pub snapshot: Option<Snapshot>,
    pub filename: String,
    pub markdown: String,
    pub files: Vec<String>,
    pub path: String,
    pub total_lines: usize,
    pub first: usize,
    pub last: usize,
    pub content: String,
    pub text: String,
    pub git: Option<Git>,
    pub diff: String,
    pub diff_error: String,
    pub items: Vec<Import>,
}

/// The message above the page. Polls queue behind a slow request in the
/// helper and fail with it, so their message covers the user's own one only
/// until polling works again.
#[derive(Default)]
pub struct Notice {
    action: String,
    poll: String,
}
impl Notice {
    pub fn text(&self) -> &str {
        if self.poll.is_empty() {
            &self.action
        } else {
            &self.poll
        }
    }
    pub fn offline(&self) -> bool {
        !self.poll.is_empty()
    }
    /// The outcome of something the user did. Empty text removes the old one.
    pub fn act(&mut self, message: impl Into<String>) {
        self.action = message.into();
        self.poll.clear();
    }
    pub fn lose(&mut self, message: impl Into<String>) {
        self.poll = message.into();
    }
    pub fn recover(&mut self) {
        self.poll.clear();
    }
    /// Milliseconds between polls. Only trouble with polling itself slows it
    /// down: a message about a failed copy must not hold back an approval.
    pub fn pause(&self, visible: bool, busy: bool) -> f64 {
        match (self.offline(), visible, busy) {
            (true, ..) => 3_000.,
            (_, true, true) => 280.,
            (_, true, false) => 950.,
            _ => 2_450.,
        }
    }
}

/// Longest task the sidebar sends, in bytes.
pub const PROMPT_LIMIT: usize = 60_000;
/// Longest draft the helper keeps.
const DRAFT_LIMIT: usize = 64 * 1024;
/// Lines that one reference may hold.
const LINE_LIMIT: usize = 500;

/// The part of an unsent draft that the helper may keep. A pasted key stays
/// in the editor only, where sending it is refused.
pub fn storable(text: &str) -> &str {
    if text.len() > DRAFT_LIMIT || crate::plan_key::contains_plan_key(text) {
        ""
    } else {
        text
    }
}

/// The text of a conversation that opens while something is being typed.
pub fn joined(stored: String, typed: &str) -> String {
    if typed.is_empty() || stored == typed {
        stored
    } else if stored.is_empty() {
        typed.to_owned()
    } else {
        format!("{stored}\n{typed}")
    }
}

/// Put a block below whatever is already being written, unless the result
/// could no longer be sent.
pub fn append(draft: &str, block: &str) -> Option<String> {
    let gap = if draft.is_empty() || draft.ends_with("\n\n") {
        ""
    } else if draft.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let text = format!("{draft}{gap}{block}");
    (text.len() <= PROMPT_LIMIT).then_some(text)
}

/// Lines shown when a file opens.
pub const OPENING_LINES: (usize, usize) = (1, 120);

/// The range to show after one end was edited. Typing a later first line
/// moves the window along instead of leaving an empty range. The length of a
/// file is unknown until a part of it could be shown.
pub fn line_range(
    shown: (usize, usize),
    typed: (usize, usize),
    total: Option<usize>,
) -> (usize, usize) {
    let total = total.unwrap_or(u32::MAX as usize).max(1);
    let first = typed.0.clamp(1, total);
    let mut last = typed.1;
    if last < first {
        last = if typed.0 != shown.0 {
            first + shown.1.saturating_sub(shown.0)
        } else {
            first
        };
    }
    (first, last.clamp(first, total.min(first + LINE_LIMIT - 1)))
}

pub fn count(text: &str, label: &str) -> Result<u64, String> {
    let digits = text.trim().replace([',', '，'], "");
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("{label}应为非负整数。"));
    }
    digits.parse().map_err(|_| format!("{label}过大。"))
}

/// A settings field follows the helper until the user types in it.
pub fn follows(known: Option<&str>, typed: &str) -> bool {
    known.is_none_or(|old| old == typed)
}

/// What a settings field counts as known once `sent` was stored. None lets it
/// show the stored value. Text typed while the request was under way is newer
/// and has to stay, so it is then compared with what was sent.
pub fn after_saving(sent: &Value, typed: &str) -> Option<String> {
    let (same, known) = match sent {
        Value::String(text) => (text == typed, text.clone()),
        Value::Null => (typed.trim().is_empty(), String::new()),
        number => (count(typed, "").ok() == number.as_u64(), number.to_string()),
    };
    (!same).then_some(known)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contract_and_isolation() {
        let response: Reply = serde_json::from_str(r#"{"ok":true,"snapshot":{"revision":4,"sessionId":"abc","configured":true,"conversationId":"session","openSeq":8,"draftId":"d","usage":{"input":15,"output":7},"approval":{"id":"1","can_run":true}}}"#).unwrap();
        assert!(response.ok && response.error.is_empty());
        assert!(!response.unchanged && response.editor_text.is_none());
        assert!(response.snapshot.as_ref().unwrap().undo.is_none());
        let idle: Reply = serde_json::from_str(r#"{"ok":true,"unchanged":true}"#).unwrap();
        assert!(idle.unchanged && idle.snapshot.is_none());
        let snapshot = response.snapshot.unwrap();
        assert!(snapshot.foreign("other"));
        assert!(!snapshot.foreign("abc"));
        assert_eq!(snapshot.total(), 22);
        assert_eq!(snapshot.revision, 4);
        assert_eq!(snapshot.open_seq, 8);
        assert_eq!(snapshot.draft_id, "d");
        assert!(snapshot.approval.unwrap().can_run);
    }
    #[test]
    fn mutation_identifies_the_visible_conversation() {
        for session in ["", "owner-a"] {
            let snapshot = Snapshot {
                conversation_id: "visible-conversation".into(),
                scope: "Recent4".into(),
                version: "fresh-7".into(),
                session_id: session.into(),
                mode: "Review".into(),
                ..Default::default()
            };
            for name in [
                "key",
                "configure",
                "enable_yolo",
                "new",
                "resume",
                "send",
                "retry",
                "interrupt",
                "acknowledge_usage",
                "decide",
                "clear_draft",
                "delete",
                "save_draft",
            ] {
                let mut request = serde_json::json!({"action":name,"expectedSessionId":"outdated"});
                snapshot.bind(&mut request);
                if matches!(name, "send" | "retry") {
                    assert_eq!(request["expectedMode"], "Review");
                    assert_eq!(request["expectedScope"], "Recent4");
                    assert_eq!(request["expectedVersion"], "fresh-7");
                } else {
                    assert!(request.get("expectedVersion").is_none());
                }
                assert_eq!(request["expectedSessionId"], session);
                assert_eq!(request["expectedConversationId"], "visible-conversation");
            }
            for name in ["state", "workspace"] {
                let mut request = serde_json::json!({"action":name});
                snapshot.bind(&mut request);
                assert_eq!(request, serde_json::json!({"action":name}));
            }
        }
    }
    #[test]
    fn helper_fields_reach_the_sidebar() {
        let reply: Reply = serde_json::from_str(r#"{"ok":true,"snapshot":{
            "canPersistKey":true,"savedDraft":"写到一半","lastPrompt":"上条","undoCount":2,
            "git":{"branch":"main","dirty":true,"staged":1,"unstaged":2,"untracked":3,"changedFiles":["a b.rs"]},
            "templates":[{"id":"t","name":"审查","text":"请审查"}],
            "maxRounds":12,"maxOutput":8192,"tokenStop":0,"commandTimeoutSecs":120,"autoRetry":true,
            "loadProjectInstructions":true,"projectInstructions":{"source":"AGENTS.md","bytes":40},
            "customInstructions":"简洁","creditUsed":null,"creditLimit":200000,"creditUpdated":5}}"#).unwrap();
        let s = reply.snapshot.unwrap();
        let git = s.git.unwrap();
        assert_eq!((git.changes(), git.name()), (6, "main"));
        assert_eq!(git.counts(), "暂存 1 · 未暂存 2 · 未跟踪 3");
        assert_eq!(git.changed_files, ["a b.rs"]);
        assert!(s.can_persist_key && s.auto_retry && s.load_project_instructions);
        assert_eq!(
            (s.max_rounds, s.max_output, s.command_timeout_secs),
            (12, 8192, 120)
        );
        assert_eq!((s.credit_used, s.credit_limit), (None, 200_000));
        assert_eq!(
            (s.saved_draft.as_str(), s.templates[0].name.as_str()),
            ("写到一半", "审查")
        );
        assert_eq!(s.project_instructions.unwrap().bytes, 40);
        // Lookups carry no snapshot and may report that there is no repository.
        let file: Reply = serde_json::from_str(
            r#"{"ok":true,"path":"a.rs","totalLines":9,"first":1,"last":9,"content":"x"}"#,
        )
        .unwrap();
        assert!(file.ok && file.snapshot.is_none() && file.total_lines == 9);
        let git: Reply = serde_json::from_str(r#"{"ok":true,"git":null,"diff":""}"#).unwrap();
        assert!(git.git.is_none());
    }
    #[test]
    fn retry_is_offered_only_after_a_failed_turn() {
        let message = |role: &str, index| Message {
            role: role.into(),
            index,
            ..Default::default()
        };
        let mut s = Snapshot {
            configured: true,
            last_prompt: Some("question".into()),
            messages: vec![message("user", Some(0)), message("notice", Some(1))],
            ..Default::default()
        };
        assert!(s.can_retry());
        s.busy = true;
        assert!(!s.can_retry());
        s.busy = false;
        s.messages.push(message("assistant", Some(2)));
        assert!(!s.can_retry());
        assert!(!s.can_reference());
        s.project = "E:/demo".into();
        assert!(s.can_reference());
        s.mode = "Chat".into();
        assert!(!s.can_reference());
        // The note about a shortened list is not a failed turn.
        s.messages = vec![message("notice", None)];
        assert!(!s.can_retry());
    }
    #[test]
    fn a_poll_never_removes_the_message_of_an_action() {
        let mut notice = Notice::default();
        notice.lose("正在重试");
        assert!(notice.offline() && notice.text() == "正在重试");
        notice.recover();
        assert!(!notice.offline() && notice.text().is_empty());
        notice.act("未能读取");
        notice.lose("正在重试");
        assert_eq!(notice.text(), "正在重试");
        notice.recover();
        assert_eq!(notice.text(), "未能读取");
        notice.lose("正在重试");
        notice.act("操作未确认");
        assert_eq!(notice.text(), "操作未确认");
        notice.act("");
        assert!(notice.text().is_empty());
    }
    #[test]
    fn only_failed_polls_slow_polling_down() {
        let mut notice = Notice::default();
        assert_eq!(notice.pause(true, true), 280.);
        notice.act("复制失败");
        assert_eq!(notice.pause(true, true), 280.);
        assert_eq!(notice.pause(true, false), 950.);
        assert_eq!(notice.pause(false, true), 2_450.);
        notice.lose("正在重试");
        assert_eq!(notice.pause(true, true), 3_000.);
        notice.recover();
        assert_eq!(notice.pause(true, true), 280.);
    }
    #[test]
    fn stored_drafts_never_hold_a_key() {
        assert_eq!(storable("修一下 <b>"), "修一下 <b>");
        assert_eq!(storable("用 sk-sp-Demo_A7.r-z 试试"), "");
        assert_eq!(storable(&"x".repeat(DRAFT_LIMIT)).len(), DRAFT_LIMIT);
        assert_eq!(storable(&"x".repeat(DRAFT_LIMIT + 1)), "");
    }
    #[test]
    fn typed_text_joins_the_draft_that_opens() {
        assert_eq!(joined(String::new(), ""), "");
        assert_eq!(joined("已保存".into(), ""), "已保存");
        assert_eq!(joined(String::new(), "刚输入"), "刚输入");
        assert_eq!(joined("同一句".into(), "同一句"), "同一句");
        assert_eq!(joined("已保存".into(), "刚输入"), "已保存\n刚输入");
    }
    #[test]
    fn references_and_numbers_are_checked_before_they_are_sent() {
        assert_eq!(append("", "a").unwrap(), "a");
        for draft in ["x", "x\n", "x\n\n"] {
            assert_eq!(append(draft, "a").unwrap(), "x\n\na");
        }
        assert!(append("", &"a".repeat(PROMPT_LIMIT)).is_some());
        assert!(append("x", &"a".repeat(PROMPT_LIMIT - 2)).is_none());
        let long = Some(2000);
        assert_eq!(line_range((1, 120), (1, 120), Some(40)), (1, 40));
        assert_eq!(line_range((1, 120), (300, 120), long), (300, 419));
        assert_eq!(line_range((1, 120), (1990, 120), long), (1990, 2000));
        assert_eq!(line_range((300, 419), (300, 5), long), (300, 300));
        assert_eq!(line_range((1, 120), (1, 2000), long), (1, 500));
        assert_eq!(line_range((1, 120), (0, 0), long), (1, 120));
        assert_eq!(line_range((1, 1), (5, 5), Some(0)), (1, 1));
        assert_eq!(line_range(OPENING_LINES, (300, 120), None), (300, 419));
        assert_eq!(line_range(OPENING_LINES, (10, 12), None), (10, 12));
        assert_eq!(count(" 200,000 ", "总额度"), Ok(200_000));
        for bad in ["", "-1", "1.5", "abc", "99999999999999999999999"] {
            assert!(count(bad, "总额度").unwrap_err().starts_with("总额度"));
        }
        assert!(follows(None, "typed"));
        assert!(follows(Some("12"), "12"));
        assert!(!follows(Some("12"), "1"));
    }
    #[test]
    fn text_typed_while_saving_is_kept() {
        let sent = serde_json::json!({"text":"先说结论","used":1500,"none":null});
        // Untouched fields show the stored form, such as 1500 for 1,500.
        assert_eq!(after_saving(&sent["text"], "先说结论"), None);
        assert_eq!(after_saving(&sent["used"], " 1,500 "), None);
        assert_eq!(after_saving(&sent["none"], " "), None);
        for (key, typed, stored) in [
            ("text", "先说结论，再补充", "先说结论"),
            ("text", "", "先说结论"),
            ("used", "15001", "1500"),
            ("used", "x", "1500"),
            ("none", "7", ""),
        ] {
            let known = after_saving(&sent[key], typed);
            assert_eq!(known.as_deref(), Some(stored));
            assert!(!follows(known.as_deref(), typed));
        }
    }
}
