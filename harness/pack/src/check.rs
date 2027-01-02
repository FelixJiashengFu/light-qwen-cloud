//! Offline smoke checks for each complete package. No real key is read and
//! no turn is submitted. Data paths and the working directory are temporary.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

/// A packaged program that sees only temporary folders and no credentials.
fn offline(program: &OsStr, home: &Path) -> Command {
    let mut process = Command::new(program);
    process.env_clear();
    for name in [
        "PATH",
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "TEMP",
        "TMP",
        "TMPDIR",
    ] {
        if let Some(value) = env::var_os(name) {
            process.env(name, value);
        }
    }
    for name in [
        "HOME",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
    ] {
        process.env(name, home);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x08000000);
    }
    process
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    process
}

/// Waits for the program to end and stops one that hangs.
pub fn wait(child: &mut Child, limit: Duration, name: &str) -> Result<ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{name} did not end within {} seconds", limit.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn helper(executable: &Path) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let mut child = offline(executable.as_os_str(), temp.path())
        .current_dir(&project)
        .spawn()
        .context("Could not start packaged qwen-panel")?;
    let mut stdin = child.stdin.take().context("No input pipe")?;
    let mut stdout = BufReader::new(
        child
            .stdout
            .take()
            .context("No output pipe")?
            .take(1024 * 1024),
    );
    let exchange = std::thread::spawn(move || -> Result<()> {
        let mut id = 0;
        let mut send = |mut request: Value| -> Result<Value> {
            id += 1;
            request["id"] = json!(id);
            writeln!(stdin, "{request}")?;
            stdin.flush()?;
            let mut line = String::new();
            stdout.read_line(&mut line)?;
            let reply: Value = serde_json::from_str(&line)?;
            ensure!(reply["id"] == id, "Unexpected helper response id");
            Ok(reply)
        };
        let workspace = send(json!({"action":"workspace","sessionId":"test","path":project}))?;
        ensure!(workspace["ok"] == true, "Could not bind test project");
        let draft = send(
            json!({"action":"tool","sessionId":"test","name":"qwen_draft","text":"离线草稿"}),
        )?;
        ensure!(draft["ok"] == true, "Could not prepare draft");
        let state = send(json!({"action":"state"}))?;
        let snapshot = &state["snapshot"];
        ensure!(
            snapshot["draft"] == "离线草稿"
                && snapshot["busy"] == false
                && snapshot["configured"] == false
                && snapshot["sessionId"] == "test"
                && snapshot["usage"]["requests"] == 0,
            "Draft-only smoke check failed"
        );
        let read = send(json!({"action":"tool","sessionId":"test","name":"qwen_read"}))?;
        ensure!(
            read["ok"] == false,
            "Private history must not be shared by default"
        );
        let expected = &snapshot["conversationId"];
        let cached = send(json!({"action":"state","ifVersion":snapshot["version"]}))?;
        ensure!(
            cached["unchanged"] == true && cached.get("snapshot").is_none(),
            "Unchanged poll unexpectedly returned the transcript"
        );
        let scope = send(
            json!({"action":"scope","scope":"Recent4","expectedSessionId":"test","expectedConversationId":expected}),
        )?;
        ensure!(
            scope["snapshot"]["scope"] == "Recent4"
                && scope["snapshot"]["version"] != snapshot["version"],
            "Scope change not reflected"
        );
        let star = send(
            json!({"action":"favorite","model":"qwen4-max","expectedSessionId":"test","expectedConversationId":expected}),
        )?;
        ensure!(
            star["snapshot"]["favorites"] == json!(["qwen4-max"]),
            "Favorite not saved"
        );
        let configure = json!({"action":"configure", "model":"qwen4-max", "thinking":"XHigh", "expectedSessionId":"test", "expectedConversationId":expected});
        let changed = send(configure)?;
        ensure!(
            changed["snapshot"]["thinking"] == "XHigh",
            "Effort not applied"
        );
        let yolo = json!({"action":"enable_yolo","confirmed":true,"expectedSessionId":"test","expectedConversationId":expected});
        ensure!(
            send(yolo.clone())?["snapshot"]["mode"] == "Yolo",
            "YOLO unavailable"
        );
        let foreign = send(
            json!({"action":"new","expectedSessionId":"other","expectedConversationId":expected}),
        )?;
        ensure!(foreign["ok"] == false, "Wrong-session action was accepted");
        let create =
            json!({"action":"new","expectedSessionId":"test","expectedConversationId":expected});
        let fresh = send(create.clone())?;
        ensure!(
            fresh["ok"] == true
                && fresh["snapshot"]["conversationId"] != *expected
                && fresh["snapshot"]["scope"] == "All",
            "New conversation failed"
        );
        ensure!(
            fresh["snapshot"]["mode"] == "Review" && send(yolo)?["ok"] == false,
            "YOLO grant escaped the previous conversation"
        );
        let stale = send(create)?;
        ensure!(
            stale["ok"] == false,
            "Stale conversation action was accepted"
        );
        Ok(())
    });
    let status = wait(&mut child, Duration::from_secs(25), "The packaged helper")?;
    ensure!(status.success(), "The packaged helper exited with {status}");
    exchange
        .join()
        .map_err(|_| anyhow::anyhow!("Smoke test worker failed"))??;
    println!(
        "Offline check passed: project, draft, private history, conditional polling, scope, favorites, effort, YOLO reset, stale windows and EOF."
    );
    Ok(())
}

