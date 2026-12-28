//! Manually run with `cargo run --example stable_probe`. Uses the official
//! Qwen Code 0.32.0 Windows archive and its bundled runtime. To test another
//! location pass the directory containing node/ and lib/ after --.
//! No real endpoint or user key is accepted. Only a synthetic edit in the
//! disposable project can be approved, after checking every proposed input.
use anyhow::{Context, Result, bail, ensure};
use light_qwen_cloud::{import, model::Role};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    process::Command,
    time::timeout,
};
use uuid::Uuid;

const FIXTURE_KEY: &str = "sk-sp-loopback-only";
const PROMPTS: [&str; 3] = ["FIRST_LOCAL_TEST", "DENY_TEMP_WRITE", "ALLOW_TEMP_WRITE"];
const REPLIES: [&str; 3] = ["回环测试成功。", "本次写入已拒绝。", "测试文件已创建。"];
const PROOF: &str = "local fixture\n";

#[derive(Default)]
struct Checks {
    streamed: [u8; 3],
    declined: bool,
    approved: bool,
}

fn contains(msg: &Value, role: &str, needle: &str) -> bool {
    msg["role"] == role && msg["content"].to_string().contains(needle)
}
fn streamed(body: &Value, workspace: &Path, state: &mut Checks) -> Result<String> {
    let msgs = body["messages"]
        .as_array()
        .context("missing chat messages")?;
    let mut phase = 0;
    let mut start = 0;
    for (index, prompt) in PROMPTS.iter().enumerate() {
        let Some(found) = msgs.iter().position(|m| contains(m, "user", prompt)) else {
            break;
        };
        if index > 0 {
            ensure!(
                found > start
                    && msgs[start + 1..found].iter().any(|m| contains(
                        m,
                        "assistant",
                        REPLIES[index - 1]
                    )),
                "earlier reply missing or out of order after --resume"
            );
        }
        phase = index;
        start = found;
    }
    ensure!(
        contains(&msgs[start], "user", PROMPTS[phase]),
        "missing test prompt"
    );
    state.streamed[phase] += 1;
    let tool_result = msgs[start + 1..].iter().find(|m| m["role"] == "tool");
    let needs_tool = phase != 0 && tool_result.is_none();
    if let Some(result) = tool_result {
        let cancelled = result["content"].to_string().contains("denied by fixture");
        if phase == 1 {
            ensure!(cancelled, "denial was not sent to the model");
            state.declined = true
        }
        if phase == 2 {
            ensure!(!cancelled, "accepted write was cancelled");
            state.approved = true
        }
    }
    let (delta, finish) = if needs_tool {
        let filename = if phase == 1 {
            "refused.txt"
        } else {
            "approved.txt"
        };
        let input = json!({"file_path":workspace.join(filename),"content":PROOF});
        (
            json!({"tool_calls":[{"index":0,"id":format!("call_{phase}"),"type":"function",
            "function":{"name":"write_file","arguments":input.to_string()}}]}),
            "tool_calls",
        )
    } else {
        (json!({"content":REPLIES[phase]}), "stop")
    };
    let mut text = String::new();
    for (delta, reason, usage) in [
        (
            json!({"role":"assistant","content":""}),
            Value::Null,
            Value::Null,
        ),
        (delta, Value::Null, Value::Null),
        (
            json!({}),
            json!(finish),
            json!({"prompt_tokens":15,"completion_tokens":7,"total_tokens":22}),
        ),
    ] {
        let frame = json!({"id":"chatcmpl-loopback","object":"chat.completion.chunk","model":"auto","created":1760000000,
            "choices":[{"index":0,"delta":delta,"finish_reason":reason}],"usage":usage});
        text.push_str(&format!("data: {frame}\n\n"));
    }
    text.push_str("data: [DONE]\n\n");
    Ok(text)
}

