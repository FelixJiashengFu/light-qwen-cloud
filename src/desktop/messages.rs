//! Errors stay until they are closed or no longer apply. Confirmations and
//! hints go away by themselves.
use super::*;

const SHOW: Duration = Duration::from_secs(6);
const MAX_PROBLEMS: usize = 5;

/// What an error is about, so that it can go away once that works again.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Topic {
    Other,
    Key,
    Send,
    Drafts,
}

pub(super) struct Problem {
    pub text: String,
    topic: Topic,
}

pub(super) struct Notice {
    pub text: String,
    good: bool,
    at: Instant,
}

impl Desktop {
    /// Something the user should do first. Not an error.
    pub(super) fn hint(&mut self, text: impl Into<String>) {
        self.tell(text.into(), false);
    }
    pub(super) fn success(&mut self, text: impl Into<String>) {
        self.tell(text.into(), true);
    }
    fn tell(&mut self, text: String, good: bool) {
        if self.overlay.is_some() && !good {
            self.error = text;
        } else {
            self.notice = Some(Notice {
                text,
                good,
                at: Instant::now(),
            });
        }
    }
    pub(super) fn problem(&mut self, topic: Topic, text: impl Into<String>) {
        let text = text.into();
        self.problems.retain(|p| p.text != text);
        self.problems.push(Problem { text, topic });
        let extra = self.problems.len().saturating_sub(MAX_PROBLEMS);
        self.problems.drain(..extra);
    }
    /// An open dialog shows its own error and keeps what was entered.
    pub(super) fn alert(&mut self, topic: Topic, text: impl Into<String>) {
        if self.overlay.is_some() {
            self.error = text.into();
        } else {
            self.problem(topic, text);
        }
    }
    pub(super) fn settled(&mut self, topic: Topic) {
        self.problems.retain(|p| p.topic != topic);
    }
    pub(super) fn done<T>(&mut self, result: anyhow::Result<T>) -> Option<T> {
        self.done_for(Topic::Other, result)
    }
    pub(super) fn done_for<T>(&mut self, topic: Topic, result: anyhow::Result<T>) -> Option<T> {
        match result {
            Ok(v) => {
                if topic != Topic::Other {
                    self.settled(topic);
                }
                Some(v)
            }
            Err(e) => {
                self.alert(topic, scrub_error(&e));
                None
            }
        }
    }

    /// The latest error above the input box. Returns the height it takes.
    pub(super) fn problem_card(&mut self, ui: &mut Ui, c: Palette, area: Rect) -> f32 {
        let Some(problem) = self.problems.last() else {
            return 0.;
        };
        let mut job = egui::text::LayoutJob::simple(
            problem.text.clone(),
            font(14., false),
            c.danger,
            (area.width() - 96.).max(80.),
        );
        job.wrap.max_rows = 3;
        let galley = ui.painter().layout_job(job);
        let more = self.problems.len() - 1;
        let extra = if more > 0 { 19. } else { 0. };
        let h = (galley.size().y + extra + 22.).max(44.);
        let r = rect(area.left(), area.bottom() - h, area.width(), h);
        ui.painter().rect_filled(r, 10, c.card);
        paint_box(
            ui.painter(),
            r,
            10,
            c.danger.gamma_multiply(0.07),
            c.danger.gamma_multiply(0.45),
        );
        let cut = galley.elided;
        let body = rect(r.left() + 14., r.top() + 11., galley.size().x, h - 22.);
        let at = pos2(
            body.left(),
            if more > 0 {
                body.top()
            } else {
                r.center().y - galley.size().y / 2.
            },
        );
        ui.painter().galley(at, galley, c.danger);
        if more > 0 {
            line(
                ui.painter(),
                pos2(body.left(), r.bottom() - 17.),
                &format!("关闭后还有 {more} 条"),
                12.,
                false,
                c.hint,
            );
        }
        let text = problem.text.clone();
        announced(ui, body, "problem", accesskit::Role::Alert, &text);
        if cut {
            ui.interact(body, ui.scope_id().with("problem-text"), Sense::hover())
                .on_hover_text(&text);
        }
        let x = r.right() - 22.;
        let close = icon(ui, c, pos2(x, r.center().y), Glyph::X, "关闭提示");
        if icon(
            ui,
            c,
            pos2(x - 34., r.center().y),
            Glyph::Copy,
            "复制错误信息",
        ) {
            ui.ctx().copy_text(text);
            self.success("已复制错误信息。");
        }
        if close {
            self.problems.pop();
        }
        h + 9.
    }

    pub(super) fn notice_card(&mut self, ui: &mut Ui, c: Palette, near: Rect) {
        let Some(notice) = &self.notice else {
            return;
        };
        if notice.at.elapsed() > SHOW {
            self.notice = None;
            return;
        }
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        let (color, edge) = if notice.good {
            (c.good, c.good.gamma_multiply(0.45))
        } else {
            (c.ink, c.bar)
        };
        paint_box(ui.painter(), near, 10, c.card, edge);
        clipped(
            ui.painter(),
            near.shrink2(vec2(13., 6.)),
            &notice.text,
            14.,
            false,
            color,
        );
        announced(ui, near, "notice", accesskit::Role::Status, &notice.text);
        if hit(ui, near, "hide-hint", "关闭提示")
            .on_hover_text(&notice.text)
            .clicked()
        {
            self.notice = None
        }
    }
}
