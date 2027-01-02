mod approval;
mod composer;
mod dialogs;
mod drafts;
mod excerpt;
mod finder;
mod links;
mod messages;
mod paint;
mod picker;
#[cfg(debug_assertions)]
mod preview;
mod rail;
mod session;
mod templates;
#[cfg(test)]
mod tests;
mod transcript;
pub mod window;

use composer::take_enter;
use dialogs::{heading, info};
use eframe::egui::{self, *};
use light_qwen_cloud::{
    cloud::scrub_error,
    controller::Controller,
    import::Candidate,
    model::*,
    storage::{Store, export_new},
};
use messages::Topic;
use paint::*;
use std::{
    path::Path,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroize;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    Settings,
    Models,
    Usage,
    Project,
    Import,
    Manage(Uuid),
    Delete(Uuid),
    Approval,
    Undo(Uuid),
    Mode,
    Yolo(Uuid),
    Thinking,
    Context,
    Find,
    File,
    QuickFile,
    Branch(Uuid, usize),
    Guide,
    Link,
    Templates,
}
pub struct Desktop {
    app: Controller,
    mark: TextureHandle,
    overlay: Option<Overlay>,
    rail_visible: bool,
    draft: String,
    drafts: drafts::Drafts,
    window: window::Memory,
    filter: String,
    finder: finder::Finder,
    picker: picker::Picker,
    templates: templates::Templates,
    navigation: transcript::Navigation,
    search: session::Search,
    selection: Option<excerpt::Selection>,
    link: Option<links::Address>,
    model_filter: String,
    scope_edit: HistoryScope,
    focus_filter: bool,
    secret: String,
    save_secret: bool,
    prefs: Preferences,
    /// Custom instructions that were edited but not saved.
    instructions: Option<String>,
    /// The project's rules file, as found when Settings opened.
    rules: Option<String>,
    used: String,
    title_edit: String,
    answer: String,
    candidates: Vec<Candidate>,
    selected: usize,
    seen_approval: Option<Uuid>,
    /// An approval that has not been put in front of the user yet.
    waiting: bool,
    review: approval::Review,
    problems: Vec<messages::Problem>,
    notice: Option<messages::Notice>,
    error: String,
    set_focus: bool,
    /// Input time when the input box last had the focus and was last edited.
    draft_seen: f64,
    typed: f64,
    /// The focused widget before a dialog opened, and where to go back to.
    last_focus: Option<Id>,
    return_focus: Option<Id>,
    refocus: bool,
    /// Input time of the first of two Esc presses that stop a turn.
    stop_asked: Option<f64>,
    was_busy: bool,
    /// Input time when the last turn ended.
    ended: f64,
    /// The widget whose text is being composed in an input method.
    ime: Option<Id>,
    /// Input time of the last frame that was handled.
    clock: f64,
    smoke: u32,
    /// Shows a running turn in tests and previews and notes its decisions.
    /// Nothing is sent.
    #[cfg(any(test, debug_assertions))]
    staged: Option<Vec<(bool, String)>>,
    /// Addresses a test would have opened.
    #[cfg(test)]
    opened: Vec<String>,
    #[cfg(debug_assertions)]
    capture: Option<preview::Capture>,
}

