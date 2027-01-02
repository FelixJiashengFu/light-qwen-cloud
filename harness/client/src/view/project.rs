//! Project files and Git. Both pages show lookups and change nothing. A file
//! range only becomes part of the draft, which the user still has to send.
use super::*;
use crate::model::{Git, OPENING_LINES, Reply, append, line_range};
use serde_json::Value;

const FILES_SHOWN: usize = 200;

pub(super) struct Opened {
    path: String,
    shown: (usize, usize),
    /// None until a part of the file could be shown. The first lines may be
    /// too long or hold a key while others can still be used.
    total: Option<usize>,
}

/// The helper's notes for an empty diff are written for the model.
fn no_diff(diff: &str, staged: bool, filtered: bool) -> Option<&'static str> {
    (diff.is_empty() || diff.starts_with("（没有")).then_some(match (staged, filtered) {
        (true, false) => "没有已暂存的改动。",
        (false, false) => "没有未暂存的改动。新文件不会显示在差异中。",
        _ => "这个文件在当前范围内没有差异。新文件不会显示在差异中。",
    })
}

impl View {
    pub(super) fn open_files(self: &Rc<Self>, app: &Rc<Runtime>) {
        self.last.borrow_mut().file = None;
        self.page(app, Page::Files);
        self.search_files(app);
    }
    pub(super) fn search_files(self: &Rc<Self>, app: &Rc<Runtime>) {
        self.query_at.set(0.);
        let query = self.value("file_query");
        app.lookup(
            self,
            json!({"action":"browse_files","query":query.trim(),"limit":FILES_SHOWN}),
        );
    }
    pub(super) fn open_file(self: &Rc<Self>, app: &Rc<Runtime>, path: &str) {
        self.last.borrow_mut().file = Some(Opened {
            path: path.to_owned(),
            shown: OPENING_LINES,
            total: None,
        });
        self.fill("file_source", "");
        for key in ["file_first", "file_last"] {
            self.set_value(key, "");
        }
        self.txt("file_name", path);
        if let Some(el) = self.el("file_name") {
            attr(&el, "title", path);
        }
        self.page(app, Page::File);
        app.lookup(self, json!({"action":"file_preview","path":path}));
    }
    /// The range in the two fields, valid for the file on screen.
    fn typed_range(&self, file: &Opened) -> (usize, usize) {
        let number = |key: &str, or: usize| self.value(key).trim().parse().unwrap_or(or);
        line_range(
            file.shown,
            (
                number("file_first", file.shown.0),
                number("file_last", file.shown.1),
            ),
            file.total,
        )
    }
    pub(super) fn change_range(self: &Rc<Self>, app: &Rc<Runtime>) {
        let request = {
            let cache = self.last.borrow();
            let Some(file) = &cache.file else { return };
            let (first, last) = self.typed_range(file);
            if (first, last) == file.shown && file.total.is_some() {
                self.set_value("file_first", &first.to_string());
                self.set_value("file_last", &last.to_string());
                return;
            }
            json!({"action":"file_preview","path":file.path,"first":first,"last":last})
        };
        app.lookup(self, request);
    }
    pub(super) fn add_file(self: &Rc<Self>, app: &Rc<Runtime>) {
        let request = {
            let cache = self.last.borrow();
            let Some(file) = cache.file.as_ref().filter(|f| f.total.is_some()) else {
                return;
            };
            let (first, last) = self.typed_range(file);
            json!({"action":"file_excerpt","path":file.path,"first":first,"last":last})
        };
        app.lookup(self, request);
    }

    pub(super) fn open_git(self: &Rc<Self>, app: &Rc<Runtime>, path: Option<String>, staged: bool) {
        let moved = {
            let mut cache = self.last.borrow_mut();
            let moved = cache.git_staged != staged || cache.git_path != path;
            cache.git_staged = staged;
            cache.git_path = path.clone();
            moved
        };
        // The old diff would read as the answer to the new question.
        if moved {
            self.clear_diff("");
        }
        if self.last.borrow().page != Page::Git {
            self.txt("git_name", "");
            self.clear_diff("");
            self.hide("git_body", true);
            self.page(app, Page::Git);
        }
        let mut request = json!({"action":"git_status","staged":staged});
        if let Some(path) = path {
            request["path"] = json!(path);
        }
        app.lookup(self, request);
    }

    /// The branch stays visible during a turn, when the helper omits it.
    pub(super) fn render_git_label(&self, s: &Snapshot, cache: &mut Cache) {
        if let Some(git) = &s.git {
            cache.git = Some((git.name().to_owned(), git.changes()));
        } else if !s.busy {
            cache.git = None;
        }
        self.hide_btn("git", cache.git.is_none());
        if let (Some((branch, changes)), Some(btn)) = (&cache.git, self.button("git")) {
            self.txt("git_branch", branch);
            self.txt(
                "git_count",
                &if *changes > 0 {
                    changes.to_string()
                } else {
                    String::new()
                },
            );
            let label = if *changes > 0 {
                format!("Git · {branch}，{changes} 处改动")
            } else {
                format!("Git · {branch}，没有改动")
            };
            attr(&btn, "title", &label);
            attr(&btn, "aria-label", &label);
        }
    }

