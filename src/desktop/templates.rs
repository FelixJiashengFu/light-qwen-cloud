//! Saved prompts. Choosing one only adds its text to the draft.
use super::*;

const MAX_NAME: usize = 40;

/// A template that is being written. Kept until it is saved or discarded.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Edit {
    /// None adds a new template.
    id: Option<String>,
    name: String,
    text: String,
}

#[derive(Default)]
pub(super) struct Templates {
    edit: Option<Edit>,
    remove: Option<String>,
}

impl Templates {
    pub fn reset(&mut self) {
        self.remove = None;
    }
    /// Views of a different height, see `Desktop::dialog`.
    pub fn variant(&self, saved: usize) -> usize {
        if self.edit.is_some() { 0 } else { saved + 1 }
    }
}

impl Desktop {
    pub(super) fn templates_dialog(&mut self, ui: &mut Ui, c: Palette) {
        if self.templates.edit.is_some() {
            self.template_editor(ui, c);
            return;
        }
        let list = self.app.prefs.templates.clone();
        info(
            ui,
            c,
            if list.is_empty() {
                "把常用的提问保存为模板。选择后加入草稿，可以继续编辑，不会自动发送。"
            } else {
                "选择后加入草稿，可以继续编辑，不会自动发送。"
            },
        );
        let height = (ui.ctx().content_rect().height() - 300.).clamp(120., 400.);
        ScrollArea::vertical()
            .id_salt("templates")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.;
                for item in &list {
                    ui.push_id(&item.id, |ui| self.template_row(ui, c, item));
                }
            });
        ui.add_space(5.);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
        let draft = self.draft.trim().to_owned();
        if !draft.is_empty()
            && button(
                ui,
                c,
                rect(r.left(), r.top(), 178., 38.),
                "把当前草稿存为模板",
                None,
                Kind::Border,
            )
        {
            self.edit_template(Edit {
                text: draft,
                ..Default::default()
            });
        }
        if button(
            ui,
            c,
            rect(r.right() - 126., r.top(), 126., 38.),
            "新建模板",
            Some(Glyph::Plus),
            Kind::Primary,
        ) {
            self.edit_template(Edit::default());
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn edit_first_template(&mut self) {
        let item = &self.app.prefs.templates[0];
        self.templates.edit = Some(Edit {
            id: Some(item.id.clone()),
            name: item.name.clone(),
            text: format!("{}\n最后给出建议的改法。", item.text),
        });
    }
    #[cfg(test)]
    pub(super) fn templates_remove(&mut self, id: &str) {
        self.templates.remove = Some(id.to_owned());
    }

    fn edit_template(&mut self, edit: Edit) {
        self.error.clear();
        self.templates.edit = Some(edit);
        self.focus_filter = true;
    }

    fn template_row(&mut self, ui: &mut Ui, c: Palette, item: &PromptTemplate) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
        if self.templates.remove.as_deref() == Some(&item.id) {
            ui.painter()
                .rect_filled(r, 9, c.danger.gamma_multiply(0.07));
            clipped(
                ui.painter(),
                rect(r.left() + 14., r.top(), r.width() - 190., r.height()),
                &format!("删除“{}”？", item.name),
                14.,
                false,
                c.danger,
            );
            let y = r.center().y - 17.;
            if button(
                ui,
                c,
                rect(r.right() - 164., y, 74., 34.),
                "保留",
                None,
                Kind::Border,
            ) {
                self.templates.remove = None;
            }
            if button(
                ui,
                c,
                rect(r.right() - 82., y, 74., 34.),
                "删除",
                None,
                Kind::Destructive,
            ) {
                let result = self.app.remove_template(&item.id);
                self.done(result);
                self.templates.remove = None;
            }
            return;
        }
        let pick = rect(r.left(), r.top(), r.width() - 74., r.height());
        let res = hit(ui, pick, "insert", &format!("插入模板 {}", item.name));
        if hot(&res) {
            ui.painter().rect_filled(pick, 9, c.hover);
        }
        clipped(
            ui.painter(),
            rect(r.left() + 13., r.top() + 4., pick.width() - 24., 26.),
            &item.name,
            14.,
            true,
            if hot(&res) { c.accent } else { c.ink },
        );
        clipped(
            ui.painter(),
            rect(r.left() + 13., r.top() + 27., pick.width() - 24., 24.),
            &short(&item.text, 120),
            12.8,
            false,
            c.hint,
        );
        let chosen = res.on_hover_text(short(&item.text, 600)).clicked();
        let y = r.center().y;
        if icon(ui, c, pos2(r.right() - 54., y), Glyph::Pen, "编辑模板") {
            self.edit_template(Edit {
                id: Some(item.id.clone()),
                name: item.name.clone(),
                text: item.text.clone(),
            });
        }
        if icon(ui, c, pos2(r.right() - 18., y), Glyph::Trash, "删除模板") {
            self.templates.remove = Some(item.id.clone());
        }
        if chosen {
            self.draft = drafts::join(std::mem::take(&mut self.draft), &item.text);
            self.close();
            self.set_focus = true;
        }
    }

    fn template_editor(&mut self, ui: &mut Ui, c: Palette) {
        let composing = self.composing();
        let saved = self.templates.edit.as_ref().and_then(|edit| {
            let id = edit.id.as_deref()?;
            self.app.prefs.templates.iter().find(|t| t.id == id)
        });
        let saved = saved.map(|t| (t.name.clone(), t.text.clone()));
        let Some(edit) = &mut self.templates.edit else {
            return;
        };
        heading(
            ui,
            c,
            if edit.id.is_some() {
                "编辑模板"
            } else {
                "新模板"
            },
        );
        let name = ui.add(
            TextEdit::singleline(&mut edit.name)
                .char_limit(MAX_NAME)
                .font(font(14., false))
                .desired_width(f32::INFINITY)
                .frame(field(c))
                .hint_text("名称，例如：代码审查"),
        );
        if std::mem::take(&mut self.focus_filter) {
            name.request_focus();
        }
        let enter = name.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !composing;
        name.accessible_name("模板名称");
        let height = (ui.ctx().content_rect().height() - 380.).clamp(90., 300.);
        ScrollArea::vertical()
            .id_salt("template-text")
            .max_height(height)
            .show(ui, |ui| {
                let text = ui.add(
                    TextEdit::multiline(&mut edit.text)
                        .font(font(14., false))
                        .desired_rows(6)
                        .desired_width(f32::INFINITY)
                        .frame(field(c))
                        .hint_text("选择模板时加入草稿的内容"),
                );
                if enter && edit.text.is_empty() {
                    text.request_focus();
                }
                text.accessible_name("模板内容");
            });
        let changed = match &saved {
            Some((name, text)) => edit.name != *name || edit.text != *text,
            None => !edit.name.is_empty() || !edit.text.is_empty(),
        };
        if changed {
            info(ui, c, "尚未保存。关闭窗口后会保留到退出应用。");
        }
        let edit = edit.clone();
        ui.add_space(4.);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
        if button(
            ui,
            c,
            rect(r.left(), r.top(), 104., 38.),
            if changed { "放弃修改" } else { "返回" },
            None,
            Kind::Border,
        ) {
            self.error.clear();
            self.templates.edit = None;
            return;
        }
        if button(
            ui,
            c,
            rect(r.right() - 126., r.top(), 126., 38.),
            "保存模板",
            Some(Glyph::Check),
            Kind::Primary,
        ) {
            let result = self
                .app
                .set_template(edit.id.as_deref(), &edit.name, &edit.text);
            if self.done(result).is_some() {
                self.error.clear();
                self.templates.edit = None;
            }
        }
    }
}
