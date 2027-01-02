//! Single-flight polling with a mutation barrier. GETs are deliberately
//! avoided so browser caches and speculative prefetch cannot obtain sessions.
//! Lookups, such as a file preview, run beside both: they change nothing, and
//! only the latest one is shown.
use crate::{
    binding,
    model::{Notice, Reply, Snapshot},
    view::{Kind, View},
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AbortController, Headers, RequestCache, RequestCredentials, RequestInit, RequestMode,
    RequestRedirect, Response,
};

const ROUTE: &str = "/plugins/dsh-light-qwen-cloud/rpc";
type Timer = (i32, Closure<dyn FnMut()>);

pub struct Runtime {
    pub ctx: JsValue,
    pub snapshot: RefCell<Option<Rc<Snapshot>>>,
    pub waiting: Cell<bool>,
    pub notice: RefCell<Notice>,
    /// Editor text by conversation. An empty entry is known to be empty.
    pub drafts: RefCell<std::collections::HashMap<String, String>>,
    looking: RefCell<Option<AbortController>>,
    look_seq: Cell<u64>,
    views: RefCell<Vec<Weak<View>>>,
    timer: RefCell<Option<Timer>>,
    inflight: RefCell<Option<AbortController>>,
    seq: Cell<u64>,
    closed: Cell<bool>,
    last_poll: Cell<f64>,
    opened: Cell<u64>,
}
impl Runtime {
    pub fn new(ctx: JsValue) -> Rc<Self> {
        Rc::new(Self {
            ctx,
            snapshot: RefCell::new(None),
            waiting: Cell::new(false),
            notice: RefCell::default(),
            drafts: RefCell::default(),
            looking: RefCell::default(),
            look_seq: Cell::new(0),
            views: RefCell::default(),
            timer: RefCell::default(),
            inflight: RefCell::default(),
            seq: Cell::new(0),
            closed: Cell::new(false),
            last_poll: Cell::new(0.),
            opened: Cell::new(0),
        })
    }
    pub fn start(self: &Rc<Self>) {
        if self.timer.borrow().is_some() {
            return;
        }
        let Some(win) = web_sys::window() else { return };
        let weak = Rc::downgrade(self);
        let pulse = Closure::<dyn FnMut()>::new(move || {
            if let Some(app) = weak.upgrade() {
                app.tick()
            }
        });
        if let Ok(id) = win.set_interval_with_callback_and_timeout_and_arguments_0(
            pulse.as_ref().unchecked_ref(),
            320,
        ) {
            *self.timer.borrow_mut() = Some((id, pulse));
        }
    }
    pub fn dispose(&self) {
        self.closed.set(true);
        if let Some((id, _timer)) = self.timer.borrow_mut().take()
            && let Some(win) = web_sys::window()
        {
            win.clear_interval_with_handle(id)
        }
        for slot in [&self.inflight, &self.looking] {
            if let Some(abort) = slot.borrow_mut().take() {
                abort.abort()
            }
        }
        self.views.borrow_mut().clear();
        self.drafts.borrow_mut().clear();
        self.snapshot.borrow_mut().take();
    }
    pub fn attach(self: &Rc<Self>, view: &Rc<View>) {
        self.views.borrow_mut().push(Rc::downgrade(view));
        self.last_poll.set(0.);
        self.paint();
        let app = Rc::clone(self);
        spawn_local(async move {
            app.tick();
        });
    }
    fn live(&self) -> Vec<Rc<View>> {
        let mut list = self.views.borrow_mut();
        list.retain(|v| v.strong_count() > 0);
        list.iter().filter_map(Weak::upgrade).collect()
    }
    pub fn tab(&self, sid: &str) -> Option<String> {
        self.live()
            .iter()
            .find(|v| v.kind == Kind::Panel && v.session == sid && v.visible())
            .map(|v| v.tab_id.clone())
    }
    pub fn paint(&self) {
        let current = self.snapshot.borrow().clone();
        let views = self.live();
        for v in &views {
            v.render(current.as_deref(), self)
        }
    }
    pub fn fail(&self, error: &str) {
        self.notice.borrow_mut().act(error);
        self.paint();
    }
    fn tick(self: &Rc<Self>) {
        if self.closed.get() {
            return;
        }
        let views = self.live();
        for v in &views {
            v.pulse(self)
        }
        if self.inflight.borrow().is_some() {
            return;
        }
        if views.is_empty() {
            return;
        }
        if web_sys::window()
            .and_then(|win| win.document())
            .is_some_and(|d| d.hidden())
        {
            return;
        }
        let snap = self.snapshot.borrow().clone();
        let panel = views.iter().find(|v| v.kind == Kind::Panel && v.visible());
        if let (Some(v), Some(s)) = (panel, snap.as_deref())
            && !s.busy
            && s.session_id.is_empty()
            && !v.session.is_empty()
            && !v.binding_attempted.replace(true)
        {
            self.act(v, json!({"action":"workspace","sessionId":v.session}));
            return;
        }
        let busy = snap.as_ref().is_some_and(|s| s.busy);
        let interval = self.notice.borrow().pause(panel.is_some(), busy);
        if js_sys::Date::now() - self.last_poll.get() >= interval {
            let mut request = json!({"action":"state"});
            if let Some(s) = snap.as_deref()
                && !s.version.is_empty()
                && s.open_seq <= self.opened.get()
                && !self.notice.borrow().offline()
            {
                request["ifVersion"] = json!(s.version);
            }
            self.request(None, request, None);
        }
    }
    pub fn act(self: &Rc<Self>, view: &Rc<View>, mut payload: Value) {
        let Some(current) = self.snapshot.borrow().clone() else {
            return;
        };
        if self.waiting.get() || payload["action"] != "workspace" && current.foreign(&view.session)
        {
            return;
        }
        current.bind(&mut payload);
        // The helper files a draft under its current conversation, so text
        // that is not stored yet has to arrive before the switch.
        let leaving = matches!(
            payload["action"].as_str(),
            Some("workspace" | "detach_project" | "new" | "resume" | "fork" | "import_run")
        );
        let draft = leaving.then(|| view.unsaved_draft(&current)).flatten();
        self.request(Some(Rc::downgrade(view)), payload, draft)
    }
    /// Read data that only this view shows.
    pub fn lookup(self: &Rc<Self>, view: &Rc<View>, mut payload: Value) {
        let Some(current) = self.snapshot.borrow().clone() else {
            return;
        };
        if self.closed.get() || current.foreign(&view.session) {
            return;
        }
        let Ok(controller) = AbortController::new() else {
            self.fail("浏览器不支持请求取消。");
            return;
        };
        current.bind(&mut payload);
        if let Some(prev) = self.looking.replace(Some(controller.clone())) {
            prev.abort();
        }
        let seq = self.look_seq.get().wrapping_add(1);
        self.look_seq.set(seq);
        self.fail("");
        let app = Rc::clone(self);
        let source = Rc::downgrade(view);
        let key = view.current();
        spawn_local(async move {
            let outcome = rpc(&payload, &controller).await;
            if app.closed.get() || seq != app.look_seq.get() {
                return;
            }
            app.looking.borrow_mut().take();
            // An answer for a conversation that has left the screen is moot.
            let Some(view) = source.upgrade().filter(|v| v.current() == key) else {
                return;
            };
            match outcome {
                Ok(reply) if reply.ok => {
                    view.found(&app, &payload, reply);
                    app.paint();
                }
                Ok(reply) => {
                    view.missed(&payload);
                    app.fail(&explain(&reply.error));
                }
                Err(_) => {
                    view.missed(&payload);
                    app.fail("未能读取，请重试。");
                }
            }
        });
    }
    pub fn looking(&self) -> bool {
        self.looking.borrow().is_some()
    }
    pub fn stop_looking(&self) {
        self.look_seq.set(self.look_seq.get().wrapping_add(1));
        if let Some(prev) = self.looking.borrow_mut().take() {
            prev.abort();
        }
    }
    /// Store a draft in passing. The text also stays in the editor, so a
    /// failure needs no message, only another attempt.
    pub fn store_draft(&self, draft: Value, view: Weak<View>) {
        if self.closed.get() {
            return;
        }
        let key = view.upgrade().map(|v| v.current());
        spawn_local(async move {
            let Ok(controller) = AbortController::new() else {
                return;
            };
            let stored = rpc(&draft, &controller).await.is_ok_and(|reply| reply.ok);
            if !stored
                && let Some(view) = view.upgrade()
                && Some(view.current()) == key
            {
                view.draft_missed();
            }
        });
    }
    fn request(self: &Rc<Self>, source: Option<Weak<View>>, body: Value, draft: Option<Value>) {
        if self.closed.get() || self.waiting.get() {
            return;
        }
        let Ok(controller) = AbortController::new() else {
            self.fail("浏览器不支持请求取消。");
            return;
        };
        let action = body["action"].as_str().unwrap_or("").to_owned();
        let mutation = source.is_some();
        if mutation {
            self.waiting.set(true);
            self.notice.borrow_mut().act("");
            self.stop_looking();
        }
        // A user action preempts a stale poll, never another user action.
        if let Some(prev) = self.inflight.replace(Some(controller.clone())) {
            prev.abort();
        }
        let seq = self.seq.get().wrapping_add(1);
        self.seq.set(seq);
        self.last_poll.set(js_sys::Date::now());
        if mutation {
            self.paint();
        }
        let app = Rc::clone(self);
        let sent_key = source
            .as_ref()
            .and_then(Weak::upgrade)
            .map(|view| view.current());
        // Only the request itself may hold the secret.
        let sent = if action == "key" {
            json!({"action":action})
        } else {
            body.clone()
        };
        spawn_local(async move {
            if let Some(draft) = draft {
                let _ = rpc(&draft, &controller).await;
            }
            let outcome = rpc(&body, &controller).await;
            drop(body);
            if app.closed.get() || seq != app.seq.get() {
                return;
            }
            app.inflight.borrow_mut().take();
            app.waiting.set(false);
            match outcome {
                Ok(Reply {
                    ok: true,
                    unchanged: true,
                    snapshot: None,
                    ..
                }) if !mutation => {
                    // No DOM work or message hashing on a quiet poll.
                    app.tick();
                    return;
                }
                Ok(Reply {
                    ok: true,
                    snapshot: Some(s),
                    editor_text,
                    ..
                }) => {
                    let old = app.snapshot.borrow().clone();
                    let stale = !mutation
                        && old.as_ref().is_some_and(|p| {
                            p.revision > s.revision && p.conversation_id == s.conversation_id
                        });
                    if !stale {
                        if mutation {
                            app.notice.borrow_mut().act("");
                        } else {
                            app.notice.borrow_mut().recover();
                        }
                        let destination = if s.open_session_id.is_empty() {
                            &s.session_id
                        } else {
                            &s.open_session_id
                        };
                        let open = s.open_seq > app.opened.get()
                            && s.open_seq != 0
                            && app.live().iter().any(|v| {
                                v.kind == Kind::Toggle
                                    && (destination.is_empty() || &v.session == destination)
                                    && v.visible()
                            });
                        if open || s.open_seq == 0 {
                            app.opened.set(s.open_seq)
                        }
                        let first = old.as_ref().is_none_or(|p| {
                            p.conversation_id != s.conversation_id
                                || p.version != s.version
                                || p.revision != s.revision
                                || p.session_id != s.session_id
                        });
                        if first || mutation {
                            if s.warning.as_ref().is_some_and(|m| !m.is_empty())
                                && s.warning != old.as_ref().and_then(|p| p.warning.clone())
                                && app.notice.borrow().text().is_empty()
                            {
                                app.notice
                                    .borrow_mut()
                                    .act(s.warning.clone().unwrap_or_default());
                            }
                            app.snapshot.replace(Some(Rc::new(s)));
                        }
                        if let Some(target) = source.and_then(|v| v.upgrade())
                            && (action != "send" || sent_key.as_ref() == Some(&target.current()))
                        {
                            target.accepted(&sent, editor_text);
                        }
                        if action == "send"
                            && let Some(k) = sent_key
                        {
                            let mut drafts = app.drafts.borrow_mut();
                            if let Some(text) = drafts.get_mut(&k)
                                && sent["text"] == text.as_str()
                            {
                                text.clear();
                            }
                        }
                        if open && binding::open(&app.ctx).is_err() {
                            app.fail("无法打开右侧栏，请确认侧栏插件已启用。")
                        }
                    }
                }
                Ok(reply) => {
                    let error = if action == "key" {
                        "未能应用密钥，请检查当前项目和插件版本，稍后重试。".into()
                    } else {
                        explain(&reply.error)
                    };
                    if mutation {
                        app.notice.borrow_mut().act(error);
                    } else {
                        app.notice.borrow_mut().lose(error);
                    }
                }
                Err(_) => {
                    let mut notice = app.notice.borrow_mut();
                    if mutation {
                        notice.act("操作未确认，请先核对会话状态。客户端不会自动重发。");
                    } else {
                        notice.lose("无法连接本机插件，正在重试。");
                    }
                }
            }
            app.paint();
            if !mutation {
                app.tick();
            }
        });
    }
}

