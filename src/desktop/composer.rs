use super::*;

impl Desktop {
    pub(super) fn welcome(&mut self, ui: &mut Ui, c: Palette, r: Rect) {
        let need_key = !self.app.access.configured();
        let need_folder = self.app.chat.project.is_none() && self.app.prefs.mode != Mode::Chat;
        let compact = r.height() < 375.;
        let w = r.width().min(532.);
        let center = r.center().x;
        let x = center - w / 2.;
        let top = r.center().y - if compact { 110. } else { 142. };
        let mark_y = top + if compact { 29. } else { 38. };
        let side = if compact { 48. } else { 62. };
        let p = ui.painter().with_clip_rect(r);
        wave(&p, c, center, mark_y, w.min(460.));
        brand(
            &p,
            self.mark.id(),
            Rect::from_center_size(pos2(center, mark_y), Vec2::splat(side)),
        );
        let title = if need_key {
            "连接 QwenCloud"
        } else if need_folder {
            "选择一个项目"
        } else {
            "今天想做点什么？"
        };
        let y = mark_y + if compact { 51. } else { 72. };
        text(
            &p,
            pos2(center, y),
            Align2::CENTER_CENTER,
            title,
            if compact { 23. } else { 28. },
            true,
            c.ink,
        );
        let key_hint = if need_key && !self.secret.trim().is_empty() {
            Some(light_qwen_cloud::access::checked(&self.secret).map(|_| ()))
        } else {
            None
        };
        let caption = if let Some(check) = &key_hint {
            match check {
                Ok(()) => "格式已识别，首次发送任务时才会在线验证。",
                Err(_) => "请核对完整密钥，点击「使用密钥」查看具体原因。",
            }
        } else if need_key {
            "使用新加坡区 Token Plan 的专属密钥开始编程"
        } else if need_folder {
            "选择可信任的文件夹，或切换到仅对话模式"
        } else if self.app.prefs.mode == Mode::Chat {
            "当前为仅对话模式，不会读取本地项目"
        } else {
            "输入任务，或从下方选择一个起点"
        };
        text(
            &p,
            pos2(center, y + 33.),
            Align2::CENTER_CENTER,
            caption,
            14.5,
            false,
            if matches!(key_hint, Some(Ok(()))) {
                c.good
            } else {
                c.hint
            },
        );
        let y = y + if compact { 59. } else { 73. };
        if need_key {
            let row = rect(x, y, w, 48.);
            let key_id = Id::unique("first-secret");
            let active = ui.memory(|m| m.has_focus(key_id));
            paint_box(&p, row, 12, c.card, if active { c.accent } else { c.bar });
            symbol(&p, Glyph::Key, pos2(x + 23., row.center().y), 19., c.soft);
            let mut child = sub(
                ui,
                rect(x + 42., y + 10., w - 177., 31.),
                "first-secret-input",
            );
            let res = child.add(
                TextEdit::singleline(&mut self.secret)
                    .id(key_id)
                    .desired_width(w - 179.)
                    .password(true)
                    .hint_text("sk-sp-… 或 sk-spd-…")
                    .font(font(16., false))
                    .frame(Frame::NONE),
            );
            let res = res.accessible_name("Token Plan 专属密钥");
            if res.changed() {
                self.settled(Topic::Key);
            }
            if !self.secret.is_empty()
                && icon(
                    ui,
                    c,
                    pos2(row.right() - 112., row.center().y),
                    Glyph::X,
                    "清空密钥输入框",
                )
            {
                self.secret.zeroize();
                self.settled(Topic::Key);
                res.request_focus();
            }
            let go = button(
                ui,
                c,
                rect(row.right() - 91., y + 6., 85., 36.),
                "使用密钥",
                None,
                Kind::Primary,
            );
            if go
                || (res.lost_focus()
                    && ui.input(|i| i.key_pressed(Key::Enter))
                    && !self.composing())
            {
                self.save_key();
            }
            if cfg!(any(windows, target_os = "macos")) {
                let mut check = sub(ui, rect(x + 2., y + 58., w - 140., 31.), "remember");
                check
                    .add(Checkbox::new(
                        &mut self.save_secret,
                        RichText::new(if cfg!(target_os = "macos") {
                            "保存到系统钥匙串"
                        } else {
                            "在本机加密保存"
                        })
                        .size(13.)
                        .color(c.hint),
                    ))
                    .on_hover_text("只保存桌面版的密钥。未勾选时只在本次运行中使用。");
            } else {
                line(
                    &p,
                    pos2(x + 2., y + 73.),
                    "仅在本次运行中保存",
                    13.,
                    false,
                    c.hint,
                );
            }
            if link(ui, c, row.right() - 102., y + 73., "获取专属密钥", KEY_PAGE) {
                self.go(KEY_PAGE);
            }
        } else if need_folder {
            let start = center - 162.;
            if button(
                ui,
                c,
                rect(start, y, 173., 43.),
                "选择项目文件夹",
                Some(Glyph::Folder),
                Kind::Primary,
            ) {
                self.pick_project();
            }
            if button(
                ui,
                c,
                rect(start + 184., y, 140., 43.),
                "仅对话",
                Some(Glyph::Chat),
                Kind::Border,
            ) {
                let mut prefs = self.app.prefs.clone();
                prefs.mode = Mode::Chat;
                self.settings(ui.ctx(), prefs);
            }
        } else {
            let chat = self.app.prefs.mode == Mode::Chat;
            let items = if chat {
                [
                    (
                        Glyph::Book,
                        "解释代码",
                        "请逐步解释下面这段代码的行为，特别指出边界情况。\n\n",
                    ),
                    (
                        Glyph::Branch,
                        "设计算法",
                        "根据以下需求设计一个算法，说明复杂度和测试思路。\n\n",
                    ),
                    (
                        Glyph::Terminal,
                        "分析报错",
                        "分析以下报错，给出最小修复方案和验证步骤。\n\n",
                    ),
                ]
            } else {
                [
                    (
                        Glyph::Folder,
                        "了解项目",
                        "请先查看项目结构，说明主要入口、技术栈和本地运行方式。只读分析，不要改动文件。",
                    ),
                    (
                        Glyph::Branch,
                        "审查改动",
                        "请审查当前 Git 改动，按影响列出具体问题、文件位置和复现方法。先不要修改文件。",
                    ),
                    (
                        Glyph::Terminal,
                        "补充测试",
                        "请查看项目测试结构，找出缺少覆盖的一项关键行为，先给出测试方案，等我确认后再实现。",
                    ),
                ]
            };
            let width = (w - 20.) / 3.;
            for (i, (g, name, prompt)) in items.iter().enumerate() {
                if button(
                    ui,
                    c,
                    rect(x + (width + 10.) * i as f32, y, width, 44.),
                    name,
                    Some(*g),
                    Kind::Border,
                ) {
                    if !self.draft.is_empty() {
                        self.draft.push('\n');
                    }
                    self.draft.push_str(prompt);
                    self.set_focus = true;
                }
            }
        }
    }
    pub(super) fn save_key(&mut self) {
        if self.secret.trim().is_empty() {
            self.hint("请输入 Token Plan 专属密钥。");
            return;
        }
        let result = self.app.key(&self.secret, self.save_secret);
        if self.done_for(Topic::Key, result).is_some() {
            self.close();
            self.success("已识别 Token Plan 格式，首次发送时由服务端验证。");
        }
    }

