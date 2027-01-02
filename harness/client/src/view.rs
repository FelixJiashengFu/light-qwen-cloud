//! Keep editable fields in the DOM while the model streams. Controls are
//! attached once at the root. Every user mutation carries its displayed id.
mod keep;
mod library;
mod project;
mod settings;
mod workspace;
use crate::{
    binding,
    model::{Message, PROMPT_LIMIT, Snapshot, joined, storable},
    runtime::Runtime,
    template::{self as tpl, grouped},
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    rc::{Rc, Weak},
};
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    Element, Event, HtmlElement, HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement,
    KeyboardEvent,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Toggle,
    Panel,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Chat,
    Settings,
    Records,
    Find,
    Branch,
    Context,
    Rename,
    Undo,
    Yolo,
    Confirm,
    Export,
    Import,
    Files,
    File,
    Git,
    Templates,
    Template,
}
impl Page {
    const SCREENS: [(&str, Self); 17] = [
        ("chat", Self::Chat),
        ("settings", Self::Settings),
        ("records", Self::Records),
        ("find", Self::Find),
        ("branch", Self::Branch),
        ("context", Self::Context),
        ("rename", Self::Rename),
        ("undo_page", Self::Undo),
        ("yolo", Self::Yolo),
        ("confirm", Self::Confirm),
        ("export", Self::Export),
        ("import", Self::Import),
        ("files_page", Self::Files),
        ("file_page", Self::File),
        ("git_page", Self::Git),
        ("templates", Self::Templates),
        ("template", Self::Template),
    ];
    /// The control that takes focus when the page opens.
    fn landing(self) -> &'static str {
        match self {
            Self::Chat => "prompt",
            Self::Settings => "secret",
            Self::Records => "search",
            Self::Context => "scope",
            Self::Find => "find_text",
            Self::Branch => "branch_cancel",
            Self::Rename => "rename_text",
            Self::Yolo => "yolo_cancel",
            Self::Undo => "undo_cancel",
            Self::Confirm => "confirm_cancel",
            Self::Export => "export_text",
            Self::Import => "import_list",
            Self::Files => "file_query",
            Self::File => "file_source",
            Self::Git => "git_scroll",
            Self::Templates => "template_list",
            Self::Template => "template_name",
        }
    }
}
#[derive(Default)]
struct Cache {
    current: String,
    /// The conversation on screen has no project.
    unbound: bool,
    models: Vec<String>,
    favorites: Vec<String>,
    branch: Option<(usize, String)>,
    rename: Option<String>,
    fork_draft: Option<String>,
    undo_key: Option<String>,
    effort_model: String,
    messages: Vec<u64>,
    history: Option<u64>,
    approval: String,
    page: Page,
    last_insert: String,
    removal: Option<library::Removal>,
    export: Option<library::Export>,
    template: Option<String>,
    file: Option<project::Opened>,
    git: Option<(String, usize)>,
    git_path: Option<String>,
    git_staged: bool,
    note: String,
    /// Saved settings as last shown in their fields.
    fields: HashMap<&'static str, String>,
}
// Focusing a dialog may synchronously commit a previously edited textarea.
// Browser change callbacks must allow this nested dispatch.
type Listener = (&'static str, Closure<dyn Fn(Event)>);
pub struct View {
    root: Element,
    pub kind: Kind,
    pub session: String,
    pub tab_id: String,
    pub binding_attempted: Cell<bool>,
    last: RefCell<Cache>,
    filled: RefCell<HashMap<&'static str, u64>>,
    held: RefCell<Option<keep::Mark>>,
    /// Times of the last edits that still wait for a pause in typing.
    edited: Cell<f64>,
    query_at: Cell<f64>,
    listeners: RefCell<Vec<Listener>>,
}

const DRAFT_PAUSE: f64 = 600.;
/// Further wait after a draft could not be stored.
const DRAFT_RETRY: f64 = 5_000.;
const QUERY_PAUSE: f64 = 200.;

fn hash(value: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}
fn hash_message(m: &Message) -> u64 {
    hash((m.index, &m.role, m.at, &m.text, &m.detail, &m.reasoning))
}
fn short_time(stamp: i64) -> String {
    let date = js_sys::Date::new(&JsValue::from_f64(stamp as f64));
    format!(
        "{:02}/{:02} {:02}:{:02}",
        date.get_month() + 1,
        date.get_date(),
        date.get_hours(),
        date.get_minutes()
    )
}
fn attr(el: &Element, key: &str, value: &str) {
    if el.get_attribute(key).as_deref() != Some(value) {
        let _ = el.set_attribute(key, value);
    }
}
fn flag(el: &Element, key: &str, value: bool) {
    if el.has_attribute(key) != value {
        let _ = el.toggle_attribute_with_force(key, value);
    }
}

impl View {
    pub fn mount(
        app: &Rc<Runtime>,
        kind: Kind,
        session: &str,
        tab_id: &str,
        root: Element,
    ) -> Rc<Self> {
        root.set_inner_html(&if kind == Kind::Toggle {
            tpl::toggle()
        } else {
            tpl::panel()
        });
        let view = Rc::new(Self {
            root,
            kind,
            session: session.into(),
            tab_id: tab_id.into(),
            binding_attempted: Cell::new(false),
            last: RefCell::default(),
            filled: RefCell::default(),
            held: RefCell::default(),
            edited: Cell::new(0.),
            query_at: Cell::new(0.),
            listeners: RefCell::default(),
        });
        for event_type in ["click", "keydown", "input", "change"] {
            let weak = Rc::downgrade(&view);
            let app = Rc::downgrade(app);
            let cb = Closure::<dyn Fn(Event)>::new(move |e: Event| {
                if let (Some(v), Some(app)) = (weak.upgrade(), app.upgrade()) {
                    v.dispatch(&app, e)
                }
            });
            if view
                .root
                .add_event_listener_with_callback(event_type, cb.as_ref().unchecked_ref())
                .is_ok()
            {
                view.listeners.borrow_mut().push((event_type, cb));
            }
        }
        app.attach(&view);
        view
    }
    pub fn visible(&self) -> bool {
        self.root.is_connected() && self.root.client_width() > 0 && self.root.client_height() > 0
    }
    pub fn current(&self) -> String {
        self.last.borrow().current.clone()
    }
    pub fn retain_draft(&self, app: &Runtime) {
        if self.kind == Kind::Panel {
            self.remember(app, self.current());
            let draft = app
                .snapshot
                .borrow()
                .as_deref()
                .and_then(|s| self.unsaved_draft(s));
            if let Some(draft) = draft {
                app.store_draft(draft, Weak::new());
            }
        }
    }
    fn key(&self, s: &Snapshot) -> String {
        format!("{}\n{}\n{}", self.session, s.project, s.conversation_id)
    }
    /// The request that stores text typed since the last one. The helper
    /// keeps it while the sidebar is closed. A pasted key is never sent.
    pub fn unsaved_draft(&self, s: &Snapshot) -> Option<Value> {
        if self.edited.get() == 0. || self.current() != self.key(s) {
            return None;
        }
        self.edited.set(0.);
        let text = self.text("prompt");
        let mut request = json!({"action":"save_draft","text":storable(&text)});
        s.bind(&mut request);
        Some(request)
    }
    /// The text still counts as unsaved, also when the conversation is left.
    pub fn draft_missed(&self) {
        if self.edited.get() == 0. {
            self.edited.set(js_sys::Date::now() + DRAFT_RETRY);
        }
    }
    /// Work that waits for a pause in typing.
    pub fn pulse(self: &Rc<Self>, app: &Rc<Runtime>) {
        if self.kind != Kind::Panel || app.waiting.get() {
            return;
        }
        let now = js_sys::Date::now();
        let due = |at: &Cell<f64>, pause: f64| at.get() > 0. && now - at.get() >= pause;
        if due(&self.edited, DRAFT_PAUSE)
            && let Some(s) = app.snapshot.borrow().as_deref()
            && let Some(draft) = self.unsaved_draft(s)
        {
            app.store_draft(draft, Rc::downgrade(self));
        }
        if due(&self.query_at, QUERY_PAUSE) {
            self.query_at.set(0.);
            if self.last.borrow().page == Page::Files {
                self.search_files(app);
            }
        }
    }
    fn remember(&self, app: &Runtime, key: String) {
        if key.is_empty() {
            return;
        }
        let mut text = self.text("prompt");
        if crate::plan_key::contains_plan_key(&text) {
            text.clear();
        }
        let mut drafts = app.drafts.borrow_mut();
        if drafts.len() < 64 || drafts.contains_key(&key) {
            drafts.insert(key, text);
        }
    }
    fn query(&self, q: &str) -> Option<Element> {
        self.root.query_selector(q).ok().flatten()
    }
    fn el(&self, key: &str) -> Option<Element> {
        self.query(&format!("[data-ui=\"{key}\"]"))
    }
    fn button(&self, key: &str) -> Option<Element> {
        self.query(&format!("[data-act=\"{key}\"]"))
    }
    fn txt(&self, key: &str, text: &str) {
        if let Some(el) = self.el(key)
            && el.text_content().as_deref() != Some(text)
        {
            el.set_text_content(Some(text))
        }
    }
    fn hide(&self, key: &str, hidden: bool) {
        if let Some(el) = self.el(key) {
            flag(&el, "hidden", hidden)
        }
    }
    fn btn(&self, action: &str, disabled: bool) {
        if let Some(el) = self.button(action) {
            flag(&el, "disabled", disabled)
        }
    }
    fn hide_btn(&self, action: &str, hidden: bool) {
        if let Some(el) = self.button(action) {
            flag(&el, "hidden", hidden)
        }
    }
    fn input(&self, key: &str) -> Option<HtmlInputElement> {
        self.el(key)?.dyn_into().ok()
    }
    fn area(&self, key: &str) -> Option<HtmlTextAreaElement> {
        self.el(key)?.dyn_into().ok()
    }
    fn text(&self, key: &str) -> String {
        self.area(key).map(|a| a.value()).unwrap_or_default()
    }
    fn value(&self, key: &str) -> String {
        self.input(key).map(|a| a.value()).unwrap_or_default()
    }
    /// Text of a field, whether it has one line or several.
    fn field(&self, key: &str) -> String {
        self.input(key)
            .map_or_else(|| self.text(key), |input| input.value())
    }
    fn set_value(&self, key: &str, value: &str) {
        if let Some(input) = self.input(key) {
            input.set_value(value)
        } else if let Some(area) = self.area(key) {
            area.set_value(value)
        }
    }
    fn set_draft(&self, text: &str) {
        self.set_value("prompt", text);
        self.edited.set(js_sys::Date::now());
    }
    fn focus(&self, key: &str) {
        if let Some(el) = self
            .el(key)
            .and_then(|el| el.dyn_into::<HtmlElement>().ok())
        {
            let _ = el.focus();
        }
    }
    fn pick(&self, key: &str, value: &str, disabled: bool) {
        if let Some(el) = self
            .el(key)
            .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
        {
            if el.value() != value {
                el.set_value(value)
            }
            if el.disabled() != disabled {
                el.set_disabled(disabled)
            }
        }
    }
    fn insert(&self, prompt: &str) {
        if let Some(input) = self.area("prompt") {
            let mut draft = input.value();
            if !draft.is_empty() {
                draft.push('\n')
            }
            draft.push_str(prompt);
            self.set_draft(&draft);
            let _ = input.focus();
        }
    }
    fn page(&self, app: &Runtime, page: Page) {
        if page != Page::Settings
            && let Some(secret) = self.input("secret")
        {
            secret.set_value("")
        }
        app.stop_looking();
        self.last.borrow_mut().page = page;
        app.paint();
        self.focus(page.landing());
    }
    /// Pages opened from a list go back to it.
    fn back(self: &Rc<Self>, app: &Rc<Runtime>) {
        let page = self.last.borrow().page;
        let removal = self.last.borrow().removal.clone();
        let target = match (page, removal) {
            (Page::Confirm, Some(library::Removal::Template(_))) | (Page::Template, _) => {
                Page::Templates
            }
            (Page::Confirm | Page::Rename | Page::Export | Page::Import, _) => Page::Records,
            (Page::File, _) => Page::Files,
            _ => Page::Chat,
        };
        self.page(app, target);
        if target == Page::Files {
            self.search_files(app);
        }
    }

    fn render_messages(&self, s: &Snapshot, cache: &mut Cache) {
        let Some(stream) = self.el("messages") else {
            return;
        };
        let Some(flow) = self.el("flow") else { return };
        let hashes = s.messages.iter().map(hash_message).collect::<Vec<_>>();
        let same = cache
            .messages
            .iter()
            .zip(&hashes)
            .take_while(|(a, b)| a == b)
            .count();
        if same == cache.messages.len() && same == hashes.len() {
            return;
        }
        let stick = flow.scroll_height() - flow.scroll_top() - flow.client_height() < 70
            || same == 0
            || s.messages.get(same).is_some_and(|m| m.role == "user");
        let top = flow.scroll_top();
        let mut kept = Vec::new();
        for _ in same..cache.messages.len() {
            if let Some(last) = stream.last_element_child() {
                if let Some(key) = last.get_attribute("data-message") {
                    kept.push((key, keep::Kept::of(&last)));
                }
                last.remove()
            }
        }
        let mut html = String::new();
        for (index, m) in s.messages.iter().enumerate().skip(same) {
            html.push_str(&tpl::message(m, index))
        }
        if !html.is_empty() {
            let _ = stream.insert_adjacent_html("beforeend", &html);
        }
        for (key, state) in kept {
            if let Ok(Some(el)) = stream.query_selector(&format!("[data-message=\"{key}\"]")) {
                state.apply(&el);
            }
        }
        cache.messages = hashes;
        flow.set_scroll_top(if stick { flow.scroll_height() } else { top });
    }
    fn render_records(&self, s: &Snapshot, cache: &mut Cache) {
        let filter = self.value("search").trim().to_lowercase();
        let mark = hash((
            &filter,
            &s.conversation_id,
            s.history
                .iter()
                .map(|x| (&x.id, x.updated, x.pinned, &x.title, x.total))
                .collect::<Vec<_>>(),
        ));
        if cache.history == Some(mark) {
            return;
        }
        let Some(list) = self.el("list") else { return };
        let mut html = String::new();
        for item in &s.history {
            if !filter.is_empty()
                && !item.title.to_lowercase().contains(&filter)
                && !item.snippet.to_lowercase().contains(&filter)
                && !item.model.to_lowercase().contains(&filter)
            {
                continue;
            }
            html.push_str(&tpl::record(
                item,
                &short_time(item.updated),
                item.id == s.conversation_id,
            ));
        }
        if html.is_empty() {
            html.push_str(if filter.is_empty() {
                "<p>这个项目还没有保存的会话。</p>"
            } else {
                "<p>没有找到匹配的记录。</p>"
            })
        }
        list.set_inner_html(&html);
        cache.history = Some(mark);
    }
    pub fn render(&self, snapshot: Option<&Snapshot>, app: &Runtime) {
        let mark = self.focused();
        self.draw(snapshot, app);
        if self.kind == Kind::Panel {
            self.refocus(app, mark);
        }
    }
    fn draw(&self, snapshot: Option<&Snapshot>, app: &Runtime) {
        let waiting = app.waiting.get();
        if self.kind == Kind::Toggle {
            if let Some(button) = self.button("toggle") {
                let shown = app.tab(&self.session).is_some();
                let attention =
                    snapshot.is_some_and(|s| !s.foreign(&self.session) && s.approval.is_some());
                let label = if shown {
                    "收起 Light QwenCloud"
                } else {
                    "打开 Light QwenCloud"
                };
                attr(&button, "aria-label", label);
                attr(&button, "title", label);
                attr(
                    &button,
                    "aria-pressed",
                    if shown { "true" } else { "false" },
                );
                self.hide("attention", !attention);
            }
            return;
        }
        let notice = app.notice.borrow();
        let error = notice.text();
        self.hide("error", error.is_empty());
        self.txt("error_text", error);
        let Some(s) = snapshot else {
            for k in [
                "new",
                "records",
                "settings",
                "connect",
                "send",
                "bind",
                "files",
                "templates",
            ] {
                self.btn(k, true)
            }
            return;
        };
        let other = s.foreign(&self.session);
        let mut cache = self.last.borrow_mut();
        let key = self.key(s);
        if cache.current != key || other {
            let previous = std::mem::take(&mut cache.current);
            // While the sidebar connects, and when an empty chat is given its
            // project, the user may already be typing. That text goes along.
            let opening = previous.is_empty()
                || cache.unbound && cache.messages.is_empty() && !s.project.is_empty();
            let typed = if opening && !other {
                self.text("prompt")
            } else {
                String::new()
            };
            if !previous.is_empty() {
                self.remember(app, previous);
            }
            let draft = if other {
                String::new()
            } else {
                // A conversation seen before is newer here than in a snapshot,
                // which does not change when only a draft was stored.
                let seen = app.drafts.borrow().get(&key).cloned();
                let stored = cache
                    .fork_draft
                    .take()
                    .or(seen)
                    .unwrap_or_else(|| s.saved_draft.clone());
                joined(stored, &typed)
            };
            // Setting the same text would move the caret and end composition.
            if self.text("prompt") != draft {
                self.set_value("prompt", &draft);
            }
            self.edited.set(if other || draft == s.saved_draft {
                0.
            } else {
                js_sys::Date::now()
            });
            if !other {
                cache.current = key;
                cache.unbound = s.project.is_empty();
            }
            cache.messages.clear();
            cache.approval.clear();
            cache.branch = None;
            cache.rename = None;
            cache.undo_key = None;
            self.txt("undo_label", "");
            self.txt("undo_preview", "");
            cache.fork_draft = None;
            cache.removal = None;
            cache.export = None;
            cache.template = None;
            cache.file = None;
            cache.git = None;
            cache.git_path = None;
            cache.history = None;
            cache.last_insert.clear();
            cache.page = Page::Chat;
            for id in [
                "messages",
                "pending",
                "list",
                "branch_sample",
                "export_text",
            ] {
                if let Some(el) = self.el(id) {
                    el.set_inner_html("")
                }
            }
            for id in [
                "find_results",
                "context_list",
                "files",
                "file_source",
                "git_files",
                "git_diff",
                "import_list",
            ] {
                self.fill(id, "")
            }
            for id in ["secret", "find_text", "rename_text", "search", "file_query"] {
                self.set_value(id, "")
            }
        }
        if s.busy || s.approval.is_some() {
            cache.page = Page::Chat
        }
        let blocked = s.busy || waiting || other;
        let page = cache.page;
        for (key, screen) in Page::SCREENS {
            self.hide(key, other || page != screen);
        }
        self.hide_btn("undo", s.undo.is_none() || s.busy || other);
        if let Some(btn) = self.button("undo") {
            let text = if s.undo_count > 1 {
                format!("撤销最近一次文件修改（共 {} 步）", s.undo_count)
            } else {
                "撤销最近一次文件修改".to_owned()
            };
            if btn.text_content().as_deref() != Some(text.as_str()) {
                btn.set_text_content(Some(&text));
            }
        }
        self.btn("undo", blocked);
        if page == Page::Undo && !other {
            let stale =
                s.undo.as_ref().map(|item| &item.id) != cache.undo_key.as_ref() || s.undo.is_none();
            let readonly = !matches!(s.mode.as_str(), "Review" | "AutoRead" | "Yolo");
            self.btn("confirm_undo", blocked || stale || readonly);
            self.txt(
                "undo_note",
                if stale {
                    "预览已失效，请重新打开。"
                } else if readonly {
                    "请切换到逐项确认后再恢复文件。"
                } else {
                    ""
                },
            );
        }
        self.hide_btn("find", s.messages.is_empty() || other);
        self.hide("branch_badge", s.branch_of.is_none());
        self.btn(
            "create_branch",
            blocked
                || cache
                    .branch
                    .as_ref()
                    .is_none_or(|(_, version)| version != &s.version),
        );
        self.btn("save_title", blocked);
        self.btn("context", blocked);
        self.btn("templates", blocked);
        self.hide_btn("files", !s.can_reference());
        self.btn("files", blocked);
        self.btn("git", blocked);
        self.btn("imports", blocked || s.project.is_empty());
        self.btn("confirm_delete", blocked);
        self.hide("retry_row", other || !s.can_retry());
        self.btn("retry", blocked);
        if let Some(btn) = self.button("retry") {
            let prompt = s.last_prompt.as_deref().unwrap_or_default();
            let start = prompt.chars().take(80).collect::<String>();
            attr(&btn, "title", &format!("重新发送：{start}"));
        }
        self.btn(
            "yolo_on",
            blocked || s.project.is_empty() || s.session_id.is_empty(),
        );
        self.txt("yolo_project", if other { "" } else { &s.project });
        self.hide("yolo_badge", s.mode != "Yolo");
        attr(&self.root, "data-mode", &s.mode);
        self.hide("other", !other);
        for key in ["new", "records", "settings", "find"] {
            self.btn(key, blocked)
        }
        for selector in [
            "[data-ui=chat] [data-act=bind]",
            "[data-ui=other] [data-act=bind]",
        ] {
            if let Some(btn) = self.query(selector) {
                flag(
                    &btn,
                    "disabled",
                    waiting || s.busy || self.session.is_empty(),
                )
            }
        }
        if other {
            self.txt("status", "另一条主聊天");
            self.txt(
                "other_hint",
                if s.busy {
                    "原会话仍在运行，请先在原会话处理待办或停止任务。"
                } else {
                    "切换后只显示当前项目的记录。"
                },
            );
            self.txt("incoming_text", "");
            return;
        }
        let approval = s.approval.as_ref();
        let state = if approval.is_some() {
            "等待确认"
        } else if s.busy {
            &s.status
        } else if !s.configured {
            "待配置"
        } else if s.status.is_empty() {
            "就绪"
        } else {
            &s.status
        };
        self.txt("status", state);
        attr(
            &self.root,
            "data-state",
            if approval.is_some() {
                "pending"
            } else if s.busy {
                "working"
            } else if s.configured {
                "ready"
            } else {
                "offline"
            },
        );
        let folder = s
            .project
            .rsplit(['/', '\\'])
            .find(|x| !x.is_empty())
            .unwrap_or("跟随当前项目");
        self.txt("project", folder);
        if let Some(el) = self.query("[data-ui=chat] [data-act=bind]") {
            attr(&el, "title", &format!("跟随当前项目\n{}", s.project));
        }
        self.render_git_label(s, &mut cache);
        self.txt("tokens", &format!("本机 {} tokens", grouped(s.total())));
        let mut usage = if s.usage.cached > 0 {
            format!(
                "输入 {}（含缓存 {}） · 输出 {} · {} 次请求",
                grouped(s.usage.input),
                grouped(s.usage.cached),
                grouped(s.usage.output),
                s.usage.requests
            )
        } else {
            format!(
                "输入 {} · 输出 {} · {} 次请求",
                grouped(s.usage.input),
                grouped(s.usage.output),
                s.usage.requests
            )
        };
        self.hide("unreported_row", s.usage.unreported == 0);
        self.btn("acknowledge", blocked);
        if s.usage.unreported > 0 {
            usage.push_str(&format!(" · {} 次未返回用量", s.usage.unreported));
            self.txt(
                "unreported",
                &format!(
                    "{} 次请求缺少完整用量，实际消耗可能更高。设有会话阈值时，核对后才能继续。",
                    s.usage.unreported
                ),
            );
        }
        if let Some(el) = self.el("tokens") {
            attr(&el, "title", &usage)
        }
        self.txt("usage", &usage);
        self.txt("turn_report", s.turn_report.as_deref().unwrap_or_default());
        self.txt(
            "source",
            &if s.configured {
                format!("密钥来源 · {}", s.source)
            } else {
                "尚未设置密钥".into()
            },
        );
        self.btn("forget", !s.configured || blocked);
        self.btn("save", blocked || self.value("secret").trim().is_empty());
        self.btn("connect", blocked);
        self.hide_btn("connect", s.configured);
        self.hide("suggestions", !s.configured);
        self.hide("welcome", !s.messages.is_empty());
        if let Some(flow) = self.el("flow") {
            attr(&flow, "aria-label", &format!("会话 · {}", s.title));
        }
        self.txt(
            "headline",
            if s.configured {
                "开始编程任务"
            } else {
                "连接 QwenCloud"
            },
        );
        self.txt(
            "intro",
            if !s.configured {
                "使用新加坡个人版 Token Plan。"
            } else if s.project.is_empty() || s.mode == "Chat" {
                "当前仅发送对话内容，不访问项目文件。"
            } else if s.mode == "Yolo" {
                "YOLO 已开启，自动读写和运行命令。"
            } else if s.mode == "AutoRead" {
                "读自动 · 写确认：自动查看文件与 Git，改动前逐项审批。"
            } else if s.mode == "Read" {
                "只读模式下，读取文件前会请你确认。"
            } else {
                "读写项目文件和运行命令前，都会请你确认。"
            },
        );
        self.txt(
            "policy",
            match s.mode.as_str() {
                "Chat" => "仅对话，不开放任何本地工具。",
                "Read" => "只读分析，列目录、读取与搜索都需要确认。",
                "AutoRead" => "读自动 · 写确认，自动读取与查看 Git，修改文件与运行命令需审批。",
                "Yolo" => "YOLO 会自动读写文件和执行命令，命令可以访问项目外的文件和网络。",
                _ => "逐项确认，文件读写与命令运行都需先审批。",
            },
        );
        if let Some(share) = self.input("share") {
            if !waiting {
                share.set_checked(s.share);
            }
            share.set_disabled(blocked)
        }
        self.txt(
            "scope_label",
            match s.scope.as_str() {
                "Recent4" => "近 4 轮",
                "Recent8" => "近 8 轮",
                "Recent12" => "近 12 轮",
                "Current" => "仅本条",
                _ => "全部",
            },
        );
        self.hide_btn("favorite", s.model == "auto");
        self.btn("favorite", blocked);
        if let Some(star) = self.button("favorite") {
            let pinned = s.favorites.contains(&s.model);
            let label = if pinned {
                "取消收藏模型"
            } else {
                "收藏当前模型"
            };
            attr(&star, "aria-pressed", if pinned { "true" } else { "false" });
            attr(&star, "aria-label", label);
            attr(&star, "title", label);
        }
        if cache.models != s.models || cache.favorites != s.favorites {
            if let Some(el) = self.el("model") {
                el.set_inner_html(&tpl::options(&s.models, &s.favorites));
            }
            cache.favorites = s.favorites.clone();
            cache.models = s.models.clone()
        }
        if cache.effort_model != s.model {
            let options = tpl::thinking_options(&s.thinking_options);
            for id in ["effort", "thinking"] {
                if let Some(el) = self.el(id) {
                    el.set_inner_html(&options);
                    attr(&el, "title", &s.thinking_hint);
                }
            }
            cache.effort_model = s.model.clone();
            self.txt("thinking_hint", &s.thinking_hint);
        }
        let detail = s
            .thinking_options
            .iter()
            .find(|item| item.value == s.thinking)
            .map(|item| item.description.as_str())
            .unwrap_or_default();
        self.txt("thinking_detail", detail);
        if waiting {
            for id in ["model", "mode", "thinking", "effort", "scope"] {
                if let Some(el) = self.el(id) {
                    flag(&el, "disabled", true);
                }
            }
        } else {
            self.pick("model", &s.model, blocked);
            self.pick("mode", &s.mode, blocked);
            self.pick("scope", &s.scope, blocked);
            for id in ["thinking", "effort"] {
                self.pick(id, &s.thinking, blocked || s.thinking_options.len() <= 1);
            }
        }
        self.hide("progress", !s.busy || approval.is_some());
        self.txt("progress_text", &s.status);
        if let Some(a) = approval {
            if cache.approval != a.id
                && let Some(el) = self.el("pending")
            {
                cache.approval = a.id.clone();
                el.set_inner_html(&tpl::approval(a));
            }
            self.btn(
                "allow",
                waiting || (a.question && self.text("answer").trim().is_empty()),
            );
            self.btn("deny", waiting);
            if let Some(btn) = self.button("allow") {
                attr(&btn, "title", &a.tool)
            }
        } else if !cache.approval.is_empty() {
            cache.approval.clear();
            if let Some(el) = self.el("pending") {
                el.set_inner_html("")
            }
        }
        self.hide("pending", approval.is_none());
        self.hide(
            "incoming",
            s.draft.is_empty() || s.draft_id.is_empty() || approval.is_some(),
        );
        self.txt("incoming_text", &s.draft);
        self.btn("acceptdraft", waiting);
        self.btn("rejectdraft", waiting);
        self.hide_btn("stop", !s.busy);
        self.hide_btn("send", s.busy);
        self.btn("stop", waiting);
        self.btn("send", blocked || self.text("prompt").trim().is_empty());
        self.gate_template(blocked);
        self.render_settings(s, &mut cache, blocked);
        self.render_messages(s, &mut cache);
        match page {
            Page::Records => self.render_records(s, &mut cache),
            Page::Find => self.render_find(s),
            Page::Context => self.render_context(s),
            Page::Templates => self.render_templates(s),
            _ => self.render_lookups(app, page, &cache),
        }
    }
    fn gate_template(&self, blocked: bool) {
        self.btn(
            "save_template",
            blocked
                || self.value("template_name").trim().is_empty()
                || self.text("template_text").trim().is_empty(),
        );
    }

    pub fn accepted(&self, sent: &Value, editor_text: Option<String>) {
        let action = sent["action"].as_str().unwrap_or_default();
        if action == "send" && sent["text"] == self.text("prompt").as_str() {
            // Also store the empty text. A draft request that left just before
            // the task may arrive after it.
            self.set_draft("");
        }
        if action == "configure" {
            self.saved_settings(sent);
        }
        let mut cache = self.last.borrow_mut();
        if action == "fork" {
            cache.fork_draft = editor_text;
        }
        match action {
            "rename" | "delete" => cache.page = Page::Records,
            "template_save" | "template_delete" => cache.page = Page::Templates,
            "key" | "new" | "resume" | "workspace" | "detach_project" | "enable_yolo" | "fork"
            | "undo_edit" | "import_run" => cache.page = Page::Chat,
            _ => {}
        }
    }

    fn copy(self: &Rc<Self>, app: &Rc<Runtime>, button: Element, text: String) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let app = Rc::downgrade(app);
        spawn_local(async move {
            let clipboard = window.navigator().clipboard();
            if clipboard.is_undefined()
                || JsFuture::from(clipboard.write_text(&text)).await.is_err()
            {
                if let Some(app) = app.upgrade() {
                    app.fail("复制失败，请选中所需文字后手动复制。")
                }
            } else {
                attr(&button, "title", "已复制");
                attr(&button, "aria-label", "已复制");
                button.set_text_content(Some("已复制"));
            }
        });
    }
    fn dispatch(self: &Rc<Self>, app: &Rc<Runtime>, e: Event) {
        let Some(target) = e.target().and_then(|node| node.dyn_into::<Element>().ok()) else {
            return;
        };
        let snap = app.snapshot.borrow().clone();
        if matches!(e.type_().as_str(), "click" | "keydown") {
            self.held.take();
        }
        if e.type_() == "keydown" {
            let Some(evt) = e.dyn_ref::<KeyboardEvent>() else {
                return;
            };
            if evt.is_composing() || evt.key_code() == 229 {
                return;
            }
            if evt.key() == "Escape" && self.last.borrow().page != Page::Chat {
                evt.prevent_default();
                evt.stop_propagation();
                self.back(app);
            } else if (evt.ctrl_key() || evt.meta_key())
                && evt.key().eq_ignore_ascii_case("f")
                && snap
                    .as_ref()
                    .is_some_and(|s| !s.busy && !s.foreign(&self.session))
            {
                evt.prevent_default();
                evt.stop_propagation();
                self.page(
                    app,
                    if evt.shift_key() {
                        Page::Records
                    } else {
                        Page::Find
                    },
                );
            } else if evt.key() == "Enter" && !evt.shift_key() && !evt.repeat() {
                let key = target.get_attribute("data-ui").unwrap_or_default();
                let submit = match key.as_str() {
                    "prompt" => "send",
                    "secret" => "save",
                    "rename_text" => "save_title",
                    "max_rounds" | "max_output" | "token_stop" | "timeout" => "save_limits",
                    "credit_used" | "credit_limit" => "save_credits",
                    "file_first" | "file_last" => "",
                    _ => return,
                };
                evt.prevent_default();
                evt.stop_propagation();
                if submit.is_empty() {
                    self.change_range(app);
                } else if let Some(btn) = self.button(submit)
                    && !btn.has_attribute("disabled")
                    && !btn.has_attribute("hidden")
                {
                    self.action(app, btn);
                }
            }
            return;
        }
        if e.type_() == "input" {
            match target.get_attribute("data-ui").as_deref() {
                Some("find_text") => {
                    if let Some(s) = &snap {
                        self.render_find(s)
                    }
                }
                Some("search") => {
                    if let Some(s) = &snap {
                        self.render_records(s, &mut self.last.borrow_mut())
                    }
                }
                Some("secret") => self.btn(
                    "save",
                    self.value("secret").trim().is_empty() || app.waiting.get(),
                ),
                Some("prompt") => {
                    self.edited.set(js_sys::Date::now());
                    self.btn(
                        "send",
                        self.text("prompt").trim().is_empty()
                            || app.waiting.get()
                            || snap.as_ref().is_none_or(|s| s.busy),
                    )
                }
                Some("file_query") => self.query_at.set(js_sys::Date::now()),
                Some("reason") => {
                    if let Some(btn) = self.button("deny") {
                        btn.set_text_content(Some(if self.text("reason").trim().is_empty() {
                            "拒绝"
                        } else {
                            "拒绝并说明"
                        }));
                    }
                }
                Some("template_name" | "template_text") => {
                    self.gate_template(app.waiting.get() || snap.as_ref().is_none_or(|s| s.busy))
                }
                Some(
                    "max_rounds" | "max_output" | "token_stop" | "timeout" | "custom"
                    | "credit_used" | "credit_limit" | "save_key",
                ) => self.gate_settings(
                    &self.last.borrow(),
                    app.waiting.get() || snap.as_ref().is_none_or(|s| s.busy),
                ),
                Some("answer") => self.btn(
                    "allow",
                    self.text("answer").trim().is_empty() || app.waiting.get(),
                ),
                _ => (),
            }
            return;
        }
        if e.type_() == "change" {
            let key = target.get_attribute("data-ui").unwrap_or_default();
            if !snap
                .as_ref()
                .is_some_and(|s| !s.foreign(&self.session) && !s.busy)
            {
                return;
            }
            if matches!(key.as_str(), "file_first" | "file_last") {
                self.change_range(app);
                return;
            }
            if key == "scope"
                && let Some(sel) = target.dyn_ref::<HtmlSelectElement>()
            {
                app.act(self, json!({"action":"scope","scope":sel.value()}));
                return;
            }
            if matches!(key.as_str(), "model" | "mode" | "thinking" | "effort")
                && let Some(sel) = target.dyn_ref::<HtmlSelectElement>()
            {
                if key == "mode" && sel.value() == "Yolo" {
                    if snap
                        .as_ref()
                        .is_none_or(|s| s.project.is_empty() || s.session_id.is_empty())
                    {
                        app.fail("请先跟随一个可信任的项目。");
                        app.paint();
                    } else {
                        self.page(app, Page::Yolo);
                    }
                    return;
                }
                let field = if key == "effort" { "thinking" } else { &key };
                app.act(self, json!({"action":"configure",(field):sel.value()}))
            } else if let Some(field) = match key.as_str() {
                "share" => Some("share"),
                "auto_retry" => Some("autoRetry"),
                "load_rules" => Some("loadProjectInstructions"),
                _ => None,
            } && let Some(el) = target.dyn_ref::<HtmlInputElement>()
            {
                app.act(self, json!({"action":"configure",(field):el.checked()}))
            }
            return;
        }
        if let Ok(Some(btn)) = target.closest("[data-act]")
            && self.root.contains(Some(&btn))
            && !btn.has_attribute("disabled")
        {
            e.prevent_default();
            e.stop_propagation();
            self.action(app, btn);
        }
    }

    fn action(self: &Rc<Self>, app: &Rc<Runtime>, btn: Element) {
        let action = btn.get_attribute("data-act").unwrap_or_default();
        if action == "toggle" {
            let result = if let Some(id) = app.tab(&self.session).filter(|id| !id.is_empty()) {
                binding::close(&app.ctx, &id)
            } else {
                binding::open(&app.ctx)
            };
            if result.is_err() {
                app.fail("请在 Harness 中启用右侧栏。")
            }
            return;
        }
        if action == "dismiss" {
            app.fail("");
            return;
        }
        if action == "back" {
            self.back(app);
            return;
        }
        let Some(s) = app.snapshot.borrow().clone() else {
            return;
        };
        if app.waiting.get() {
            return;
        }
        if action == "bind" {
            self.binding_attempted.set(true);
            app.act(self, json!({"action":"workspace","sessionId":self.session}));
            return;
        }
        if s.foreign(&self.session) {
            return;
        }
        let id = || btn.get_attribute("data-id");
        let path = || btn.get_attribute("data-path");
        match action.as_str() {
            "retry" if s.can_retry() => app.act(self, json!({"action":"retry"})),
            "acknowledge" => app.act(self, json!({"action":"acknowledge_usage"})),
            "files" if s.can_reference() => self.open_files(app),
            "open_file" => {
                if let Some(path) = path() {
                    self.open_file(app, &path);
                }
            }
            "add_file" => self.add_file(app),
            "git" | "git_all" | "git_unstaged" | "git_staged" | "git_refresh" | "git_file" => {
                let (old, staged) = {
                    let cache = self.last.borrow();
                    (cache.git_path.clone(), cache.git_staged)
                };
                let (path, staged) = match action.as_str() {
                    "git" => (None, false),
                    "git_all" => (None, staged),
                    "git_unstaged" => (old, false),
                    "git_staged" => (old, true),
                    "git_file" => (path(), staged),
                    _ => (old, staged),
                };
                self.open_git(app, path, staged);
            }
            "delete" => {
                if let Some(id) = id() {
                    self.ask_removal(app, &s, library::Removal::Conversation(id));
                }
            }
            "drop_template" => {
                if let Some(id) = id() {
                    self.ask_removal(app, &s, library::Removal::Template(id));
                }
            }
            "confirm_delete" if self.last.borrow().page == Page::Confirm => {
                self.remove_confirmed(app)
            }
            "export" => {
                if let Some(id) = id() {
                    self.open_export(app, &id);
                }
            }
            "copy_export" | "save_export" => self.use_export(app, btn, action == "copy_export"),
            "imports" if !s.project.is_empty() => self.open_imports(app),
            "import_run" => {
                if let Some(index) = btn
                    .get_attribute("data-index")
                    .and_then(|n| n.parse::<u64>().ok())
                {
                    app.act(self, json!({"action":"import_run","index":index}));
                }
            }
            "templates" => self.page(app, Page::Templates),
            "new_template" => self.edit_template(app, &s, None),
            "edit_template" => self.edit_template(app, &s, id()),
            "save_template" => self.save_template(app),
            "use_template" => {
                if let Some(item) = id().and_then(|id| s.templates.iter().find(|t| t.id == id)) {
                    self.insert(&item.text);
                    self.page(app, Page::Chat);
                }
            }
            "save_limits" | "save_custom" | "save_credits" => self.save_settings(app, &action),
            "detach" if !s.project.is_empty() => app.act(self, json!({"action":"detach_project"})),
            "settings" | "connect" => self.page(app, Page::Settings),
            "yolo_on" if self.last.borrow().page == Page::Yolo => {
                app.act(self, json!({"action":"enable_yolo","confirmed":true}))
            }
            "records" => self.page(app, Page::Records),
            "undo" if !s.busy => {
                if let Some(card) = &s.undo {
                    self.last.borrow_mut().undo_key = Some(card.id.clone());
                    self.txt("undo_label", &card.label);
                    if let Some(pre) = self.el("undo_preview") {
                        pre.set_inner_html(&tpl::diff_preview(card));
                    }
                    self.page(app, Page::Undo);
                }
            }
            "confirm_undo" if self.last.borrow().page == Page::Undo => {
                let pinned = self.last.borrow().undo_key.clone();
                if let Some(card) = &s.undo
                    && pinned.as_ref() == Some(&card.id)
                {
                    app.act(
                        self,
                        json!({"action":"undo_edit","editId":card.id,"confirmed":true}),
                    );
                }
            }
            "context" if !s.busy => self.page(app, Page::Context),
            "favorite" if !s.busy && s.model != "auto" => {
                app.act(self, json!({"action":"favorite","model":s.model}))
            }
            "find" if !s.busy => self.page(app, Page::Find),
            "locate" => {
                if let Some(index) = btn.get_attribute("data-index").and_then(|v| v.parse().ok()) {
                    self.reveal(app, index);
                }
            }
            "branch" | "quote" => self.branch_or_quote(app, &s, &btn, action == "quote"),
            "create_branch" if self.last.borrow().page == Page::Branch => {
                let selected = self.last.borrow().branch.clone();
                if let Some((index, version)) = selected {
                    app.act(
                        self,
                        json!({"action":"fork","index":index,"expectedVersion":version}),
                    );
                }
            }
            "pin" | "rename" => {
                if let Some(id) = btn.get_attribute("data-id")
                    && let Some(item) = s.history.iter().find(|m| m.id == id)
                {
                    if action == "pin" {
                        app.act(self, json!({"action":"pin","conversationId":id}));
                    } else {
                        self.last.borrow_mut().rename = Some(id);
                        if let Some(el) = self.input("rename_text") {
                            el.set_value(&item.title)
                        }
                        self.page(app, Page::Rename);
                    }
                }
            }
            "save_title" => {
                let id = self.last.borrow().rename.clone();
                if let Some(id) = id {
                    let title = self.value("rename_text");
                    if title.trim().is_empty() {
                        app.fail("请输入会话名称。");
                        return;
                    }
                    app.act(
                        self,
                        json!({"action":"rename","conversationId":id,"title":title.trim()}),
                    );
                }
            }
            "save" => {
                let Some(secret) = self.input("secret") else {
                    return;
                };
                let raw = zeroize::Zeroizing::new(secret.value());
                let value = match crate::plan_key::parse(&raw) {
                    Ok(value) => value,
                    Err(reason) => {
                        app.fail(reason);
                        return;
                    }
                };
                let mut request = json!({"action":"key","value":value.as_str()});
                if self.keeps_key() {
                    request["save"] = json!(true);
                }
                secret.set_value("");
                app.act(self, request)
            }
            "forget" => app.act(self, json!({"action":"key","value":""})),
            "send" => {
                let draft = self.text("prompt");
                if s.busy || draft.trim().is_empty() {
                    return;
                }
                if !s.configured {
                    self.page(app, Page::Settings);
                    return;
                }
                if draft.len() > PROMPT_LIMIT {
                    app.fail("任务超过 60,000 字节，请分段提交。");
                    return;
                }
                if crate::plan_key::contains_plan_key(&draft) {
                    app.fail("请勿发送套餐密钥，请将它填入连接设置。");
                    return;
                }
                app.act(self, json!({"action":"send","text":draft}));
            }
            "new" => app.act(self, json!({"action":"new"})),
            "stop" => app.act(self, json!({"action":"interrupt"})),
            "resume" => {
                if let Some(id) = btn.get_attribute("data-id") {
                    app.act(self, json!({"action":"resume","conversationId":id}))
                }
            }
            "allow" | "deny" => {
                let Some(a) = s.approval.as_ref() else { return };
                let Ok(Some(card)) = btn.closest("[data-approval]") else {
                    return;
                };
                if card.get_attribute("data-approval").as_deref() != Some(&a.id) {
                    return;
                }
                let allow = action == "allow";
                let answer = match (a.question, allow) {
                    (true, true) => self.text("answer"),
                    (false, false) => self.text("reason").trim().to_owned(),
                    _ => String::new(),
                };
                if allow && a.question && answer.trim().is_empty() {
                    return;
                }
                if crate::plan_key::contains_plan_key(&answer) {
                    app.fail("请勿在回答中发送套餐密钥。");
                    return;
                }
                if answer.len() > 8192 {
                    app.fail("内容超过 8 KiB，请精简后再提交。");
                    return;
                }
                app.act(
                    self,
                    json!({"action":"decide","approvalId":a.id,"allow":allow,"answer":answer}),
                );
            }
            "acceptdraft" | "rejectdraft" => {
                if action == "acceptdraft" && self.last.borrow().last_insert != s.draft_id {
                    self.insert(&s.draft);
                    self.last.borrow_mut().last_insert = s.draft_id.clone();
                }
                app.act(self, json!({"action":"clear_draft","draftId":s.draft_id}));
            }
            "structure" | "review" | "tests" => {
                self.insert(match action.as_str(){
                    "structure"=>"请先浏览项目结构，说明入口、核心模块和测试方式。先不要修改任何文件。",
                    "review"=>"请审查当前改动，按影响程度列出潜在问题、位置和复现方法。先不要修改任何文件。",
                    _=>"请找出项目中最需要补充测试的逻辑，说明边界条件，再提出最小测试改动。",
                });
                app.paint();
            }
            "copy" => {
                if let Ok(Some(article)) = btn.closest("[data-index]")
                    && let Some(i) = article
                        .get_attribute("data-index")
                        .and_then(|v| v.parse::<usize>().ok())
                    && let Some(m) = s.messages.get(i)
                {
                    self.copy(app, btn, m.text.clone())
                }
            }
            "wrap" => {
                if let Ok(Some(block)) = btn.closest(".lqc-fence") {
                    keep::wrap(&block, !block.has_attribute("data-wrapped"));
                }
            }
            "copycode" => {
                if let Ok(Some(block)) = btn.closest(".lqc-fence")
                    && let Ok(Some(code)) = block.query_selector("pre code")
                {
                    self.copy(app, btn, code.text_content().unwrap_or_default())
                }
            }
            _ => (),
        }
    }
}
impl Drop for View {
    fn drop(&mut self) {
        for (kind, cb) in self.listeners.borrow_mut().drain(..) {
            let _ = self
                .root
                .remove_event_listener_with_callback(kind, cb.as_ref().unchecked_ref());
        }
        if let Some(secret) = self.input("secret") {
            secret.set_value("")
        }
    }
}
