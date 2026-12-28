//! Native, selectable chat history. Markdown is data only. No browser,
//! image loader, URL handler, or raw HTML interpreter is used for messages.
use super::paint::{self, Glyph, Palette, font};
use eframe::egui::{
    cache::{ComputerMut, FrameCache},
    text::{LayoutJob, TextFormat},
    *,
};
use light_qwen_cloud::model::{Conversation, Message, Role, local_time};
use pulldown_cmark::{CodeBlockKind, Event as Md, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::sync::Arc;

pub(super) fn draw(
    ui: &mut Ui,
    rect: Rect,
    c: Palette,
    logo: TextureId,
    chat: &Conversation,
    busy: bool,
) -> Option<String> {
    let mut quote = None;
    let mut pane = paint::sub(ui, rect, ("chat-history", chat.id));
    ScrollArea::vertical()
        .id_salt(("dialogue", chat.id))
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(&mut pane, |ui| {
            let width = ui.available_width();
            let inset = ((width - 800.) / 2.).max(if width < 580. { 17. } else { 30. });
            let content = ui.available_rect_before_wrap().shrink2(vec2(inset, 0.));
            ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
                ui.spacing_mut().item_spacing = vec2(6., 6.);
                ui.set_width(content.width().max(80.));
                ui.add_space(15.);
                for (i, m) in chat.messages.iter().enumerate() {
                    // Keep scrolling smooth on imported conversations. Reserve
                    // the previous height for unchanged offscreen messages.
                    let key = ui.scope_id().with(("height", i));
                    let signature = (
                        content.width().to_bits(),
                        m.text.len(),
                        m.detail.len(),
                        c.dark,
                    );
                    let measured = ui.data(|d| d.get_temp::<((u32, usize, usize, bool), f32)>(key));
                    let start = ui.cursor().min;
                    if let Some((previous, h)) = measured
                        && previous == signature
                        && !ui.is_rect_visible(
                            Rect::from_min_size(start, vec2(content.width(), h)).expand(100.),
                        )
                    {
                        ui.allocate_space(vec2(content.width(), h));
                    } else {
                        let row = ui.push_id(i, |ui| match m.role {
                            Role::User => user(ui, c, m, &mut quote),
                            Role::Assistant => assistant(ui, c, logo, m, &mut quote),
                            Role::Tool => tool(ui, c, m),
                            Role::Notice => notice(ui, c, &m.text),
                        });
                        let h = row.response.rect.height();
                        if measured != Some((signature, h)) {
                            ui.data_mut(|d| d.insert_temp(key, (signature, h)));
                        }
                    }
                    ui.add_space(if m.role == Role::Tool { 1. } else { 10. });
                }
                if busy
                    && chat
                        .messages
                        .last()
                        .is_none_or(|m| m.role != Role::Assistant)
                {
                    ui.horizontal(|ui| {
                        ui.add(Spinner::new().size(14.).color(c.accent));
                        ui.label(
                            RichText::new("正在处理…")
                                .font(font(13., false))
                                .color(c.hint),
                        );
                    });
                }
                ui.add_space(5.);
            });
        });
    quote
}

fn user(ui: &mut Ui, c: Palette, m: &Message, quote: &mut Option<String>) {
    let width = ui.available_width();
    let mut job = LayoutJob::simple(
        m.text.clone(),
        font(15.5, false),
        c.ink,
        (width * 0.81 - 30.).max(80.),
    );
    job.sections[0].format.line_height = Some(24.);
    let galley = ui.painter().layout_job(job);
    let (row, _) = ui.allocate_exact_size(vec2(width, galley.size().y + 22.), Sense::hover());
    let bubble = Rect::from_min_max(
        pos2(row.right() - galley.size().x - 30., row.top()),
        row.max,
    );
    ui.painter().rect_filled(
        bubble,
        CornerRadius {
            nw: 15,
            ne: 5,
            sw: 15,
            se: 15,
        },
        c.tint,
    );
    let mut child = paint::sub(ui, bubble.shrink2(vec2(15., 11.)), "user-content");
    child.add(Label::new(galley).selectable(true));
    toolbar(ui, c, m, quote, None);
}

