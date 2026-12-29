use serde::Deserialize;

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

    // A stale page must never apply a change to a replacement conversation,
    // even when two browser windows belong to the same local owner.
    pub fn bind(&self, payload: &mut serde_json::Value) {
        if payload["action"] == "send" {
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

#[derive(Deserialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(default)]
    pub unchanged: bool,
    #[serde(default, rename = "editorText")]
    pub editor_text: Option<String>,
    #[serde(default)]
    pub error: String,
    pub snapshot: Option<Snapshot>,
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
                "interrupt",
                "decide",
                "clear_draft",
            ] {
                let mut request = serde_json::json!({"action":name,"expectedSessionId":"outdated"});
                snapshot.bind(&mut request);
                if name == "send" {
                    assert_eq!(request["expectedMode"], "Review");
                    assert_eq!(request["expectedScope"], "Recent4");
                    assert_eq!(request["expectedVersion"], "fresh-7");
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
}
