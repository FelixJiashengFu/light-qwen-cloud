//! The panel and the chat tools intentionally have disjoint capabilities.
//! No HTTP request can supply an executable path, directory, RPC id or tool.
//! File names are relative to the project that the host itself resolved.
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

/// The environment of the helper. Other provider credentials, plugin settings,
/// debug hooks and injected Node options are not inherited. Both spellings of
/// the proxy names are in use; the helper does not pass them on to commands.
pub const HELPER_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "USER",
    "USERNAME",
    "LANG",
    "LC_ALL",
    "TEMP",
    "TMP",
    "TMPDIR",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMDATA",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "all_proxy",
    "no_proxy",
    // Where Qwen Code keeps its sessions when the user has moved them.
    "QWEN_HOME",
    "QWENCLOUD_TOKEN_PLAN_API_KEY",
];

/// Largest draft the helper keeps, equal to its own message limit.
const DRAFT_LIMIT: usize = 64 * 1024;
/// Largest integer that survives a round trip through JavaScript.
const SAFE_INTEGER: u64 = (1 << 53) - 1;

fn valid_string(value: &Value, max: usize) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.len() <= max && !s.contains('\0'))
}
fn valid_count(value: &Value, least: u64, most: u64) -> bool {
    value.as_u64().is_some_and(|n| (least..=most).contains(&n))
}
/// A name inside the project. The helper resolves it again and also refuses
/// links and protected files.
fn valid_path(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        !s.is_empty()
            && s.len() <= 1024
            && !s.chars().any(char::is_control)
            && !s.starts_with(['/', '\\'])
            && s.as_bytes().get(1) != Some(&b':')
            && !s.split(['/', '\\']).any(|part| part == "..")
    })
}

/// Exact types and lengths. Ranges that depend on settings are left to the
/// helper, which explains them to the user.
fn valid_field(action: &str, field: &str, data: &Value) -> bool {
    match field {
        "ifVersion" | "expectedVersion" => valid_string(data, 64),
        "index" => valid_count(data, 0, u32::MAX.into()),
        "first" | "last" => valid_count(data, 1, u32::MAX.into()),
        "limit" => valid_count(data, 1, 500),
        "allow" | "share" | "save" | "staged" | "autoRetry" | "loadProjectInstructions" => {
            data.is_boolean()
        }
        "confirmed" => data == true,
        "maxRounds" | "maxOutput" | "tokenStop" | "commandTimeoutSecs" | "creditLimit" => {
            valid_count(data, 0, SAFE_INTEGER)
        }
        // Null clears the note about used Credits.
        "creditUsed" => data.is_null() || valid_count(data, 0, SAFE_INTEGER),
        "customInstructions" => valid_string(data, 8192),
        "path" => valid_path(data),
        "query" => valid_string(data, 256),
        "draft" => valid_string(data, DRAFT_LIMIT),
        "id" => valid_string(data, 64) && data != "",
        "name" => valid_string(data, 160) && data != "",
        "text" if action == "template_save" => valid_string(data, 8192) && data != "",
        "text" if action == "save_draft" => valid_string(data, DRAFT_LIMIT),
        "text" => valid_string(data, BODY_LIMIT),
        "answer" => valid_string(data, 8192),
        "value" => valid_string(data, 4096),
        _ => valid_string(data, 512),
    }
}

