//! Exercise the production request encoder, HTTP stream parser, approval
//! channel and project operations together. Cloud::url admits only loopback
//! addresses and these fixed non-secret fixtures in test builds.
use crate::{
    access::checked,
    agent::turn,
    cloud::Cloud,
    model::{Approval, Conversation, Decision, Event, Message, Mode, Preferences, Role, Usage},
    storage::Store,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    sync::mpsc::{self, Receiver},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc::unbounded_channel,
    time::{sleep, timeout},
};

pub(crate) const FIXTURE: &str = "sk-sp-loopback-only";
pub(crate) const ALT_FIXTURE: &str = "sk-spd-test.mock+part/demo==";
const DEADLINE: Duration = Duration::from_secs(40);

async fn fixture() -> Result<(Cloud, TcpListener)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut api = Cloud::new(checked(FIXTURE)?)?;
    api.loopback = Some(listener.local_addr()?);
    Ok((api, listener))
}

async fn request(listener: &TcpListener) -> Result<(TcpStream, Value)> {
    request_with_token(listener, FIXTURE).await
}

async fn request_with_token(listener: &TcpListener, expected: &str) -> Result<(TcpStream, Value)> {
    let (mut stream, peer) = listener.accept().await?;
    ensure!(peer.ip().is_loopback(), "nonlocal test peer");
    let mut r = BufReader::new(&mut stream);
    let mut headers = String::new();
    loop {
        let n = r.read_line(&mut headers).await?;
        ensure!(n > 0 && headers.len() < 16_384, "invalid test HTTP header");
        if headers.ends_with("\r\n\r\n") {
            break;
        }
    }
    let mut lines = headers.lines();
    assert_eq!(
        lines.next(),
        Some("POST /compatible-mode/v1/chat/completions HTTP/1.1")
    );
    let mut authorized = false;
    let mut size = 0;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if k.eq_ignore_ascii_case("authorization") {
            authorized = v.trim() == format!("Bearer {expected}")
        }
        if k.eq_ignore_ascii_case("content-length") {
            size = v.trim().parse::<usize>()?
        }
    }
    assert!(authorized);
    assert!((1..=4 * 1024 * 1024).contains(&size));
    let mut bytes = vec![0; size];
    r.read_exact(&mut bytes).await?;
    let body: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"]["include_usage"], true);
    assert!(!body.to_string().contains(expected));
    Ok((stream, body))
}

/// HTTP transfer chunks are deliberately independent of JSON and UTF-8
/// boundaries. The usage-only event follows the final finish_reason.
async fn sse(
    mut stream: TcpStream,
    deltas: Vec<Value>,
    finish: &str,
    report: bool,
    done: bool,
) -> Result<()> {
    let mut body = String::from(": ping\r\n\r\n");
    for delta in deltas {
        body.push_str(&format!(
            "data: {}\r\n\r\n",
            json!({"choices":[{"index":0,"delta":delta}]})
        ));
    }
    body.push_str(&format!(
        "data: {}\n\n",
        json!({"choices":[{"index":0,"delta":{},"finish_reason":finish}]})
    ));
    if report {
        body.push_str(
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":19,\"completion_tokens\":4}}\n\n",
        )
    }
    if done {
        body.push_str("data: [DONE]\n\n")
    }
    let mut wire=b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
    for chunk in body.as_bytes().chunks(7) {
        wire.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
        wire.extend_from_slice(chunk);
        wire.extend_from_slice(b"\r\n");
    }
    wire.extend_from_slice(b"0\r\n\r\n");
    stream.write_all(&wire).await?;
    stream.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn alternate_prefix_reaches_only_the_authorization_header_unchanged() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut api = Cloud::new(checked(&format!("Bearer '{ALT_FIXTURE}'"))?)?;
    api.loopback = Some(listener.local_addr()?);
    let (tx, events) = mpsc::channel();
    let payload = crate::cloud::request_body(
        &Preferences::default(),
        &[json!({"role":"user","content":"local transport check"})],
        &[],
    );
    let server = async {
        let (stream, _) = request_with_token(&listener, ALT_FIXTURE).await?;
        sse(stream, vec![json!({"content":"done"})], "stop", true, true).await
    };
    let (reply, ()) = timeout(DEADLINE, async {
        tokio::try_join!(api.complete(&payload, &tx), server)
    })
    .await??;
    assert_eq!(reply.text, "done");
    assert!(!format!("{:?}", events.try_iter().collect::<Vec<_>>()).contains(ALT_FIXTURE));
    Ok(())
}

