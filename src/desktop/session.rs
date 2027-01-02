//! Navigation and context controls operate on local text only. No selection
//! here submits a prompt, executes a tool, or mutates the source conversation.
use super::*;
use light_qwen_cloud::{context::MAX_CONTEXT_BYTES, model::Role};
use regex::RegexBuilder;

#[derive(Default)]
pub(super) struct Search {
    pub query: String,
    cached: Option<(Uuid, u64, String)>,
    hits: Vec<(usize, usize, usize)>,
}

impl Search {
    fn update(&mut self, chat: &Conversation, revision: u64) {
        let query = self.query.trim();
        if self
            .cached
            .as_ref()
            .is_some_and(|(id, r, s)| *id == chat.id && *r == revision && s == query)
        {
            return;
        }
        self.hits.clear();
        let matcher = RegexBuilder::new(&regex::escape(query))
            .case_insensitive(true)
            .build()
            .ok();
        for (i, m) in chat.messages.iter().enumerate().rev() {
            if query.is_empty() {
                if m.is_dialogue() {
                    self.hits.push((i, 0, 0));
                }
            } else if let Some(hit) = matcher.as_ref().and_then(|r| r.find(&m.text)) {
                self.hits.push((i, hit.start(), hit.end()));
            }
        }
        self.cached = Some((chat.id, revision, query.into()));
    }
}

fn display_role(role: Role) -> &'static str {
    match role {
        Role::User => "我",
        Role::Assistant => "QwenCloud",
        Role::Tool => "工具",
        Role::Notice => "提示",
    }
}

fn excerpt(text: &str, offset: usize) -> String {
    let start = text[..offset]
        .char_indices()
        .rev()
        .nth(14)
        .map_or(0, |(i, _)| i);
    let preview = short(text[start..].trim(), 110).replace(['\r', '\n', '\t'], " ");
    if start > 0 {
        format!("…{preview}")
    } else {
        preview
    }
}

fn filter_box(ui: &mut Ui, c: Palette, value: &mut String, focus: &mut bool, hint: &str) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 39.), Sense::hover());
    paint_box(ui.painter(), r, 10, c.rail, c.edge);
    symbol(
        ui.painter(),
        Glyph::Search,
        r.left_center() + vec2(19., 0.),
        16.,
        c.hint,
    );
    let field = rect(r.left() + 36., r.top() + 5., r.width() - 73., 30.);
    let mut child = sub(ui, field, "filter");
    let response = child.add(
        TextEdit::singleline(value)
            .char_limit(128)
            .frame(Frame::NONE)
            .hint_text(hint)
            .font(font(14., false))
            .desired_width(field.width()),
    );
    let response = response.accessible_name(hint);
    if std::mem::take(focus) {
        response.request_focus();
    }
    if !value.is_empty()
        && icon(
            ui,
            c,
            r.right_center() - vec2(18., 0.),
            Glyph::X,
            "清除搜索",
        )
    {
        value.clear();
        response.request_focus();
    }
    response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

pub(super) fn list_surface(
    ui: &mut Ui,
    c: Palette,
    selected: bool,
    height: f32,
    name: &str,
) -> (Rect, Response) {
    let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    named(&res, name);
    let bg = if selected {
        c.tint
    } else if hot(&res) {
        c.hover
    } else {
        c.card
    };
    ui.painter().rect_filled(r, 9, bg);
    (r, res.on_hover_cursor(CursorIcon::PointingHand))
}