fn action(
    ui: &mut Ui,
    c: Palette,
    right: Pos2,
    kind: Glyph,
    label: &str,
    hint: &str,
    done: bool,
) -> bool {
    let r = Rect::from_min_size(right - vec2(68., 13.), vec2(68., 26.));
    let response = paint::hit(ui, r, label).on_hover_text(hint);
    let hot = response.hovered() || response.has_focus();
    if hot {
        ui.painter().rect_filled(r, 7, c.hover);
    }
    let color = if done {
        c.good
    } else if hot {
        c.accent
    } else {
        c.hint
    };
    let glyph = if done { Glyph::Check } else { kind };
    let label = if done { "已复制" } else { label };
    let x = r.left() + if done { 5. } else { 11. };
    paint::symbol(ui.painter(), glyph, pos2(x + 7., right.y), 15., color);
    paint::line(
        ui.painter(),
        pos2(x + 19., right.y),
        label,
        12.5,
        false,
        color,
    );
    response.clicked()
}

fn copy(ui: &mut Ui, c: Palette, right: Pos2, text: &str, hint: &str) {
    let key = ui.scope_id().with("copied-until");
    let now = ui.input(|i| i.time);
    let done = ui
        .data(|d| d.get_temp::<f64>(key))
        .is_some_and(|end| end > now);
    if action(ui, c, right, Glyph::Copy, "复制", hint, done) {
        ui.ctx().copy_text(text.to_owned());
        ui.data_mut(|d| d.insert_temp(key, now + 1.4));
        ui.ctx().request_repaint_after_secs(1.45);
    }
}

fn toolbar(
    ui: &mut Ui,
    c: Palette,
    m: &Message,
    quote: &mut Option<String>,
    logo: Option<TextureId>,
) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 27.), Sense::hover());
    let y = r.center().y;
    let time = local_time(m.at);
    let time = time.get(11..).unwrap_or(&time);
    let mut x = r.right();
    if let Some(logo) = logo {
        paint::brand(
            ui.painter(),
            logo,
            Rect::from_center_size(pos2(r.left() + 12., y), Vec2::splat(24.)),
        );
        let name = paint::line(
            ui.painter(),
            pos2(r.left() + 33., y),
            "QwenCloud",
            14.,
            true,
            c.ink,
        );
        if r.width() > 310. {
            paint::line(
                ui.painter(),
                pos2(name.right() + 10., y),
                time,
                12.,
                false,
                c.soft,
            );
        }
    } else {
        paint::text(
            ui.painter(),
            pos2(x - 2., y),
            Align2::RIGHT_CENTER,
            time,
            12.,
            false,
            c.soft,
        );
        x -= 45.;
    }
    copy(ui, c, pos2(x, y), &m.text, "复制整条消息");
    if action(
        ui,
        c,
        pos2(x - 69., y),
        Glyph::Quote,
        "引用",
        "引用到草稿",
        false,
    ) {
        *quote = Some(m.text.clone());
    }
}

