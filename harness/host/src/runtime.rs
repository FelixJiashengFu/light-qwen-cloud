//! Host services are injected by Cordis. The route and all five tool
//! registrations belong to the same effect and share one local transport.
mod bridge;
mod interop;
use crate::protocol::*;
use bridge::Bridge;
use interop::*;
use js_sys::{Function, Promise, Reflect, Symbol, Uint8Array};
use serde_json::{Value, json};
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::future_to_promise;

#[wasm_bindgen]
pub fn apply(ctx: JsValue) -> JsResult<()> {
    let activate = Closure::<dyn Fn(JsValue) -> JsResult<()>>::own_aborting(move |ctx: JsValue| {
        let services = ctx.clone();
        let setup =
            Closure::<dyn Fn() -> JsResult<JsValue>>::own_aborting(move || mount(&services));
        call(
            &ctx,
            "effect",
            &[setup.into_js_value(), "Light QwenCloud 本机侧栏".into()],
        )?;
        Ok(())
    });
    call(
        &ctx,
        "inject",
        &[
            object(&json!(["webServer", "tools"]))?,
            activate.into_js_value(),
        ],
    )?;
    Ok(())
}

fn mount(ctx: &JsValue) -> JsResult<JsValue> {
    let bridge = Bridge::new();
    let mut removers = Vec::new();
    let dispose = |removers: &mut Vec<JsValue>| {
        for remover in removers.drain(..).rev() {
            if let Some(f) = remover.dyn_ref::<Function>() {
                let _ = f.call0(&JsValue::UNDEFINED);
            } else {
                let _ = call(&remover, "dispose", &[]);
            }
        }
    };
    let register = (|| -> JsResult<()> {
        let server = call(ctx, "get", &["webServer".into()])?;
        let tools = call(ctx, "get", &["tools".into()])?;
        let route = object(&json!({"kind":"exact","path":RPC_PATH,"auth":"required"}))?;
        let service = ctx.clone();
        let owner = bridge.clone();
        let handler = Closure::<dyn Fn(JsValue, JsValue, JsValue) -> Promise>::own_aborting(
            move |request: JsValue, response: JsValue, peer: JsValue| {
                let ctx = service.clone();
                let bridge = owner.clone();
                future_to_promise(async move {
                    let reply = panel(&ctx, &request, &peer, &bridge).await;
                    if reply.is_err() {
                        let _ = call(&request, "resume", &[]);
                    }
                    respond(&response, reply)?;
                    Ok(JsValue::UNDEFINED)
                })
            },
        );
        set(&route, "handler", &handler.into_js_value())?;
        removers.push(call(&server, "register", &[route])?);
        for &(name, description) in TOOL_SPECS {
            let tool = tool_definition(name, description, &bridge)?;
            removers.push(call(&tools, "register", &[tool])?);
        }
        Ok(())
    })();
    if let Err(error) = register {
        dispose(&mut removers);
        bridge.dispose();
        return Err(error);
    }
    Ok(Closure::<dyn FnMut()>::own_aborting(move || {
        dispose(&mut removers);
        bridge.dispose();
    })
    .into_js_value())
}

fn respond(res: &JsValue, reply: Check<Value>) -> JsResult<()> {
    if get(res, "destroyed").as_bool() == Some(true) {
        return Ok(());
    }
    let (status, value) = match reply {
        Ok(data) => (200, data),
        Err(f) => (f.0, f.json()),
    };
    let headers = object(&json!({"content-type":"application/json; charset=utf-8",
        "cache-control":"no-store","x-content-type-options":"nosniff","referrer-policy":"no-referrer"}))?;
    call(res, "writeHead", &[status.into(), headers])?;
    call(res, "end", &[value.to_string().into()])?;
    Ok(())
}

async fn panel(ctx: &JsValue, req: &JsValue, peer: &JsValue, bridge: &Rc<Bridge>) -> Check<Value> {
    let server = call(ctx, "get", &["webServer".into()]).map_err(|_| UNAVAILABLE)?;
    let origin = call(&server, "getOrigin", &[])
        .map_err(|_| BLOCKED)?
        .as_string()
        .ok_or(BLOCKED)?;
    let headers = get(req, "headers");
    // Electron runs the Desktop Host as a Node child with an IPC channel.
    // Do not infer the host environment from client-supplied headers.
    let desktop_host = PROCESS.with(|p| {
        !string(&get(p, "versions"), "electron").is_empty()
            && get(p, "connected").as_bool() == Some(true)
            && get(p, "send").is_function()
    });
    guard(&RequestInfo {
        desktop_host,
        owner: string(&get(peer, "principal"), "kind") == "owner"
            && get(&get(peer, "signal"), "aborted").as_bool() != Some(true),
        remote: &string(&get(req, "socket"), "remoteAddress"),
        method: &string(req, "method"),
        host: &string(&headers, "host"),
        origin: &string(&headers, "origin"),
        server_origin: &origin,
        site: &string(&headers, "sec-fetch-site"),
        marker: &string(&headers, "x-light-qwen"),
        content_type: &string(&headers, "content-type"),
        length: &string(&headers, "content-length"),
    })?;
    let mut value = read_body(req).await?;
    if value["action"] == "workspace" {
        let session = value["sessionId"].as_str().ok_or(INVALID)?;
        let path = directory(ctx, session).await?;
        value["path"] = json!(path);
    }
    if wants_saved_key(&value) {
        may_save_key(&bridge.send(json!({"action":"state"})).await?)?;
    }
    if get(&get(peer, "signal"), "aborted").as_bool() == Some(true) {
        return Err(BLOCKED);
    }
    bridge.send(value).await
}

