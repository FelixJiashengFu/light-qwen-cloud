use light_qwen_cloud::{cloud::scrub_error, controller::Controller, panel::Panel, storage::Store};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use zeroize::Zeroize;

fn main() -> io::Result<()> {
    // DSH owns both ends. A closed stdin drops the controller, which cancels
    // any outstanding turn. No host-supplied command line is executed.
    let mut app = Store::open("harness")
        .and_then(|s| Controller::open(s, false))
        .map(Panel::new);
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
        let Some(id) = v.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let mut response = match &mut app {
            Ok(panel) => panel
                .handle(&v)
                .unwrap_or_else(|e| json!({"ok":false,"error":scrub_error(&e)})),
            Err(e) => json!({"ok":false,"error":scrub_error(e)}),
        };
        if let Some(Value::String(s)) = v.get_mut("value") {
            s.zeroize()
        }
        response["id"] = json!(id);
        writeln!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}
