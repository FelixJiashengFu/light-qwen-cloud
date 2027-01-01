//! Ctrl + P. The project is listed on another thread and searched in memory.
use super::*;
use light_qwen_cloud::actions::excerpt;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
};

const ROW: f32 = 37.;
const GAP: f32 = 2.;

type Listing = anyhow::Result<(Vec<String>, bool)>;

#[derive(Default)]
pub(super) struct Finder {
    query: String,
    root: Option<PathBuf>,
    files: Vec<String>,
    partial: bool,
    failed: Option<String>,
    scan: Option<Receiver<Listing>>,
    /// Indices into `files` for this query.
    found: Option<(String, Vec<usize>)>,
    cursor: usize,
    offset: f32,
    page: f32,
}

impl Finder {
    /// The previous list stays usable while the project is listed again.
    pub fn start(&mut self, root: &Path, ctx: &Context) {
        if self.root.as_deref() != Some(root) {
            *self = Self {
                root: Some(root.to_owned()),
                ..Default::default()
            };
        }
        // A list that arrived after the dialog was closed may be old by now.
        self.poll();
        self.query.clear();
        self.found = None;
        self.cursor = 0;
        self.offset = 0.;
        if self.scan.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let (root, ctx) = (root.to_owned(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(excerpt::index(&root));
            ctx.request_repaint();
        });
        self.scan = Some(rx);
    }

    fn poll(&mut self) {
        let Some(scan) = &self.scan else {
            return;
        };
        let listing = match scan.try_recv() {
            Ok(listing) => listing,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("读取项目文件时中断。")),
        };
        self.scan = None;
        match listing {
            Ok((files, partial)) => {
                let current = self.current().map(str::to_owned);
                (self.files, self.partial, self.failed) = (files, partial, None);
                self.found = None;
                self.search();
                // Stay on the same file when the list was refreshed.
                if let Some(at) =
                    current.and_then(|c| self.hits().iter().position(|&i| self.files[i] == c))
                {
                    self.cursor = at;
                }
            }
            Err(e) => self.failed = Some(scrub_error(&e)),
        }
    }

    fn search(&mut self) {
        // The list uses `/`. On Windows people type and paste `\` as well.
        let query = self.query.trim();
        let query = &if cfg!(windows) {
            query.replace('\\', "/")
        } else {
            query.to_owned()
        };
        if self.found.as_ref().is_some_and(|(q, _)| q == query) {
            return;
        }
        let mut hits: Vec<usize> = (0..self.files.len())
            .filter(|&i| excerpt::matches(query, &self.files[i]))
            .collect();
        if !query.is_empty() && !query.contains(['*', '?', '{', '/']) {
            let wanted = query.to_lowercase();
            hits.sort_by_cached_key(|&i| {
                let name = self.files[i].rsplit('/').next().unwrap_or_default();
                match name.to_lowercase().find(&wanted) {
                    Some(0) => 0,
                    Some(_) => 1,
                    None => 2,
                }
            });
        }
        self.found = Some((query.to_owned(), hits));
        self.cursor = 0;
        self.offset = 0.;
    }

    fn hits(&self) -> &[usize] {
        self.found.as_ref().map_or(&[], |(_, hits)| hits)
    }
    fn current(&self) -> Option<&str> {
        self.hits().get(self.cursor).map(|&i| &*self.files[i])
    }

    /// Move the selection and keep it in view.
    fn step(&mut self, by: isize) {
        let last = self.hits().len().saturating_sub(1);
        self.cursor = self.cursor.saturating_add_signed(by).min(last);
        let top = self.cursor as f32 * (ROW + GAP);
        self.offset = self.offset.min(top).max(top + ROW - self.page);
    }

    #[cfg(debug_assertions)]
    pub fn demo(&mut self, query: &str) {
        self.query = query.to_owned();
    }
    #[cfg(test)]
    pub fn ready(&self) -> bool {
        self.scan.is_none()
    }
}