impl Desktop {
    pub(super) fn find_dialog(&mut self, ui: &mut Ui, c: Palette) {
        let enter = filter_box(
            ui,
            c,
            &mut self.search.query,
            &mut self.focus_filter,
            "搜索消息、代码或工具名称",
        );
        self.search.update(&self.app.chat, self.app.revision);
        let hits = &self.search.hits;
        ui.label(
            RichText::new(if self.search.query.trim().is_empty() {
                format!("最近问答  ·  {} 条消息", hits.len())
            } else {
                format!("{} 条匹配消息  ·  按 Enter 定位最近一条", hits.len())
            })
            .size(13.)
            .color(c.hint),
        );
        let mut target = None;
        if enter && !self.composing() {
            target = hits.first().map(|entry| entry.0);
        }
        let h = (ui.ctx().content_rect().height() - 260.)
            .clamp(174., 363.)
            .min((hits.len().max(2) as f32 * 60.) + 3.);
        ui.allocate_ui(vec2(ui.available_width(), h), |ui| {
            if hits.is_empty() {
                ui.add_space(32.);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("没有匹配消息，试试更短的关键词").color(c.hint));
                });
                return;
            }
            ui.spacing_mut().item_spacing.y = 3.;
            ScrollArea::vertical()
                .id_salt(("hits", &self.search.query))
                .max_height(h)
                .auto_shrink([false, false])
                .show_rows(ui, 57., hits.len(), |ui, range| {
                    for n in range {
                        let (index, start, end) = hits[n];
                        let m = &self.app.chat.messages[index];
                        let name = format!(
                            "{} #{}  {}",
                            display_role(m.role),
                            index + 1,
                            excerpt(&m.text, start)
                        );
                        let (r, response) = list_surface(ui, c, false, 57., &name);
                        let p = ui.painter();
                        line(
                            p,
                            r.left_top() + vec2(10., 15.),
                            display_role(m.role),
                            12.5,
                            true,
                            if m.role == Role::User {
                                c.accent
                            } else {
                                c.hint
                            },
                        );
                        text(
                            p,
                            r.right_top() + vec2(-11., 15.),
                            Align2::RIGHT_CENTER,
                            &format!("#{}    {}", index + 1, local_time(m.at)),
                            12.,
                            false,
                            c.soft,
                        );
                        let area = rect(r.left() + 10., r.top() + 25., r.width() - 24., 27.);
                        let mut job = egui::text::LayoutJob::default();
                        let cut = m.text[..start]
                            .char_indices()
                            .rev()
                            .nth(14)
                            .map_or(0, |(n, _)| n);
                        let prefix = if cut > 0 { "…" } else { "" };
                        let before = format!("{prefix}{}", &m.text[cut..start]);
                        let after = short(&m.text[end..], 110);
                        for (span, matched) in [
                            (before.as_str(), false),
                            (&m.text[start..end], true),
                            (after.as_str(), false),
                        ] {
                            job.append(
                                &span.replace(['\r', '\n', '\t'], " "),
                                0.,
                                egui::TextFormat {
                                    font_id: font(14., matched),
                                    color: if matched { c.accent } else { c.ink },
                                    background: if matched {
                                        c.tint
                                    } else {
                                        Color32::TRANSPARENT
                                    },
                                    ..Default::default()
                                },
                            );
                        }
                        clipped_job(p, area, job, c.ink);
                        if response.clicked() {
                            target = Some(index);
                        }
                    }
                });
        });
        if let Some(i) = target {
            self.navigation
                .locate(&self.app.chat, i, ui.input(|i| i.time));
            self.close();
        }
    }

    pub(super) fn branch_dialog(&mut self, ui: &mut Ui, c: Palette, id: Uuid, index: usize) {
        let chat = &self.app.chat;
        let Some(m) = chat
            .messages
            .get(index)
            .filter(|m| chat.id == id && m.is_dialogue())
        else {
            self.close();
            return;
        };
        let edit = m.role == Role::User;
        let n = chat.messages[..index]
            .iter()
            .filter(|m| m.is_dialogue())
            .count()
            + usize::from(!edit);
        Frame::new()
            .fill(c.rail)
            .inner_margin(14)
            .corner_radius(11)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(format!(
                        "{}   ·   {}",
                        display_role(m.role),
                        local_time(m.at)
                    ))
                    .color(c.hint)
                    .size(12.5),
                );
                ui.label(RichText::new(short(&m.text, 180)).color(c.ink).size(14.));
            });
        ui.add_space(4.);
        ui.label(
            RichText::new(if edit && n == 0 {
                "这条问题会放入新分支的输入框，供你编辑。".to_owned()
            } else if edit {
                format!("保留此前 {n} 条问答，把这条问题放进新分支的输入框。")
            } else {
                format!("复制截至这条回复的 {n} 条问答，从这里继续。")
            })
            .font(font(14., true))
            .color(c.ink),
        );
        ui.label(
            RichText::new(
                "原对话保持不变。新分支单独统计用量，不继承 YOLO 或工具结果，创建时不发送请求。",
            )
            .color(c.hint)
            .size(13.),
        );
        ui.add_space(8.);
        let w = ui.available_width();
        let (bar, _) = ui.allocate_exact_size(vec2(w, 38.), Sense::hover());
        if button(
            ui,
            c,
            rect(bar.left(), bar.top(), 92., 38.),
            "取消",
            None,
            Kind::Border,
        ) {
            self.close();
        }
        if button(
            ui,
            c,
            rect(bar.right() - 154., bar.top(), 154., 38.),
            "创建分支",
            Some(Glyph::Branch),
            Kind::Primary,
        ) {
            let mut draft = None;
            self.change(|app| {
                draft = Some(app.fork(id, index)?);
                Ok(())
            });
            if let Some(value) = draft {
                // A branch without history shares the project's unsent draft.
                self.draft = drafts::join(std::mem::take(&mut self.draft), &value);
                self.set_focus = true;
                self.success("已创建分支。原对话和项目文件保持不变。");
            }
        }
    }

    pub(super) fn context_dialog(&mut self, ui: &mut Ui, c: Palette) {
        ui.label(
            RichText::new("选择下条消息携带的历史。只影响此对话，本机记录始终保留。")
                .size(13.5)
                .color(c.hint),
        );
        let width = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(width, 38.), Sense::hover());
        let n = HistoryScope::CHOICES.len() as f32;
        let cell = (width - 6. * (n - 1.)) / n;
        for (col, scope) in HistoryScope::CHOICES.into_iter().enumerate() {
            let box_rect = rect(r.left() + (cell + 6.) * col as f32, r.top(), cell, 38.);
            if button(
                ui,
                c,
                box_rect,
                scope.label(),
                None,
                if self.scope_edit == scope {
                    Kind::Primary
                } else {
                    Kind::Border
                },
            ) {
                self.scope_edit = scope;
            }
            let id = ui.scope_id().with(scope.label());
            ui.ctx()
                .accesskit_node_builder(id, |n| n.set_toggled((self.scope_edit == scope).into()));
        }
        let info = self.app.chat.context_info(self.scope_edit);
        let bytes = info.bytes + self.draft.trim().len();
        let exceeded = bytes > MAX_CONTEXT_BYTES;
        let tone = if exceeded { c.danger } else { c.accent };
        ui.add_space(4.);
        let (summary, _) = ui.allocate_exact_size(vec2(width, 24.), Sense::hover());
        let carried = format!("携带 {} / {} 条历史问答", info.included, info.available);
        said(ui, summary, accesskit::Role::Label, &carried);
        line(
            ui.painter(),
            summary.left_center(),
            &carried,
            14.,
            true,
            c.ink,
        );
        text(
            ui.painter(),
            summary.right_center(),
            Align2::RIGHT_CENTER,
            &format!(
                "{} / {} 字节 · ~{} tok",
                count(bytes as u64),
                count(MAX_CONTEXT_BYTES as u64),
                count((bytes / 3) as u64)
            ),
            12.5,
            false,
            tone,
        );
        let (bar, _) = ui.allocate_exact_size(vec2(width, 5.), Sense::hover());
        ui.painter().rect_filled(bar, 3, c.rail);
        if bytes > 0 {
            let mut fill = bar;
            fill.set_width(
                (bar.width() * bytes as f32 / MAX_CONTEXT_BYTES as f32).clamp(3., bar.width()),
            );
            ui.painter().rect_filled(fill, 3, tone);
        }
        ui.label(
            RichText::new(if exceeded {
                "超过本地正文上限，请减少携带轮数或缩短草稿。"
            } else {
                "按问答和当前草稿的 UTF-8 字节计，不代表 tokens 或 Credits。"
            })
            .size(12.5)
            .color(if exceeded { c.danger } else { c.hint }),
        );
        let h = (ui.ctx().content_rect().height() - 385.).clamp(100., 242.);
        Frame::new()
            .fill(c.rail)
            .corner_radius(10)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let rows = self.app.chat.messages[info.start..]
                    .iter()
                    .filter(|m| m.is_dialogue())
                    .collect::<Vec<_>>();
                if rows.is_empty() {
                    ui.set_min_height(h);
                    ui.add_space(h / 3.);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("下次只发送当前问题，不携带历史问答。")
                                .size(13.)
                                .color(c.hint),
                        );
                    });
                } else {
                    ScrollArea::vertical()
                        .id_salt(("preview", info.start))
                        .max_height(h)
                        .auto_shrink([false, false])
                        .show_rows(ui, 31., rows.len(), |ui, range| {
                            for i in range {
                                let m = rows[i];
                                let (r, _) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 31.),
                                    Sense::hover(),
                                );
                                let who = if m.role == Role::User {
                                    "我"
                                } else {
                                    "助手"
                                };
                                line(
                                    ui.painter(),
                                    r.left_center() + vec2(3., 0.),
                                    who,
                                    12.,
                                    true,
                                    if m.role == Role::User {
                                        c.accent
                                    } else {
                                        c.hint
                                    },
                                );
                                clipped(
                                    ui.painter(),
                                    rect(r.left() + 43., r.top(), r.width() - 50., r.height()),
                                    &excerpt(&m.text, 0),
                                    13.,
                                    false,
                                    c.ink,
                                );
                            }
                        });
                }
            });
        ui.label(
            RichText::new("这里预览历史问答。旧工具输出和推理内容不带入下一轮。")
                .size(12.5)
                .color(c.hint),
        );
        if self.busy() {
            ui.label("本轮结束后可以修改范围。");
        } else {
            let (r, _) = ui.allocate_exact_size(vec2(width, 39.), Sense::hover());
            if button(ui, c, r, "应用到本对话", Some(Glyph::Check), Kind::Primary) {
                let scope = self.scope_edit;
                self.change(|a| a.set_scope(scope));
            }
        }
    }

    pub(super) fn model_choices(&mut self, ui: &mut Ui, c: Palette) {
        let enter = filter_box(
            ui,
            c,
            &mut self.model_filter,
            &mut self.focus_filter,
            "搜索模型，例如 Qwen4、GLM、Flash",
        );
        let query = self.model_filter.trim().to_lowercase();
        let matches = |id: &str| id.to_lowercase().contains(&query);
        let mut rows = vec![];
        if matches("auto") {
            rows.push(("", "auto"));
        }
        for &m in MODELS.iter().skip(1).filter(|m| matches(m)) {
            let group = if self.app.prefs.favorites.iter().any(|id| id == m) {
                "已收藏"
            } else if m.starts_with("qwen") {
                "Qwen"
            } else if m.starts_with("glm") {
                "GLM"
            } else {
                "DeepSeek"
            };
            rows.push((group, m));
        }
        rows.sort_by_key(|(g, _)| match *g {
            "" => 0,
            "已收藏" => 1,
            "Qwen" => 2,
            "GLM" => 3,
            _ => 4,
        });
        let mut selected = if enter && !self.composing() && !query.is_empty() {
            rows.first().map(|(_, m)| *m)
        } else {
            None
        };
        let mut toggle = None;
        let h = (ui.ctx().content_rect().height() - 260.).clamp(190., 446.);
        ui.spacing_mut().item_spacing.y = 3.;
        ScrollArea::vertical()
            .id_salt(("models", &query))
            .max_height(h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut prev = "";
                if rows.is_empty() {
                    ui.label("没有匹配的模型。");
                }
                for (group, model) in rows {
                    if group != prev {
                        ui.add_space(4.);
                        ui.label(RichText::new(group).size(12.).color(c.soft));
                        prev = group;
                    }
                    let current = self.app.prefs.model == model;
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 39.), Sense::hover());
                    let mut pick = r;
                    if model != "auto" {
                        pick.max.x -= 38.;
                    }
                    let response = hit(ui, pick, ("model", model), model);
                    chosen(&response, current);
                    if current || hot(&response) {
                        ui.painter()
                            .rect_filled(pick, 9, if current { c.tint } else { c.hover });
                    }
                    let tone = if current { c.accent } else { c.ink };
                    symbol(
                        ui.painter(),
                        if current { Glyph::Check } else { Glyph::Model },
                        r.left_center() + vec2(17., 0.),
                        15.,
                        tone,
                    );
                    line(
                        ui.painter(),
                        r.left_center() + vec2(35., 0.),
                        if model == "auto" { "Auto" } else { model },
                        14.,
                        current,
                        tone,
                    );
                    let level = if current {
                        self.app.prefs.thinking
                    } else {
                        self.app
                            .prefs
                            .thinking_by_model
                            .get(model)
                            .copied()
                            .unwrap_or_default()
                    };
                    text(
                        ui.painter(),
                        pick.right_center() - vec2(12., 0.),
                        Align2::RIGHT_CENTER,
                        if model == "auto" {
                            "平台路由"
                        } else {
                            level.label()
                        },
                        12.5,
                        false,
                        if current { tone } else { c.hint },
                    );
                    if response.clicked() {
                        selected = Some(model);
                    }
                    if model != "auto" {
                        let pinned = group == "已收藏";
                        let at = r.right_center() - vec2(18., 0.);
                        let pin = hit(
                            ui,
                            Rect::from_center_size(at, vec2(31., 31.)),
                            ("pin-model", model),
                            &format!("收藏 {model}"),
                        );
                        chosen(&pin, pinned);
                        let pin = pin.on_hover_text(if pinned {
                            "取消收藏"
                        } else {
                            "收藏模型"
                        });
                        if hot(&pin) {
                            ui.painter().circle_filled(at, 15., c.tint);
                        }
                        symbol(
                            ui.painter(),
                            Glyph::Star,
                            at,
                            17.,
                            if pinned || hot(&pin) {
                                c.accent
                            } else {
                                c.soft
                            },
                        );
                        if pinned {
                            ui.painter().circle_filled(at, 2.8, c.accent);
                        }
                        if pin.clicked() {
                            toggle = Some(model);
                        }
                    }
                }
            });
        if let Some(model) = toggle {
            let mut prefs = self.app.prefs.clone();
            let result = prefs
                .toggle_favorite(model)
                .and_then(|_| self.app.settings(prefs));
            self.done(result);
        } else if let Some(model) = selected {
            let mut p = self.app.prefs.clone();
            p.select_model(model);
            self.settings(ui.ctx(), p);
        }
    }
}