pub fn body(raw: &[u8]) -> Check<Value> {
    if raw.len() > BODY_LIMIT {
        return Err(TOO_BIG);
    }
    let value: Value = serde_json::from_slice(raw).map_err(|_| INVALID)?;
    let map = value.as_object().ok_or(INVALID)?;
    let action = value["action"].as_str().ok_or(INVALID)?;
    // Required fields, then fields that may be left out. Anything else is an
    // error, including `browse_dirs`: the project always comes from the host.
    let (required, optional): (&[&str], &[&str]) = match action {
        "state" => (&[], &["ifVersion"]),
        "new" | "interrupt" | "detach_project" | "import_list" | "acknowledge_usage" => (&[], &[]),
        "workspace" => (&["sessionId"], &[]),
        "key" => (&["value"], &["save"]),
        "configure" => (
            &[],
            &[
                "model",
                "mode",
                "thinking",
                "share",
                "maxRounds",
                "maxOutput",
                "tokenStop",
                "commandTimeoutSecs",
                "autoRetry",
                "loadProjectInstructions",
                "customInstructions",
                "creditUsed",
                "creditLimit",
            ],
        ),
        "resume" | "pin" | "delete" => (&["conversationId"], &[]),
        "export_markdown" => (&[], &["conversationId"]),
        "rename" => (&["conversationId", "title"], &[]),
        "send" => (
            &["text"],
            &["expectedMode", "expectedScope", "expectedVersion"],
        ),
        // A retry carries no text to compare, so it always names the state
        // that was on screen when the button was pressed.
        "retry" => (&["expectedMode", "expectedScope", "expectedVersion"], &[]),
        "scope" => (&["scope"], &[]),
        "favorite" => (&["model"], &[]),
        "fork" => (&["index", "expectedVersion"], &[]),
        "enable_yolo" => (&["confirmed"], &[]),
        "undo_edit" => (&["editId", "confirmed"], &[]),
        "decide" => (&["approvalId", "allow"], &["answer"]),
        "clear_draft" => (&["draftId"], &[]),
        "import_run" => (&["index"], &[]),
        "browse_files" => (&[], &["query", "limit"]),
        "file_preview" => (&["path"], &["first", "last"]),
        "file_excerpt" => (&["path"], &["first", "last", "draft"]),
        "git_status" => (&[], &["path", "staged"]),
        "save_draft" => (&["text"], &[]),
        "template_save" => (&["name", "text"], &["id"]),
        "template_delete" => (&["id"], &[]),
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
    for (key, data) in map {
        let key = key.as_str();
        let known = key == "action"
            || guarded && matches!(key, "expectedConversationId" | "expectedSessionId")
            || (required.contains(&key) || optional.contains(&key))
                && valid_field(action, key, data);
        if !known {
            return Err(INVALID);
        }
    }
    if required.iter().any(|key| !map.contains_key(*key))
        || action == "configure" && !optional.iter().any(|key| map.contains_key(*key))
    {
        return Err(INVALID);
    }
    Ok(value)
}

/// Saving a key needs protected storage. Only the helper knows whether this
/// system has it, so the host asks instead of trusting the page.
pub fn wants_saved_key(request: &Value) -> bool {
    request["action"] == "key" && request["save"] == true
}
pub fn may_save_key(state: &Value) -> Check<()> {
    if state["ok"] == true && state["snapshot"]["canPersistKey"] == true {
        Ok(())
    } else {
        Err(Failure(409, "当前系统不支持保存密钥，请改为仅本次使用。"))
    }
}

/// One line for the helper. `id` pairs it with its reply, so the id of a
/// template travels as `templateId` and the helper puts it back.
pub fn frame(mut request: Value, id: u32) -> String {
    if let Some(own) = request.get_mut("id").map(Value::take) {
        request["templateId"] = own;
    }
    request["id"] = json!(id);
    format!("{request}\n")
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
            json!({"action":"acknowledge_usage"}),
            json!({"action":"decide","approvalId":"a","allow":false}),
            json!({"action":"decide","approvalId":"a","allow":false,"answer":"请先改测试"}),
            json!({"action":"clear_draft","draftId":"b"}),
            json!({"action":"key","value":"","save":false}),
            json!({"action":"retry","expectedMode":"Review","expectedScope":"All","expectedVersion":"instance-5"}),
            json!({"action":"delete","conversationId":"abc"}),
            json!({"action":"export_markdown"}),
            json!({"action":"export_markdown","conversationId":"abc"}),
            json!({"action":"detach_project"}),
            json!({"action":"import_list"}),
            json!({"action":"import_run","index":0}),
            json!({"action":"browse_files"}),
            json!({"action":"browse_files","query":"*.rs","limit":200}),
            json!({"action":"file_preview","path":"src/能量.rs"}),
            json!({"action":"file_preview","path":"src\\main.rs","first":1,"last":120}),
            json!({"action":"file_excerpt","path":"a..b/main.rs","first":2,"last":2,"draft":""}),
            json!({"action":"git_status"}),
            json!({"action":"git_status","path":"src/main.rs","staged":true}),
            json!({"action":"save_draft","text":""}),
            json!({"action":"template_save","name":"审查","text":"请审查改动"}),
            json!({"action":"template_save","id":"t1","name":"审查","text":"请审查改动"}),
            json!({"action":"template_delete","id":"t1"}),
            json!({"action":"configure","maxRounds":12,"maxOutput":8192,"tokenStop":0}),
            json!({"action":"configure","commandTimeoutSecs":240,"autoRetry":false,
                "loadProjectInstructions":true,"customInstructions":""}),
            json!({"action":"configure","creditUsed":null,"creditLimit":200000}),
            json!({"action":"configure","creditUsed":1500}),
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
            json!({"action":"retry"}),
            json!({"action":"retry","expectedMode":"Review","expectedScope":"All"}),
            json!({"action":"retry","expectedMode":"Yolo","expectedScope":"All","expectedVersion":"a","text":"new"}),
            json!({"action":"delete"}),
            json!({"action":"delete","conversationId":7}),
            json!({"action":"export_markdown","path":"C:/out.md"}),
            json!({"action":"detach_project","path":"C:/dir"}),
            json!({"action":"import_list","path":"C:/dir"}),
            json!({"action":"import_run","index":"0"}),
            json!({"action":"browse_files","query":"x".repeat(257)}),
            json!({"action":"browse_files","limit":0}),
            json!({"action":"browse_files","limit":501}),
            json!({"action":"file_preview"}),
            json!({"action":"file_preview","path":"a.rs","first":0}),
            json!({"action":"file_preview","path":"a.rs","last":"9"}),
            json!({"action":"file_excerpt","path":"a.rs","draft":"x".repeat(DRAFT_LIMIT + 1)}),
            json!({"action":"git_status","staged":"true"}),
            json!({"action":"git_status","kind":"log"}),
            json!({"action":"browse_dirs"}),
            json!({"action":"browse_dirs","path":"C:/"}),
            json!({"action":"save_draft"}),
            json!({"action":"save_draft","text":"x".repeat(DRAFT_LIMIT + 1)}),
            json!({"action":"template_save","name":"","text":"x"}),
            json!({"action":"template_save","name":"x","text":""}),
            json!({"action":"template_save","name":"x","text":"y".repeat(8193)}),
            json!({"action":"template_save","name":"x","text":"y","id":4}),
            json!({"action":"template_delete"}),
            json!({"action":"template_delete","id":""}),
            json!({"action":"configure","maxRounds":"12"}),
            json!({"action":"configure","maxOutput":-1}),
            json!({"action":"configure","tokenStop":1.5}),
            json!({"action":"configure","tokenStop":SAFE_INTEGER + 1}),
            json!({"action":"configure","commandTimeoutSecs":null}),
            json!({"action":"configure","autoRetry":1}),
            json!({"action":"configure","loadProjectInstructions":"yes"}),
            json!({"action":"configure","customInstructions":"x".repeat(8193)}),
            json!({"action":"configure","creditUsed":"10"}),
            json!({"action":"configure","creditLimit":null}),
            json!({"action":"configure","templates":[]}),
            json!({"action":"key","value":"x","save":"true"}),
            json!({"action":"decide","approvalId":"a","allow":false,"answer":"x".repeat(8193)}),
        ] {
            v["expectedConversationId"] = json!("current");
            v["expectedSessionId"] = json!("owner");
            assert_eq!(body(v.to_string().as_bytes()), Err(INVALID));
        }
    }
    #[test]
    fn file_names_stay_inside_the_project() {
        for path in [
            "",
            "/etc/hosts",
            "\\\\server\\share",
            "C:\\Windows\\win.ini",
            "c:notes.txt",
            "../other/a.rs",
            "src/../../a.rs",
            "src\\..\\..\\a.rs",
            "a\nb",
            "a\0b",
        ] {
            for action in ["file_preview", "file_excerpt", "git_status"] {
                let v = json!({"action":action,"path":path,
                    "expectedConversationId":"a","expectedSessionId":"b"});
                assert_eq!(body(v.to_string().as_bytes()), Err(INVALID), "{path}");
            }
        }
    }
    #[test]
    fn a_key_is_saved_only_where_the_helper_offers_storage() {
        let save = json!({"action":"key","value":"x","save":true,
            "expectedConversationId":"a","expectedSessionId":"b"});
        assert!(wants_saved_key(&body(save.to_string().as_bytes()).unwrap()));
        for v in [
            json!({"action":"key","value":"x"}),
            json!({"action":"key","value":"x","save":false}),
            json!({"action":"template_save","save":true}),
        ] {
            assert!(!wants_saved_key(&v));
        }
        may_save_key(&json!({"ok":true,"snapshot":{"canPersistKey":true}})).unwrap();
        for v in [
            json!({"ok":true,"snapshot":{"canPersistKey":false}}),
            json!({"ok":true,"snapshot":{"canPersistKey":"true"}}),
            json!({"ok":true,"snapshot":{}}),
            json!({"ok":true,"unchanged":true}),
            json!({"ok":false,"snapshot":{"canPersistKey":true}}),
        ] {
            assert_eq!(may_save_key(&v).unwrap_err().0, 409);
        }
    }
    #[test]
    fn frames_keep_the_rpc_id_apart_from_template_ids() {
        let line = frame(json!({"action":"template_delete","id":"t1"}), 7);
        assert!(line.ends_with("}\n") && line.matches('\n').count() == 1);
        let sent: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            sent,
            json!({"action":"template_delete","templateId":"t1","id":7})
        );
        let plain: Value = serde_json::from_str(&frame(json!({"action":"state"}), 8)).unwrap();
        assert_eq!(plain, json!({"action":"state","id":8}));
    }
    #[test]
    fn the_helper_sees_the_proxy_but_no_other_settings() {
        for name in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "NO_PROXY"] {
            assert!(HELPER_ENV.contains(&name));
            assert!(HELPER_ENV.contains(&name.to_lowercase().as_str()));
        }
        // The import reads it, and would otherwise find nothing.
        assert!(HELPER_ENV.contains(&"QWEN_HOME"));
        let secrets = HELPER_ENV
            .iter()
            .filter(|n| {
                ["KEY", "TOKEN", "SECRET", "NODE"]
                    .iter()
                    .any(|s| n.contains(s))
            })
            .collect::<Vec<_>>();
        assert_eq!(secrets, [&"QWENCLOUD_TOKEN_PLAN_API_KEY"]);
    }
}
