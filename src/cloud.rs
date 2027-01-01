//! QwenCloud Chat Completions, streaming. This client only runs in response
//! to a human submitting a turn. It does not expose a proxy, API or daemon.
//! https://docs.qwencloud.com/api-reference/chat/openai-chat
use crate::{
    access::{Secret, redact},
    model::{BASE, Event, Preferences, Usage},
};
use anyhow::{Result, anyhow, bail, ensure};
use reqwest::{Client, StatusCode, redirect, retry};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::mpsc::Sender, time::Duration};

const MAX_LINE: usize = 2 * 1024 * 1024;
const MAX_REPLY: usize = 4 * 1024 * 1024;
const MAX_TOOLS: usize = 24;

pub struct Cloud {
    client: Client,
    key: Secret,
    #[cfg(test)]
    pub(crate) loopback: Option<std::net::SocketAddr>,
}

#[derive(Default, Debug)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}
#[derive(Default)]
pub struct Completion {
    pub text: String,
    reasoning: String,
    pub calls: BTreeMap<usize, Call>,
    pub usage: Usage,
    finish: String,
    done: bool,
    partial: Vec<u8>,
    data: String,
    bytes: usize,
}
impl Completion {
    pub fn assistant(&self) -> Value {
        let mut msg = json!({"role":"assistant","content":self.text});
        if !self.reasoning.is_empty() {
            msg["reasoning_content"] = json!(self.reasoning);
        }
        if !self.calls.is_empty() {
            msg["tool_calls"]=Value::Array(self.calls.values().map(|call|json!({
                "id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments}
            })).collect());
        }
        msg
    }
    fn event(&mut self, tx: &Sender<Event>) -> Result<()> {
        let raw = std::mem::take(&mut self.data);
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(());
        }
        if raw == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let obj: Value = serde_json::from_str(raw).context("套餐服务返回的数据无法解析。")?;
        if obj.get("error").is_some_and(|v| !v.is_null()) {
            return Err(remote_error(StatusCode::OK, code_of(&obj), detail_of(&obj)));
        }
        if let Some(u) = obj.get("usage").filter(|v| v.is_object()) {
            self.usage.input = u["prompt_tokens"].as_u64().unwrap_or(0);
            self.usage.output = u["completion_tokens"].as_u64().unwrap_or(0);
            self.usage.cached = u["prompt_tokens_details"]["cached_tokens"]
                .as_u64()
                .unwrap_or(0);
            self.usage.unreported =
                u64::from(!(u["prompt_tokens"].is_u64() && u["completion_tokens"].is_u64()));
        }
        let Some(choice) = obj["choices"].get(0) else {
            return Ok(());
        };
        // Some gateways send "" on every chunk that is not the last one.
        if let Some(f) = choice["finish_reason"].as_str().filter(|f| !f.is_empty()) {
            self.finish = f.to_owned()
        }
        let delta = &choice["delta"];
        if let Some(s) = delta["reasoning_content"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            if self.reasoning.is_empty() {
                let _ = tx.send(Event::Status("正在思考".into()));
            }
            self.reasoning.push_str(s);
            let _ = tx.send(Event::Reasoning(s.to_owned()));
        }
        if let Some(s) = delta["content"].as_str().filter(|s| !s.is_empty()) {
            self.text.push_str(s);
            let _ = tx.send(Event::Text(s.to_owned()));
        }
        if let Some(parts) = delta["tool_calls"].as_array() {
            for part in parts {
                let n = part["index"].as_u64().unwrap_or(0) as usize;
                ensure!(n < MAX_TOOLS, "一次请求的工具数过多，已停止。");
                if self.calls.is_empty() {
                    let _ = tx.send(Event::Status("正在准备操作".into()));
                }
                let call = self.calls.entry(n).or_default();
                if let Some(id) = part["id"].as_str()
                    && !id.is_empty()
                {
                    ensure!(call.id.is_empty() || call.id == id, "工具编号冲突。");
                    call.id = id.into();
                }
                if let Some(name) = part["function"]["name"].as_str() {
                    call.name.push_str(name);
                }
                if let Some(args) = part["function"]["arguments"].as_str() {
                    ensure!(
                        args.len() + call.arguments.len() <= 256 * 1024,
                        "单项操作内容过大，已停止。"
                    );
                    call.arguments.push_str(args);
                }
            }
        }
        Ok(())
    }
    fn line(&mut self, tx: &Sender<Event>) -> Result<()> {
        let data = std::mem::take(&mut self.partial);
        let line = std::str::from_utf8(&data)?.trim_end_matches('\r');
        if line.is_empty() {
            self.event(tx)?
        } else if let Some(raw) = line.strip_prefix("data:") {
            if !self.data.is_empty() {
                self.data.push('\n')
            }
            self.data.push_str(raw.trim_start());
        } else if line.starts_with('{') {
            bail!("服务未返回流式响应，请检查套餐和模型。")
        }
        Ok(())
    }
    fn feed(&mut self, chunk: &[u8], tx: &Sender<Event>) -> Result<()> {
        self.bytes += chunk.len();
        ensure!(self.bytes <= MAX_REPLY * 8, "本轮响应超过安全大小限制。");
        for b in chunk {
            if *b == b'\n' {
                self.line(tx)?;
                if self.done {
                    break;
                }
            } else {
                self.partial.push(*b)
            }
            ensure!(
                self.data.len() + self.partial.len() <= MAX_LINE,
                "单条响应过大。"
            );
        }
        ensure!(
            self.text.len() + self.reasoning.len() <= MAX_REPLY,
            "回复过长，已停止接收。"
        );
        Ok(())
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.done,
            "连接中断，本轮没有收到结束标记。请核对已执行的操作后再继续。"
        );
        match self.finish.as_str() {
            "stop" | "tool_calls" => (),
            "length" => bail!("回复达到输出上限，可调整上限或继续提问。"),
            "content_filter" => bail!("服务没有返回本轮完整内容。"),
            _ => bail!("没有收到有效的结束状态，本轮已停止。"),
        }
        ensure!(
            !self.text.trim().is_empty() || !self.calls.is_empty(),
            "模型没有返回正文或工具请求。"
        );
        let mut ids = std::collections::HashSet::new();
        for call in self.calls.values() {
            ensure!(
                !call.id.is_empty()
                    && ids.insert(&call.id)
                    && !call.name.is_empty()
                    && call.id.len() <= 256,
                "模型返回了重复或不完整的工具请求。"
            );
        }
        Ok(())
    }
}

