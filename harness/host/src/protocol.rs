//! The panel and the chat tools intentionally have disjoint capabilities.
//! No HTTP request can supply an executable path, directory, RPC id or tool.
use serde_json::{Value, json};
use std::net::IpAddr;

pub const RPC_PATH: &str = "/plugins/dsh-light-qwen-cloud/rpc";
pub const BODY_LIMIT: usize = 128 * 1024;
pub const TOOL_SPECS: &[(&str, &str)] = &[
    (
        "qwen_open",
        "打开本机 Light QwenCloud 侧栏。不会自动发送任务。",
    ),
    (
        "qwen_status",
        "查看当前 QwenCloud 会话的模型、工作区与运行状态。",
    ),
    (
        "qwen_draft",
        "在侧栏起草交给 QwenCloud 的任务。仅当用户确认并发送后才会调用套餐。请勿包含密钥。",
    ),
    (
        "qwen_read",
        "用户已在面板允许共享时，读取与本次主聊天绑定的 QwenCloud 对话。",
    ),
    (
        "qwen_interrupt",
        "中断本会话在本机 Light QwenCloud 侧栏运行的任务。",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Failure(pub u16, pub &'static str);
pub type Check<T> = Result<T, Failure>;
pub const INVALID: Failure = Failure(400, "请求格式无效。");
pub const BLOCKED: Failure = Failure(403, "仅限本机的 Harness 所有者页面调用。");
pub const TOO_BIG: Failure = Failure(413, "请求超过 128 KiB。");
pub const UNAVAILABLE: Failure = Failure(503, "本机 QwenCloud 组件未就绪，请检查插件安装。");
pub const PROJECT: Failure = Failure(409, "无法识别当前项目，请先在主聊天中选择项目。");

impl Failure {
    pub fn json(self) -> Value {
        json!({"ok":false,"error":self.1})
    }
}

pub struct RequestInfo<'a> {
    pub owner: bool,
    pub desktop_host: bool,
    pub remote: &'a str,
    pub method: &'a str,
    pub host: &'a str,
    pub origin: &'a str,
    pub server_origin: &'a str,
    pub site: &'a str,
    pub marker: &'a str,
    pub content_type: &'a str,
    pub length: &'a str,
}

fn loopback(remote: &str) -> bool {
    remote
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

fn origin_parts(origin: &str) -> Option<(&str, u16)> {
    let (scheme, authority) = origin.split_once("://")?;
    let default = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let (name, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (ipv6, suffix) = rest.split_once(']')?;
        (
            ipv6,
            if suffix.is_empty() {
                default
            } else {
                suffix.strip_prefix(':')?.parse().ok()?
            },
        )
    } else if let Some((name, port)) = authority.split_once(':') {
        (name, port.parse().ok()?)
    } else {
        (authority, default)
    };
    if !name.eq_ignore_ascii_case("localhost") && !loopback(name) {
        return None;
    }
    Some((scheme, port))
}
pub fn guard(info: &RequestInfo<'_>) -> Check<()> {
    if !info.owner || !loopback(info.remote) {
        return Err(BLOCKED);
    }
    if info.method != "POST" {
        return Err(Failure(405, "仅支持 POST。"));
    }
    let server = info.server_origin.trim_end_matches('/');
    let expected = origin_parts(server).ok_or(BLOCKED)?;
    // Web clients must provide a matching browser Origin and Host. Desktop
    // validates dsh-app://app in Electron, then forwards the request without
    // Origin or Sec-Fetch-Site. Accept that shape only in the IPC-backed
    // Electron Host on its exact loopback authority, never in the Web Host.
    let source_ok = match info.marker {
        "1" => {
            matches!(info.site, "" | "same-origin")
                && origin_parts(info.origin) == Some(expected)
                && info.origin.split_once("://").map(|(_, s)| s) == Some(info.host)
        }
        "desktop-v1" => {
            info.desktop_host
                && info.origin.is_empty()
                && info.site.is_empty()
                && server.split_once("://").map(|(_, s)| s) == Some(info.host)
        }
        _ => false,
    };
    if !source_ok {
        return Err(BLOCKED);
    }
    if !info
        .content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json")
    {
        return Err(Failure(415, "需要 JSON 请求。"));
    }
    if !info.length.is_empty() && info.length.parse::<usize>().map_err(|_| INVALID)? > BODY_LIMIT {
        return Err(TOO_BIG);
    }
    Ok(())
}

fn valid_string(value: &Value, max: usize) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.len() <= max && !s.contains('\0'))
}
pub fn body(raw: &[u8]) -> Check<Value> {
    if raw.len() > BODY_LIMIT {
        return Err(TOO_BIG);
    }
    let value: Value = serde_json::from_slice(raw).map_err(|_| INVALID)?;
    let map = value.as_object().ok_or(INVALID)?;
    let action = value["action"].as_str().ok_or(INVALID)?;
    let fields: &[&str] = match action {
        "state" => &["ifVersion"],
        "new" | "interrupt" => &[],
        "workspace" => &["sessionId"],
        "key" => &["value"],
        "configure" => &["model", "mode", "thinking", "share"],
        "resume" => &["conversationId"],
        "send" => &["text", "expectedMode", "expectedScope", "expectedVersion"],
        "scope" => &["scope"],
        "favorite" => &["model"],
        "fork" => &["index", "expectedVersion"],
        "pin" => &["conversationId"],
        "rename" => &["conversationId", "title"],
        "enable_yolo" => &["confirmed"],
        "undo_edit" => &["editId", "confirmed"],
        "decide" => &["approvalId", "allow", "answer"],
        "clear_draft" => &["draftId"],
        _ => return Err(INVALID),
    };
    let guarded = !matches!(action, "workspace" | "state");
    if guarded
        && (!valid_string(&value["expectedSessionId"], 512)
            || !valid_string(&value["expectedConversationId"], 64)
            || value["expectedConversationId"] == "")
    {
        return Err(INVALID);
    }
    if map.keys().any(|k| {
        k != "action"
            && !fields.contains(&k.as_str())
            && !(guarded && matches!(k.as_str(), "expectedConversationId" | "expectedSessionId"))
    }) {
        return Err(INVALID);
    }
    for &field in fields {
        let Some(data) = map.get(field) else {
            if action == "configure"
                || (action == "send" && field == "expectedVersion")
                || matches!(
                    field,
                    "answer" | "expectedMode" | "expectedScope" | "ifVersion"
                )
            {
                continue;
            }
            return Err(INVALID);
        };
        let valid = match field {
            "ifVersion" | "expectedVersion" => valid_string(data, 64),
            "index" => data.as_u64().is_some_and(|n| n <= u32::MAX.into()),
            "allow" | "share" => data.is_boolean(),
            "confirmed" => data == true,
            "text" => valid_string(data, BODY_LIMIT),
            "answer" => valid_string(data, 8192),
            "value" => valid_string(data, 4096),
            _ => valid_string(data, 512),
        };
        if !valid {
            return Err(INVALID);
        }
    }
    if action == "configure" && !fields.iter().any(|key| map.contains_key(*key)) {
        return Err(INVALID);
    }
    Ok(value)
}

pub fn tool_request(name: &str, session: &str, text: &str) -> Check<Value> {
    if !TOOL_SPECS.iter().any(|(id, _)| *id == name)
        || session.is_empty()
        || session.len() > 512
        || session.chars().any(char::is_control)
        || text.len() > 32_000
        || text.contains('\0')
        || (name == "qwen_draft" && text.trim().is_empty())
        || (name != "qwen_draft" && !text.is_empty())
    {
        return Err(INVALID);
    }
    Ok(json!({"action":"tool","name":name,"sessionId":session,"text":text}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn local() -> RequestInfo<'static> {
        RequestInfo {
            owner: true,
            desktop_host: false,
            remote: "::ffff:127.0.0.1",
            method: "POST",
            host: "localhost:51600",
            origin: "http://localhost:51600",
            server_origin: "http://127.0.0.1:51600",
            site: "same-origin",
            marker: "1",
            content_type: "application/json; charset=utf-8",
            length: "20",
        }
    }
    #[test]
    fn authenticated_desktop_relay_is_distinct_from_the_web_origin() {
        let desktop = || RequestInfo {
            desktop_host: true,
            marker: "desktop-v1",
            host: "127.0.0.1:51600",
            remote: "127.0.0.1",
            origin: "",
            site: "",
            ..local()
        };
        guard(&desktop()).unwrap();
        for bad in [
            RequestInfo {
                desktop_host: false,
                ..desktop()
            },
            RequestInfo {
                owner: false,
                ..desktop()
            },
            RequestInfo {
                remote: "192.0.2.5",
                ..desktop()
            },
            RequestInfo {
                marker: "1",
                ..desktop()
            },
            RequestInfo {
                marker: "",
                ..desktop()
            },
            RequestInfo {
                origin: "null",
                ..desktop()
            },
            RequestInfo {
                origin: "https://elsewhere.invalid",
                ..desktop()
            },
            RequestInfo {
                site: "cross-site",
                ..desktop()
            },
            RequestInfo {
                host: "127.0.0.1:51601",
                ..desktop()
            },
            RequestInfo {
                host: "localhost:51600",
                ..desktop()
            },
            RequestInfo {
                server_origin: "http://192.0.2.5:51600",
                ..desktop()
            },
        ] {
            assert_eq!(guard(&bad), Err(BLOCKED));
        }
        assert_eq!(
            guard(&RequestInfo {
                method: "GET",
                ..desktop()
            })
            .unwrap_err()
            .0,
            405
        );
        assert_eq!(
            guard(&RequestInfo {
                content_type: "text/plain",
                ..desktop()
            })
            .unwrap_err()
            .0,
            415
        );
        assert_eq!(
            guard(&RequestInfo {
                length: "131073",
                ..desktop()
            }),
            Err(TOO_BIG)
        );
    }
    #[test]
    fn owner_localhost_guard() {
        guard(&local()).unwrap();
        for bad in [
            RequestInfo {
                owner: false,
                ..local()
            },
            RequestInfo {
                remote: "192.0.2.7",
                ..local()
            },
            RequestInfo {
                origin: "",
                ..local()
            },
            RequestInfo {
                origin: "http://127.0.0.1:51600",
                ..local()
            },
            RequestInfo {
                server_origin: "https://127.0.0.1:51600",
                ..local()
            },
            RequestInfo {
                server_origin: "http://127.0.0.1:51601",
                ..local()
            },
            RequestInfo {
                site: "cross-site",
                ..local()
            },
            RequestInfo {
                marker: "",
                ..local()
            },
            RequestInfo {
                host: "elsewhere.invalid:51600",
                origin: "http://elsewhere.invalid:51600",
                ..local()
            },
        ] {
            assert_eq!(guard(&bad), Err(BLOCKED))
        }
        guard(&RequestInfo {
            remote: "::1",
            host: "[::1]:51600",
            origin: "http://[::1]:51600",
            ..local()
        })
        .unwrap();
        assert_eq!(
            guard(&RequestInfo {
                method: "GET",
                ..local()
            })
            .unwrap_err()
            .0,
            405
        );
        assert_eq!(
            guard(&RequestInfo {
                content_type: "text/plain",
                ..local()
            })
            .unwrap_err()
            .0,
            415
        );
        assert_eq!(
            guard(&RequestInfo {
                length: "131073",
                ..local()
            }),
            Err(TOO_BIG)
        );
    }
    #[test]
    fn panel_cannot_invoke_chat_tools_or_supply_paths() {
        for value in [
            json!({"action":"tool","name":"qwen_read"}),
            json!({"action":"workspace","sessionId":"abc","path":"C:/dir"}),
            json!({"action":"state","id":1}),
            json!({"action":"key","value":42}),
            json!({"action":"send","text":{"command":"x"}}),
            json!({"action":"configure","endpoint":"anything"}),
            json!({"action":"state","ifVersion":"x".repeat(65)}),
            json!({"action":"state","scope":"Current"}),
            json!({"action":"decide","approvalId":"a","allow":"true"}),
        ] {
            assert_eq!(body(value.to_string().as_bytes()), Err(INVALID))
        }
        assert_eq!(body(&vec![0; BODY_LIMIT + 1]), Err(TOO_BIG));
    }
    #[test]
    fn key_frames_match_the_shared_input_limit() {
        let frame = |n| {
            json!({"action":"key","value":"x".repeat(n),
            "expectedConversationId":"demo", "expectedSessionId":"work"})
            .to_string()
        };
        assert!(body(frame(4096).as_bytes()).is_ok());
        assert_eq!(body(frame(4097).as_bytes()), Err(INVALID));
    }
    #[test]
    fn valid_panel_and_tool_actions() {
        for mut item in [
            json!({"action":"state"}),
            json!({"action":"workspace","sessionId":"A"}),
            json!({"action":"key","value":""}),
            json!({"action":"configure","model":"auto","share":false}),
            json!({"action":"favorite","model":"qwen4-max"}),
            json!({"action":"scope","scope":"Recent4"}),
            json!({"action":"fork","index":12,"expectedVersion":"instance-5"}),
            json!({"action":"pin","conversationId":"abc"}),
            json!({"action":"rename","conversationId":"abc","title":"new"}),
            json!({"action":"new"}),
            json!({"action":"resume","conversationId":"id"}),
            json!({"action":"send","text":"你好"}),
            json!({"action":"send","text":"检查","expectedMode":"Yolo"}),
            json!({"action":"enable_yolo","confirmed":true}),
            json!({"action":"undo_edit","editId":"demo","confirmed":true}),
            json!({"action":"interrupt"}),
            json!({"action":"decide","approvalId":"a","allow":false}),
            json!({"action":"clear_draft","draftId":"b"}),
        ] {
            if !matches!(item["action"].as_str(), Some("workspace" | "state")) {
                assert_eq!(body(item.to_string().as_bytes()), Err(INVALID));
                item["expectedSessionId"] = json!("");
                assert_eq!(body(item.to_string().as_bytes()), Err(INVALID));
                item["expectedConversationId"] = json!("current");
            }
            assert_eq!(body(item.to_string().as_bytes()).unwrap(), item)
        }
        for &(name, _) in TOOL_SPECS {
            let value =
                tool_request(name, "s", if name == "qwen_draft" { "测试" } else { "" }).unwrap();
            assert_eq!(value["action"], "tool");
        }
        assert!(tool_request("send", "s", "x").is_err());
        assert!(tool_request("qwen_read", "s", "something").is_err());
        assert!(tool_request("qwen_draft", "s", &"x".repeat(32_001)).is_err());
        assert!(tool_request("qwen_draft", "s", "  ").is_err());
        assert!(tool_request("qwen_read", "", "").is_err());
    }
    #[test]
    fn guard_fields_do_not_admit_unexpected_payloads() {
        for mut v in [
            json!({"action":"configure"}),
            json!({"action":"send","text":123}),
            json!({"action":"enable_yolo"}),
            json!({"action":"enable_yolo","confirmed":false}),
            json!({"action":"undo_edit","editId":"demo","confirmed":false}),
            json!({"action":"undo_edit","editId":"demo","confirmed":true,"path":"file.txt"}),
            json!({"action":"fork","index":-1,"expectedVersion":"test"}),
            json!({"action":"fork","index":0}),
            json!({"action":"scope","scope":"All","text":"unexpected"}),
            json!({"action":"configure","path":"unexpected","mode":"Read"}),
            json!({"action":"key","value":"x","id":2}),
            json!({"action":"decide","approvalId":"A","allow":"false"}),
            json!({"action":"workspace","sessionId":"A"}),
            json!({"action":"state"}),
        ] {
            v["expectedConversationId"] = json!("current");
            v["expectedSessionId"] = json!("owner");
            assert_eq!(body(v.to_string().as_bytes()), Err(INVALID));
        }
    }
}