    pub(super) fn render_lookups(&self, app: &Runtime, page: Page, cache: &Cache) {
        let busy = app.looking();
        let note = |idle: &str| if busy { "正在读取…" } else { idle }.to_owned();
        match page {
            Page::Files => self.txt("files_note", &note(&cache.note)),
            Page::File => {
                let total = cache.file.as_ref().and_then(|f| f.total);
                let length = total.map(|n| format!("共 {} 行", grouped(n as u64)));
                self.txt("file_note", &note(&length.unwrap_or_default()));
                // Leaving a range field starts a preview between press and
                // release. Disabling the button there would swallow the click.
                self.btn("add_file", total.is_none());
            }
            Page::Git => {
                self.txt("git_note", &note(""));
                for (act, on) in [
                    ("git_unstaged", !cache.git_staged),
                    ("git_staged", cache.git_staged),
                ] {
                    if let Some(btn) = self.button(act) {
                        attr(&btn, "aria-pressed", if on { "true" } else { "false" });
                    }
                }
                self.hide("git_filter", cache.git_path.is_none());
                self.txt("git_path", cache.git_path.as_deref().unwrap_or_default());
            }
            Page::Import => self.txt("import_note", &note(&cache.note)),
            Page::Export => {
                self.txt("export_note", &note(&cache.note));
                for act in ["copy_export", "save_export"] {
                    self.btn(act, cache.export.is_none());
                }
            }
            _ => {}
        }
    }

    fn clear_diff(&self, reason: &str) {
        self.fill("git_diff", "");
        self.hide("git_diff", true);
        self.txt("git_empty", reason);
        self.hide("git_empty", reason.is_empty());
    }
    /// A lookup failed. The reason is above the page and may have left by the
    /// time the user looks, so an empty page explains itself.
    pub fn missed(&self, sent: &Value) {
        if sent["action"] != "git_status" || self.last.borrow().page != Page::Git {
            return;
        }
        if self
            .el("git_body")
            .is_some_and(|el| el.has_attribute("hidden"))
        {
            self.txt("git_name", "未能读取 Git 状态，请刷新重试。");
        } else if self
            .el("git_diff")
            .is_some_and(|el| el.has_attribute("hidden"))
        {
            self.clear_diff("未能读取差异，请刷新重试。");
        }
    }
    fn show_git(&self, git: Option<&Git>, diff: &str, problem: &str) {
        let (staged, filtered) = {
            let cache = self.last.borrow();
            (cache.git_staged, cache.git_path.is_some())
        };
        self.hide("git_body", git.is_none());
        let Some(git) = git else {
            self.txt(
                "git_name",
                "未能读取 Git 状态。请刷新重试，并确认本机已安装 Git。",
            );
            return;
        };
        self.txt("git_name", git.name());
        self.txt("git_files_note", &git.counts());
        self.hide("git_changed", git.changed_files.is_empty());
        self.fill(
            "git_files",
            &git.changed_files
                .iter()
                .map(|path| tpl::file_row("git_file", path))
                .collect::<String>(),
        );
        let empty = if problem.is_empty() {
            no_diff(diff, staged, filtered)
        } else {
            Some(problem)
        };
        self.txt("git_empty", empty.unwrap_or_default());
        self.hide("git_empty", empty.is_none());
        self.hide("git_diff", empty.is_some());
        self.fill(
            "git_diff",
            &if empty.is_some() {
                String::new()
            } else {
                tpl::git_diff(diff)
            },
        );
    }

    /// The answer to a lookup, unless the user has left its page.
    pub fn found(self: &Rc<Self>, app: &Rc<Runtime>, sent: &Value, reply: Reply) {
        let page = self.last.borrow().page;
        match (sent["action"].as_str().unwrap_or_default(), page) {
            ("browse_files", Page::Files) => {
                let count = reply.files.len();
                self.fill(
                    "files",
                    &reply
                        .files
                        .iter()
                        .map(|path| tpl::file_row("open_file", path))
                        .collect::<String>(),
                );
                self.last.borrow_mut().note = if count == 0 {
                    "没有匹配的文本文件。".into()
                } else if count >= FILES_SHOWN {
                    format!("显示前 {count} 个文件，可继续输入以缩小范围")
                } else {
                    format!("{count} 个文件")
                };
            }
            ("file_preview", Page::File) => {
                self.set_value("file_first", &reply.first.to_string());
                self.set_value("file_last", &reply.last.to_string());
                self.fill("file_source", &tpl::source(&reply.content, reply.first));
                if let Some(el) = self.el("file_source") {
                    el.set_scroll_top(0);
                }
                self.last.borrow_mut().file = Some(Opened {
                    path: reply.path,
                    shown: (reply.first, reply.last),
                    total: Some(reply.total_lines),
                });
            }
            ("file_excerpt", Page::File) => {
                let Some(text) = append(&self.text("prompt"), &reply.text) else {
                    app.fail("加入后超过 60,000 字节，请缩小行范围。");
                    return;
                };
                if crate::plan_key::contains_plan_key(&reply.text) {
                    app.fail("所选内容包含套餐密钥，未加入草稿。");
                    return;
                }
                self.set_draft(&text);
                self.page(app, Page::Chat);
            }
            ("git_status", Page::Git) => {
                self.show_git(reply.git.as_ref(), &reply.diff, &reply.diff_error)
            }
            ("export_markdown", Page::Export) => self.show_export(reply.filename, reply.markdown),
            ("import_list", Page::Import) => self.show_imports(&reply.items),
            _ => {}
        }
    }
}