    pub(super) fn composer(&mut self, ui: &mut Ui, c: Palette, r: Rect) {
        let busy = self.busy();
        // Undo history belongs to one conversation as well.
        let draft_id = Id::unique(("user-draft", self.app.chat.id));
        let focused = ui.memory(|m| m.has_focus(draft_id));
        if focused {
            self.draft_seen = self.clock;
        }
        let p = ui.painter().clone();
        let outline = if focused {
            c.accent.gamma_multiply(0.72)
        } else {
            c.bar
        };
        if !c.dark {
            for n in (1..=8).rev() {
                let spread = n as f32;
                p.rect_filled(
                    r.expand(spread).translate(vec2(0., 3.)),
                    17 + n,
                    Color32::from_rgba_unmultiplied(34, 14, 104, 2),
                );
            }
        }
        paint_box(&p, r, 18, c.card, outline);
        let x = r.left() + 17.;
        let y = r.bottom() - 26.;
        let input_r = rect(x, r.top() + 14., r.width() - 62., r.height() - 63.);
        let mut editor = sub(ui, input_r, "editor");
        let mut pressed = false;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("draft-scroll")
            .show(&mut editor, |ui| {
                let w = ui.available_width();
                let mut submit = false;
                if focused && self.overlay.is_none() && !busy && !self.composing() {
                    submit = ui.input_mut(take_enter);
                }
                let placeholder = if busy {
                    "可以先起草下一条消息…"
                } else if self.app.prefs.mode == Mode::Chat {
                    "输入问题或粘贴代码…"
                } else {
                    "描述任务，或粘贴需要检查的代码…"
                };
                let input = TextEdit::multiline(&mut self.draft)
                    .id(draft_id)
                    .font(font(15.5, false))
                    .text_color(c.ink)
                    .frame(Frame::NONE)
                    .hint_text(RichText::new(placeholder).size(15.5).color(c.soft))
                    .desired_rows(3)
                    .desired_width(w)
                    .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
                let response = ui.add(input).accessible_name("消息草稿");
                if response.changed() {
                    self.typed = self.clock;
                }
                if self.set_focus && self.overlay.is_none() {
                    response.request_focus();
                    self.set_focus = false;
                }
                pressed = submit;
            });
        if icon(
            ui,
            c,
            pos2(r.right() - 25., r.top() + 25.),
            Glyph::Template,
            if cfg!(target_os = "macos") {
                "提示词模板（⌘ T）"
            } else {
                "提示词模板（Ctrl + T）"
            },
        ) {
            self.open(Overlay::Templates);
        }
        let mode = self.app.prefs.mode;
        let mode_name = mode.label();
        let mode_g = match mode {
            Mode::Chat => Glyph::Chat,
            Mode::Read => Glyph::Eye,
            Mode::AutoRead => Glyph::Search,
            Mode::Review => Glyph::Shield,
            Mode::Yolo => Glyph::Terminal,
        };
        let model = self.app.prefs.model.clone();
        let model_name = if model == "auto" {
            "Auto".to_owned()
        } else {
            model.clone()
        };
        let mut l = r.left() + 11.;
        let file_action = !busy && self.app.chat.project.is_some() && mode != Mode::Chat;
        // Keep the file shortcut reachable at the minimum window width.
        let reserve = if file_action { 345. } else { 310. };
        let width = if model == "auto" {
            93.
        } else {
            (model_name.chars().count() as f32 * 7.4 + 58.)
                .min(238.)
                .min((r.width() - reserve).max(106.))
        };
        let config = rect(l, y - 16., width, 32.);
        if choice(ui, c, config, Glyph::Model, &model_name, true) {
            self.open(Overlay::Models);
        }
        l += width + 5.;
        let config = rect(
            l,
            y - 16.,
            match mode {
                Mode::Chat => 96.,
                Mode::AutoRead => 138.,
                _ => 109.,
            },
            32.,
        );
        if choice(ui, c, config, mode_g, mode_name, false) {
            self.open(Overlay::Mode);
        }
        l = config.right() + 5.;
        let level = self.app.prefs.thinking;
        let effort = if model == "auto" || level == Thinking::Default {
            "推理强度".to_owned()
        } else if matches!(level, Thinking::On | Thinking::Off) {
            level.label().to_owned()
        } else {
            format!("推理 · {}", level.label())
        };
        if l + 123. < r.right() - 52.
            && choice(
                ui,
                c,
                rect(l, y - 16., 123., 32.),
                Glyph::Layers,
                &effort,
                false,
            )
        {
            self.open(Overlay::Thinking);
        }
        let scope = self.app.chat.scope;
        let wide_context = l + 128. + 151. < r.right() - if file_action { 89. } else { 54. };
        if wide_context {
            let label = format!("上下文 · {}", scope.label());
            if choice(
                ui,
                c,
                rect(l + 128., y - 16., 151., 32.),
                Glyph::Book,
                &label,
                scope != HistoryScope::All,
            ) {
                self.open(Overlay::Context);
            }
        }
        if file_action {
            let tool_end = l + if wide_context { 279. } else { 123. };
            let limit = r.right() - 55.;
            if limit - tool_end >= 109. {
                if button(
                    ui,
                    c,
                    rect(limit - 106., y - 16., 106., 32.),
                    "引用文件",
                    Some(Glyph::Quote),
                    Kind::Quiet,
                ) {
                    self.choose_file();
                }
            } else if limit - tool_end >= 34.
                && icon(ui, c, pos2(limit - 17., y), Glyph::Quote, "引用项目文件")
            {
                self.choose_file();
            }
        }
        let ready = busy || !self.draft.trim().is_empty();
        let send =
            Rect::from_center_size(pos2(r.right() - 29., r.bottom() - 28.), Vec2::splat(36.));
        let response =
            hit(ui, send, "send", if busy { "停止本轮" } else { "发送" }).on_hover_text(if busy {
                "停止本轮"
            } else {
                "发送（Enter）"
            });
        p.circle_filled(
            send.center(),
            18.,
            if busy {
                c.danger
            } else if ready || hot(&response) {
                c.action
            } else {
                c.hover
            },
        );
        symbol(
            &p,
            if busy { Glyph::Stop } else { Glyph::Send },
            send.center(),
            21.,
            if ready || hot(&response) {
                Color32::WHITE
            } else {
                c.soft
            },
        );
        if (pressed || response.clicked()) && self.overlay.is_none() {
            if busy {
                self.stop();
            } else if pressed || self.clock - self.ended > 0.5 {
                // A click on the stop button that comes too late sends nothing.
                self.start();
            }
        }
        let bottom = r.bottom() + 16.;
        let left = if busy {
            format!(
                "{}  ·  {} tokens",
                self.app.status,
                count(self.app.chat.usage.total())
            )
        } else {
            format!(
                "{} tokens  ·  {} 次请求",
                count(self.app.chat.usage.total()),
                self.app.chat.usage.requests
            )
        };
        let status = if self.stop_armed() {
            "再按一次 Esc 停止本轮"
        } else if let Some(card) = &self.app.approval {
            if card.question {
                "等待回答"
            } else {
                "等待审批"
            }
        } else if busy {
            &self.app.status
        } else {
            "就绪"
        };
        let area = rect(r.left() + 5., bottom - 9., 190., 18.);
        announced(ui, area, "status", accesskit::Role::Status, status);
        if self.stop_armed() {
            line(
                &p,
                pos2(r.left() + 5., bottom),
                "再按一次 Esc 停止本轮",
                12.5,
                true,
                c.danger,
            );
        } else if let Some(card) = self.app.approval.as_ref() {
            let label = if card.question {
                "等待回答  ·  点击处理"
            } else {
                "等待审批  ·  点击处理"
            };
            let b = line(&p, pos2(r.left() + 5., bottom), label, 12.5, true, c.accent);
            if hit(ui, b.expand(6.), "approval-open", label).clicked() {
                self.open(Overlay::Approval);
            }
        } else {
            let b = line(
                &p,
                pos2(r.left() + 5., bottom),
                &left,
                12.,
                false,
                if busy { c.accent } else { c.soft },
            );
            if hit(ui, b.expand(5.), "usage-link", &left)
                .on_hover_text("本机会话统计")
                .clicked()
            {
                self.open(Overlay::Usage);
            }
        }
        if !wide_context {
            let label = format!("上下文 · {}", scope.label());
            let area = rect(r.right() - 129., bottom - 12., 125., 24.);
            let res =
                hit(ui, area, "context-compact", &label).on_hover_text("调整下条问题携带的历史");
            let color = if hot(&res) || scope != HistoryScope::All {
                c.accent
            } else {
                c.hint
            };
            text(
                &p,
                area.right_center() - vec2(16., 0.),
                Align2::RIGHT_CENTER,
                &label,
                12.,
                false,
                color,
            );
            symbol(
                &p,
                Glyph::Chevron,
                area.right_center() - vec2(6., 0.),
                12.,
                color,
            );
            if res.clicked() {
                self.open(Overlay::Context);
            }
            if mode == Mode::Yolo {
                text(
                    &p,
                    pos2(r.right() - 141., bottom),
                    Align2::RIGHT_CENTER,
                    "YOLO",
                    12.,
                    true,
                    c.danger,
                );
            }
            return;
        }
        text(
            &p,
            pos2(r.right() - 5., bottom),
            Align2::RIGHT_CENTER,
            if mode == Mode::Yolo {
                "YOLO · 自动执行"
            } else {
                "Enter 发送    Shift + Enter 换行"
            },
            12.,
            mode == Mode::Yolo,
            if mode == Mode::Yolo { c.danger } else { c.soft },
        );
    }
}
/// Only a plain Enter sends. `consume_key` would also accept Shift + Enter.
pub(super) fn take_enter(i: &mut InputState) -> bool {
    // Forget the Enter key used to confirm an IME candidate.
    if i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))) {
        return false;
    }
    let before = i.events.len();
    i.events.retain(|e| {
        !matches!(
            e,
            egui::Event::Key {
                key: Key::Enter,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if modifiers.is_none()
        )
    });
    i.events.len() != before
}
fn choice(ui: &mut Ui, c: Palette, r: Rect, g: Glyph, label: &str, accent: bool) -> bool {
    let what = match g {
        Glyph::Model => "模型",
        Glyph::Layers | Glyph::Book => "",
        _ => "项目权限",
    };
    let res = hit(ui, r, ("choice", label), format!("{what} {label}").trim());
    let hot = hot(&res);
    let res = if matches!(g, Glyph::Model) {
        res.on_hover_text(label)
    } else {
        res
    };
    let danger = matches!(g, Glyph::Terminal);
    let color = if danger {
        c.danger
    } else if accent {
        c.accent
    } else {
        c.hint
    };
    let p = ui.painter();
    paint_box(
        p,
        r,
        9,
        if danger {
            c.danger.gamma_multiply(if hot { 0.19 } else { 0.10 })
        } else if hot {
            c.hover
        } else if accent {
            c.tint
        } else {
            Color32::TRANSPARENT
        },
        Color32::TRANSPARENT,
    );
    let compact_model = matches!(g, Glyph::Model) && r.width() < 130. && label != "Auto";
    let pad = if compact_model { 9. } else { 30. };
    if !compact_model {
        symbol(p, g, r.left_center() + vec2(16., 0.), 16.5, color);
    }
    clipped(
        p,
        rect(r.left() + pad, r.top(), r.width() - pad - 19., r.height()),
        label,
        13.5,
        accent,
        color,
    );
    symbol(
        p,
        Glyph::Chevron,
        r.right_center() - vec2(13., 0.),
        12.5,
        color,
    );
    res.clicked()
}

fn wave(p: &Painter, c: Palette, x: f32, y: f32, w: f32) {
    // A pair of fine oscillating ribbons behind the app mark.
    for side in [-1., 1.] {
        for band in 0..11 {
            let b = band as f32 / 10.;
            for n in 0..43 {
                let t = n as f32 / 42.;
                let a = 32. + t * (w * 0.5 - 32.);
                let amp = (t * std::f32::consts::PI).sin().max(0.);
                let phase = t * 6.0 - 0.9 + b * 1.6;
                let z = side * ((phase.sin() * 18. + (b - 0.5) * 33.) * amp + (b - 0.5) * 8.);
                let alpha = (1. - t).powf(0.55) * (0.25 + 0.35 * amp);
                p.circle_filled(
                    pos2(x + side * a, y + z),
                    0.82 * (1. - 0.35 * t),
                    c.accent.gamma_multiply(alpha),
                );
            }
        }
    }
}