/// What a host starts, read from the packaged mcp_config.json.
#[derive(Debug, PartialEq)]
struct Launch {
    command: String,
    args: Vec<String>,
    cwd: Option<String>,
    env: Vec<(String, String)>,
}
fn launch(root: &Path, data: &Path) -> Result<Launch> {
    let config: Value = serde_json::from_slice(&fs::read(root.join("mcp_config.json"))?)?;
    let servers = config["mcpServers"]
        .as_object()
        .context("mcp_config.json lists no servers")?;
    let server = servers
        .get("qwen")
        .and_then(Value::as_object)
        .context("mcp_config.json has no qwen server")?;
    // Anything else would go untested below.
    ensure!(
        servers.len() == 1
            && server
                .keys()
                .all(|key| ["command", "args", "cwd", "env"].contains(&key.as_str())),
        "mcp_config.json has settings this check does not apply"
    );
    let root = root.to_str().context("Package path is not Unicode")?;
    let data = data.to_str().context("Data path is not Unicode")?;
    let expand = |part: &Value| {
        let part = part
            .as_str()
            .context("The settings must be text")?
            .replace("${PLUGIN_ROOT}", root)
            .replace("${PLUGIN_DATA}", data);
        ensure!(!part.contains("${"), "Unknown variable in {part}");
        Ok(part)
    };
    let command = server["command"].as_str().context("No command")?;
    // `agy plugin validate --strict` reports this as well.
    ensure!(
        !command.contains("${"),
        "Antigravity expands variables in args, cwd and env only, not in {command}"
    );
    Ok(Launch {
        command: command.to_owned(),
        args: server
            .get("args")
            .and_then(Value::as_array)
            .context("No arguments")?
            .iter()
            .map(expand)
            .collect::<Result<_>>()?,
        cwd: server.get("cwd").map(expand).transpose()?,
        env: server
            .get("env")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(name, value)| Ok((name.clone(), expand(value)?)))
            .collect::<Result<_>>()?,
    })
}

/// The token that the app page carries for its own calls. Older servers have
/// none.
fn panel_token(html: &str) -> Result<Option<String>> {
    let tag = html
        .split_once("<html")
        .and_then(|(_, rest)| rest.split_once('>'))
        .map(|(tag, _)| tag)
        .context("The app page has no html element")?;
    let Some((_, rest)) = tag.split_once("data-panel-token=\"") else {
        return Ok(None);
    };
    let token = rest.split('"').next().unwrap_or_default();
    ensure!(
        token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()),
        "The panel token must have 32 hex digits"
    );
    Ok(Some(token.to_owned()))
}

/// True when a tool call was turned down and returned no state.
fn refused(reply: &Value) -> bool {
    let result = &reply["result"];
    (reply["error"].is_object()
        || result["isError"] == true
        || result["structuredContent"]["ok"] == false)
        && result["structuredContent"]["snapshot"].is_null()
}

