//! Saved conversations and prompt templates: export, import, editing and
//! the confirmation before something is deleted.
use super::*;
use crate::model::Import;
use js_sys::Array;
use web_sys::{Blob, BlobPropertyBag, HtmlAnchorElement, Url};

/// Enough to judge the text without laying out megabytes.
const PREVIEW_CHARS: usize = 20_000;
const TEMPLATE_LIMIT: usize = 8192;

#[derive(Clone)]
pub(super) enum Removal {
    Conversation(String),
    Template(String),
}
#[derive(Clone)]
pub(super) struct Export {
    name: String,
    text: String,
}

fn save_file(name: &str, text: &str) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or(JsValue::UNDEFINED)?;
    let document = window.document().ok_or(JsValue::UNDEFINED)?;
    let options = BlobPropertyBag::new();
    options.set_type("text/markdown;charset=utf-8");
    let blob = Blob::new_with_str_sequence_and_options(&Array::of1(&text.into()).into(), &options)?;
    let url = Url::create_object_url_with_blob(&blob)?;
    let link: HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
    link.set_href(&url);
    link.set_download(name);
    link.click();
    // The browser reads the blob after this call returns.
    let release = Closure::once_into_js(move || {
        let _ = Url::revoke_object_url(&url);
    });
    window
        .set_timeout_with_callback_and_timeout_and_arguments_0(release.unchecked_ref(), 60_000)?;
    Ok(())
}

impl View {
    pub(super) fn ask_removal(&self, app: &Runtime, s: &Snapshot, item: Removal) {
        let (title, name, text) = match &item {
            Removal::Conversation(id) => {
                let Some(row) = s.history.iter().find(|h| &h.id == id) else {
                    return;
                };
                (
                    "删除会话？",
                    &row.title,
                    "此操作会删除本机保存的对话，删除后无法恢复。导出的文件和原始 CLI 日志不受影响。",
                )
            }
            Removal::Template(id) => {
                let Some(row) = s.templates.iter().find(|t| &t.id == id) else {
                    return;
                };
                (
                    "删除模板？",
                    &row.name,
                    "删除后无法恢复。已加入草稿的内容不受影响。",
                )
            }
        };
        self.txt("confirm_title", title);
        self.txt("confirm_name", name);
        self.txt("confirm_text", text);
        self.last.borrow_mut().removal = Some(item);
        self.page(app, Page::Confirm);
    }
    pub(super) fn remove_confirmed(self: &Rc<Self>, app: &Rc<Runtime>) {
        let item = self.last.borrow().removal.clone();
        match item {
            Some(Removal::Conversation(id)) => {
                app.act(self, json!({"action":"delete","conversationId":id}))
            }
            Some(Removal::Template(id)) => {
                app.act(self, json!({"action":"template_delete","id":id}))
            }
            None => {}
        }
    }

    pub(super) fn open_export(self: &Rc<Self>, app: &Rc<Runtime>, id: &str) {
        {
            let mut cache = self.last.borrow_mut();
            cache.export = None;
            cache.note.clear();
        }
        self.txt("export_text", "");
        if let Some(btn) = self.button("copy_export") {
            btn.set_text_content(Some("复制"));
        }
        self.page(app, Page::Export);
        app.lookup(
            self,
            json!({"action":"export_markdown","conversationId":id}),
        );
    }
    pub(super) fn show_export(&self, name: String, text: String) {
        let preview = text.chars().take(PREVIEW_CHARS).collect::<String>();
        self.txt("export_text", &preview);
        let mut cache = self.last.borrow_mut();
        cache.note = if preview.len() < text.len() {
            format!("{name} · 仅预览开头部分，导出内容完整")
        } else {
            name.clone()
        };
        cache.export = Some(Export { name, text });
    }
    pub(super) fn use_export(self: &Rc<Self>, app: &Rc<Runtime>, btn: Element, copy: bool) {
        let Some(export) = self.last.borrow().export.clone() else {
            return;
        };
        if copy {
            self.copy(app, btn, export.text);
        } else if save_file(&export.name, &export.text).is_err() {
            app.fail("无法保存文件，请改用复制。");
        }
    }

    pub(super) fn open_imports(self: &Rc<Self>, app: &Rc<Runtime>) {
        self.last.borrow_mut().note.clear();
        self.fill("import_list", "");
        self.page(app, Page::Import);
        app.lookup(self, json!({"action":"import_list"}));
    }
    pub(super) fn show_imports(&self, items: &[Import]) {
        self.fill(
            "import_list",
            &items
                .iter()
                .map(|item| tpl::import_row(item, &short_time(item.updated)))
                .collect::<String>(),
        );
        self.last.borrow_mut().note = if items.is_empty() {
            "未找到匹配的 Qwen Code 记录。请核对当前项目和本机 Qwen Code 的工作目录。".into()
        } else {
            format!("{} 个会话", items.len())
        };
    }

    pub(super) fn render_templates(&self, s: &Snapshot) {
        let html = s
            .templates
            .iter()
            .map(tpl::template_row)
            .collect::<String>();
        self.fill(
            "template_list",
            if html.is_empty() {
                "<p>把常用的任务说明存为模板，使用时加入输入框。</p>"
            } else {
                &html
            },
        );
    }
    pub(super) fn edit_template(&self, app: &Runtime, s: &Snapshot, id: Option<String>) {
        let item = id
            .as_ref()
            .and_then(|id| s.templates.iter().find(|t| &t.id == id));
        if id.is_some() && item.is_none() {
            return;
        }
        self.txt(
            "template_title",
            if id.is_some() {
                "编辑模板"
            } else {
                "新建模板"
            },
        );
        self.set_value("template_name", item.map_or("", |t| &t.name));
        self.set_value("template_text", item.map_or("", |t| &t.text));
        self.last.borrow_mut().template = id;
        self.page(app, Page::Template);
    }
    pub(super) fn save_template(self: &Rc<Self>, app: &Rc<Runtime>) {
        let name = self.value("template_name");
        let text = self.text("template_text");
        let (name, text) = (name.trim(), text.trim());
        if name.is_empty() || text.is_empty() {
            app.fail("模板名称和正文不能为空。");
            return;
        }
        if text.len() > TEMPLATE_LIMIT {
            app.fail("模板正文超过 8 KiB，请精简后再保存。");
            return;
        }
        if [name, text]
            .into_iter()
            .any(crate::plan_key::contains_plan_key)
        {
            app.fail("请勿在模板中保存套餐密钥。");
            return;
        }
        let mut request = json!({"action":"template_save","name":name,"text":text});
        if let Some(id) = &self.last.borrow().template {
            request["id"] = json!(id);
        }
        app.act(self, request);
    }
}
