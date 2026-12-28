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