/// Starts the server exactly as the packaged mcp_config.json tells the host
/// to and walks through the app's actions. `root` is the unpacked plugin.
pub fn mcp_server(root: &Path, version: &str) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let project = temp.path().join("project");
    // Plugin folders can have spaces and non-Latin names.
    let data = temp.path().join("plugin data 数据");
    fs::create_dir(&project)?;
    fs::create_dir(&data)?;
    let start = launch(root, &data)?;
    let mut child = offline(start.command.as_ref(), temp.path())
        .args(&start.args)
        .current_dir(start.cwd.as_deref().map_or(project.as_path(), Path::new))
        .envs(start.env.iter().map(|(name, value)| (name, value)))
        .spawn()
        .with_context(|| format!("Could not start {start:?} from mcp_config.json"))?;
    let version = version.to_owned();
    let mut stdin = child.stdin.take().context("No input pipe")?;
    let mut stdout = BufReader::new(
        child
            .stdout
            .take()
            .context("No output pipe")?
            .take(4 * 1024 * 1024),
    );
    let exchange = std::thread::spawn(move || -> Result<()> {
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "pack-check", "version": env!("CARGO_PKG_VERSION") }
            },
        });
        writeln!(stdin, "{init_req}")?;
        stdin.flush()?;
        let mut init_line = String::new();
        ensure!(
            stdout.read_line(&mut init_line)? > 0,
            "Unexpected EOF waiting for initialize"
        );
        let init: Value = serde_json::from_str(&init_line)?;
        ensure!(
            init["id"] == 1
                && init["result"]["serverInfo"]["name"] == "light-qwen-cloud"
                && init["result"]["serverInfo"]["version"] == version.as_str()
                && init["result"]["protocolVersion"].is_string(),
            "MCP initialize failed"
        );
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{}})
        )?;
        stdin.flush()?;

        let mut id = 1u64;
        let mut send = |method: &str, params: Value| -> Result<Value> {
            id += 1;
            let request = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params,
            });
            writeln!(stdin, "{request}")?;
            stdin.flush()?;
            let mut line = String::new();
            let read = stdout.read_line(&mut line)?;
            ensure!(read > 0, "Unexpected EOF waiting for response to {method}");
            let reply: Value = serde_json::from_str(&line)?;
            ensure!(reply["id"] == id, "Unexpected MCP response id for {method}");
            Ok(reply)
        };

        let tools = send("tools/list", json!({}))?;
        let list = tools["result"]["tools"]
            .as_array()
            .context("tools/list missing array")?;
        ensure!(list.len() == 7, "Expected 7 MCP tools, got {}", list.len());
        let open = list
            .iter()
            .find(|t| t["name"] == "qwen_open")
            .context("Missing qwen_open")?;
        let entrypoints = open["_meta"]["com.google.antigravity/ui"]["entrypoints"]
            .as_array()
            .context("Missing Antigravity entrypoints")?;
        ensure!(
            entrypoints
                .iter()
                .any(|e| { e["type"] == "aux_pane" && e["hideFloatingComposer"] == true })
                && entrypoints.iter().any(|e| e["type"] == "global"),
            "qwen_open entrypoints incomplete"
        );
        let rpc = list
            .iter()
            .find(|t| t["name"] == "qwen_panel_rpc")
            .context("Missing qwen_panel_rpc")?;
        ensure!(
            rpc["_meta"]["ui"]["visibility"] == json!(["app"]),
            "qwen_panel_rpc must be app-only"
        );

        let res = send(
            "resources/read",
            json!({"uri": "ui://light-qwen-cloud/app.html"}),
        )?;
        let content = &res["result"]["contents"][0];
        let html = content["text"].as_str().unwrap_or_default();
        ensure!(
            content["mimeType"] == "text/html;profile=mcp-app" && html.contains("ui/initialize"),
            "MCP App resource invalid"
        );
        // Only the page may use the panel tool, and the token proves it.
        let token = panel_token(html)?;
        if token.is_some() {
            for wrong in [
                json!({"action": "state"}),
                json!({"action": "state", "panelToken": "0".repeat(32)}),
            ] {
                let reply = send(
                    "tools/call",
                    json!({"name": "qwen_panel_rpc", "arguments": wrong}),
                )?;
                ensure!(
                    refused(&reply),
                    "qwen_panel_rpc must refuse a call without the panel token"
                );
            }
        }

        let mut call = |name: &str, mut arguments: Value| -> Result<Value> {
            if name == "qwen_panel_rpc"
                && let Some(token) = &token
            {
                arguments["panelToken"] = json!(token);
            }
            let reply = send("tools/call", json!({"name": name, "arguments": arguments}))?;
            Ok(reply["result"].clone())
        };

        let opened = call("qwen_open", json!({}))?;
        ensure!(
            opened["structuredContent"]["tab"] == "chat",
            "qwen_open failed"
        );
        let models = call("qwen_models", json!({}))?;
        ensure!(
            models["structuredContent"]["models"]
                .as_array()
                .is_some_and(|a| a.len() == 17),
            "qwen_models count mismatch"
        );
        let status = call("qwen_status", json!({}))?;
        ensure!(
            status["structuredContent"]["shareEnabled"] == false,
            "Sharing must default to false"
        );

        let state0 = call("qwen_panel_rpc", json!({"action": "state"}))?;
        ensure!(
            state0["structuredContent"]["ok"] == true
                && state0["structuredContent"]["snapshot"]["sessionId"] == "antigravity",
            "Initial MCP state failed"
        );
        let dirs = call(
            "qwen_panel_rpc",
            json!({"action": "browse_dirs", "path": project}),
        )?;
        ensure!(
            dirs["structuredContent"]["ok"] == true,
            "browse_dirs failed before project bind"
        );

        let ws = call(
            "qwen_panel_rpc",
            json!({"action": "workspace", "path": project}),
        )?;
        let expected = ws["structuredContent"]["snapshot"]["conversationId"].clone();
        ensure!(
            ws["structuredContent"]["ok"] == true && expected.is_string(),
            "Workspace bind failed"
        );

        let bad_draft = call("qwen_draft", json!({"text": "sk-sp-must-be-rejected"}))?;
        ensure!(
            bad_draft["isError"] == true,
            "Secret in qwen_draft must be rejected"
        );
        let draft = call("qwen_draft", json!({"text": "离线 Antigravity 草稿"}))?;
        ensure!(
            draft["isError"].is_null() && draft["structuredContent"]["hasDraft"] == true,
            "Valid qwen_draft failed"
        );
        let read = call("qwen_read", json!({}))?;
        ensure!(
            read["isError"] == true,
            "qwen_read must fail until user enables share"
        );

        let cfg = call(
            "qwen_panel_rpc",
            json!({
                "action": "configure",
                "mode": "AutoRead",
                "expectedSessionId": "antigravity",
                "expectedConversationId": expected
            }),
        )?;
        ensure!(
            cfg["structuredContent"]["snapshot"]["mode"] == "AutoRead",
            "AutoRead configure failed"
        );
        let scope = call(
            "qwen_panel_rpc",
            json!({
                "action": "scope",
                "scope": "Recent8",
                "expectedSessionId": "antigravity",
                "expectedConversationId": expected
            }),
        )?;
        ensure!(
            scope["structuredContent"]["snapshot"]["scope"] == "Recent8",
            "Recent8 scope failed"
        );
        let fav = call(
            "qwen_panel_rpc",
            json!({
                "action": "favorite",
                "model": "qwen4-max",
                "expectedSessionId": "antigravity",
                "expectedConversationId": expected
            }),
        )?;
        ensure!(
            fav["structuredContent"]["snapshot"]["favorites"] == json!(["qwen4-max"]),
            "Favorite failed"
        );
        let yolo = call(
            "qwen_panel_rpc",
            json!({
                "action": "enable_yolo",
                "confirmed": true,
                "expectedSessionId": "antigravity",
                "expectedConversationId": expected
            }),
        )?;
        ensure!(
            yolo["structuredContent"]["snapshot"]["mode"] == "Yolo",
            "YOLO grant failed"
        );
        let new_req = json!({
            "action": "new",
            "expectedSessionId": "antigravity",
            "expectedConversationId": expected
        });
        let fresh = call("qwen_panel_rpc", new_req.clone())?;
        ensure!(
            fresh["structuredContent"]["ok"] == true
                && fresh["structuredContent"]["snapshot"]["mode"] == "Review"
                && fresh["structuredContent"]["snapshot"]["scope"] == "All"
                && fresh["structuredContent"]["snapshot"]["conversationId"] != expected,
            "New conversation reset failed"
        );
        let stale = call("qwen_panel_rpc", new_req)?;
        ensure!(
            stale["structuredContent"]["ok"] == false,
            "Stale conversation action must be rejected"
        );
        Ok(())
    });
    let status = wait(
        &mut child,
        Duration::from_secs(25),
        "The packaged light-qwen-mcp",
    )?;
    ensure!(
        status.success(),
        "The packaged light-qwen-mcp exited with {status}"
    );
    exchange
        .join()
        .map_err(|_| anyhow::anyhow!("MCP smoke test worker failed"))??;
    ensure!(
        fs::read_dir(&data)?.next().is_some(),
        "The server did not use the data folder from mcp_config.json"
    );
    println!(
        "Offline MCP check passed: packaged command, initialize, tools/list, resources/read, qwen_open/models/status/draft/read, AutoRead, Recent8, favorite, YOLO reset, stale rejection and EOF."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_follows_the_packaged_config() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().to_str().unwrap();
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (config, expected) in [
            (
                "mcp_config.json",
                Launch {
                    command: "/bin/sh".into(),
                    args: vec![
                        format!("{root}/antigravity/launch.sh"),
                        "--data-dir=my data".into(),
                    ],
                    cwd: None,
                    env: vec![],
                },
            ),
            (
                "antigravity/mcp_config.windows.json",
                Launch {
                    command: "cmd.exe".into(),
                    args: ["/d", "/c", r"bin\light-qwen-mcp.exe"]
                        .map(String::from)
                        .to_vec(),
                    cwd: Some(root.to_owned()),
                    env: vec![("LIGHT_QWEN_DATA_DIR".into(), "my data".into())],
                },
            ),
        ] {
            fs::copy(repository.join(config), temp.path().join("mcp_config.json"))?;
            assert_eq!(
                launch(temp.path(), Path::new("my data"))?,
                expected,
                "{config}"
            );
        }
        for server in [
            json!({"command": "${PLUGIN_ROOT}/server.exe", "args": []}),
            json!({"command": "server", "args": ["${HOME}"]}),
            json!({"command": "server", "args": [], "env": {"A": 1}}),
            json!({"command": "server", "args": [], "timeout": 5}),
            json!({"command": "server"}),
        ] {
            fs::write(
                temp.path().join("mcp_config.json"),
                json!({"mcpServers": {"qwen": server}}).to_string(),
            )?;
            assert!(launch(temp.path(), Path::new("data")).is_err());
        }
        Ok(())
    }

    #[test]
    fn panel_token_comes_from_the_html_element_only() -> Result<()> {
        let token = "0123456789abcdef0123456789ABCDEF";
        let page = format!("<!doctype html>\n<html lang=\"zh-CN\" data-panel-token=\"{token}\">");
        assert_eq!(panel_token(&page)?.as_deref(), Some(token));
        let none = "<html lang=\"zh-CN\"><script>'data-panel-token=\"x\"'</script>";
        assert_eq!(panel_token(none)?, None);
        assert!(panel_token("<html data-panel-token=\"{{TOKEN}}\">").is_err());
        assert!(panel_token("no page").is_err());
        Ok(())
    }

    #[test]
    fn a_refusal_returns_no_state() {
        for reply in [
            json!({"error": {"code": -32602, "message": "no"}}),
            json!({"result": {"isError": true, "content": []}}),
            json!({"result": {"structuredContent": {"ok": false, "error": "no"}}}),
        ] {
            assert!(refused(&reply), "{reply}");
        }
        for reply in [
            json!({"result": {"structuredContent": {"ok": true, "snapshot": {}}}}),
            json!({"result": {"isError": true, "structuredContent": {"snapshot": {"draft": ""}}}}),
            json!({"result": {}}),
        ] {
            assert!(!refused(&reply), "{reply}");
        }
    }
}