fn tool(ui: &mut Ui, c: Palette, m: &Message) {
    let status = if m.text.starts_with("已拒绝")
        || m.text.starts_with("未完成")
        || m.text.starts_with("已阻止")
    {
        c.danger
    } else {
        c.hint
    };
    let expanded_id = ui.scope_id().with("expanded");
    let available = !m.detail.is_empty();
    let mut expanded = available
        && ui
            .data(|d| d.get_temp::<bool>(expanded_id))
            .unwrap_or(false);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::hover());
    let hovered = if available {
        let response = paint::hit(ui, r, "toggle-output").on_hover_text("展开或收起本轮工具输出");
        if response.clicked() {
            expanded = !expanded;
            ui.data_mut(|d| d.insert_temp(expanded_id, expanded));
        }
        response.hovered() || response.has_focus()
    } else {
        false
    };
    let p = ui.painter();
    paint::paint_box(
        p,
        r,
        8,
        if hovered { c.hover } else { c.rail },
        Color32::TRANSPARENT,
    );
    paint::symbol(
        p,
        Glyph::Terminal,
        r.left_center() + vec2(19., 0.),
        16.,
        status,
    );
    let mut body = r;
    body.min.x += 35.;
    body.max.x -= if available { 36. } else { 99. };
    paint::clipped(p, body, &m.text, 13., false, status);
    if available {
        paint::symbol(
            p,
            if expanded {
                Glyph::Chevron
            } else {
                Glyph::Right
            },
            r.right_center() - vec2(18., 0.),
            15.,
            c.hint,
        );
    } else {
        paint::text(
            p,
            r.right_center() - vec2(12., 0.),
            Align2::RIGHT_CENTER,
            "未保存输出",
            12.,
            false,
            c.soft,
        );
    }
    if expanded {
        code(ui, c, "工具输出", &m.detail);
    }
}

fn notice(ui: &mut Ui, c: Palette, text: &str) {
    let tone = if text.contains("已停止") || text.contains("中止") {
        c.hint
    } else {
        c.danger
    };
    Frame::new()
        .fill(tone.gamma_multiply(0.07))
        .inner_margin(Margin::symmetric(13, 10))
        .corner_radius(9)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut format = TextFormat::simple(font(14., false), tone);
            format.line_height = Some(22.);
            ui.add(
                Label::new(LayoutJob::simple_format(text.to_string(), format))
                    .wrap()
                    .selectable(true),
            );
        });
}

fn code(ui: &mut Ui, c: Palette, language: &str, source: &str) {
    Frame::new()
        .stroke(Stroke::new(1., c.edge))
        .fill(c.rail)
        .inner_margin(Margin::symmetric(12, 9))
        .corner_radius(11)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
            let p = ui.painter();
            paint::symbol(
                p,
                Glyph::Terminal,
                r.left_center() + vec2(8., 0.),
                15.,
                c.hint,
            );
            let mut title = r;
            title.min.x += 22.;
            title.max.x -= 75.;
            paint::clipped(p, title, language, 12.5, true, c.hint);
            copy(ui, c, r.right_center(), source, "只复制此段代码或输出");
            let (rule, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
            ui.painter()
                .hline(rule.x_range(), rule.center().y, Stroke::new(1., c.edge));
            let mut fmt = TextFormat::simple(FontId::monospace(13.5), c.ink);
            fmt.line_height = Some(21.);
            let job = LayoutJob::simple_format(
                source.strip_suffix('\n').unwrap_or(source).to_owned(),
                fmt,
            );
            ui.add(Label::new(job).wrap().selectable(true));
        });
}

enum Block {
    Text {
        job: Arc<LayoutJob>,
        indent: u8,
        quoted: bool,
        heading: bool,
    },
    Code {
        language: String,
        source: String,
    },
    Table(Vec<Vec<Arc<LayoutJob>>>),
    Divider,
}

/// Cache only while a reply is actually being rendered. Edits to a streamed
/// reply invalidate that message without keeping a second long-term archive.
#[derive(Default)]
struct Parse;
impl ComputerMut<(&str, bool), Arc<Vec<Block>>> for Parse {
    fn compute(&mut self, (s, dark): (&str, bool)) -> Arc<Vec<Block>> {
        Arc::new(blocks(s, Palette::new(dark)))
    }
}