impl Desktop {
    pub(super) fn quick_file_dialog(&mut self, ui: &mut Ui, c: Palette) {
        let Some(root) = self.app.chat.project.clone() else {
            info(ui, c, "请先选择项目文件夹。");
            return;
        };
        let composing = self.composing();
        let finder = &mut self.finder;
        if finder.root.as_ref() != Some(&root) {
            finder.start(&root, ui.ctx());
        }
        finder.poll();
        let id = Id::unique("quick-file");
        let mut enter = false;
        let mut moved = false;
        if !composing && ui.memory(|m| m.has_focus(id)) {
            let page = ((finder.page / (ROW + GAP)) as isize - 1).max(1);
            for (key, by) in [
                (Key::ArrowDown, 1),
                (Key::ArrowUp, -1),
                (Key::PageDown, page),
                (Key::PageUp, -page),
            ] {
                let n = ui.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key));
                if n > 0 {
                    finder.step(by * n as isize);
                    moved = true;
                }
            }
            enter = ui.input_mut(take_enter);
        }
        let field = ui
            .add(
                TextEdit::singleline(&mut finder.query)
                    .id(id)
                    .char_limit(200)
                    .desired_width(f32::INFINITY)
                    .frame(field(c))
                    .hint_text("输入文件名或 glob（例如 *.rs、src/）"),
            )
            .accessible_name("搜索项目文件");
        // Enter that confirmed a word in an input method ends the editing.
        let confirmed = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if std::mem::take(&mut self.focus_filter) || confirmed {
            field.request_focus();
        }
        // Text in an input method is not a query yet.
        if !composing {
            finder.search();
        }
        let hits = finder.hits();
        let listing = finder.scan.is_some();
        let (text, color) = if let Some(why) = &finder.failed {
            (format!("未能读取项目文件。{why}"), c.danger)
        } else if listing && finder.files.is_empty() {
            ("正在读取项目文件…".to_owned(), c.hint)
        } else {
            let total = count(finder.files.len() as u64);
            (
                format!("匹配 {} 个，共 {total} 个文件", count(hits.len() as u64)),
                c.hint,
            )
        };
        let shown = ui.label(RichText::new(&text).size(13.5).color(color));
        // The input keeps the focus, so the selected file is read out here.
        let spoken = match finder.current() {
            Some(file) if moved || !finder.query.is_empty() => format!("{file}，{text}"),
            _ => text,
        };
        announced(
            ui,
            shown.rect,
            "files-found",
            accesskit::Role::Status,
            &spoken,
        );
        if finder.partial {
            ui.label(
                RichText::new(
                    "项目较大或读取较慢，这里只列出了一部分。其余文件可以用 Ctrl + Shift + O 选择。"
                        .replace("Ctrl + Shift + O", if cfg!(target_os = "macos") { "⌘ Shift O" } else { "Ctrl + Shift + O" }),
                )
                .size(13.)
                .color(c.accent),
            );
        }
        let mut chosen = finder.current().filter(|_| enter).map(|rel| root.join(rel));
        let height = (ui.ctx().content_rect().height() - 290.).clamp(120., 330.);
        ui.spacing_mut().item_spacing.y = GAP;
        let mut area = ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, false])
            .id_salt(("quick-file-list", &finder.query));
        if moved {
            area = area.vertical_scroll_offset(finder.offset);
        }
        let out = area.show_rows(ui, ROW, hits.len(), |ui, range| {
            for n in range {
                let rel = &finder.files[hits[n]];
                let current = n == finder.cursor;
                let (r, res) = session::list_surface(ui, c, current, ROW, rel);
                paint::chosen(&res, current);
                let (folder, name) = rel.rsplit_once('/').unwrap_or(("", rel));
                symbol(
                    ui.painter(),
                    Glyph::Book,
                    r.left_center() + vec2(20., 0.),
                    16.,
                    if current { c.accent } else { c.hint },
                );
                let tone = if current { c.accent } else { c.ink };
                let wide = ui
                    .painter()
                    .layout_no_wrap(name.to_owned(), font(14., current), tone)
                    .size()
                    .x
                    .min(r.width() - 52.);
                let at = rect(r.left() + 39., r.top(), wide + 1., ROW);
                clipped(ui.painter(), at, name, 14., current, tone);
                let rest = r.right() - at.right() - 24.;
                if rest > 40. && !folder.is_empty() {
                    clipped(
                        ui.painter(),
                        rect(at.right() + 12., r.top(), rest, ROW),
                        folder,
                        12.5,
                        false,
                        c.soft,
                    );
                }
                if res.on_hover_text(rel).clicked() {
                    chosen = Some(root.join(rel));
                }
            }
        });
        finder.offset = out.state.clamped_offset().y;
        finder.page = out.inner_rect.height();
        if let Some(file) = chosen {
            self.preview_file(&file);
        }
    }
}