fn explain(error: &str) -> String {
    if error.is_empty() || crate::plan_key::contains_plan_key(error) {
        "操作未完成，请重试。".into()
    } else {
        error.chars().take(500).collect()
    }
}

/// Authorization is enforced by the owner-only Harness route. The secret is
/// sent once to the local helper and never appears in a URL or state response.
async fn rpc(body: &Value, controller: &AbortController) -> Result<Reply, JsValue> {
    let win = web_sys::window().ok_or(JsValue::UNDEFINED)?;
    let headers = Headers::new()?;
    headers.set("content-type", "application/json")?;
    // Only the installed renderer uses the desktop relay. An owner is
    // authenticated separately by Harness before our handler ever runs.
    let location = win.location();
    let desktop = location.protocol()? == "dsh-app:" && location.host()? == "app";
    headers.set("x-light-qwen", if desktop { "desktop-v1" } else { "1" })?;
    let request = RequestInit::new();
    request.set_method("POST");
    request.set_headers_headers(&headers);
    request.set_mode(RequestMode::SameOrigin);
    request.set_credentials(RequestCredentials::SameOrigin);
    request.set_cache(RequestCache::NoStore);
    request.set_redirect(RequestRedirect::Error);
    request.set_signal(Some(&controller.signal()));
    request.set_body_opt_str(Some(&body.to_string()));
    let stop = controller.clone();
    let on_timeout = Closure::<dyn FnMut()>::new(move || stop.abort());
    let id = win.set_timeout_with_callback_and_timeout_and_arguments_0(
        on_timeout.as_ref().unchecked_ref(),
        20_000,
    )?;
    let data: Result<Reply, JsValue> = async {
        let resp = JsFuture::from(win.fetch_with_str_and_init(ROUTE, &request))
            .await?
            .dyn_into::<Response>()?;
        let raw = JsFuture::from(resp.text()?)
            .await?
            .as_string()
            .ok_or(JsValue::UNDEFINED)?;
        let reply: Reply = serde_json::from_str(&raw).map_err(|_| JsValue::UNDEFINED)?;
        if !resp.ok() && reply.ok {
            return Err(JsValue::UNDEFINED);
        }
        Ok(reply)
    }
    .await;
    win.clear_timeout_with_handle(id);
    data
}