fn assistant(ui: &mut Ui, c: Palette, logo: TextureId, m: &Message, quote: &mut Option<String>) {
    toolbar(ui, c, m, quote, Some(logo));
    type Cache = FrameCache<Arc<Vec<Block>>, Parse>;
    let parsed = ui.memory_mut(|mem| {
        mem.caches
            .cache::<Cache>()
            .get((m.text.as_str(), c.dark))
            .clone()
    });
    for (i, block) in parsed.iter().enumerate() {
        ui.push_id(("block", i), |ui| match block {
            Block::Text {
                job,
                indent,
                quoted,
                heading,
            } => {
                if *heading && i > 0 {
                    ui.add_space(6.)
                }
                let left = if *quoted { 14 } else { 0 } + *indent as i8 * 14;
                let frame = Frame::new()
                    .inner_margin(Margin {
                        left,
                        ..Default::default()
                    })
                    .show(ui, |ui| {
                        ui.add(Label::new(job.clone()).wrap().selectable(true));
                    });
                if *quoted {
                    let r = frame.response.rect;
                    ui.painter()
                        .vline(r.left() + 1., r.y_range(), Stroke::new(2.5, c.accent));
                }
            }
            Block::Code { language, source } => code(ui, c, language, source),
            Block::Table(rows) => table(ui, c, rows),
            Block::Divider => {
                ui.separator();
            }
        });
    }
}

fn table(ui: &mut Ui, c: Palette, rows: &[Vec<Arc<LayoutJob>>]) {
    let count = rows.first().map_or(0, Vec::len);
    if count == 0 {
        return;
    }
    let width = ui.available_width().max(count as f32 * 102.);
    ScrollArea::horizontal()
        .id_salt("columns")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.;
            for (idx, row) in rows.iter().enumerate() {
                let bg = if idx == 0 { c.rail } else { c.page };
                Frame::new()
                    .fill(bg)
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_width(width - 20.);
                        ui.columns(count, |cols| {
                            for (col, job) in cols.iter_mut().zip(row) {
                                col.add(Label::new(job.clone()).wrap().selectable(true));
                            }
                        });
                    });
                let (r, _) = ui.allocate_exact_size(vec2(width, 1.), Sense::hover());
                ui.painter()
                    .hline(r.x_range(), r.top(), Stroke::new(1., c.edge));
            }
        });
}

#[derive(Default)]
struct Inline {
    bold: usize,
    italic: usize,
    strike: usize,
    link: usize,
    heading: Option<HeadingLevel>,
    quotes: usize,
    table: bool,
    header: bool,
}
impl Inline {
    fn format(&self, c: Palette, code: bool) -> TextFormat {
        let size = match self.heading {
            Some(HeadingLevel::H1) => 21.,
            Some(HeadingLevel::H2) => 18.5,
            Some(_) => 16.5,
            None if self.table => 14.,
            None => 15.5,
        };
        let color = if self.link > 0 || code {
            c.accent
        } else if self.quotes > 0 {
            c.hint
        } else {
            c.ink
        };
        let font = if code {
            FontId::monospace(size - 1.5)
        } else {
            font(size, self.heading.is_some() || self.bold > 0 || self.header)
        };
        let mut fmt = TextFormat::simple(font, color);
        fmt.line_height = Some(if self.table { 22. } else { (size + 9.).round() });
        fmt.italics = self.italic > 0;
        if self.strike > 0 {
            fmt.strikethrough = Stroke::new(1., color)
        }
        if code {
            fmt.background = c.tint;
            fmt.background_margin = Margin::symmetric(3, 1);
            fmt.background_corner_radius = 4.into();
        }
        fmt
    }
}