/// Assemble two interleaved calls. Both function names and arguments arrive
/// over multiple frames, and only the first operation should run.
fn proposals() -> Vec<Value> {
    vec![
        json!({"reasoning_content":"PRIVATE_ROUND_REASONING"}),
        json!({"content":"准备操作。"}),
        json!({"tool_calls":[{"index":0,"id":"accepted","type":"function",
            "function":{"name":"create_","arguments":"{\"path\":\"通过"}}]}),
        json!({"tool_calls":[{"index":1,"id":"declined","type":"function",
            "function":{"name":"create_file","arguments":"{\"path\":\"拒绝.txt\","}}]}),
        json!({"tool_calls":[{"index":0,"function":{"name":"file","arguments":".txt\",\"content\":\"写入成功\"}"}}]}),
        json!({"tool_calls":[{"index":1,"function":{"arguments":"\"content\":\"不得写入\"}"}}]}),
    ]
}

async fn next_card(events: &Receiver<Event>, seen: &mut Vec<Event>) -> Result<Approval> {
    loop {
        while let Ok(event) = events.try_recv() {
            if let Event::Ask(card) = event {
                return Ok(card);
            }
            seen.push(event);
        }
        sleep(Duration::from_millis(1)).await;
    }
}

#[tokio::test]
async fn restored_history_and_reviewed_interleaved_calls() -> Result<()> {
    let (api, listener) = fixture().await?;
    let tmp = tempfile::tempdir()?;
    let root = dunce::canonicalize(tmp.path())?;
    let project = root.join("project");
    std::fs::create_dir(&project)?;
    let store = Store::at(root.join("state"))?;
    let mut c = Conversation::new(Some(project.clone()), "qwen4-max");
    c.messages = vec![
        Message::new(Role::User, "第一问"),
        Message::new(Role::Tool, "DO_NOT_REPLAY_TOOL"),
        Message::new(Role::Assistant, "第一答"),
        Message::new(Role::Notice, "DO_NOT_REPLAY_NOTICE"),
    ];
    store.save(&c)?;
    let id = c.id;
    drop(store);
    drop(c);
    let mut chat = Store::at(root.join("state"))?.get(id, Some(&project))?;
    chat.messages.push(Message::new(Role::User, "第二问"));
    let prefs = Preferences {
        model: "qwen4-max".into(),
        mode: Mode::Review,
        ..Default::default()
    };
    let (tx, events) = mpsc::channel();
    let (decide, replies) = unbounded_channel();
    let mut seen = Vec::new();
    let server = async {
        let (stream, body) = request(&listener).await?;
        assert_eq!(body["model"], "qwen4-max");
        assert!(!body.to_string().contains("DO_NOT_REPLAY"));
        let dialogue: Vec<_> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] != "system")
            .map(|m| m["content"].as_str().unwrap())
            .collect();
        assert_eq!(dialogue, ["第一问", "第一答", "第二问"]);
        assert!(
            body["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["function"]["name"] == "create_file")
        );
        sse(stream, proposals(), "tool_calls", true, true).await?;
        let a = next_card(&events, &mut seen).await?;
        assert_eq!(a.tool, "create_file");
        assert!(a.preview.contains("通过.txt") && a.preview.contains("写入成功"));
        assert!(!project.join("通过.txt").exists());
        decide.send(Decision {
            id: a.id,
            allow: true,
            answer: String::new(),
        })?;
        let b = next_card(&events, &mut seen).await?;
        assert_ne!(a.id, b.id);
        assert!(b.preview.contains("拒绝.txt"));
        assert_eq!(
            std::fs::read_to_string(project.join("通过.txt"))?,
            "写入成功"
        );
        // A duplicated approval for the first operation must be ignored.
        decide.send(Decision {
            id: a.id,
            allow: true,
            answer: String::new(),
        })?;
        decide.send(Decision {
            id: b.id,
            allow: false,
            answer: String::new(),
        })?;
        let (stream, second) = request(&listener).await?;
        assert!(!project.join("拒绝.txt").exists());
        let messages = second["messages"].as_array().unwrap();
        let tail = &messages[messages.len() - 3..];
        assert_eq!(tail[0]["role"], "assistant");
        assert_eq!(tail[0]["reasoning_content"], "PRIVATE_ROUND_REASONING");
        assert_eq!(tail[0]["tool_calls"][0]["function"]["name"], "create_file");
        assert_eq!(tail[1]["tool_call_id"], "accepted");
        assert!(tail[1]["content"].as_str().unwrap().contains("已创建"));
        assert_eq!(tail[2]["tool_call_id"], "declined");
        assert!(tail[2]["content"].as_str().unwrap().contains("拒绝"));
        sse(
            stream,
            vec![
                json!({"content":"写入一项，"}),
                json!({"content":"拒绝一项。"}),
            ],
            "stop",
            true,
            true,
        )
        .await
    };
    timeout(DEADLINE, async {
        tokio::try_join!(turn(&api, &prefs, &chat, &tx, replies), server)
    })
    .await??;
    seen.extend(events.try_iter());
    let mut usage = Usage::default();
    let mut text = String::new();
    for event in &seen {
        match event {
            Event::Usage(u) => usage.add(*u),
            Event::Text(s) => text.push_str(s),
            _ => {}
        }
    }
    assert_eq!(
        usage,
        Usage {
            input: 38,
            output: 8,
            requests: 2,
            ..Default::default()
        }
    );
    assert_eq!(text, "准备操作。写入一项，拒绝一项。");
    assert_eq!(
        seen.iter().filter(|e| matches!(e, Event::EndText)).count(),
        2
    );
    assert_eq!(
        seen.iter()
            .filter(|e| matches!(e, Event::Tool { .. }))
            .count(),
        2
    );
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Reasoning(s) if s == "PRIVATE_ROUND_REASONING"))
    );
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, Event::Text(s) if s.contains("PRIVATE_ROUND_REASONING")))
    );
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum Halt {
    Limit,
    MissingUsage,
    Interrupted,
    LastRound,
    Quota,
    Rate,
    Redirect,
    Dismissed,
    Chat,
}