/// Refused before any part of a reply was produced. Only these requests may
/// be sent again; an interrupted stream may already have been billed.
#[derive(Debug)]
struct Busy {
    reason: &'static str,
    message: String,
    after: Option<Duration>,
    tries: usize,
}
impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Busy {}

const PAUSES: [u64; 3] = [2, 6, 15];
/// A longer wait is the user's decision, not ours.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

fn retry_after(value: Option<&reqwest::header::HeaderValue>) -> Option<Duration> {
    let text = value?.to_str().ok()?.trim();
    if let Ok(n) = text.parse() {
        return Some(Duration::from_secs(n));
    }
    let at = chrono::DateTime::parse_from_rfc2822(text).ok()?;
    Some(
        (at.to_utc() - chrono::Utc::now())
            .to_std()
            .unwrap_or_default(),
    )
}

// If a successful stream is cancelled, the server may still account for
// it. Do not claim a known zero or let a local usage ceiling silently reset.
struct PendingUsage<'a>(Option<&'a Sender<Event>>);
impl Drop for PendingUsage<'_> {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(Event::Usage(Usage {
                requests: 1,
                unreported: 1,
                ..Default::default()
            }));
        }
    }
}
impl Cloud {
    pub fn new(key: Secret) -> Result<Self> {
        let client = Client::builder()
            .tls_backend_native()
            .https_only(!cfg!(test))
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .connect_timeout(Duration::from_secs(25))
            .read_timeout(Duration::from_secs(180))
            .timeout(Duration::from_secs(900))
            .user_agent(concat!("Light-QwenCloud/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            client,
            key,
            #[cfg(test)]
            loopback: None,
        })
    }
    fn url(&self) -> String {
        #[cfg(test)]
        if let Some(addr) = self.loopback {
            use crate::roundtrip_tests::{ALT_FIXTURE, FIXTURE};
            assert!(addr.ip().is_loopback() && matches!(self.key.as_str(), FIXTURE | ALT_FIXTURE));
            return format!("http://{addr}/compatible-mode/v1/chat/completions");
        }
        format!("{BASE}/chat/completions")
    }
    /// Wait and resend a request that the service refused to start. Dropping
    /// the future, as the stop button does, also ends the wait.
    pub async fn complete_patiently(
        &self,
        body: &Value,
        tx: &Sender<Event>,
        retry: bool,
    ) -> Result<Completion> {
        let mut attempt = 0;
        loop {
            let err = match self.complete(body, tx).await {
                Ok(reply) => return Ok(reply),
                Err(err) => err,
            };
            let wait = match err.downcast_ref::<Busy>() {
                Some(busy) if retry && attempt < busy.tries => busy
                    .after
                    .unwrap_or(Duration::from_secs(PAUSES[attempt]))
                    .min(LONGEST_PAUSE + Duration::from_secs(1)),
                _ => return Err(err),
            };
            if wait > LONGEST_PAUSE {
                return Err(err);
            }
            let (reason, tries) = err
                .downcast_ref::<Busy>()
                .map_or(("", 0), |b| (b.reason, b.tries));
            attempt += 1;
            for left in (1..=wait.as_secs()).rev() {
                let _ = tx.send(Event::Status(format!(
                    "{reason}，{left} 秒后重试（{attempt}/{tries}）"
                )));
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            let _ = tx.send(Event::Status("正在重试".into()));
        }
    }
    pub async fn complete(&self, body: &Value, tx: &Sender<Event>) -> Result<Completion> {
        #[cfg(test)]
        ensure!(self.loopback.is_some(), "单元测试只允许本机模拟连接。");
        let mut response = self
            .client
            .post(self.url())
            .bearer_auth(self.key.as_str())
            .header("accept", "text/event-stream")
            .json(body)
            .send()
            .await
            .map_err(|e| {
                // The connection was never made, so nothing reached the service.
                if e.is_connect() && !e.is_timeout() {
                    anyhow::Error::new(Busy {
                        reason: "无法连接",
                        message: network_error(e).to_string(),
                        after: None,
                        tries: 2,
                    })
                } else {
                    network_error(e)
                }
            })?;
        let status = response.status();
        if !status.is_success() {
            let after = retry_after(response.headers().get("retry-after"));
            let mut bytes = Vec::new();
            while let Ok(Some(chunk)) = response.chunk().await {
                if bytes.len() + chunk.len() > 32768 {
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            let payload: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            let code = code_of(&payload);
            let error = remote_error(status, code, detail_of(&payload));
            let reason = match status.as_u16() {
                429 if !out_of_credit(code) => "请求受限",
                503 => "服务繁忙",
                _ => return Err(error),
            };
            return Err(Busy {
                reason,
                message: error.to_string(),
                after,
                tries: PAUSES.len(),
            }
            .into());
        }
        let mut pending = PendingUsage(Some(tx));
        let mut reply = Completion {
            usage: Usage {
                requests: 1,
                unreported: 1,
                ..Default::default()
            },
            ..Default::default()
        };
        let received = async {
            while let Some(chunk) = response.chunk().await.map_err(network_error)? {
                reply.feed(&chunk, tx)?;
                if reply.done {
                    break;
                }
            }
            if !reply.partial.is_empty() {
                reply.line(tx)?
            }
            if !reply.done && !reply.data.is_empty() {
                reply.event(tx)?
            }
            reply.validate()
        }
        .await;
        let _ = tx.send(Event::EndText);
        pending.0 = None;
        let _ = tx.send(Event::Usage(reply.usage));
        received?;
        Ok(reply)
    }
}

use anyhow::Context;
fn network_error(err: reqwest::Error) -> anyhow::Error {
    if err.is_timeout() {
        anyhow!("等待 QwenCloud 超时，请检查网络后再试。")
    } else if err.is_connect() {
        anyhow!("无法连接新加坡套餐服务，请检查网络或系统证书。")
    } else {
        anyhow!("连接已中断，未自动重发。")
    }
}
fn code_of(payload: &Value) -> &str {
    let error = &payload["error"];
    [&error["code"], &payload["code"], &error["type"]]
        .into_iter()
        .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
        .unwrap_or("")
}
fn detail_of(payload: &Value) -> &str {
    payload["error"]["message"]
        .as_str()
        .or(payload["message"].as_str())
        .unwrap_or("")
}
fn out_of_credit(code: &str) -> bool {
    matches!(code, "insufficient_quota" | "quota_exceeded")
}
fn remote_error(status: StatusCode, code: &str, detail: &str) -> anyhow::Error {
    let msg = match (status.as_u16(), code) {
        (401, _) | (_, "invalid_api_key") => {
            "密钥无效或已过期，请检查新加坡区域的 Token Plan 专属密钥。"
        }
        (403, _) => "当前套餐或密钥没有该模型的权限，请检查订阅或切换到 Auto。",
        (_, code) if out_of_credit(code) => {
            "套餐额度已用尽。请到官方用量页核对剩余额度与重置时间。"
        }
        (429, _) => "请求过于频繁，稍后再试。若仍受限，请查看官方用量页。",
        (400, "context_length_exceeded") | (413, _) => "上下文过长，请新建对话并引用需要的消息。",
        (400, _) => "服务未接受请求。请尝试切换模型、保持默认思考设置或缩短上下文。",
        (404, _) => "套餐暂不支持此模型，请切换到 Auto。",
        (300..=399, _) => "服务要求跳转。为了保护密钥，已停止请求。",
        (500..=599, _) => "QwenCloud 暂时不可用，请稍后重试。",
        _ => "套餐服务返回错误，请核对密钥、额度和模型权限。",
    };
    // A rejected request needs the service's own explanation.
    let detail = detail.split_whitespace().collect::<Vec<_>>().join(" ");
    let note = if detail.is_empty() || !matches!(status.as_u16(), 200 | 400 | 404 | 422) {
        String::new()
    } else {
        format!(
            "（服务说明：{}）",
            redact(&crate::model::short(&detail, 240))
        )
    };
    if status.is_success() {
        anyhow!("{msg}{note}")
    } else {
        anyhow!("HTTP {} · {msg}{note}", status.as_u16())
    }
}

pub fn request_body(prefs: &Preferences, messages: &[Value], tools: &[Value]) -> Value {
    let mut body = json!({"model":prefs.model, "messages":messages, "stream":true,
        "stream_options":{"include_usage":true},"max_tokens":prefs.max_output});
    if !tools.is_empty() {
        body["tools"] = json!(tools)
    }
    prefs.thinking.apply(&prefs.model, &mut body);
    body
}
pub fn scrub_error(err: &anyhow::Error) -> String {
    redact(&crate::model::short(&err.to_string(), 600))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Thinking;
    #[test]
    fn fixed_endpoint_and_auto() {
        let p = Preferences {
            thinking: Thinking::On,
            ..Default::default()
        };
        let b = request_body(&p, &[], &[]);
        assert_eq!(b["model"], "auto");
        for k in [
            "enable_thinking",
            "thinking_budget",
            "reasoning_effort",
            "tool_choice",
            "tools",
            "api_key",
        ] {
            assert!(b.get(k).is_none())
        }
        assert_eq!(
            Cloud::new(crate::access::checked("sk-sp-testvalue88888").unwrap())
                .unwrap()
                .url(),
            "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1/chat/completions"
        );
    }
    #[test]
    fn fragmented_sse_with_tools_and_usage() -> Result<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut c = Completion::default();
        let parts = [
            json!({"choices":[{"delta":{"content":"中文","reasoning_content":"private"}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"one","function":{"name":"read_file","arguments":"{\"pa"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"a\"}"}}]},"finish_reason":"tool_calls"}]}),
            json!({"choices":[],"usage":{"prompt_tokens":20,"completion_tokens":17,"prompt_tokens_details":{"cached_tokens":12}}}),
        ];
        let mut data = parts
            .iter()
            .map(|p| format!("data: {p}\r\n\r\n"))
            .collect::<String>();
        data += "data: [DONE]\n\n";
        for chunk in data.as_bytes().chunks(1) {
            c.feed(chunk, &tx)?
        }
        c.validate()?;
        assert_eq!(c.text, "中文");
        assert_eq!(c.usage.total(), 37);
        assert_eq!(c.usage.cached, 12);
        assert_eq!(c.calls[&0].arguments, r#"{"path":"a"}"#);
        assert_eq!(c.assistant()["reasoning_content"], "private");
        let events: Vec<_> = rx.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Reasoning(s) if s == "private"))
        );
        Ok(())
    }
    #[test]
    fn empty_finish_reason_does_not_hide_the_real_one() -> Result<()> {
        let (tx, _) = std::sync::mpsc::channel();
        let mut c = Completion::default();
        for p in [
            json!({"choices":[{"delta":{"content":"ok"},"finish_reason":""}]}),
            json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
            json!({"choices":[{"delta":{"content":""},"finish_reason":""}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
        ] {
            c.feed(format!("data: {p}\n\n").as_bytes(), &tx)?;
        }
        c.feed(b"data: [DONE]\n\n", &tx)?;
        c.validate()
    }
    #[test]
    fn rejected_requests_carry_a_short_redacted_explanation() {
        let payload = json!({"error":{"code":null,"type":"invalid_request_error",
            "message":format!("bad field\n sk-sp-synthetic-key {}", "x".repeat(900))}});
        assert_eq!(code_of(&payload), "invalid_request_error");
        let text = remote_error(StatusCode::BAD_REQUEST, "", detail_of(&payload)).to_string();
        assert!(text.contains("bad field") && !text.contains("synthetic"));
        assert!(text.chars().count() < 400);
        let hidden = remote_error(StatusCode::UNAUTHORIZED, "", detail_of(&payload)).to_string();
        assert!(!hidden.contains("bad field"));
    }
    #[test]
    fn retry_after_accepts_seconds_and_dates() {
        let parse = |s: &str| retry_after(Some(&s.parse().unwrap()));
        assert_eq!(parse("7"), Some(Duration::from_secs(7)));
        let past = "Wed, 21 Oct 2015 07:28:00 GMT";
        assert_eq!(parse(past), Some(Duration::ZERO));
        assert_eq!(parse("soon"), None);
        assert_eq!(retry_after(None), None);
    }
    #[test]
    fn interrupted_stream_cannot_authorize_tools() {
        let (tx, _) = std::sync::mpsc::channel();
        let mut c = Completion::default();
        c.feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",&tx).unwrap();
        assert!(c.validate().is_err());
    }
    #[test]
    fn quota_and_throttling_are_distinct() {
        assert!(
            remote_error(StatusCode::TOO_MANY_REQUESTS, "insufficient_quota", "")
                .to_string()
                .contains("已用尽")
        );
        assert!(
            remote_error(StatusCode::TOO_MANY_REQUESTS, "rate_limit_exceeded", "")
                .to_string()
                .contains("频繁")
        );
    }
}