async fn read_body(req: &JsValue) -> Check<Value> {
    // Iterate Node's byte chunks, including chunked requests without a size
    // header. Do not decode individual chunks: UTF-8 may cross boundaries.
    let start = Reflect::get(req, &Symbol::async_iterator())
        .map_err(|_| INVALID)?
        .dyn_into::<Function>()
        .map_err(|_| INVALID)?;
    let iter = start.call0(req).map_err(|_| INVALID)?;
    let mut bytes = Vec::new();
    loop {
        let item = settled(call(&iter, "next", &[]).map_err(|_| INVALID)?)
            .await
            .map_err(|_| INVALID)?;
        if get(&item, "done").as_bool() == Some(true) {
            break;
        }
        let chunk = get(&item, "value")
            .dyn_into::<Uint8Array>()
            .map_err(|_| INVALID)?;
        if bytes.len() + chunk.length() as usize > BODY_LIMIT {
            return Err(TOO_BIG);
        }
        bytes.extend_from_slice(&chunk.to_vec());
    }
    body(&bytes)
}

async fn directory(ctx: &JsValue, session: &str) -> Check<String> {
    let dirs = call(ctx, "get", &["workingDirectory".into()]).map_err(|_| PROJECT)?;
    if !session.is_empty() {
        let agents = call(ctx, "get", &["agents".into()]).map_err(|_| PROJECT)?;
        let agent = call(&agents, "get", &[session.into()]).map_err(|_| PROJECT)?;
        if !agent.is_null() && !agent.is_undefined() {
            let resolved = settled(call(&dirs, "ensure", &[agent]).map_err(|_| PROJECT)?)
                .await
                .map_err(|_| PROJECT)?;
            return resolved
                .as_string()
                .filter(|path| !path.is_empty())
                .ok_or(PROJECT);
        }
    }
    get(&dirs, "defaultDirectory")
        .as_string()
        .filter(|s| !s.is_empty())
        .ok_or(PROJECT)
}

fn tool_definition(
    name: &'static str,
    description: &str,
    bridge: &Rc<Bridge>,
) -> JsResult<JsValue> {
    let mut params = json!({"type":"object","additionalProperties":false,"properties":{}});
    if name == "qwen_draft" {
        params["properties"]["text"] =
            json!({"type":"string","description":"填写在侧栏中等待用户确认的编程任务。"});
        params["required"] = json!(["text"]);
    }
    let tool = object(
        &json!({"name":name,"description":description,"host":"independent",
        "parameters":params,"output":{"schema":{"type":"object","additionalProperties":false,
            "properties":{"text":{"type":"string"}},"required":["text"]}}}),
    )?;
    let render = Closure::<dyn Fn(JsValue, JsValue) -> JsValue>::own_aborting(
        |_: JsValue, value: JsValue| {
            let text = string(&value, "text")
                .chars()
                .take(24_000)
                .collect::<String>();
            object(&json!([{"type":"text","text":text}])).unwrap_or(JsValue::UNDEFINED)
        },
    );
    set(&get(&tool, "output"), "render", &render.into_js_value())?;
    let bridge = bridge.clone();
    let execute = Closure::<dyn Fn(JsValue, JsValue) -> Promise>::own_aborting(
        move |args: JsValue, exec: JsValue| {
            let bridge = bridge.clone();
            future_to_promise(async move {
                let signal = get(&exec, "signal");
                if get(&signal, "aborted").as_bool() == Some(true) {
                    return Err("操作已取消。".into());
                }
                let session = string(&get(&exec, "agent"), "id");
                let text = if name == "qwen_draft" {
                    string(&args, "text")
                } else {
                    String::new()
                };
                let req =
                    tool_request(name, &session, &text).map_err(|e| JsValue::from_str(e.1))?;
                let reply = bridge.send(req).await.map_err(|e| JsValue::from_str(e.1))?;
                if get(&signal, "aborted").as_bool() == Some(true) {
                    return Err("操作已取消。".into());
                }
                if reply["ok"] != true {
                    return Err(JsValue::from_str(
                        reply["error"].as_str().unwrap_or("本机会话不可用。"),
                    ));
                }
                let text = reply["text"]
                    .as_str()
                    .ok_or_else(|| JsValue::from_str("会话响应不完整。"))?;
                object(&json!({"text":text}))
            })
        },
    );
    set(&tool, "execute", &execute.into_js_value())?;
    Ok(tool)
}
