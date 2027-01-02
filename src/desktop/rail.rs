use super::*;
impl Desktop {
    pub(super) fn rail(&mut self, ui: &mut Ui, c: Palette, r: Rect) {
        let (l, t, w, b) = (r.left(), r.top(), r.width(), r.bottom());
        let x = l + 15.;
        let wide = w - 30.;
        ui.painter().rect_filled(r, 0, c.rail);
        ui.painter()
            .vline(r.right(), r.y_range(), Stroke::new(1., c.edge));
        brand(
            ui.painter(),
            self.mark.id(),
            rect(x + 3., t + 19., 31., 31.),
        );
        line(
            ui.painter(),
            pos2(x + 44., t + 34.),
            "Light QwenCloud",
            18.,
            true,
            c.ink,
        );

        let start = rect(x, t + 76., wide, 40.);
        let res = hit(ui, start, "new-conversation", "新对话");
        paint_box(
            ui.painter(),
            start,
            10,
            if hot(&res) { hex(0x5731d3) } else { c.action },
            Color32::TRANSPARENT,
        );
        symbol(
            ui.painter(),
            Glyph::Plus,
            pos2(x + 20., start.center().y),
            19.,
            Color32::WHITE,
        );
        line(
            ui.painter(),
            pos2(x + 39., start.center().y),
            "新对话",
            14.,
            true,
            Color32::WHITE,
        );
        text(
            ui.painter(),
            start.right_center() - vec2(12., 0.),
            Align2::RIGHT_CENTER,
            if cfg!(target_os = "macos") {
                "⌘ N"
            } else {
                "Ctrl N"
            },
            12.,
            false,
            Color32::from_white_alpha(208),
        );
        if res.clicked() {
            self.change(Controller::new_chat);
        }
        let import = rect(x, t + 123., wide, 36.);
        let res = hit(ui, import, "import-cli", "导入 Qwen Code")
            .on_hover_text("从本机 Qwen Code 导入当前项目的对话正文");
        if hot(&res) {
            ui.painter().rect_filled(import, 8, c.hover);
        }
        symbol(
            ui.painter(),
            Glyph::Import,
            pos2(x + 20., import.center().y),
            17.,
            c.hint,
        );
        line(
            ui.painter(),
            pos2(x + 39., import.center().y),
            "导入 Qwen Code",
            14.,
            false,
            c.ink,
        );
        if res.clicked() {
            self.import_list();
        }

        let y = t + 187.;
        line(
            ui.painter(),
            pos2(x + 6., y),
            "当前项目",
            12.5,
            true,
            c.soft,
        );
        let folder = rect(x, y + 15., wide, 50.);
        let path = self.app.chat.project.as_ref();
        let project = path
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("选择文件夹");
        let display = path
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "在可信任的文件夹中开始".into());
        let res = hit(ui, folder, "folder", &format!("当前项目 {project}")).on_hover_text(&display);
        paint_box(
            ui.painter(),
            folder,
            10,
            if hot(&res) { c.hover } else { c.card },
            c.edge,
        );
        symbol(
            ui.painter(),
            Glyph::Folder,
            pos2(x + 21., folder.center().y),
            19.,
            c.accent,
        );
        if path.is_some() {
            clipped(
                ui.painter(),
                rect(x + 39., y + 19., wide - 62., 22.),
                project,
                14.,
                true,
                c.ink,
            );
            // Read from a background query. Starting Git here would block
            // every frame.
            let git = self.app.git_summary();
            if self.app.git_loading() {
                ui.ctx().request_repaint_after(Duration::from_millis(150));
            }
            let sub_meta = if let Some(git) = git
                && !git.branch.is_empty()
            {
                let dirty_mark = if git.dirty { " *" } else { "" };
                format!("{}{dirty_mark} · {}", git.branch, display)
            } else {
                display.clone()
            };
            clipped(
                ui.painter(),
                rect(x + 39., y + 40., wide - 62., 20.),
                &sub_meta,
                11.5,
                false,
                c.soft,
            );
        } else {
            line(
                ui.painter(),
                pos2(x + 39., folder.center().y),
                project,
                14.,
                false,
                c.ink,
            );
        }
        symbol(
            ui.painter(),
            Glyph::Chevron,
            folder.right_center() - vec2(18., 0.),
            14.,
            c.soft,
        );
        if res.clicked() {
            if self.app.prefs.projects.is_empty() {
                self.pick_project()
            } else {
                self.open(Overlay::Project)
            }
        }