async fn respond(mut stream: TcpStream, workspace: &Path, state: &mut Checks) -> Result<()> {
    let mut r = BufReader::new(&mut stream);
    let mut request = String::new();
    r.read_line(&mut request).await?;
    if request.is_empty() {
        return Ok(());
    }
    let mut authorized = false;
    let mut length = 0usize;
    let mut header_bytes = 0;
    loop {
        let mut line = String::new();
        let n = (&mut r).take(16384).read_line(&mut line).await?;
        header_bytes += n;
        ensure!(n > 0 && header_bytes <= 32768, "invalid local headers");
        if line.trim().is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').context("malformed header")?;
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse()?
        }
        if name.eq_ignore_ascii_case("authorization") {
            authorized = value.trim() == format!("Bearer {FIXTURE_KEY}");
        }
    }
    ensure!(length < 8 * 1024 * 1024, "request too large");
    let mut bytes = vec![0; length];
    r.read_exact(&mut bytes).await?;
    let (kind, payload) = if request.starts_with("POST /compatible-mode/v1/chat/completions ") {
        ensure!(authorized, "Qwen Code did not use the isolated fixture key");
        let body: Value = serde_json::from_slice(&bytes)?;
        ensure!(body["model"] == "auto", "unexpected model");
        if body["stream"] == true {
            ("text/event-stream", streamed(&body, workspace, state)?)
        } else {
            // Some CLI releases perform a local model request to update memory.
            ("application/json",json!({"id":"chatcmpl-local","object":"chat.completion","created":1760000000,
              "model":"auto","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"{}"}}]}).to_string())
        }
    } else if request.starts_with("GET /compatible-mode/v1/models ") {
        (
            "application/json",
            json!({"object":"list","data":[{"id":"auto","object":"model"}]}).to_string(),
        )
    } else if request.starts_with("GET /compatible-mode/props ") {
        ("application/json", "{}".into())
    } else {
        bail!("unexpected route in loopback test")
    };
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(headers.as_bytes()).await?;
    stream.write_all(payload.as_bytes()).await?;
    Ok(())
}

fn isolated(cmd: &mut Command, tmp: &Path, cwd: &Path, config: &Path) {
    cmd.env_clear().current_dir(cwd);
    for name in [
        "PATH",
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "TEMP",
        "TMP",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PROGRAMDATA",
        "OS",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
    ] {
        if let Some(v) = env::var_os(name) {
            cmd.env(name, v);
        }
    }
    for name in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
        cmd.env(name, tmp);
    }
    for name in ["QWEN_HOME", "QWEN_RUNTIME_DIR"] {
        cmd.env(name, config);
    }
    for name in [
        "QWEN_TELEMETRY",
        "QWEN_USAGE_STATISTICS",
        "QWEN_CODE_MEMORY_LOCAL",
        "QWEN_CODE_MEMORY_TEAM",
        "QWEN_CODE_MEMORY_TEAM_SYNC",
    ] {
        cmd.env(name, "false");
    }
    for name in [
        "QWEN_CODE_SKIP_UPDATE",
        "QWEN_CODE_DISABLE_PRECONNECT",
        "QWEN_DISABLE_AUTO_TITLE",
        "QWEN_CODE_DISABLE_LSP",
        "NODE_USE_ENV_PROXY",
    ] {
        cmd.env(name, "1");
    }
    for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        cmd.env(name, "http://127.0.0.1:1");
    }
    cmd.env("NO_PROXY", "127.0.0.1,localhost")
        .env("QWENCLOUD_TOKEN_PLAN_API_KEY", FIXTURE_KEY)
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
}

