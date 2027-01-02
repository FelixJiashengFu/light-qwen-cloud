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
    pub(crate) silence: Duration,
    #[cfg(test)]
    pub(crate) loopback: Option<std::net::SocketAddr>,
}

#[derive(Default, Debug)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}
impl Call {
    /// A tool without required arguments is often called with an empty string.
    pub fn input(&self) -> &str {
        if self.arguments.trim().is_empty() {
            "{}"
        } else {
            &self.arguments
        }
    }
    /// What later requests repeat. Malformed JSON is refused here and must not
    /// make the service refuse the whole conversation as well.
    fn replay(&self) -> &str {
        match serde_json::from_str::<serde_json::Map<String, Value>>(self.input()) {
            Ok(_) => self.input(),
            Err(_) => "{}",
        }
    }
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
    events: usize,
}
impl Completion {
    /// The output limit ended the reply, so its last part may be missing.
    pub fn truncated(&self) -> bool {
        self.finish == "length"
    }
    /// The visible part of a reply without its tool calls.
    pub fn spoken(&self) -> Option<Value> {
        (!self.text.trim().is_empty()).then(|| json!({"role":"assistant","content":self.text}))
    }
    pub fn assistant(&self) -> Value {
        let mut msg = json!({"role":"assistant","content":self.text});
        if !self.reasoning.is_empty() {
            msg["reasoning_content"] = json!(self.reasoning);
        }
        if !self.calls.is_empty() {
            msg["tool_calls"]=Value::Array(self.calls.values().map(|call|json!({
                "id":call.id,"type":"function","function":{"name":call.name,"arguments":call.replay()}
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
        self.events += 1;
        let obj: Value = serde_json::from_str(raw).context("套餐服务返回的数据无法解析。")?;
        if obj.get("error").is_some_and(|v| !v.is_null()) {
            return Err(remote_error(StatusCode::OK, &Refusal::read(&obj, None)));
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
                let id = part["id"].as_str().filter(|id| !id.is_empty());
                // Without an index, a new id starts another call and a part
                // without an id continues the last one.
                let n = match (part["index"].as_u64(), id) {
                    (Some(n), _) => n as usize,
                    (None, Some(id)) => self
                        .calls
                        .iter()
                        .find(|(_, call)| call.id == id)
                        .map_or(self.calls.len(), |(&n, _)| n),
                    (None, None) => self.calls.len().saturating_sub(1),
                };
                ensure!(n < MAX_TOOLS, "一次请求的工具数过多，已停止。");
                if self.calls.is_empty() {
                    let _ = tx.send(Event::Status("正在准备操作".into()));
                }
                let call = self.calls.entry(n).or_default();
                if let Some(id) = id {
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
        // One token can take 300 bytes of framing. The text itself is limited below.
        ensure!(self.bytes <= MAX_REPLY * 64, "本轮响应超过安全大小限制。");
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
            // The caller decides how to go on. Nothing in it may be executed.
            "length" => return Ok(()),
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
/// Comment lines keep a connection open without bringing anything new.
const SILENCE: Duration = Duration::from_secs(600);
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
        let builder = Client::builder();
        // Loopback fixtures must not go through the developer's own proxy.
        #[cfg(test)]
        let builder = builder.no_proxy();
        let client = builder
            .tls_backend_native()
            .https_only(!cfg!(test))
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .connect_timeout(Duration::from_secs(25))
            // Ends a stalled connection. There is no limit on the total time,
            // since long reasoning can stream for more than 15 minutes.
            .read_timeout(Duration::from_secs(180))
            .user_agent(concat!("Light-QwenCloud/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            client,
            key,
            silence: SILENCE,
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
        // From here on the service may count the request, even if it is stopped
        // before the first byte of a reply.
        let mut pending = PendingUsage(Some(tx));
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
                if e.is_connect() || e.is_builder() {
                    pending.0 = None;
                }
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
            pending.0 = None;
            let request_id = response
                .headers()
                .get("x-request-id")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let after = retry_after(response.headers().get("retry-after"));
            let mut bytes = Vec::new();
            while let Ok(Some(chunk)) = response.chunk().await {
                if bytes.len() + chunk.len() > 32768 {
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            let payload: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            let refusal = Refusal::read(&payload, request_id);
            let error = remote_error(status, &refusal);
            let reason = match status.as_u16() {
                429 if !refusal.out_of_credit() => "请求受限",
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
        let mut reply = Completion {
            usage: Usage {
                requests: 1,
                unreported: 1,
                ..Default::default()
            },
            ..Default::default()
        };
        let received = async {
            let mut heard = (0, tokio::time::Instant::now());
            while let Some(chunk) =
                tokio::time::timeout_at(heard.1 + self.silence, response.chunk())
                    .await
                    .map_err(|_| anyhow!("服务长时间没有返回新内容，已停止等待。"))?
                    .map_err(network_error)?
            {
                reply.feed(&chunk, tx)?;
                if reply.done {
                    break;
                }
                if reply.events != heard.0 {
                    heard = (reply.events, tokio::time::Instant::now());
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
        anyhow!("无法连接新加坡套餐服务，请检查网络、系统代理或证书。")
    } else {
        anyhow!("连接已中断，未自动重发。")
    }
}
/// The service's own account of why it refused a request.
#[derive(Default)]
struct Refusal {
    code: String,
    detail: String,
    request_id: Option<String>,
}
impl Refusal {
    fn read(payload: &Value, request_id: Option<String>) -> Self {
        let error = &payload["error"];
        let first = |items: [&Value; 3]| {
            items
                .into_iter()
                .find_map(|v| v.as_str().filter(|s| !s.trim().is_empty()))
                .unwrap_or("")
                .to_owned()
        };
        Self {
            code: first([&error["code"], &payload["code"], &error["type"]]),
            detail: first([&error["message"], &payload["message"], &Value::Null]),
            request_id: request_id.or_else(|| {
                let id = first([&payload["request_id"], &error["request_id"], &Value::Null]);
                (!id.is_empty()).then_some(id)
            }),
        }
    }
    fn says(&self, words: &str) -> bool {
        self.detail.to_ascii_lowercase().contains(words)
    }
    fn out_of_credit(&self) -> bool {
        matches!(self.code.as_str(), "insufficient_quota" | "quota_exceeded")
            || self.says("token-plan quota")
    }
    fn about(&self, name: &str) -> bool {
        // Codes appear as Throttling.RateQuota and as limit_requests.
        let plain = |s: &str| s.replace(['_', '.'], "").to_ascii_lowercase();
        plain(&self.code).contains(&plain(name))
    }
}

// Messages are matched as well as codes: the same code stands for several
// causes, and an error can arrive inside a stream that began with HTTP 200.
// https://docs.qwencloud.com/api-reference/preparation/error-messages
fn remote_error(status: StatusCode, why: &Refusal) -> anyhow::Error {
    let msg = match status.as_u16() {
        401 => "密钥无效、已过期或订阅已到期，请检查新加坡区域的 Token Plan 专属密钥。",
        _ if why.about("invalid_api_key") => {
            "密钥无效、已过期或订阅已到期，请检查新加坡区域的 Token Plan 专属密钥。"
        }
        _ if why.says("input length") || why.code == "context_length_exceeded" => {
            "上下文过长，请减少携带的上文，或新建对话并引用需要的消息。"
        }
        _ if why.says("repetitive tool calls") => {
            "模型反复发出相同的操作，服务已停止本轮。请换一种说法，或指出需要查看的文件。"
        }
        _ if why.about("data_inspection_failed") => {
            "内容没有通过服务端的安全检查，请调整后再发送。"
        }
        _ if why.about("arrearage") => "账户有未结清的费用，请到官方控制台处理。",
        // The service uses this wording for the plan and for the token rate.
        _ if why.about("allocation_quota") || why.says("allocated quota exceeded") => {
            "已达到额度或速率上限。稍后再试，若仍受限，请到官方用量页核对剩余额度。"
        }
        _ if why.out_of_credit() => "套餐额度已用尽。请到官方用量页核对剩余额度与重置时间。",
        _ if why.about("concurrency") => {
            "同时进行的请求过多。请等待其他窗口或工具中的任务结束后再试。"
        }
        _ if why.about("service_overloaded") || why.about("resource_exhausted") => {
            "QwenCloud 当前繁忙，请稍后再试。"
        }
        403 => "当前套餐或密钥没有该模型的权限，请检查订阅或切换到 Auto。",
        404 => "套餐暂不支持此模型，请切换到 Auto。",
        413 => "上下文过长，请减少携带的上文，或新建对话并引用需要的消息。",
        300..=399 => "服务要求跳转。为了保护密钥，已停止请求。",
        429 => "请求过于频繁，稍后再试。若仍受限，请查看官方用量页。",
        _ if why.about("throttling") || why.code.starts_with("limit_") => {
            "请求过于频繁，稍后再试。若仍受限，请查看官方用量页。"
        }
        500..=599 => "QwenCloud 暂时不可用，请稍后重试。",
        400 | 422 => "服务未接受请求。请尝试切换模型、保持默认思考设置或缩短上下文。",
        _ if why.about("internal_error") => "QwenCloud 暂时不可用，请稍后重试。",
        _ => "套餐服务返回错误，请核对密钥、额度和模型权限。",
    };
    let mut text = if status.is_success() {
        msg.to_owned()
    } else {
        format!("HTTP {} · {msg}", status.as_u16())
    };
    // A rejected key may be repeated in the message, so leave that one out.
    let detail = why.detail.split_whitespace().collect::<Vec<_>>().join(" ");
    if !detail.is_empty() && status != StatusCode::UNAUTHORIZED {
        text.push_str(&format!(
            "（服务说明：{}）",
            redact(&crate::model::short(&detail, 240))
        ));
    }
    if let Some(id) = why
        .request_id
        .as_deref()
        .filter(|id| id.len() <= 80 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    {
        text.push_str(&format!("（请求编号 {id}）"));
    }
    anyhow!(text)
}

pub fn request_body(prefs: &Preferences, messages: &[Value], tools: &[Value]) -> Value {
    let mut body = json!({"model":prefs.model, "messages":messages, "stream":true,
        "stream_options":{"include_usage":true},
        "max_tokens":prefs.thinking.output_limit(&prefs.model, prefs.max_output)});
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
    fn parallel_calls_without_an_index_are_kept_apart() -> Result<()> {
        let (tx, _) = std::sync::mpsc::channel();
        let mut c = Completion::default();
        let call = |id: &str, args: &str| json!({"id":id,"function":{"name":if id.is_empty() {""} else {"read_file"},"arguments":args}});
        for parts in [
            json!([call("one", "{\"pa"), call("two", "{}")]),
            json!([call("three", "{\"a")]),
            json!([call("", "\":1}")]),
        ] {
            let p = json!({"choices":[{"delta":{"tool_calls":parts}}]});
            c.feed(format!("data: {p}\n\n").as_bytes(), &tx)?;
        }
        let seen: Vec<_> = c.calls.values().map(|v| (&*v.id, &*v.arguments)).collect();
        assert_eq!(
            seen,
            [("one", "{\"pa"), ("two", "{}"), ("three", "{\"a\":1}")]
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
    fn refused(status: u16, code: &str, message: &str) -> String {
        let payload = json!({"error":{"code":code,"message":message},"request_id":"a1-b2"});
        remote_error(
            StatusCode::from_u16(status).unwrap(),
            &Refusal::read(&payload, None),
        )
        .to_string()
    }
    #[test]
    fn rejected_requests_carry_a_short_redacted_explanation() {
        let message = format!("bad field\n sk-sp-synthetic-key {}", "x".repeat(900));
        let payload =
            json!({"error":{"code":null,"type":"invalid_request_error","message":message}});
        assert_eq!(Refusal::read(&payload, None).code, "invalid_request_error");
        let text = refused(400, "", &message);
        assert!(text.contains("bad field") && !text.contains("synthetic"));
        assert!(text.contains("请求编号 a1-b2") && text.chars().count() < 400);
        assert!(!refused(401, "", &message).contains("bad field"));
    }
    #[test]
    fn causes_are_told_apart_by_code_and_message() {
        for (status, code, message, expected) in [
            (
                400,
                "InvalidParameter",
                "Range of input length should be [1, 1000000]",
                "上下文过长",
            ),
            (
                400,
                "InternalError.Algo.InvalidParameter",
                "Repetitive tool calls detected",
                "相同的操作",
            ),
            (
                400,
                "DataInspectionFailed",
                "Input data may contain inappropriate content",
                "安全检查",
            ),
            (400, "data_inspection_failed", "", "安全检查"),
            (200, "limit_requests", "", "过于频繁"),
            (200, "Throttling.RateQuota", "", "过于频繁"),
            (429, "Throttling.Concurrency", "", "同时进行"),
            (
                429,
                "Throttling.AllocationQuota",
                "Allocated quota exceeded",
                "额度或速率",
            ),
            (429, "insufficient_quota", "", "已用尽"),
            (
                429,
                "Throttling",
                "Your token-plan quota has been exhausted.",
                "已用尽",
            ),
            (429, "rate_limit_exceeded", "", "频繁"),
            (200, "InternalError.Algo", "", "暂时不可用"),
            (503, "ServiceUnavailable", "", "暂时不可用"),
            (200, "InvalidApiKey", "", "密钥无效"),
        ] {
            let text = refused(status, code, message);
            assert!(text.contains(expected), "{status} {code}: {text}");
        }
    }
    #[test]
    fn malformed_arguments_are_not_sent_back() {
        let call = |s: &str| Call {
            arguments: s.into(),
            ..Default::default()
        };
        assert_eq!((call(" ").input(), call("").replay()), ("{}", "{}"));
        assert_eq!(call(r#"{"path": "a"#).replay(), "{}");
        assert_eq!(call("[1]").replay(), "{}");
        assert_eq!(call(r#"{"path":"a"}"#).replay(), r#"{"path":"a"}"#);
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
}
