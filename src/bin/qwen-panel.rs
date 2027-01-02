use anyhow::Result;
use light_qwen_cloud::{cloud::scrub_error, controller::Controller, panel::Panel, storage::Store};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::time::{Duration, Instant};
use zeroize::Zeroize;

/// Two Harness windows can start a helper each, but only one may use the
/// records. The second keeps trying, so closing the first is enough.
struct Helper<F> {
    open: F,
    app: Result<Panel>,
    tried: Instant,
}
impl<F: Fn() -> Result<Panel>> Helper<F> {
    const PAUSE: Duration = Duration::from_secs(1);

    fn new(open: F) -> Self {
        Self {
            app: open(),
            open,
            tried: Instant::now(),
        }
    }
    fn handle(&mut self, v: &Value) -> Value {
        if self.app.is_err() && self.tried.elapsed() >= Self::PAUSE {
            self.app = (self.open)();
            self.tried = Instant::now();
        }
        match &mut self.app {
            Ok(panel) => panel
                .handle(v)
                .unwrap_or_else(|e| json!({"ok":false,"error":scrub_error(&e)})),
            Err(e) => json!({"ok":false,"error":scrub_error(e)}),
        }
    }
}

/// The frame id is a number that pairs the reply. An action's own `id`, used
/// by templates, arrives beside it.
fn frame_id(v: &mut Value) -> Option<u64> {
    let id = v.get("id").and_then(Value::as_u64)?;
    if let Some(own) = v.get_mut("templateId").map(Value::take) {
        v["id"] = own;
    }
    Some(id)
}

fn main() -> io::Result<()> {
    // DSH owns both ends. A closed stdin drops the controller, which cancels
    // any outstanding turn. No host-supplied command line is executed.
    let mut helper = Helper::new(|| {
        Store::open("harness")
            .and_then(|s| Controller::open(s, false))
            .map(Panel::new)
    });
    let mut output = io::stdout().lock();
    let mut input = io::stdin().lock();
    let mut line = String::new();
    loop {
        if input.read_line(&mut line)? == 0 {
            break;
        }
        if line.len() > 160 * 1024 {
            break;
        }
        let mut v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        line.zeroize();
        let Some(id) = frame_id(&mut v) else {
            continue;
        };
        let mut response = helper.handle(&v);
        if let Some(Value::String(s)) = v.get_mut("value") {
            s.zeroize()
        }
        response["id"] = json!(id);
        writeln!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use light_qwen_cloud::access::Access;
    use std::cell::Cell;

    fn panel(store: Store) -> Result<Panel> {
        let access = Access::empty(&store.root);
        Controller::open_with_access(store, access, false).map(Panel::new)
    }

    #[test]
    fn a_second_helper_recovers_once_the_first_has_closed() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let data = tmp.path().join("data");
        let first = Store::at(data.clone())?;
        let attempts = Cell::new(0);
        let mut second = Helper::new(|| {
            attempts.set(attempts.get() + 1);
            Store::at(data.clone()).and_then(panel)
        });
        let state = json!({"action":"state"});
        let refused = second.handle(&state);
        assert!(refused["ok"] == false && refused["error"].as_str().unwrap().contains("已在运行"));
        // Polls arrive every few hundred milliseconds. Do not hammer the disk.
        second.handle(&state);
        assert_eq!(attempts.get(), 1);
        let earlier = |t: Instant| t.checked_sub(Duration::from_secs(2)).unwrap();
        second.tried = earlier(second.tried);
        assert_eq!(second.handle(&state)["ok"], false);
        assert_eq!(attempts.get(), 2);
        drop(first);
        second.tried = earlier(second.tried);
        let reply = second.handle(&state);
        assert!(reply["ok"] == true && reply["snapshot"].is_object());
        second.handle(&state);
        assert_eq!(attempts.get(), 3);
        Ok(())
    }

    #[test]
    fn templates_can_be_edited_and_deleted_through_a_frame() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut helper = Helper::new(|| panel(Store::at(tmp.path().join("data"))?));
        let chat = helper.handle(&json!({"action":"state"}))["snapshot"]["conversationId"].clone();
        let mut send = |mut v: Value| {
            v["expectedSessionId"] = json!("");
            v["expectedConversationId"] = chat.clone();
            v["id"] = json!(41);
            assert_eq!(frame_id(&mut v), Some(41));
            helper.handle(&v)["snapshot"]["templates"].clone()
        };
        let list = send(json!({"action":"template_save","name":"审查","text":"旧"}));
        let own = list[0]["id"].clone();
        let list =
            send(json!({"action":"template_save","templateId":own,"name":"审查","text":"新"}));
        assert_eq!(list, json!([{"id":own,"name":"审查","text":"新"}]));
        let list = send(json!({"action":"template_delete","templateId":own}));
        assert_eq!(list, json!([]));
        assert!(frame_id(&mut json!({"id":"41"})).is_none());
        Ok(())
    }
}