async fn turn(
    root: &Path,
    tmp: &Path,
    cwd: &Path,
    config: &Path,
    sid: &str,
    phase: usize,
) -> Result<()> {
    let mut cmd = Command::new(root.join("node/node.exe"));
    isolated(&mut cmd, tmp, cwd, config);
    let flag = if phase == 0 {
        "--session-id"
    } else {
        "--resume"
    };
    let mut child = cmd
        .arg(root.join("lib/cli-entry.js"))
        .args([
            "--auth-type",
            "openai",
            "--model",
            "auto",
            flag,
            sid,
            "--approval-mode",
            "default",
            "--output-format",
            "stream-json",
            "--input-format",
            "stream-json",
            "--include-partial-messages",
            "--chat-recording",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("launching the stable Qwen Code archive")?;
    let mut input = child.stdin.take().context("missing stdin")?;
    for msg in [
        json!({"type":"control_request","request_id":"init01","request":{"subtype":"initialize","hooks":{}}}),
        json!({"type":"user","message":{"role":"user","content":PROMPTS[phase]},"session_id":sid,"parent_tool_use_id":null}),
    ] {
        input.write_all(format!("{msg}\n").as_bytes()).await?;
    }
    let mut lines = BufReader::new(child.stdout.take().context("missing stdout")?).lines();
    let mut initialized = false;
    let mut approval = false;
    let mut finished = false;
    let mut text = String::new();
    while let Some(line) = lines.next_line().await? {
        let frame: Value = serde_json::from_str(&line).context("malformed Qwen Code frame")?;
        match frame["type"].as_str() {
            Some("control_response") if frame["response"]["request_id"] == "init01" => {
                ensure!(
                    frame["response"]["subtype"] == "success"
                        && frame["response"]["response"]["session_id"] == sid,
                    "CLI did not preserve the session ID"
                );
                initialized = true;
            }
            Some("control_request") => {
                let req = &frame["request"];
                let name = if phase == 1 {
                    "refused.txt"
                } else {
                    "approved.txt"
                };
                let expected = json!({"file_path":cwd.join(name),"content":PROOF});
                ensure!(
                    phase > 0
                        && !approval
                        && req["subtype"] == "can_use_tool"
                        && req["tool_name"] == "write_file"
                        && req["input"] == expected
                        && !cwd.join(name).exists(),
                    "unexpected permission request"
                );
                approval = true;
                let decision = if phase == 1 {
                    json!({"behavior":"deny","message":"denied by fixture"})
                } else {
                    json!({"behavior":"allow","updatedInput":expected})
                };
                let answer = json!({"type":"control_response","response":{"subtype":"success","request_id":frame["request_id"],"response":decision}});
                input.write_all(format!("{answer}\n").as_bytes()).await?;
            }
            Some("stream_event") => {
                if let Some(s) = frame["event"]["delta"]["text"].as_str() {
                    text.push_str(s)
                }
            }
            Some("result") => {
                ensure!(
                    frame["session_id"] == sid
                        && frame["is_error"] == false
                        && frame["result"] == REPLIES[phase]
                        && frame["usage"]["output_tokens"].as_u64().unwrap_or(0) > 0,
                    "missing result or token usage"
                );
                finished = true;
                break;
            }
            _ => {}
        }
    }
    drop(input);
    ensure!(child.wait().await?.success(), "CLI failed");
    ensure!(
        initialized && finished && text.contains(REPLIES[phase]) && approval == (phase > 0),
        "incomplete stream or approval"
    );
    ensure!(
        !cwd.join("refused.txt").exists(),
        "denied write unexpectedly ran"
    );
    if phase == 2 {
        ensure!(
            fs::read_to_string(cwd.join("approved.txt"))?.trim() == PROOF.trim(),
            "approved file contents changed"
        )
    }
    println!(
        "Round {} passed: stream, usage, session ID, approval and disk state",
        phase + 1
    );
    Ok(())
}

fn verify_import(sid: &str) -> Result<()> {
    let project = env::current_dir()?;
    let source = import::discover(&project)?
        .into_iter()
        .find(|i| i.id == sid)
        .context("test session was not discoverable")?;
    let c = import::load(&project, &source, "auto")?;
    ensure!(
        c.messages.len() == 6 && c.imported_from.as_deref() == Some(sid),
        "unexpected imported dialogue"
    );
    for i in 0..3 {
        let user = &c.messages[i * 2];
        let reply = &c.messages[i * 2 + 1];
        ensure!(
            user.role == Role::User
                && user.text == PROMPTS[i]
                && reply.role == Role::Assistant
                && reply.text == REPLIES[i],
            "import order or content changed"
        );
    }
    println!("Verified import of six visible messages, with no tool payloads.");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let selected = args.next();
    if selected.as_deref() == Some(std::ffi::OsStr::new("--verify-import")) {
        return verify_import(
            args.next()
                .context("missing test ID")?
                .to_str()
                .context("invalid ID")?,
        );
    }
    let root = if let Some(path) = selected {
        dunce::canonicalize(path)?
    } else {
        PathBuf::from(env::var_os("LOCALAPPDATA").context("pass the extracted archive directory")?)
            .join("Programs/QwenCodeStable/0.32.0")
    };
    let manifest: Value = serde_json::from_slice(&fs::read(root.join("manifest.json"))?)?;
    ensure!(
        manifest["name"] == "@qwen-code/qwen-code" && manifest["version"] == "0.32.0",
        "requires the 0.32.0 standalone Windows CLI"
    );
    let dir = tempfile::tempdir()?;
    let tmp = dunce::canonicalize(dir.path())?;
    let cwd = tmp.join("sample");
    let config = tmp.join("profile");
    fs::create_dir(&cwd)?;
    fs::create_dir(&config)?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}/compatible-mode/v1", listener.local_addr()?);
    let settings = json!({"$version":4,"modelProviders":{"openai":[{"id":"auto","baseUrl":origin,"envKey":"QWENCLOUD_TOKEN_PLAN_API_KEY"}]},
        "model":{"name":"auto"},"security":{"auth":{"selectedType":"openai"}},
        "general":{"enableAutoUpdate":false,"enableAutoUpdateNotification":false},
        "privacy":{"usageStatisticsEnabled":false},"telemetry":{"enabled":false}});
    fs::write(config.join("settings.json"), settings.to_string())?;
    let sid = Uuid::new_v4().to_string();
    let mut state = Checks::default();
    let server = async {
        loop {
            let (stream, addr) = listener.accept().await?;
            ensure!(addr.ip().is_loopback(), "unexpected client");
            timeout(Duration::from_secs(8), respond(stream, &cwd, &mut state)).await??;
        }
        #[allow(unreachable_code)]
        Ok::<(), anyhow::Error>(())
    };
    let cli = async {
        for phase in 0..3 {
            timeout(
                Duration::from_secs(100),
                turn(&root, &tmp, &cwd, &config, &sid, phase),
            )
            .await
            .context("CLI timed out")??;
        }
        Ok::<(), anyhow::Error>(())
    };
    tokio::select! { r=server=>r?, r=cli=>r? }
    ensure!(
        state.streamed == [1, 2, 2] && state.declined && state.approved,
        "unexpected model request sequence"
    );
    let mut verify = Command::new(env::current_exe()?);
    isolated(&mut verify, &tmp, &cwd, &config);
    ensure!(
        verify
            .args(["--verify-import", &sid])
            .status()
            .await?
            .success(),
        "import failed"
    );
    ensure!(
        !fs::read_to_string(config.join("settings.json"))?.contains(FIXTURE_KEY),
        "plaintext key in CLI settings"
    );
    dir.close()?;
    println!("PASS · Qwen Code 0.32.0 · loopback only · no real credentials or credits used");
    Ok(())
}
