use super::*;
use light_qwen_cloud::actions::excerpt::Excerpt;

pub(super) struct Selection {
    excerpt: Excerpt,
    first: usize,
    last: usize,
    chat: Uuid,
}

impl Desktop {
    pub(super) fn choose_file(&mut self) {
        let Some(project) = self.app.chat.project.as_ref() else {
            self.hint("请先选择项目文件夹。");
            return;
        };
        if self.app.prefs.mode == Mode::Chat || self.busy() {
            self.hint("请在空闲时选择支持项目文件的模式。");
            return;
        }
        if let Some(file) = rfd::FileDialog::new()
            .set_title("引用项目内的文本文件")
            .set_directory(project)
            .pick_file()
        {
            self.preview_file(&file);
        }
    }

    pub(super) fn preview_file(&mut self, file: &Path) {
        if self.busy() || self.app.prefs.mode == Mode::Chat {
            self.hint("仅对话模式或任务进行中不能引用项目文件。");
            return;
        }
        let Some(root) = self.app.chat.project.as_deref() else {
            self.hint("请先选择项目文件夹，再拖入其中的文本文件。");
            return;
        };
        let result = Excerpt::open(root, file);
        if let Some(excerpt) = self.done(result) {
            self.show_excerpt(excerpt);
        }
    }

    pub(super) fn show_excerpt(&mut self, excerpt: Excerpt) {
        let last = excerpt.lines().min(80);
        self.open(Overlay::File);
        self.selection = Some(Selection {
            excerpt,
            first: 1,
            last,
            chat: self.app.chat.id,
        });
    }

    pub(super) fn file_dialog(&mut self, ui: &mut Ui, c: Palette) {
        let busy = self.busy();
        let Some(pick) = self
            .selection
            .as_mut()
            .filter(|v| v.chat == self.app.chat.id)
        else {
            self.close();
            return;
        };
        let n = pick.excerpt.lines();
        let width = ui.available_width();
        ui.label(
            RichText::new(pick.excerpt.path())
                .font(font(15., true))
                .color(c.ink),
        );
        ui.horizontal(|ui| {
            ui.label("从第");
            ui.add(DragValue::new(&mut pick.first).range(1..=n).speed(1.))
                .accessible_name("起始行");
            ui.label("行到第");
            ui.add(DragValue::new(&mut pick.last).range(1..=n).speed(1.))
                .accessible_name("结束行");
            ui.label(format!("行   /   共 {} 行", count(n as u64)));
            if n <= 500 && ui.button("全选").clicked() {
                pick.first = 1;
                pick.last = n;
            }
        });
        let preview = pick.excerpt.fragment(pick.first, pick.last);
        let height = (ui.ctx().content_rect().height() - 356.).clamp(118., 320.);
        Frame::new()
            .fill(c.rail)
            .corner_radius(10)
            .inner_margin(12)
            .stroke(Stroke::new(1., c.edge))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ScrollArea::both()
                    .max_height(height)
                    .auto_shrink([false, false])
                    .id_salt(("excerpt", pick.first, pick.last))
                    .show(ui, |ui| match &preview {
                        Ok(source) => {
                            ui.spacing_mut().item_spacing.y = 0.;
                            for (idx, line) in source.lines().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [53., 20.],
                                        Label::new(
                                            RichText::new(format!("{:>6}", pick.first + idx))
                                                .monospace()
                                                .size(12.)
                                                .color(c.soft),
                                        )
                                        .extend(),
                                    );
                                    ui.add(
                                        Label::new(
                                            RichText::new(line).monospace().size(13.).color(c.ink),
                                        )
                                        .extend()
                                        .selectable(true),
                                    );
                                });
                            }
                        }
                        Err(e) => {
                            ui.colored_label(c.danger, e.to_string());
                        }
                    });
            });
        if let Ok(value) = &preview {
            ui.label(
                RichText::new(format!(
                    "选中 {} 行  ·  {} 字节",
                    pick.last - pick.first + 1,
                    count(value.len() as u64)
                ))
                .color(c.accent)
                .size(13.),
            );
        }
        ui.label(
            RichText::new(
                "所选原文会加入输入框，可继续编辑。请检查隐私内容，只有发送任务时才会交给模型。",
            )
            .color(c.hint)
            .size(13.),
        );
        let (r, _) = ui.allocate_exact_size(vec2(width, 39.), Sense::hover());
        let cancel = button(
            ui,
            c,
            rect(r.left(), r.top(), 95., 38.),
            "取消",
            None,
            Kind::Border,
        );
        let add = preview.is_ok()
            && button(
                ui,
                c,
                rect(r.right() - 155., r.top(), 155., 38.),
                "加入草稿",
                Some(Glyph::Plus),
                Kind::Primary,
            );
        if add
            && !busy
            && self.app.prefs.mode != Mode::Chat
            && let Some(root) = self.app.chat.project.as_deref()
        {
            let result = pick
                .excerpt
                .append(root, pick.first, pick.last, &self.draft);
            if let Some(new_draft) = self.done(result) {
                self.draft = new_draft;
                self.close();
                self.set_focus = true;
            }
        } else if cancel {
            self.close();
        }
    }
}

#[cfg(test)]
impl Selection {
    pub(super) fn set_test_range(&mut self, first: usize, last: usize) {
        self.first = first;
        self.last = last;
    }
}
