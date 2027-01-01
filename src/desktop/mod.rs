mod composer;
mod dialogs;
mod excerpt;
mod paint;
#[cfg(debug_assertions)]
mod preview;
mod rail;
mod session;
#[cfg(test)]
mod tests;
mod transcript;

use eframe::egui::{self, *};
use light_qwen_cloud::{
    cloud::scrub_error,
    controller::Controller,
    import::Candidate,
    model::*,
    storage::{Store, export_new},
};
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
}
pub struct Desktop {
    app: Controller,
    mark: TextureHandle,
    overlay: Option<Overlay>,
    rail_visible: bool,
    draft: String,
    drafts: std::collections::HashMap<Uuid, String>,
    filter: String,
    quick_file_query: String,
    /// Files matching the query they were listed for.
    quick_files: Option<(String, Vec<String>)>,
    navigation: transcript::Navigation,
    search: session::Search,
    selection: Option<excerpt::Selection>,
    model_filter: String,
    scope_edit: HistoryScope,
    focus_filter: bool,
    secret: String,
    save_secret: bool,
    prefs: Preferences,
    used: String,
    title_edit: String,
    answer: String,
    candidates: Vec<Candidate>,
    selected: usize,
    seen_approval: Option<Uuid>,
    notice: Option<(String, bool, Instant)>,
    error: String,
    set_focus: bool,
    ime: bool,
    smoke: u32,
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
        let desktop = Self {
            app,
            mark,
            prefs,
            overlay: None,
            rail_visible: true,
            draft: String::new(),
            drafts: Default::default(),
            filter: String::new(),
            quick_file_query: String::new(),
            quick_files: None,
            navigation: Default::default(),
            search: Default::default(),
            selection: None,
            model_filter: String::new(),
            scope_edit: HistoryScope::All,
            focus_filter: false,
            secret: String::new(),
            save_secret: false,
            used: String::new(),
            title_edit: String::new(),
            answer: String::new(),
            candidates: Vec::new(),
            selected: 0,
            seen_approval: None,
            notice: None,
            error: String::new(),
            set_focus: false,
            ime: false,
            smoke: if smoke { 1 } else { 0 },
            #[cfg(debug_assertions)]
            capture: None,
        };
        #[cfg(debug_assertions)]
        if smoke {
            let mut preview_app = desktop;
            preview::configure(&mut preview_app, ctx);
            return Ok(preview_app);
        }
        Ok(desktop)
    }
    fn alert(&mut self, text: impl Into<String>, bad: bool) {
        if bad && self.overlay.is_some() {
            self.error = text.into();
        } else {
            self.notice = Some((text.into(), bad, Instant::now()));
        }
    }
    fn done<T>(&mut self, result: anyhow::Result<T>) -> Option<T> {
        match result {
            Ok(v) => Some(v),
            Err(e) => {
                self.alert(scrub_error(&e), true);
                None
            }
        }
    }
    fn open(&mut self, kind: Overlay) {
        self.error.clear();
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
        self.focus_filter = matches!(kind, Overlay::Find | Overlay::Models | Overlay::QuickFile);
        if kind == Overlay::Models {
            self.model_filter.clear();
        }
        if kind == Overlay::QuickFile {
            self.quick_file_query.clear();
            self.quick_files = None;
        }
        if kind == Overlay::Context {
            self.scope_edit = self.app.chat.scope;
        }
        self.overlay = Some(kind);
    }
    fn close(&mut self) {
        self.overlay = None;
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
        let result = f(&mut self.app);
        if self.done(result).is_some() {
            if old != self.app.chat.id {
                let text = std::mem::take(&mut self.draft);
                if !text.trim().is_empty()
                    && self.drafts.len() < 50
                    && !light_qwen_cloud::access::has_plan_key(&text)
                {
                    self.drafts.insert(old, text);
                }
                self.draft = self.drafts.remove(&self.app.chat.id).unwrap_or_default();
                self.filter.clear();
                self.search = Default::default();
                self.navigation = Default::default();
                self.set_focus = true;
            }
            self.close();
        }
    }
    fn pick_project(&mut self) {
        if self.app.busy() {
            self.alert("请等待本轮结束。", true);
            return;
        }
        let mut d = rfd::FileDialog::new().set_title("选择信任的项目文件夹");
        if let Some(p) = &self.app.chat.project {
            d = d.set_directory(p)
        }
        if let Some(path) = d.pick_folder() {
            self.select_project(&path);
        }
    }
    fn select_project(&mut self, path: &Path) {
        let draft = if self.app.chat.project.is_none() {
            Some(self.draft.clone())
        } else {
            None
        };
        self.change(|a| a.project(path));
        if let Some(d) = draft
            && self.app.chat.project.is_some()
        {
            self.draft = d;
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
        let name = format!(
            "QwenCloud-{}-{}.md",
            chrono::Local::now().format("%Y%m%d-%H%M"),
            &id.to_string()[..8]
        );
        if let Some(path) = rfd::FileDialog::new()
            .set_title("导出对话正文")
            .add_filter("Markdown", &["md"])
            .set_file_name(name)
            .save_file()
            && self.done(export_new(&path, &chat.markdown())).is_some()
        {
            self.close();
            self.alert("已导出 Markdown。", false);
        }
    }
    fn go(&mut self, url: &'static str) {
        if open::that_detached(url).is_err() {
            self.alert("无法打开系统浏览器。", true);
        }
    }
    fn start(&mut self) {
        if self.app.busy() {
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
        let result = self.app.send(&self.draft);
        if self.done(result).is_some() {
            self.draft.clear();
            self.navigation.latest(&self.app.chat);
            self.set_focus = true;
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
        if hit(ui, b.expand(5.), "project-link")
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
            && !self.app.busy()
        {
            let id = card.id;
            let count = self.app.undo_count();
            let tip = if count > 1 {
                format!("撤销最近一次文本替换（共 {count} 步）")
            } else {
                "撤销最近一次文本替换".to_owned()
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
            && hit(ui, title, "title")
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
        let content = rect(x, r.top() + 62., w, y - r.top() - 74.);
        if self.app.chat.messages.is_empty() {
            self.welcome(ui, c, content);
        } else if let Some(intent) = transcript::draw(
            ui,
            content,
            c,
            self.mark.id(),
            &self.app.chat,
            self.app.busy(),
            &mut self.navigation,
        ) {
            match intent {
                transcript::Interaction::Quote(s) => self.quote(&s),
                transcript::Interaction::Branch(index) => {
                    if self.app.busy() {
                        self.alert("请等待本轮结束后再创建分支。", true);
                    } else {
                        self.open(Overlay::Branch(self.app.chat.id, index));
                    }
                }
                transcript::Interaction::RetryLast => {
                    if !self.app.busy()
                        && let Some(prev) = self.app.last_user_prompt().map(str::to_owned)
                    {
                        self.draft = prev;
                        self.start();
                    }
                }
            }
        }
        self.composer(ui, c, rect(x, y, w, bottom - y));
        if let Some((message, bad, start)) = &self.notice {
            if start.elapsed() > Duration::from_secs(6) {
                self.notice = None;
                return;
            }
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            let near = rect(x, y - 54., w, 45.);
            let col = if *bad { c.danger } else { c.good };
            paint_box(ui.painter(), near, 10, c.card, col.gamma_multiply(0.45));
            clipped(
                ui.painter(),
                near.shrink2(vec2(13., 6.)),
                message,
                14.,
                false,
                col,
            );
            if hit(ui, near, "hide-hint").on_hover_text(message).clicked() {
                self.notice = None
            }
        }
    }
    fn tick(&mut self, ctx: &Context) {
        self.app.poll();
        if let Some(e) = self.app.warning.take() {
            self.alert(e, true);
        }
        if self.app.busy() {
            ctx.request_repaint_after(Duration::from_millis(42));
        }
        let current = self.app.approval.as_ref().map(|a| a.id);
        if current != self.seen_approval {
            self.seen_approval = current;
            self.answer.clear();
            if current.is_some() {
                self.open(Overlay::Approval);
            } else if self.overlay == Some(Overlay::Approval) {
                self.close();
            }
        }
        ctx.input(|i| {
            for e in &i.events {
                if let egui::Event::Ime(ime) = e {
                    self.ime = matches!(ime,ImeEvent::Preedit{text,..} if !text.is_empty());
                }
            }
        });
        if self.overlay.is_none() && !self.ime {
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
                self.alert("请一次拖入一个项目文本文件。", true);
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
                if self.app.chat.project.is_some() && self.app.prefs.mode != Mode::Chat {
                    self.open(Overlay::QuickFile);
                } else {
                    self.alert("请先选择项目并启用文件模式。", true);
                }
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L)) {
                self.open(Overlay::Context);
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
}

impl eframe::App for Desktop {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.tick(ctx);
    }
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.paint(ui);
    }
}
impl Desktop {
    fn paint(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let c = Palette::new(self.app.prefs.dark);
        ui.painter().rect_filled(r, 0, c.page);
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
        self.secret.zeroize();
    }
}