async fn halt_case(reason: Halt) -> Result<()> {
    let (api, listener) = fixture().await?;
    let dir = tempfile::tempdir()?;
    let root = dunce::canonicalize(dir.path())?;
    let mut chat = Conversation::new(Some(root.clone()), "auto");
    chat.usage.input = 7;
    chat.messages.push(Message::new(Role::User, "测试停止条件"));
    let prefs = Preferences {
        mode: if matches!(reason, Halt::Chat) {
            Mode::Chat
        } else {
            Mode::Review
        },
        token_stop: match reason {
            Halt::Limit => 30,
            Halt::MissingUsage => 100,
            _ => 0,
        },
        max_rounds: if matches!(reason, Halt::LastRound) {
            1
        } else {
            3
        },
        auto_retry: false,
        ..Default::default()
    };
    let (tx, events) = mpsc::channel();
    let (reply, replies) = unbounded_channel();
    drop(reply);
    let server = async {
        let (mut stream, body) = request(&listener).await?;
        if matches!(reason, Halt::Chat) {
            assert!(body.get("tools").is_none())
        }
        match reason {
            Halt::Quota | Halt::Rate => {
                let code = if matches!(reason, Halt::Quota) {
                    "insufficient_quota"
                } else {
                    "rate_limit_exceeded"
                };
                let body = json!({"error":{"code":code,"message":FIXTURE}}).to_string();
                stream.write_all(format!("HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await?;
            }
            Halt::Redirect => {
                stream.write_all(format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{}/unexpected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",listener.local_addr()?).as_bytes()).await?;
            }
            _ => {
                sse(
                    stream,
                    proposals(),
                    "tool_calls",
                    !matches!(reason, Halt::MissingUsage),
                    !matches!(reason, Halt::Interrupted),
                )
                .await?
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    let (res, srv) = timeout(DEADLINE, async {
        tokio::join!(turn(&api, &prefs, &chat, &tx, replies), server)
    })
    .await?;
    srv?;
    let error = res
        .err()
        .context("turn unexpectedly succeeded")?
        .to_string();
    let expected = match reason {
        Halt::Limit => "阈值",
        Halt::MissingUsage => "未返回完整用量",
        Halt::Interrupted => "连接中断",
        Halt::LastRound => "请求次数上限",
        Halt::Quota => "额度已用尽",
        Halt::Rate => "频繁",
        Halt::Redirect => "跳转",
        Halt::Dismissed => "审批已取消",
        Halt::Chat => "仅对话",
    };
    assert!(error.contains(expected), "{reason:?} returned {error}");
    assert!(!error.contains(FIXTURE));
    let seen: Vec<_> = events.try_iter().collect();
    assert_eq!(
        seen.iter().filter(|e| matches!(e, Event::Ask(_))).count(),
        usize::from(matches!(reason, Halt::Dismissed))
    );
    assert!(!seen.iter().any(|e| matches!(e, Event::Tool { .. })));
    assert!(!root.join("通过.txt").exists() && !root.join("拒绝.txt").exists());
    if matches!(reason, Halt::MissingUsage) {
        assert!(
            seen.iter()
                .any(|e| matches!(e,Event::Usage(u) if u.unreported==1))
        );
    }
    assert!(
        timeout(Duration::from_millis(30), listener.accept())
            .await
            .is_err(),
        "unexpected follow-up request"
    );
    Ok(())
}

#[tokio::test]
async fn limits_and_incomplete_streams_prevent_approval() -> Result<()> {
    for case in [
        Halt::Limit,
        Halt::MissingUsage,
        Halt::Interrupted,
        Halt::LastRound,
        Halt::Chat,
    ] {
        halt_case(case).await?
    }
    Ok(())
}

#[tokio::test]
async fn closed_approval_channel_prevents_writes() -> Result<()> {
    halt_case(Halt::Dismissed).await
}

#[tokio::test]
async fn quota_rate_and_redirect_do_not_retry_or_leak_keys() -> Result<()> {
    for case in [Halt::Quota, Halt::Rate, Halt::Redirect] {
        halt_case(case).await?
    }
    Ok(())
}

async fn refuse(mut stream: TcpStream, status: &str, code: &str, after: &str) -> Result<()> {
    let body = json!({"error":{"code":code,"message":"try later"}}).to_string();
    stream
        .write_all(
            format!(
                "HTTP/1.1 {status}\r\n{after}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await?;
    stream.shutdown().await?;
    Ok(())
}

/// A busy service in the middle of a tool loop must not lose the finished
/// operations, run them twice or count refused requests.
#[tokio::test]
async fn busy_service_is_retried_without_repeating_operations() -> Result<()> {
    let (api, listener) = fixture().await?;
    let tmp = tempfile::tempdir()?;
    let root = dunce::canonicalize(tmp.path())?;
    let mut chat = Conversation::new(Some(root.clone()), "auto");
    chat.messages.push(Message::new(Role::User, "创建文件"));
    let prefs = Preferences {
        mode: Mode::Yolo,
        ..Default::default()
    };
    let (tx, events) = mpsc::channel();
    let (_decide, replies) = unbounded_channel();
    let server = async {
        let (stream, _) = request(&listener).await?;
        refuse(
            stream,
            "503 Service Unavailable",
            "overloaded",
            "Retry-After: 0\r\n",
        )
        .await?;
        let (stream, _) = request(&listener).await?;
        sse(
            stream,
            vec![json!({"tool_calls":[{"index":0,"id":"c","type":"function","function":{
                "name":"create_file","arguments":json!({"path":"a.txt","content":"x"}).to_string()}}]})],
            "tool_calls",
            true,
            true,
        )
        .await?;
        let (stream, first) = request(&listener).await?;
        refuse(
            stream,
            "429 Too Many Requests",
            "rate_limit_exceeded",
            "Retry-After: 1\r\n",
        )
        .await?;
        let (stream, again) = request(&listener).await?;
        assert_eq!(first, again);
        assert!(again.to_string().contains("已创建 a.txt"));
        sse(stream, vec![json!({"content":"完成"})], "stop", true, true).await
    };
    timeout(DEADLINE, async {
        tokio::try_join!(turn(&api, &prefs, &chat, &tx, replies), server)
    })
    .await??;
    let seen: Vec<_> = events.try_iter().collect();
    let requests: u64 = seen
        .iter()
        .filter_map(|e| match e {
            Event::Usage(u) => Some(u.requests),
            _ => None,
        })
        .sum();
    assert_eq!(requests, 2);
    let tools = seen.iter().filter(|e| matches!(e, Event::Tool { .. }));
    assert_eq!(tools.count(), 1);
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Status(s) if s.contains("后重试（1/3）")))
    );
    Ok(())
}

/// The final request asks for a summary, so the turn ends with an answer.
#[tokio::test]
async fn last_request_asks_for_a_summary() -> Result<()> {
    let (api, listener) = fixture().await?;
    let tmp = tempfile::tempdir()?;
    let root = dunce::canonicalize(tmp.path())?;
    std::fs::write(root.join("a.txt"), "x")?;
    let mut chat = Conversation::new(Some(root), "auto");
    chat.messages.push(Message::new(Role::User, "查看"));
    let prefs = Preferences {
        mode: Mode::AutoRead,
        max_rounds: 2,
        ..Default::default()
    };
    let (tx, _events) = mpsc::channel();
    let (_decide, replies) = unbounded_channel();
    let server = async {
        let (stream, body) = request(&listener).await?;
        assert!(!body.to_string().contains("last request of this turn"));
        let call = json!({"tool_calls":[{"index":0,"id":"r","type":"function","function":{
            "name":"read_file","arguments":"{\"path\":\"a.txt\"}"}}]});
        sse(stream, vec![call], "tool_calls", true, true).await?;
        let (stream, body) = request(&listener).await?;
        let last = body["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["role"], "user");
        assert!(
            last["content"]
                .as_str()
                .unwrap()
                .contains("last request of this turn")
        );
        sse(stream, vec![json!({"content":"小结"})], "stop", true, true).await
    };
    timeout(DEADLINE, async {
        tokio::try_join!(turn(&api, &prefs, &chat, &tx, replies), server)
    })
    .await??;
    Ok(())
}

/// Output that hits the limit is continued once. Its cut tool call never runs.
#[tokio::test]
async fn output_cut_at_the_limit_continues_in_smaller_steps() -> Result<()> {
    let (api, listener) = fixture().await?;
    let tmp = tempfile::tempdir()?;
    let root = dunce::canonicalize(tmp.path())?;
    let mut chat = Conversation::new(Some(root.clone()), "auto");
    chat.messages.push(Message::new(Role::User, "创建文件"));
    let prefs = Preferences {
        mode: Mode::Yolo,
        ..Default::default()
    };
    let (tx, events) = mpsc::channel();
    let (_decide, replies) = unbounded_channel();
    let call = |args: &str| {
        json!({"tool_calls":[{"index":0,"id":"c","type":"function","function":{
            "name":"create_file","arguments":args}}]})
    };
    let server = async {
        let (stream, _) = request(&listener).await?;
        // Complete JSON, yet the reply ended early.
        let cut = call(r#"{"path":"a.txt","content":"half"}"#);
        let said = json!({"content":"先写文件。"});
        sse(stream, vec![said, cut], "length", true, true).await?;
        let (stream, body) = request(&listener).await?;
        let messages = body["messages"].as_array().unwrap();
        let last = &messages[messages.len() - 2..];
        assert_eq!(last[0]["content"], "先写文件。");
        assert!(last[0].get("tool_calls").is_none());
        assert!(last[1]["content"].as_str().unwrap().contains("cut off"));
        assert!(!root.join("a.txt").exists());
        // Some models send nothing when no argument is required.
        let list = json!({"tool_calls":[{"index":0,"id":"f","type":"function","function":{
            "name":"find_files","arguments":""}}]});
        sse(stream, vec![list], "tool_calls", true, true).await?;
        let (stream, body) = request(&listener).await?;
        let messages = body["messages"].as_array().unwrap();
        let last = &messages[messages.len() - 2..];
        assert_eq!(last[0]["tool_calls"][0]["function"]["arguments"], "{}");
        assert!(last[1]["content"].as_str().unwrap().contains("未找到"));
        sse(
            stream,
            vec![json!({"reasoning_content":"…"})],
            "length",
            true,
            true,
        )
        .await?;
        let (stream, _) = request(&listener).await?;
        sse(
            stream,
            vec![json!({"reasoning_content":"…"})],
            "length",
            true,
            true,
        )
        .await
    };
    let (result, served) = timeout(DEADLINE, async {
        tokio::join!(turn(&api, &prefs, &chat, &tx, replies), server)
    })
    .await?;
    served?;
    let error = result.unwrap_err().to_string();
    assert!(error.contains("思考用完了"), "{error}");
    let notes = events
        .try_iter()
        .filter(|e| matches!(e, Event::Tool { label, .. } if label.contains("分步继续")));
    assert_eq!(notes.count(), 2);
    assert_eq!(std::fs::read_dir(tmp.path())?.count(), 0);
    Ok(())
}

#[tokio::test]
async fn a_cut_chat_reply_is_continued_once() -> Result<()> {
    let (api, listener) = fixture().await?;
    let mut chat = Conversation::new(None, "auto");
    chat.messages.push(Message::new(Role::User, "写一篇长文"));
    let prefs = Preferences {
        mode: Mode::Chat,
        ..Default::default()
    };
    let (tx, events) = mpsc::channel();
    let (_decide, replies) = unbounded_channel();
    let server = async {
        for _ in 0..2 {
            let (stream, _) = request(&listener).await?;
            sse(
                stream,
                vec![json!({"content":"一半"})],
                "length",
                true,
                true,
            )
            .await?;
        }
        anyhow::Ok(())
    };
    let (result, served) = timeout(DEADLINE, async {
        tokio::join!(turn(&api, &prefs, &chat, &tx, replies), server)
    })
    .await?;
    served?;
    let error = result.unwrap_err().to_string();
    assert!(error.contains("单次输出上限") && !error.contains("操作"));
    assert!(
        events
            .try_iter()
            .any(|e| matches!(e, Event::Tool { label, .. } if label.contains("分步继续")))
    );
    Ok(())
}

/// Comment lines show that a connection is alive, not that an answer comes.
#[tokio::test]
async fn heartbeats_alone_do_not_hold_a_turn() -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let (mut api, listener) = fixture().await?;
    api.silence = Duration::from_secs(1);
    let payload = crate::cloud::request_body(
        &Preferences::default(),
        &[json!({"role":"user","content":"hello"})],
        &[],
    );
    let (tx, _events) = mpsc::channel();
    let server = async {
        let (mut stream, _) = request(&listener).await?;
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await?;
        while stream.write_all(b": ping\n\n").await.is_ok() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        anyhow::Ok(())
    };
    let (result, served) = timeout(DEADLINE, async {
        tokio::join!(api.complete(&payload, &tx), server)
    })
    .await?;
    served?;
    let error = result.err().unwrap().to_string();
    assert!(error.contains("没有返回新内容"), "{error}");
    Ok(())
}

#[tokio::test]
async fn yolo_runs_tools_without_cards_but_asks_questions_and_keeps_guards() -> Result<()> {
    let (api, listener) = fixture().await?;
    let tmp = tempfile::tempdir()?;
    let root = dunce::canonicalize(tmp.path())?;
    let project = root.join("测试项目");
    std::fs::create_dir(&project)?;
    let mut chat = Conversation::new(Some(project.clone()), "qwen4-max");
    chat.messages
        .push(Message::new(Role::User, "创建并检查测试文件。"));
    let prefs = Preferences {
        model: chat.model.clone(),
        mode: Mode::Yolo,
        thinking: crate::model::Thinking::XHigh,
        ..Default::default()
    };
    let (tx, events) = mpsc::channel();
    let (decide, replies) = unbounded_channel();
    let mut seen = Vec::new();
    let server = async {
        let (stream, body) = request(&listener).await?;
        assert_eq!(body["reasoning_effort"], "xhigh");
        assert_eq!(body["enable_thinking"], true);
        assert!(body.get("thinking_budget").is_none());
        assert_eq!(body["tools"].as_array().unwrap().len(), 10);
        let command = if cfg!(windows) {
            "Write-Output 'YOLO-CHECK'"
        } else {
            "printf 'YOLO-CHECK'"
        };
        let ops = [
            ("create_file", json!({"path":"note.txt","content":"one"})),
            (
                "replace_text",
                json!({"path":"note.txt","before":"one","after":"two"}),
            ),
            ("read_file", json!({"path":"note.txt"})),
            ("run_command", json!({"command":command})),
            (
                "create_file",
                json!({"path":"../outside.txt","content":"no"}),
            ),
            ("create_file", json!({"path":".env","content":"no"})),
            ("ask_user", json!({"question":"下一步？"})),
        ];
        let calls: Vec<_> = ops
            .iter()
            .enumerate()
            .map(|(i, (name, args))| {
                json!({
                    "index":i,"id":format!("t{i}"),"type":"function",
                    "function":{"name":name,"arguments":args.to_string()}
                })
            })
            .collect();
        sse(
            stream,
            vec![json!({"tool_calls":calls})],
            "tool_calls",
            true,
            true,
        )
        .await?;
        let question = next_card(&events, &mut seen).await?;
        assert!(question.question);
        assert_eq!(question.tool, "ask_user");
        assert_eq!(
            seen.iter()
                .filter(|event| matches!(event, Event::Edited(_)))
                .count(),
            2
        );
        assert_eq!(std::fs::read_to_string(project.join("note.txt"))?, "two");
        assert!(!root.join("outside.txt").exists() && !project.join(".env").exists());
        assert_eq!(
            seen.iter()
                .filter(|e| matches!(e, Event::Tool{label,..} if label.starts_with("YOLO ·")))
                .count(),
            4
        );
        decide.send(Decision {
            id: question.id,
            allow: true,
            answer: "结束".into(),
        })?;
        let (stream, body) = request(&listener).await?;
        assert_eq!(body["reasoning_effort"], "xhigh");
        let results: Vec<_> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["role"] == "tool")
            .map(|item| item["content"].as_str().unwrap())
            .collect();
        assert_eq!(results.len(), 7);
        assert!(results[2].contains("two") && results[3].contains("YOLO-CHECK"));
        assert!(seen.iter().any(|event| matches!(
            event, Event::Answered { question, answer } if question == "下一步？" && answer == "结束"
        )) || events.try_iter().any(|event| matches!(event, Event::Answered { .. })));
        let receipt = seen
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::Edited(edit) => Some(edit),
                _ => None,
            })
            .context("missing undo receipt")?;
        assert!(!body.to_string().contains(&receipt.preview.id.to_string()));
        receipt.restore(&project)?;
        assert_eq!(std::fs::read_to_string(project.join("note.txt"))?, "one");
        assert!(results[4].starts_with("未执行") && results[5].starts_with("未执行"));
        assert_eq!(results[6], "结束");
        sse(stream, vec![json!({"content":"完成"})], "stop", true, true).await
    };
    timeout(DEADLINE, async {
        tokio::try_join!(turn(&api, &prefs, &chat, &tx, replies), server)
    })
    .await??;
    Ok(())
}

#[tokio::test]
async fn current_only_turn_excludes_old_dialogue_and_can_undo_a_yolo_edit() -> Result<()> {
    let (api, listener) = fixture().await?;
    let tmp = tempfile::tempdir()?;
    let root = dunce::canonicalize(tmp.path())?;
    let file = root.join("数据.txt");
    std::fs::write(&file, "private line\r\nold\r\n")?;
    let mut chat = Conversation::new(Some(root.clone()), "auto");
    chat.scope = crate::model::HistoryScope::Current;
    chat.messages = vec![
        Message::new(Role::User, "HISTORY_SCOPE_SENTINEL question"),
        Message::new(Role::Assistant, "HISTORY_SCOPE_SENTINEL answer"),
        Message::new(Role::User, "改一行"),
    ];
    let prefs = Preferences {
        mode: Mode::Yolo,
        ..Default::default()
    };
    let (tx, events) = mpsc::channel();
    let (_decide, replies) = unbounded_channel();
    let server = async {
        let (stream, body) = request(&listener).await?;
        assert!(!body.to_string().contains("HISTORY_SCOPE_SENTINEL"));
        assert_eq!(
            body["messages"].as_array().unwrap().last().unwrap()["content"],
            "改一行"
        );
        let args = json!({"path":"数据.txt","before":"old","after":"new"});
        let call = json!({"index":0,"id":"edit","type":"function",
          "function":{"name":"replace_text","arguments":args.to_string()}});
        sse(
            stream,
            vec![json!({"tool_calls":[call]})],
            "tool_calls",
            true,
            true,
        )
        .await?;
        let (stream, body) = request(&listener).await?;
        assert!(
            !body.to_string().contains("HISTORY_SCOPE_SENTINEL")
                && !body.to_string().contains("private line")
        );
        assert_eq!(std::fs::read_to_string(&file)?, "private line\r\nnew\r\n");
        sse(
            stream,
            vec![json!({"content":"已完成"})],
            "stop",
            true,
            true,
        )
        .await
    };
    timeout(DEADLINE, async {
        tokio::try_join!(turn(&api, &prefs, &chat, &tx, replies), server)
    })
    .await??;
    let mut restored = false;
    for event in events.try_iter() {
        assert!(!matches!(event, Event::Ask(_)));
        if let Event::Edited(receipt) = event {
            assert!(!restored && !receipt.preview.preview.contains("private line"));
            receipt.restore(&root)?;
            restored = true;
        }
    }
    assert!(restored);
    assert_eq!(std::fs::read_to_string(&file)?, "private line\r\nold\r\n");
    Ok(())
}

#[tokio::test]
async fn auto_read_runs_read_tools_automatically_but_reviews_writes() -> Result<()> {
    let (api, listener) = fixture().await?;
    let tmp = tempfile::tempdir()?;
    let root = dunce::canonicalize(tmp.path())?;
    std::fs::write(root.join("hello.txt"), "AUTO_READ_OK\n")?;
    let mut chat = Conversation::new(Some(root.clone()), "auto");
    chat.messages
        .push(Message::new(Role::User, "读取并创建文件"));
    let prefs = Preferences {
        mode: Mode::AutoRead,
        ..Default::default()
    };
    let (tx, events) = mpsc::channel();
    let (decide, replies) = unbounded_channel();
    let mut seen = Vec::new();
    let server = async {
        let (stream, _) = request(&listener).await?;
        let calls = vec![
            json!({"index":0,"id":"r1","type":"function","function":{"name":"read_file","arguments":json!({"path":"hello.txt"}).to_string()}}),
            json!({"index":1,"id":"w1","type":"function","function":{"name":"create_file","arguments":json!({"path":"out.txt","content":"blocked"}).to_string()}}),
        ];
        sse(
            stream,
            vec![json!({"tool_calls":calls})],
            "tool_calls",
            true,
            true,
        )
        .await?;
        let card = next_card(&events, &mut seen).await?;
        assert_eq!(card.tool, "create_file");
        assert!(
            seen.iter()
                .any(|e| matches!(e, Event::Tool { label, detail } if label.starts_with("自动读取 ·") && detail.contains("AUTO_READ_OK")))
        );
        assert!(!root.join("out.txt").exists());
        decide.send(Decision {
            id: card.id,
            allow: false,
            answer: String::new(),
        })?;
        let (stream, _) = request(&listener).await?;
        sse(
            stream,
            vec![json!({"content":"已跳过写入"})],
            "stop",
            true,
            true,
        )
        .await
    };
    timeout(DEADLINE, async {
        tokio::try_join!(turn(&api, &prefs, &chat, &tx, replies), server)
    })
    .await??;
    assert!(!root.join("out.txt").exists());
    Ok(())
}