impl Desktop {
    pub fn new(ctx: &Context, store: Store, smoke: bool) -> anyhow::Result<Self> {
        let mut app = Controller::open(store, !smoke)?;
        if smoke {
            app.access = light_qwen_cloud::access::Access::empty(&app.store.root);
        }
        let prefs = app.prefs.clone();
        setup_fonts(ctx);
        theme(ctx, Palette::new(prefs.dark));
        let mark = ctx.load_texture(
            "light-q",
            ColorImage::from_rgba_unmultiplied([128, 128], &crate::mark::rgba(128)),
            TextureOptions::LINEAR,
        );
        let (drafts, window) = if smoke {
            Default::default()
        } else {
            (
                drafts::Drafts::load(&app.store.root),
                window::Memory::load(&app.store.root),
            )
        };
        let mut desktop = Self {
            app,
            mark,
            prefs,
            overlay: None,
            rail_visible: true,
            draft: String::new(),
            drafts,
            window,
            filter: String::new(),
            finder: Default::default(),
            picker: Default::default(),
            templates: Default::default(),
            navigation: Default::default(),
            search: Default::default(),
            selection: None,
            link: None,
            model_filter: String::new(),
            scope_edit: HistoryScope::All,
            focus_filter: false,
            secret: String::new(),
            save_secret: false,
            instructions: None,
            rules: None,
            used: String::new(),
            title_edit: String::new(),
            answer: String::new(),
            candidates: Vec::new(),
            selected: 0,
            seen_approval: None,
            waiting: false,
            review: Default::default(),
            problems: Vec::new(),
            notice: None,
            error: String::new(),
            set_focus: false,
            draft_seen: f64::NEG_INFINITY,
            typed: f64::NEG_INFINITY,
            last_focus: None,
            return_focus: None,
            refocus: false,
            stop_asked: None,
            was_busy: false,
            ended: f64::NEG_INFINITY,
            ime: None,
            clock: -1.,
            smoke: if smoke { 1 } else { 0 },
            #[cfg(any(test, debug_assertions))]
            staged: None,
            #[cfg(test)]
            opened: Vec::new(),
            #[cfg(debug_assertions)]
            capture: None,
        };
        desktop.draft = desktop.drafts.get(&desktop.place());
        #[cfg(debug_assertions)]
        if smoke {
            preview::configure(&mut desktop, ctx);
        }
        Ok(desktop)
    }
    fn busy(&self) -> bool {
        #[cfg(any(test, debug_assertions))]
        if self.staged.is_some() {
            return true;
        }
        self.app.busy()
    }
    fn stop(&mut self) {
        self.stop_asked = None;
        #[cfg(any(test, debug_assertions))]
        if self.staged.take().is_some() {
            self.app.approval = None;
            return;
        }
        let result = self.app.stop();
        self.done(result);
    }
    fn decide(&mut self, id: Uuid, allow: bool, text: &str) -> anyhow::Result<()> {
        #[cfg(any(test, debug_assertions))]
        if let Some(seen) = &mut self.staged {
            seen.push((allow, text.to_owned()));
            self.app.approval = None;
            return Ok(());
        }
        self.app.decide(id, allow, text)
    }
    fn stop_armed(&self) -> bool {
        self.stop_asked.is_some_and(|at| self.clock - at <= 2.)
    }
    fn composing(&self) -> bool {
        self.ime.is_some()
    }
    /// Where the text in the input box belongs.
    fn place(&self) -> drafts::Place {
        if self.app.chat.messages.is_empty() {
            drafts::Place::New(self.app.chat.project.clone())
        } else {
            drafts::Place::Chat(self.app.chat.id)
        }
    }
    fn save_drafts(&mut self) {
        let place = self.place();
        self.drafts.put(&place, &self.draft);
        match self.drafts.save() {
            Ok(()) => self.settled(Topic::Drafts),
            Err(_) => self.problem(Topic::Drafts, "草稿未能保存到本机，请检查可用磁盘空间。"),
        }
    }
    fn open(&mut self, kind: Overlay) {
        if self.overlay == Some(Overlay::Settings) {
            self.save_timeout();
        }
        self.error.clear();
        self.ime = None;
        if self.overlay.is_none() {
            // A click on the button that opens a dialog takes the focus first.
            self.refocus = self.set_focus || self.clock - self.draft_seen < 1.;
            self.return_focus = self.last_focus;
        }
        self.prefs = self.app.prefs.clone();
        self.used = self
            .prefs
            .credit_used
            .map(|n| n.to_string())
            .unwrap_or_default();
        if let Overlay::Manage(id) = kind {
            self.title_edit = self
                .app
                .history
                .iter()
                .find(|s| s.id == id)
                .map(|s| s.title.clone())
                .unwrap_or_default();
        }
        if kind != Overlay::File {
            self.selection = None;
        }
        self.focus_filter = match kind {
            Overlay::Find | Overlay::Models | Overlay::QuickFile => true,
            Overlay::Approval => self.app.approval.as_ref().is_some_and(|a| a.question),
            _ => false,
        };
        if kind == Overlay::Approval {
            self.waiting = false;
        }
        if kind == Overlay::Models {
            self.model_filter.clear();
        }
        if kind == Overlay::Settings {
            self.read_rules();
        }
        if kind == Overlay::Templates {
            self.templates.reset();
        }
        if kind == Overlay::Context {
            self.scope_edit = self.app.chat.scope;
        }
        self.overlay = Some(kind);
    }
    fn close(&mut self) {
        let closed = self.overlay.take();
        if closed.is_some() && std::mem::take(&mut self.refocus) {
            self.set_focus = true;
        }
        if closed == Some(Overlay::Settings) {
            self.save_timeout();
            if self.instructions.is_some() {
                self.hint("自定义指令还没有保存，再次打开设置可以继续编辑。");
            }
        }
        self.ime = None;
        self.selection = None;
        self.error.clear();
        self.secret.zeroize();
        self.save_secret = false;
    }
    fn settings(&mut self, ctx: &Context, p: Preferences) -> bool {
        let dark_changed = p.dark != self.app.prefs.dark;
        let result = self.app.settings(p);
        if self.done(result).is_some() {
            if dark_changed {
                theme(ctx, Palette::new(self.app.prefs.dark));
            }
            self.close();
            true
        } else {
            false
        }
    }
    fn change(&mut self, f: impl FnOnce(&mut Controller) -> anyhow::Result<()>) {
        let old = self.app.chat.id;
        let place = self.place();
        self.drafts.put(&place, &self.draft);
        let result = f(&mut self.app);
        if self.done(result).is_some() {
            if old != self.app.chat.id {
                self.draft = self.drafts.get(&self.place());
                self.filter.clear();
                self.search = Default::default();
                self.navigation = Default::default();
                self.set_focus = true;
            }
            self.close();
        }
    }
    fn pick_project(&mut self) {
        if self.busy() {
            self.hint("请等待本轮结束。");
            return;
        }
        self.ask_path(picker::Ask::Project { then_yolo: false });
    }
    fn select_project(&mut self, path: &Path) {
        // Text that cannot be sent without a project is meant for that project.
        // A question for an existing plain conversation stays there.
        let plain = self.app.prefs.mode == Mode::Chat && !self.app.chat.messages.is_empty();
        let from = (self.app.chat.project.is_none() && !plain).then(|| self.place());
        let text = self.draft.clone();
        self.change(|a| a.project(path));
        if let Some(from) = from
            && self.app.chat.project.is_some()
        {
            self.drafts.forget(&from);
            self.draft = drafts::join(std::mem::take(&mut self.draft), &text);
        }
    }
    fn quote(&mut self, t: &str) {
        if !self.draft.trim().is_empty() {
            self.draft.push_str("\n\n");
        }
        self.draft
            .push_str(&format!("> {}\n\n", t.replace('\n', "\n> ")));
        self.set_focus = true;
        self.close();
    }
    fn export(&mut self, id: Uuid) {
        let chat = if self.app.chat.id == id {
            self.app.chat.clone()
        } else {
            let result = self.app.store.get(id, self.app.chat.project.as_deref());
            let Some(chat) = self.done(result) else {
                return;
            };
            chat
        };
        self.ask_path(picker::Ask::Export {
            chat: id,
            text: chat.markdown(),
        });
    }
    fn go(&mut self, url: &str) {
        #[cfg(test)]
        self.opened.push(url.to_owned());
        if !cfg!(test) && open::that_detached(url).is_err() {
            self.alert(Topic::Other, "无法打开系统浏览器。");
        }
    }
    fn start(&mut self) {
        if self.busy() {
            return;
        }
        if !self.app.access.configured() {
            self.open(Overlay::Settings);
            return;
        }
        if self.app.chat.project.is_none() && self.app.prefs.mode != Mode::Chat {
            self.pick_project();
            return;
        }
        if self.draft.trim().is_empty() {
            self.set_focus = true;
            return;
        }
        let place = self.place();
        let result = self.app.send(&self.draft);
        if self.done_for(Topic::Send, result).is_some() {
            self.draft.clear();
            self.drafts.forget(&place);
            self.save_drafts();
            self.navigation.latest();
            self.set_focus = true;
        }
    }
    /// Ask the last question again. The text being drafted stays as it is.
    fn retry(&mut self) {
        if self.busy() {
            return;
        }
        if !self.app.access.configured() {
            self.open(Overlay::Settings);
            return;
        }
        let result = self.app.retry_last();
        if self.done_for(Topic::Send, result).is_some() {
            self.navigation.latest();
        }
    }
    fn import_list(&mut self) {
        let Some(p) = self.app.chat.project.as_deref() else {
            self.pick_project();
            return;
        };
        let result = light_qwen_cloud::import::discover(p);
        if let Some(list) = self.done(result) {
            self.candidates = list;
            self.selected = 0;
            self.open(Overlay::Import);
        }
    }
    fn header(&mut self, ui: &mut Ui, c: Palette, r: Rect) {
        let logo = self.mark.id();
        let h = r.top() + 30.;
        let x = r.left() + 26.;
        if icon(ui, c, pos2(x, h), Glyph::Panel, "展开或收起侧栏") {
            self.rail_visible = !self.rail_visible
        }
        let mut start = x + 28.;
        if !self.rail_visible {
            brand(ui.painter(), logo, rect(start, h - 11., 22., 22.));
            start += 32.;
        }
        let pr = self
            .app
            .chat
            .project
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("工作区");
        let project = short(pr, 14);
        let b = line(ui.painter(), pos2(start, h), &project, 14., false, c.hint);
        let name = format!("当前项目 {project}");
        if hit(ui, b.expand(5.), "project-link", &name)
            .on_hover_text("选择其他项目")
            .clicked()
        {
            self.open(Overlay::Project)
        }
        symbol(
            ui.painter(),
            Glyph::Right,
            b.right_center() + vec2(16., 0.),
            13.,
            c.soft,
        );
        let right = r.right() - 24.;
        if icon(ui, c, pos2(right, h), Glyph::Settings, "设置") {
            self.open(Overlay::Settings);
        }
        if icon(
            ui,
            c,
            pos2(right - 40., h),
            if c.dark { Glyph::Sun } else { Glyph::Moon },
            "切换外观",
        ) {
            let mut p = self.app.prefs.clone();
            p.dark = !p.dark;
            self.settings(ui.ctx(), p);
        }
        let mut end = right - 64.;
        if !self.app.chat.messages.is_empty() {
            if icon(
                ui,
                c,
                pos2(right - 80., h),
                Glyph::Download,
                "导出 Markdown",
            ) {
                self.export(self.app.chat.id);
            }
            if icon(ui, c, pos2(right - 120., h), Glyph::Search, "搜索当前对话") {
                self.open(Overlay::Find);
            }
            end -= 80.;
        }
        if let Some(card) = self.app.undo_preview()
            && !self.busy()
        {
            let id = card.id;
            let count = self.app.undo_count();
            let tip = if count > 1 {
                format!("撤销最近一次文件修改（共 {count} 步）")
            } else {
                "撤销最近一次文件修改".to_owned()
            };
            if icon(ui, c, pos2(end - 14., h), Glyph::Refresh, &tip) {
                self.open(Overlay::Undo(id));
            }
            end -= 40.;
        }
        if !self.rail_visible {
            if icon(ui, c, pos2(end - 14., h), Glyph::Plus, "新对话") {
                self.change(Controller::new_chat);
            }
            end -= 40.;
        }
        let title = rect(b.right() + 32., h - 14., end - b.right() - 35., 28.);
        clipped(ui.painter(), title, &self.app.chat.title, 14., true, c.ink);
        if !self.app.chat.messages.is_empty()
            && hit(
                ui,
                title,
                "title",
                &format!("当前会话 {}", self.app.chat.title),
            )
            .on_hover_text("管理本次会话")
            .clicked()
        {
            self.open(Overlay::Manage(self.app.chat.id))
        }
        ui.painter()
            .hline(r.x_range(), r.top() + 59., Stroke::new(1., c.edge));
    }
    fn main_area(&mut self, ui: &mut Ui, c: Palette, r: Rect) {
        self.header(ui, c, r);
        let w = (r.width() - 70.).clamp(380., 816.).min(r.width() - 26.);
        let x = r.center().x - w / 2.;
        let bottom = r.bottom() - 32.;
        let y = bottom - if r.height() >= 670. { 146. } else { 117. };
        let taken = self.problem_card(ui, c, rect(x, r.top() + 62., w, y - r.top() - 71.));
        let content = rect(x, r.top() + 62., w, y - r.top() - 74. - taken);
        let busy = self.busy();
        if self.app.chat.messages.is_empty() {
            self.welcome(ui, c, content);
        } else if let Some(intent) = transcript::draw(
            ui,
            content,
            c,
            self.mark.id(),
            &self.app.chat,
            busy,
            &mut self.navigation,
        ) {
            match intent {
                transcript::Interaction::Quote(s) => self.quote(&s),
                transcript::Interaction::Branch(index) => {
                    if self.busy() {
                        self.hint("请等待本轮结束后再创建分支。");
                    } else {
                        self.open(Overlay::Branch(self.app.chat.id, index));
                    }
                }
                transcript::Interaction::RetryLast => self.retry(),
                transcript::Interaction::Link(url) => self.show_link(&url),
            }
        }
        self.composer(ui, c, rect(x, y, w, bottom - y));
        self.notice_card(ui, c, rect(x, y - 54. - taken, w, 45.));
    }
    /// Flash the taskbar entry. Asked for once per event, and only when the
    /// system reports that another window has the focus.
    fn attract(&self, ctx: &Context) {
        if ctx.input(|i| i.viewport().focused) == Some(false) {
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                UserAttentionType::Informational,
            ));
        }
    }
    fn tick(&mut self, ctx: &Context) {
        self.app.poll();
        if let Some(e) = self.app.warning.take() {
            self.problem(Topic::Other, e);
        }
        let busy = self.busy();
        if busy {
            ctx.request_repaint_after(Duration::from_millis(42));
        } else if self.was_busy {
            self.stop_asked = None;
            self.ended = ctx.input(|i| i.time);
            self.attract(ctx);
        }
        self.was_busy = busy;
        let current = self.app.approval.as_ref().map(|a| a.id);
        if current != self.seen_approval {
            self.seen_approval = current;
            self.answer.clear();
            self.waiting = current.is_some();
            if current.is_some() {
                self.attract(ctx);
            }
            if self.overlay == Some(Overlay::Approval) {
                self.close();
            }
        }
        let place = self.place();
        self.drafts.put(&place, &self.draft);
        match self.drafts.due() {
            Some(left) if left.is_zero() => self.save_drafts(),
            Some(left) => ctx.request_repaint_after(left),
            None => {}
        }
        self.poll_picker();
        let zoom = ctx.zoom_factor();
        ctx.input(|i| self.window.watch(i.viewport(), zoom));
        match self.window.due() {
            Some(left) if left.is_zero() => self.window.save(),
            Some(left) => ctx.request_repaint_after(left),
            None => {}
        }
        // A hidden window and the second pass of a frame get no new input.
        let time = ctx.input(|i| i.time);
        if time == self.clock {
            return;
        }
        self.clock = time;
        let composing = self.composing();
        self.watch_ime(ctx);
        if self.overlay.is_none() {
            self.last_focus = ctx.memory(|m| m.focused());
        }
        // Typing counts in every input box, not only for the draft.
        let typing = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::Ime(ImeEvent::Commit(_))
                )
            })
        });
        if typing {
            self.typed = time;
        }
        // Wait for a pause in typing, and never replace an open dialog.
        if self.waiting && self.overlay.is_none() && !self.composing() {
            if time - self.typed > 1. {
                // The buttons of every card share their ids. A key meant for
                // the last card must not press one of this card.
                ctx.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id);
                    }
                });
                self.open(Overlay::Approval);
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }
        if self.overlay.is_none()
            && busy
            && !self.app.stopping()
            && !composing
            && !self.composing()
            && ctx.input_mut(take_escape)
        {
            // Esc also takes the focus out of the input box.
            self.set_focus |= time - self.draft_seen < 1.;
            if self.stop_armed() {
                self.stop();
            } else {
                self.stop_asked = Some(time);
                ctx.request_repaint_after(Duration::from_millis(2050));
            }
        }
        if self.overlay.is_none() && !self.composing() {
            let dropped = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_owned())
                    .collect::<Vec<_>>()
            });
            if let [file] = dropped.as_slice() {
                self.preview_file(file);
                return;
            }
            if dropped.len() > 1 {
                self.hint("请一次拖入一个项目文本文件。");
                return;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::O)) {
                self.choose_file();
                return;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
                self.open(Overlay::Find);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
                self.open(Overlay::Models);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::P)) {
                if let Some(root) = &self.app.chat.project
                    && self.app.prefs.mode != Mode::Chat
                {
                    self.finder.start(root, ctx);
                    self.open(Overlay::QuickFile);
                } else {
                    self.hint("请先选择项目并启用文件模式。");
                }
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L)) {
                self.open(Overlay::Context);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::T)) {
                self.open(Overlay::Templates);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)) {
                self.change(Controller::new_chat);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O)) {
                self.pick_project();
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
                self.open(Overlay::Settings);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::B)) {
                self.rail_visible = !self.rail_visible;
            }
        }
    }
    /// Some input methods stay silent when a click ends a composition, so
    /// the state is also dropped with the focus that started it.
    fn watch_ime(&mut self, ctx: &Context) {
        let focused = ctx.memory(|m| m.focused());
        ctx.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Ime(ImeEvent::Preedit { text, .. }) => {
                        self.ime = focused.filter(|_| !text.is_empty());
                    }
                    egui::Event::Ime(ImeEvent::Commit(_))
                    | egui::Event::WindowFocused(false)
                    | egui::Event::PointerButton {
                        button: PointerButton::Primary,
                        pressed: true,
                        ..
                    } => self.ime = None,
                    _ => {}
                }
            }
        });
        if self.ime != focused {
            self.ime = None;
        }
    }
}