fn blocks(source: &str, c: Palette) -> Vec<Block> {
    let flags = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
    let mut out = Vec::new();
    let mut fmt = Inline::default();
    let mut line = LayoutJob::default();
    let mut lists = Vec::<Option<u64>>::new();
    let mut code = None::<(String, String)>;
    let mut rows = Vec::<Vec<Arc<LayoutJob>>>::new();
    let mut tr = Vec::new();
    for event in Parser::new_ext(source, flags) {
        if let Some((_, body)) = code.as_mut() {
            match event {
                Md::Text(raw) => body.push_str(&raw),
                Md::End(TagEnd::CodeBlock) => {
                    if let Some((language, source)) = code.take() {
                        out.push(Block::Code { language, source })
                    }
                }
                _ => {}
            }
            continue;
        }
        if !line.text.is_empty()
            && !fmt.table
            && matches!(
                event,
                Md::End(
                    TagEnd::Paragraph
                        | TagEnd::Heading(_)
                        | TagEnd::Item
                        | TagEnd::BlockQuote(_)
                        | TagEnd::HtmlBlock
                ) | Md::Start(
                    Tag::List(_) | Tag::CodeBlock(_) | Tag::BlockQuote(_) | Tag::Table(_)
                ) | Md::Rule
            )
        {
            out.push(Block::Text {
                job: Arc::new(std::mem::take(&mut line)),
                indent: lists.len().min(6) as u8,
                quoted: fmt.quotes > 0,
                heading: fmt.heading.is_some(),
            });
        }
        match event {
            Md::Start(Tag::Heading { level, .. }) => fmt.heading = Some(level),
            Md::End(TagEnd::Heading(_)) => fmt.heading = None,
            Md::Start(Tag::BlockQuote(_)) => fmt.quotes += 1,
            Md::End(TagEnd::BlockQuote(_)) => fmt.quotes = fmt.quotes.saturating_sub(1),
            Md::Start(Tag::Strong) => fmt.bold += 1,
            Md::End(TagEnd::Strong) => fmt.bold = fmt.bold.saturating_sub(1),
            Md::Start(Tag::Emphasis) => fmt.italic += 1,
            Md::End(TagEnd::Emphasis) => fmt.italic = fmt.italic.saturating_sub(1),
            Md::Start(Tag::Strikethrough) => fmt.strike += 1,
            Md::End(TagEnd::Strikethrough) => fmt.strike = fmt.strike.saturating_sub(1),
            Md::Start(Tag::Link { .. } | Tag::Image { .. }) => fmt.link += 1,
            Md::End(TagEnd::Link | TagEnd::Image) => fmt.link = fmt.link.saturating_sub(1),
            Md::Start(Tag::List(n)) => lists.push(n),
            Md::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Md::Start(Tag::Item) => {
                let bullet = if let Some(Some(n)) = lists.last_mut() {
                    let label = format!("{n}.  ");
                    *n = n.saturating_add(1);
                    label
                } else {
                    "•  ".into()
                };
                let mut style = fmt.format(c, false);
                style.color = c.accent;
                line.append(&bullet, 0., style);
            }
            Md::Start(Tag::CodeBlock(kind)) => {
                let language = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("代码").to_owned()
                    }
                    CodeBlockKind::Indented => "代码".into(),
                };
                code = Some((language, String::new()));
            }
            Md::Start(Tag::Table(_)) => fmt.table = true,
            Md::Start(Tag::TableHead) => fmt.header = true,
            Md::End(TagEnd::TableCell) => tr.push(Arc::new(std::mem::take(&mut line))),
            Md::End(TagEnd::TableHead | TagEnd::TableRow) => {
                fmt.header = false;
                rows.push(std::mem::take(&mut tr));
            }
            Md::End(TagEnd::Table) => {
                fmt.table = false;
                out.push(Block::Table(std::mem::take(&mut rows)));
            }
            Md::Text(s) | Md::InlineHtml(s) | Md::Html(s) => {
                line.append(&s, 0., fmt.format(c, false))
            }
            Md::Code(s) => line.append(&s, 0., fmt.format(c, true)),
            Md::SoftBreak | Md::HardBreak => line.append("\n", 0., fmt.format(c, false)),
            Md::TaskListMarker(done) => {
                line.append(if done { "[x] " } else { "[ ] " }, 0., fmt.format(c, true))
            }
            Md::Rule => out.push(Block::Divider),
            _ => {}
        }
    }
    if !line.text.is_empty() {
        out.push(Block::Text {
            job: Arc::new(line),
            indent: 0,
            quoted: false,
            heading: false,
        })
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_keeps_code_and_table_cells_separate() {
        let text = "### 验证\n\n> 一行说明\n\n1. **正文** 与 ~~~\n2. [说明](https://example.invalid)\n\n~~~rust\nlet foo = \"原文\";\n~~~\n\n| 名称 | 数值 |\n| --- | ---: |\n| 长度 | 4 |";
        let parts = blocks(text, Palette::new(false));
        assert!(matches!(parts.first(),Some(Block::Text{heading:true,job,..}) if job.text=="验证"));
        assert!(
            parts
                .iter()
                .any(|p| matches!(p, Block::Text { quoted: true, .. }))
        );
        assert!(parts.iter().any(|p|matches!(p,Block::Code{language,source} if language=="rust" && source=="let foo = \"原文\";\n")));
        assert!(
            parts
                .iter()
                .any(|p| matches!(p,Block::Table(rows) if rows.len()==2 && rows[1][1].text=="4"))
        );
    }

    // Drive egui directly. Its clipboard requests terminate at PlatformOutput,
    // so no OS clipboard, display, user settings or remote service is touched.
    #[test]
    fn copy_code_quote_and_expand_in_narrow_window() {
        let ctx = Context::default();
        let mut fonts = FontDefinitions::default();
        fonts.families.insert(
            FontFamily::Name("heading".into()),
            fonts.families[&FontFamily::Proportional].clone(),
        );
        ctx.set_fonts(fonts);
        let mut chat = Conversation::new(None, "auto");
        let assistant = "**Example**\n\n~~~rust\nlet test = 42;\n~~~";
        chat.messages.push(Message::new(Role::Assistant, assistant));
        let mut tool = Message::new(Role::Tool, "Read src/main.rs");
        tool.detail = "text from the approved read".to_owned();
        chat.messages.push(tool);
        let frame = |events| {
            let viewport = Rect::from_min_size(Pos2::ZERO, vec2(460., 600.));
            let mut quote = None;
            let out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(viewport),
                    events,
                    ..Default::default()
                },
                |ui| {
                    quote = draw(
                        ui,
                        viewport,
                        Palette::new(false),
                        TextureId::Managed(0),
                        &chat,
                        false,
                    );
                },
            );
            let labels = out
                .shapes
                .iter()
                .filter_map(|s| {
                    if let Shape::Text(t) = &s.shape {
                        Some((t.galley.job.text.clone(), t.pos + t.galley.size() * 0.5))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            let mut copied = None;
            for cmd in &out.platform_output.commands {
                match cmd {
                    OutputCommand::CopyText(s) => copied = Some(s.clone()),
                    OutputCommand::OpenUrl(_) => panic!("unexpected URL navigation"),
                    _ => {}
                }
            }
            out.drop_without_applying_deltas();
            (labels, quote, copied)
        };
        let click = |pos| {
            let pointer = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(vec![Event::PointerMoved(pos), pointer(true)]);
            frame(vec![pointer(false)])
        };
        let (labels, _, _) = frame(Vec::new());
        let copies: Vec<_> = labels
            .iter()
            .filter(|(s, _)| s == "复制")
            .map(|(_, p)| *p)
            .collect();
        let pos = |label: &str| labels.iter().find(|(s, _)| s == label).unwrap().1;
        assert_eq!(copies.len(), 2);
        assert_eq!(click(copies[1]).2.as_deref(), Some("let test = 42;\n"));
        assert_eq!(click(copies[0]).2.as_deref(), Some(assistant));
        assert_eq!(click(pos("引用")).1.as_deref(), Some(assistant));
        let expanded = click(pos("Read src/main.rs")).0;
        assert!(
            expanded
                .iter()
                .any(|(s, _)| s == "text from the approved read")
        );
    }
}
