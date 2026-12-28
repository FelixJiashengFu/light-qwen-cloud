//! One local helper per plugin instance. All communication uses inherited
//! pipes. No shell, network listener, user-supplied binary, or RPC replay.
use super::interop::*;
use crate::protocol::{Check, Failure, UNAVAILABLE};
use futures_channel::oneshot;
use js_sys::{Array, Uint8Array};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};
use wasm_bindgen::prelude::*;

const MAX_FRAME: usize = 32 * 1024 * 1024;
const MAX_CONCURRENT: usize = 16;
const TIMEOUT: Failure = Failure(
    504,
    "本机组件响应超时。请先确认当前会话状态，操作未自动重发。",
);

struct Pipe {
    child: JsValue,
    stdin: JsValue,
}
pub struct Bridge {
    pipe: RefCell<Option<Pipe>>,
    disposed: Cell<bool>,
    generation: Cell<u32>,
    sequence: Cell<u32>,
    waiting: RefCell<BTreeMap<u32, oneshot::Sender<Check<Value>>>>,
}
impl Bridge {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            pipe: RefCell::new(None),
            disposed: Cell::new(false),
            generation: Cell::new(0),
            sequence: Cell::new(0),
            waiting: RefCell::new(BTreeMap::new()),
        })
    }
    pub fn dispose(&self) {
        self.disposed.set(true);
        self.reset(true);
    }
    fn reset(&self, shutdown: bool) {
        self.generation.set(self.generation.get().wrapping_add(1));
        let outstanding = std::mem::take(&mut *self.waiting.borrow_mut());
        for (_, sender) in outstanding {
            let _ = sender.send(Err(UNAVAILABLE));
        }
        let Some(pipe) = self.pipe.take() else { return };
        let _ = call(&pipe.stdin, "end", &[]);
        if shutdown {
            let child = pipe.child;
            // EOF asks the helper to stop its worker and release the record
            // lock. Force termination only if it did not honor EOF.
            let finish = Closure::<dyn Fn()>::own_aborting(move || {
                if get(&child, "exitCode").is_null() && get(&child, "signalCode").is_null() {
                    let _ = call(&child, "kill", &["SIGKILL".into()]);
                }
            });
            let timer = timeout(&finish.into_js_value(), 1500);
            let _ = call(&timer, "unref", &[]);
        }
    }
    fn connect(self: &Rc<Self>) -> JsResult<JsValue> {
        if let Some(pipe) = self.pipe.borrow().as_ref() {
            return Ok(pipe.stdin.clone());
        }
        let dir = MODULE_DIR
            .with(|v| v.as_string())
            .ok_or_else(|| JsValue::from_str("Missing module path"))?;
        let platform = PROCESS.with(|p| string(p, "platform"));
        let bin = join(
            &dir,
            if platform == "win32" {
                "qwen-panel.exe"
            } else {
                "qwen-panel"
            },
        );
        let options = object(
            &json!({"cwd":dir,"windowsHide":true,"shell":false,"stdio":["pipe","pipe","ignore"],"env":{}}),
        )?;
        let env = get(&options, "env");
        let source = PROCESS.with(|p| get(p, "env"));
        // Keep a small, explicit set. Other provider credentials, plugin
        // settings, debug hooks and injected Node options are not inherited.
        for name in [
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
            "QWENCLOUD_TOKEN_PLAN_API_KEY",
        ] {
            let v = get(&source, name);
            if v.is_string() {
                set(&env, name, &v)?;
            }
        }
        let child = spawn(&bin, &Array::new(), &options)?;
        let input = get(&child, "stdin");
        let output = get(&child, "stdout");
        let generation = self.generation.get();
        self.pipe.replace(Some(Pipe {
            child: child.clone(),
            stdin: input.clone(),
        }));
        let setup = (|| -> JsResult<()> {
            for (emitter, event) in [
                (&child, "error"),
                (&child, "close"),
                (&input, "error"),
                (&output, "error"),
            ] {
                let weak = Rc::downgrade(self);
                let stop = Closure::<dyn Fn()>::own_aborting(move || {
                    if let Some(bridge) = weak.upgrade()
                        && bridge.generation.get() == generation
                    {
                        bridge.reset(event != "close");
                    }
                });
                call(emitter, "on", &[event.into(), stop.into_js_value()])?;
            }
            let weak = Rc::downgrade(self);
            let mut pending = Vec::new();
            let reader = Closure::<dyn FnMut(JsValue)>::own_aborting(move |data: JsValue| {
                let Some(bridge) = weak.upgrade() else { return };
                if bridge.generation.get() != generation {
                    return;
                }
                let Ok(chunk) = data.dyn_into::<Uint8Array>() else {
                    bridge.reset(true);
                    return;
                };
                for fragment in chunk.to_vec().split_inclusive(|&c| c == b'\n') {
                    if pending.len() + fragment.len() > MAX_FRAME {
                        bridge.reset(true);
                        return;
                    }
                    pending.extend_from_slice(fragment);
                    if pending.last() == Some(&b'\n') {
                        if bridge.receive(&pending).is_err() {
                            bridge.reset(true);
                            return;
                        }
                        pending.clear();
                    }
                }
            });
            call(&output, "on", &["data".into(), reader.into_js_value()])?;
            Ok(())
        })();
        if setup.is_err() {
            self.reset(true);
        }
        setup?;
        Ok(input)
    }
    fn receive(&self, frame: &[u8]) -> Check<()> {
        let mut reply: Value = serde_json::from_slice(frame).map_err(|_| UNAVAILABLE)?;
        let map = reply.as_object_mut().ok_or(UNAVAILABLE)?;
        let id = map
            .remove("id")
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(UNAVAILABLE)?;
        if !reply["ok"].is_boolean() {
            return Err(UNAVAILABLE);
        }
        if let Some(sender) = self.waiting.borrow_mut().remove(&id) {
            let _ = sender.send(Ok(reply));
        }
        Ok(())
    }
    pub async fn send(self: &Rc<Self>, mut payload: Value) -> Check<Value> {
        if self.disposed.get() {
            return Err(UNAVAILABLE);
        }
        if self.waiting.borrow().len() >= MAX_CONCURRENT {
            return Err(Failure(429, "本地请求过多，请稍后再试。"));
        }
        let input = self.connect().map_err(|_| UNAVAILABLE)?;
        let id = self.sequence.get().wrapping_add(1);
        self.sequence.set(id);
        payload["id"] = json!(id);
        let (sender, receiver) = oneshot::channel();
        self.waiting.borrow_mut().insert(id, sender);
        let weak = Rc::downgrade(self);
        let fail = Closure::<dyn Fn()>::own_aborting(move || {
            if let Some(b) = weak.upgrade()
                && let Some(s) = b.waiting.borrow_mut().remove(&id)
            {
                let _ = s.send(Err(TIMEOUT));
            }
        });
        let timer = timeout(fail.as_ref(), 15_000);
        let written = call(&input, "write", &[format!("{payload}\n").into()]);
        if written.is_err() {
            self.reset(true)
        }
        let result = receiver.await.unwrap_or(Err(UNAVAILABLE));
        clear_timeout(&timer);
        result
    }
}