        let label = t + 285.;
        line(
            ui.painter(),
            pos2(x + 6., label),
            "会话记录",
            12.5,
            true,
            c.soft,
        );
        let count = self.app.history.len();
        if count != 0 {
            line(
                ui.painter(),
                pos2(x + 65., label),
                &count.to_string(),
                12.,
                false,
                c.soft,
            );
        }
        let bottom = b - 156.;
        let mut top = label + 18.;
        if count > 0 {
            let search = rect(x, top, wide, 32.);
            paint_box(ui.painter(), search, 8, c.card, c.edge);
            symbol(
                ui.painter(),
                Glyph::Search,
                pos2(x + 15., top + 16.),
                15.,
                c.soft,
            );
            let area = rect(x + 30., top + 5., wide - 38., 25.);
            let mut child = sub(ui, area, "history-search");
            child
                .add(
                    TextEdit::singleline(&mut self.filter)
                        .desired_width(area.width())
                        .font(font(13., false))
                        .frame(Frame::NONE)
                        .hint_text("搜索标题或摘要"),
                )
                .accessible_name("搜索会话记录");
            top += 40.;
        }

        let area = rect(x - 4., top, wide + 8., bottom - top);
        if count == 0 {
            if area.height() > 64. {
                let y = top + 25.;
                symbol(ui.painter(), Glyph::Clock, pos2(x + 15., y), 15., c.soft);
                line(
                    ui.painter(),
                    pos2(x + 30., y),
                    "发送后自动保存在本机",
                    12.5,
                    false,
                    c.soft,
                );
            }
        } else {
            let mut list = sub(ui, area, "history");
            let filter = self.filter.to_lowercase();
            let mut manage = None;
            let mut resume = None;
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt(("recents", self.app.chat.project.clone()))
                .show(&mut list, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    let mut shown = 0;
                    for item in self.app.history.iter().filter(|s| {
                        filter.is_empty()
                            || s.title.to_lowercase().contains(&filter)
                            || s.snippet.to_lowercase().contains(&filter)
                            || s.model.to_lowercase().contains(&filter)
                    }) {
                        shown += 1;
                        let (row, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
                        if !ui.is_rect_visible(row) {
                            continue;
                        }
                        let hot = ui.rect_contains_pointer(row);
                        let current = self.app.chat.id == item.id;
                        let show_more = hot || current;
                        let active = rect(
                            row.left(),
                            row.top(),
                            row.width() - if show_more { 36. } else { 0. },
                            row.height(),
                        );
                        let res = hit(ui, active, ("chat", item.id), &item.title);
                        chosen(&res, current);
                        let hot = hot || res.has_focus();
                        let res = res.on_hover_text(format!(
                            "{}\n{} · {}",
                            item.title,
                            item.model,
                            local_time(item.updated)
                        ));
                        if current || hot {
                            ui.painter().rect_filled(
                                row,
                                8,
                                if current { c.tint } else { c.hover },
                            );
                        }
                        let fg = if current { c.accent } else { c.ink };
                        symbol(
                            ui.painter(),
                            if item.pinned { Glyph::Pin } else { Glyph::Chat },
                            row.left_center() + vec2(18., 0.),
                            15.,
                            if current { fg } else { c.soft },
                        );
                        clipped(
                            ui.painter(),
                            rect(
                                row.left() + 34.,
                                row.top(),
                                active.width() - 40.,
                                row.height(),
                            ),
                            &item.title,
                            13.5,
                            current,
                            fg,
                        );
                        if res.clicked() {
                            resume = Some(item.id);
                        }
                        if show_more
                            && ui
                                .push_id(item.id.to_string(), |ui| {
                                    icon(
                                        ui,
                                        c,
                                        row.right_center() - vec2(18., 0.),
                                        Glyph::Dots,
                                        "管理会话",
                                    )
                                })
                                .inner
                        {
                            manage = Some(item.id);
                        }
                    }
                    if shown == 0 {
                        ui.label(RichText::new("  没有匹配的会话").color(c.soft).size(13.));
                    }
                });
            if let Some(id) = resume {
                self.change(|a| a.resume(id));
            }
            if let Some(id) = manage {
                self.open(Overlay::Manage(id));
            }
        }

