//! Decisions about a pending operation. Nothing here is focused or pressed
//! on the user's behalf, and a command has to be read to its end first.
use super::*;

#[derive(Default)]
pub(super) struct Review {
    id: Option<Uuid>,
    /// Input time when this card appeared.
    since: f64,
    /// The end of the preview has been on screen.
    read: bool,
    offset: f32,
    page: f32,
}

fn diff_job(c: Palette, card: &Approval) -> egui::text::LayoutJob {
    let is_diff = matches!(
        card.tool.as_str(),
        "replace_text" | "multi_replace_text" | "undo_edit"
    );
    let mut job = egui::text::LayoutJob::default();
    for part in card.preview.split_inclusive('\n') {
        let (color, background) = if is_diff && part.starts_with("- ") {
            (c.danger, c.danger.gamma_multiply(0.11))
        } else if is_diff && part.starts_with("+ ") {
            (c.good, c.good.gamma_multiply(0.11))
        } else {
            (c.ink, Color32::TRANSPARENT)
        };
        job.append(
            part,
            0.,
            TextFormat {
                color,
                background,
                font_id: FontId::monospace(13.5),
                ..Default::default()
            },
        );
    }
    job
}

/// Lines of the original text that end above `bottom`, and all of them.
fn lines_above(galley: &Galley, bottom: f32) -> (usize, usize) {
    let (mut shown, mut total) = (0, 0);
    for (i, row) in galley.rows.iter().enumerate() {
        let last = i + 1 == galley.rows.len();
        // The empty row after a final line break is not a line.
        if row.ends_with_newline || last && !(row.glyphs.is_empty() && i > 0) {
            total += 1;
            if row.rect().bottom() <= bottom + 1. {
                shown += 1;
            }
        }
    }
    (shown, total)
}

/// Keys that move the preview while no text is being edited.
fn scroll_keys(ui: &Ui, offset: f32, page: f32) -> Option<f32> {
    if ui.ctx().text_edit_focused() {
        return None;
    }
    let step = (page - 24.).max(24.);
    ui.input_mut(|i| {
        [
            (Key::PageDown, offset + step),
            (Key::PageUp, (offset - step).max(0.)),
            (Key::End, 1e7),
            (Key::Home, 0.),
        ]
        .into_iter()
        .find(|(key, _)| i.consume_key(Modifiers::NONE, *key))
        .map(|(_, to)| to)
    })
}

fn preview(ui: &mut Ui, c: Palette, card: &Approval, state: &mut Review, height: f32) {
    if state.id != Some(card.id) {
        *state = Review {
            id: Some(card.id),
            since: ui.input(|i| i.time),
            ..Default::default()
        };
    }
    let panel = Frame::new()
        .inner_margin(14)
        .fill(c.rail)
        .corner_radius(10)
        .stroke(Stroke::new(1., c.edge));
    let mut count = None;
    panel.show(ui, |ui| {
        ui.set_min_width((ui.available_width() - 1.).max(240.));
        // A bar that fades out would hide that there is more to read.
        ui.spacing_mut().scroll = egui::style::ScrollStyle {
            bar_width: 7.,
            foreground_color: true,
            ..egui::style::ScrollStyle::solid()
        };
        let mut area = ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true])
            .id_salt(("review", card.id));
        if let Some(to) = scroll_keys(ui, state.offset, state.page) {
            area = area.vertical_scroll_offset(to);
        }
        let out = area.show(ui, |ui| {
            let mut job = diff_job(c, card);
            job.wrap.max_width = ui.available_width();
            let galley = ui.painter().layout_job(job);
            ui.add(Label::new(galley.clone()).selectable(true));
            galley
        });
        state.offset = out.state.clamped_offset().y;
        state.page = out.inner_rect.height();
        let bottom = state.offset + state.page;
        state.read |= bottom + 1. >= out.content_size.y;
        if out.content_size.y > state.page + 1. {
            count = Some(lines_above(&out.inner, bottom));
        }
    });
    let Some((shown, total)) = count else {
        return;
    };
    // Not even the first of several very long lines may fit.
    let place = match shown {
        0 => String::new(),
        _ => format!("，当前显示到第 {shown} 行"),
    };
    let (text, color) = if shown >= total {
        (format!("共 {total} 行"), c.soft)
    } else if card.can_run && !state.read {
        (
            format!("共 {total} 行{place}。滚动到末尾后可以允许。"),
            c.accent,
        )
    } else {
        (format!("共 {total} 行{place}"), c.hint)
    };
    ui.label(RichText::new(text).size(12.5).color(color));
}

impl Desktop {
    /// Height left for the preview once everything else in the card fits.
    fn preview_height(ctx: &Context, rest: f32) -> f32 {
        let h = ctx.content_rect().height();
        (h * 0.45).min(h - rest).max(96.)
    }

