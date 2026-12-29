//! Offline smoke checks for each complete package. No real key is read and
//! no turn is submitted. Data paths and the working directory are temporary.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub fn helper(executable: &Path) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let mut process = Command::new(executable);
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
        process.env(name, temp.path());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x08000000);
    }
    let mut child = process
        .current_dir(&project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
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
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Helper exited with {status}");
            break;
        }
        if start.elapsed() > Duration::from_secs(25) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Packaged helper failed to close after EOF");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    exchange
        .join()
        .map_err(|_| anyhow::anyhow!("Smoke test worker failed"))??;
    println!(
        "Offline check passed: project, draft, private history, conditional polling, scope, favorites, effort, YOLO reset, stale windows and EOF."
    );
    Ok(())
}

pub fn archive(root: &Path, files: &[&str], zip: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(File::open(zip)?)?;
    ensure!(
        archive.len() == files.len(),
        "Wrong number of packaged files"
    );
    for &file in files {
        let name = format!("{}/{file}", super::ID);
        let mut entry = archive.by_name(&name)?;
        if file.ends_with("/qwen-panel") {
            ensure!(
                entry.unix_mode().is_some_and(|mode| mode & 0o111 == 0o111),
                "Missing executable permissions on {file}"
            );
        }
        let source = fs::read(root.join(file))?;
        ensure!(
            entry.size() == source.len() as u64,
            "Size mismatch for {file}"
        );
        let mut data = Vec::with_capacity(source.len());
        entry.read_to_end(&mut data)?;
        ensure!(data == source, "Content mismatch for {file}");
    }
    Ok(())
}

pub fn mcp_server(executable: &Path) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let project = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir(&project)?;
    fs::create_dir(&data)?;
    let mut process = Command::new(executable);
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
        process.env(name, temp.path());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x08000000);
    }
    let mut child = process
        .current_dir(&project)
        .arg(format!("--data-dir={}", data.display()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Could not start packaged light-qwen-mcp")?;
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
                "clientInfo": { "name": "pack-check", "version": "0.4.0" }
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
            entrypoints.iter().any(|e| {
                e["type"] == "aux_pane" && e["hideFloatingComposer"] == true
            }) && entrypoints.iter().any(|e| e["type"] == "global"),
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
        ensure!(
            content["mimeType"] == "text/html;profile=mcp-app"
                && content["text"]
                    .as_str()
                    .is_some_and(|s| s.contains("ui/initialize")),
            "MCP App resource invalid"
        );

        let call = |send: &mut dyn FnMut(&str, Value) -> Result<Value>,
                    name: &str,
                    arguments: Value|
         -> Result<Value> {
            let reply = send(
                "tools/call",
                json!({"name": name, "arguments": arguments}),
            )?;
            Ok(reply["result"].clone())
        };

        let opened = call(&mut send, "qwen_open", json!({}))?;
        ensure!(
            opened["structuredContent"]["tab"] == "chat",
            "qwen_open failed"
        );
        let models = call(&mut send, "qwen_models", json!({}))?;
        ensure!(
            models["structuredContent"]["models"]
                .as_array()
                .is_some_and(|a| a.len() == 17),
            "qwen_models count mismatch"
        );
        let status = call(&mut send, "qwen_status", json!({}))?;
        ensure!(
            status["structuredContent"]["shareEnabled"] == false,
            "Sharing must default to false"
        );

        let state0 = call(&mut send, "qwen_panel_rpc", json!({"action": "state"}))?;
        ensure!(
            state0["structuredContent"]["ok"] == true
                && state0["structuredContent"]["snapshot"]["sessionId"] == "antigravity",
            "Initial MCP state failed"
        );
        let dirs = call(
            &mut send,
            "qwen_panel_rpc",
            json!({"action": "browse_dirs", "path": project}),
        )?;
        ensure!(
            dirs["structuredContent"]["ok"] == true,
            "browse_dirs failed before project bind"
        );

        let ws = call(
            &mut send,
            "qwen_panel_rpc",
            json!({"action": "workspace", "path": project}),
        )?;
        let expected = ws["structuredContent"]["snapshot"]["conversationId"].clone();
        ensure!(
            ws["structuredContent"]["ok"] == true && expected.is_string(),
            "Workspace bind failed"
        );

        let bad_draft = call(
            &mut send,
            "qwen_draft",
            json!({"text": "sk-sp-must-be-rejected"}),
        )?;
        ensure!(
            bad_draft["isError"] == true,
            "Secret in qwen_draft must be rejected"
        );
        let draft = call(
            &mut send,
            "qwen_draft",
            json!({"text": "离线 Antigravity 草稿"}),
        )?;
        ensure!(
            draft["isError"].is_null() && draft["structuredContent"]["hasDraft"] == true,
            "Valid qwen_draft failed"
        );
        let read = call(&mut send, "qwen_read", json!({}))?;
        ensure!(
            read["isError"] == true,
            "qwen_read must fail until user enables share"
        );

        let cfg = call(
            &mut send,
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
            &mut send,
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
            &mut send,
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
            &mut send,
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
        let fresh = call(&mut send, "qwen_panel_rpc", new_req.clone())?;
        ensure!(
            fresh["structuredContent"]["ok"] == true
                && fresh["structuredContent"]["snapshot"]["mode"] == "Review"
                && fresh["structuredContent"]["snapshot"]["scope"] == "All"
                && fresh["structuredContent"]["snapshot"]["conversationId"] != expected,
            "New conversation reset failed"
        );
        let stale = call(&mut send, "qwen_panel_rpc", new_req)?;
        ensure!(
            stale["structuredContent"]["ok"] == false,
            "Stale conversation action must be rejected"
        );
        Ok(())
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "light-qwen-mcp exited with {status}");
            break;
        }
        if start.elapsed() > Duration::from_secs(25) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Packaged light-qwen-mcp failed to close after EOF");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    exchange
        .join()
        .map_err(|_| anyhow::anyhow!("MCP smoke test worker failed"))??;
    println!(
        "Offline MCP check passed: initialize, tools/list, resources/read, qwen_open/models/status/draft/read, AutoRead, Recent8, favorite, YOLO reset, stale rejection and EOF."
    );
    Ok(())
}

pub fn antigravity_archive(root: &Path, prefix: &str, files: &[&str], zip: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(File::open(zip)?)?;
    ensure!(
        archive.len() == files.len(),
        "Wrong number of packaged Antigravity files"
    );
    for &file in files {
        let name = format!("{prefix}/{file}");
        let mut entry = archive.by_name(&name)?;
        if file.ends_with("/light-qwen-mcp") || file.ends_with("/launch.sh") {
            ensure!(
                entry.unix_mode().is_some_and(|mode| mode & 0o111 == 0o111),
                "Missing executable permissions on {file}"
            );
        }
        let source = fs::read(root.join(file))?;
        ensure!(
            entry.size() == source.len() as u64,
            "Size mismatch for {file}"
        );
        let mut data = Vec::with_capacity(source.len());
        entry.read_to_end(&mut data)?;
        ensure!(data == source, "Content mismatch for {file}");
    }
    Ok(())
}