        let used = self.app.prefs.credit_used;
        let meter = if let Some(val) = used {
            format!("已记 {} Credits", crate_count(val))
        } else {
            format!(
                "本会话  {} tokens",
                crate_count(self.app.chat.usage.total())
            )
        };
        let plan = rect(x, b - 144., wide, 79.);
        let res = hit(ui, plan, "plan", &format!("Token Plan，{meter}"))
            .on_hover_text("管理本机用量与 Token Plan 额度");
        paint_box(
            ui.painter(),
            plan,
            12,
            if hot(&res) { c.tint } else { c.card },
            c.edge,
        );
        let y = plan.top() + 21.;
        symbol(ui.painter(), Glyph::Layers, pos2(x + 21., y), 17., c.accent);
        let rr = line(
            ui.painter(),
            pos2(x + 36., y),
            "Token Plan",
            14.5,
            true,
            c.ink,
        );
        let limit = self.app.prefs.credit_limit;
        if let Some((name, _)) = PLANS.iter().find(|(_, n)| *n == limit) {
            let width = name.len() as f32 * 7.2 + 13.;
            let tier = rect(rr.right() + 7., y - 9., width, 19.);
            paint_box(ui.painter(), tier, 6, c.tint, Color32::TRANSPARENT);
            text(
                ui.painter(),
                tier.center(),
                Align2::CENTER_CENTER,
                name,
                11.8,
                true,
                c.accent,
            );
        }
        symbol(
            ui.painter(),
            Glyph::Right,
            pos2(plan.right() - 17., y),
            14.,
            c.soft,
        );
        clipped(
            ui.painter(),
            rect(x + 13., y + 11., wide - 26., 26.),
            &meter,
            12.5,
            false,
            c.hint,
        );
        let bar = rect(x + 14., plan.bottom() - 14., wide - 28., 4.);
        ui.painter().rect_filled(bar, 2, c.edge);
        if let Some(val) = used {
            let ratio = (val as f32 / self.app.prefs.credit_limit as f32).clamp(0., 1.);
            if ratio > 0. {
                ui.painter().rect_filled(
                    rect(bar.left(), bar.top(), bar.width() * ratio, 4.),
                    2,
                    if ratio >= 0.9 { c.danger } else { c.action },
                );
            }
        }
        if res.clicked() {
            self.open(Overlay::Usage);
        }
        let footer = rect(x, b - 53., wide, 40.);
        let yes = self.app.access.configured();
        let state = if yes {
            "已配置专属密钥"
        } else {
            "未设置密钥"
        };
        let res = hit(ui, footer, "footer", state);
        if hot(&res) {
            ui.painter().rect_filled(footer, 9, c.hover);
        }
        let col = if yes { c.good } else { c.soft };
        ui.painter().circle_filled(pos2(x + 12., b - 33.), 4., col);
        line(
            ui.painter(),
            pos2(x + 26., b - 33.),
            state,
            12.8,
            false,
            c.hint,
        );
        symbol(
            ui.painter(),
            Glyph::Key,
            pos2(footer.right() - 16., b - 33.),
            17.,
            c.hint,
        );
        if res.clicked() {
            self.open(Overlay::Settings);
        }
    }
}
use light_qwen_cloud::model::{PLANS, count as crate_count};