fn take_escape(i: &mut InputState) -> bool {
    let before = i.events.len();
    i.events.retain(|e| {
        !matches!(
            e,
            egui::Event::Key {
                key: Key::Escape,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if modifiers.is_none()
        )
    });
    i.events.len() != before
}

impl eframe::App for Desktop {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.tick(ctx);
    }
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.paint(ui);
        self.show_picker(ui.ctx(), frame);
    }
}
impl Desktop {
    fn paint(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let c = Palette::new(self.app.prefs.dark);
        ui.painter().rect_filled(r, 0, c.page);
        if self.overlay.is_none()
            && let Some(id) = self.return_focus.take()
            && !self.set_focus
        {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let side = if !self.rail_visible {
            0.
        } else {
            (r.width() * 0.228).clamp(224., 278.)
        };
        if side > 0. {
            self.rail(ui, c, rect(r.left(), r.top(), side, r.height()));
        }
        self.main_area(
            ui,
            c,
            rect(r.left() + side, r.top(), r.width() - side, r.height()),
        );
        if let Some(kind) = self.overlay {
            self.dialog(ui.ctx(), c, kind);
        }
        #[cfg(debug_assertions)]
        if self.capture.is_some() {
            preview::step(self, ui.ctx());
            return;
        }
        if self.smoke > 0 {
            if self.smoke >= 4 {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
            self.smoke += 1;
            ui.ctx().request_repaint();
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.save_drafts();
        self.window.save();
        self.secret.zeroize();
    }
}