    pub(super) fn permission_card(&mut self, ui: &mut Ui, c: Palette) {
        let Some(card) = self.app.approval.clone() else {
            self.close();
            return;
        };
        heading(ui, c, &card.label);
        if let Some(p) = self.app.chat.project.as_ref() {
            info(ui, c, format!("项目   {}", p.display()));
        }
        let height = Self::preview_height(ui.ctx(), if card.question { 408. } else { 426. });
        preview(ui, c, &card, &mut self.review, height);
        // The next card can take the place of the last one within a frame. The
        // second half of a double click is not a decision about it.
        let seen = self.clock - self.review.since >= 0.5;
        let mut decision = None;
        if card.question {
            let submit = !self.composing()
                && ui.memory(|m| m.has_focus(Id::unique("answer")))
                && ui.input_mut(take_enter);
            let field = ui.add(
                TextEdit::multiline(&mut self.answer)
                    .id(Id::unique("answer"))
                    .desired_rows(2)
                    .font(font(14., false))
                    .desired_width(f32::INFINITY)
                    .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                    .frame(field(c))
                    .hint_text("填写你的回答，按 Enter 提交"),
            );
            if std::mem::take(&mut self.focus_filter) {
                field.request_focus();
            }
            field.accessible_name("你的回答");
            if submit && !self.answer.trim().is_empty() {
                decision = Some(true);
            }
        } else {
            if card.can_run {
                ui.label(
                    RichText::new("命令可以访问项目外的文件和网络。仅在理解命令后允许。")
                        .color(c.danger)
                        .size(13.5),
                );
            }
            let field = ui.add(
                TextEdit::singleline(&mut self.answer)
                    .char_limit(500)
                    .font(font(14., false))
                    .desired_width(f32::INFINITY)
                    .frame(field(c))
                    .hint_text("拒绝理由（可选），会告诉模型"),
            );
            if field.lost_focus()
                && ui.input(|i| i.key_pressed(Key::Enter))
                && !self.composing()
                && !self.answer.trim().is_empty()
            {
                decision = Some(false);
            }
            field.accessible_name("拒绝理由，可选");
        }
        info(
            ui,
            c,
            "本次决定及操作结果将发送给所选模型。关闭窗口只会收起这条确认。",
        );
        ui.add_space(4.);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 37.), Sense::hover());
        let right = r.right();
        // Drawn in tab order: the safe choice comes first.
        if button(
            ui,
            c,
            rect(right - 242., r.top(), 92., 37.),
            "拒绝",
            None,
            Kind::Border,
        ) {
            decision = Some(false);
        }
        let ready = seen && (!card.can_run || self.review.read);
        if button_if(
            ui,
            c,
            rect(right - 142., r.top(), 142., 37.),
            if card.question {
                "提交回答"
            } else {
                "仅允许这次"
            },
            Some(Glyph::Check),
            Kind::Primary,
            ready,
        ) {
            decision = Some(true);
        }
        if button(
            ui,
            c,
            rect(r.left(), r.top(), 118., 37.),
            "停止本轮",
            Some(Glyph::Stop),
            Kind::Plain,
        ) {
            self.close();
            self.stop();
            return;
        }
        if let Some(allow) = decision.filter(|_| seen) {
            // The text belongs to the answer or to the rejection, never to
            // the button it was not written for.
            let text = if card.question == allow {
                self.answer.trim()
            } else {
                ""
            };
            let text = text.to_owned();
            let result = self.decide(card.id, allow, &text);
            if self.done(result).is_some() {
                self.answer.clear();
                self.close();
            }
        }
    }

    pub(super) fn undo_card(&mut self, ui: &mut Ui, c: Palette, id: Uuid) {
        let Some(card) = self.app.undo_preview().filter(|v| v.id == id).cloned() else {
            self.close();
            return;
        };
        heading(ui, c, &card.label);
        info(
            ui,
            c,
            "确认后恢复到这次修改之前。新建的文件会被删除。文件若已变化，操作会停止。",
        );
        let height = Self::preview_height(ui.ctx(), 340.);
        preview(ui, c, &card, &mut self.review, height);
        info(
            ui,
            c,
            "只撤销这一次内置修改，命令产生的改动不受影响。不会发送模型请求。",
        );
        if !self.app.prefs.mode.can_write() {
            ui.label(RichText::new("当前模式不允许写入，切换到逐项确认后可恢复。").color(c.danger));
            return;
        }
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
        if button(
            ui,
            c,
            rect(r.left(), r.top(), 92., 38.),
            "取消",
            None,
            Kind::Border,
        ) {
            self.close();
        }
        if button(
            ui,
            c,
            rect(r.right() - 157., r.top(), 157., 38.),
            "确认撤销",
            Some(Glyph::Refresh),
            Kind::Destructive,
        ) {
            let result = self.app.undo_edit(id);
            if self.done(result).is_some() {
                self.close();
                self.success("已恢复这次替换前的文件内容。");
            }
        }
    }
}
