//! Sidebar navigation and conversation controls. UI item indexes are local
//! to the rendered slice. Only the helper's original index is valid for forks.
use super::*;
use std::fmt::Write;

fn role(role: &str) -> &'static str {
    match role {
        "user" => "我",
        "assistant" => "QwenCloud",
        "tool" => "工具",
        _ => "提示",
    }
}

impl View {
    pub(super) fn render_find(&self, s: &Snapshot) {
        let query = self.value("find_text").trim().to_lowercase();
        let mut count = 0;
        let mut html = String::new();
        for (index, m) in s.messages.iter().enumerate().rev() {
            if !matches!(m.role.as_str(), "user" | "assistant") {
                continue;
            }
            let Some(snippet) = tpl::search_excerpt(&m.text, &query) else {
                continue;
            };
            let _ = write!(
                html,
                r#"<button type="button" class="lqc-result" data-act="locate" data-index="{index}"><small>{} · {}</small><span>{snippet}</span></button>"#,
                role(&m.role),
                tpl::esc(&short_time(m.at)),
            );
            count += 1;
        }
        self.txt("find_count", &format!("当前侧栏内匹配 {count} 条问答"));
        if let Some(list) = self.el("find_results") {
            list.set_inner_html(&html);
        }
    }

    pub(super) fn render_context(&self, s: &Snapshot) {
        let info = &s.context;
        self.txt(
            "context_count",
            &format!("携带 {} / {} 条历史问答", info.included, info.available),
        );
        let bytes = info.bytes + self.text("prompt").trim().len();
        self.txt(
            "context_bytes",
            &format!(
                "正文与草稿 {} / 1,200,000 字节{}",
                grouped(bytes as u64),
                if bytes > 1_200_000 {
                    " · 请减少历史或缩短草稿"
                } else {
                    ""
                }
            ),
        );
        let mut html = String::new();
        let mut visible = 0;
        for m in &s.messages {
            if !m.index.is_some_and(|n| n >= info.start)
                || !matches!(m.role.as_str(), "assistant" | "user")
                || m.text.trim().is_empty()
            {
                continue;
            }
            let short = m.text.chars().take(120).collect::<String>();
            let _ = write!(
                html,
                "<div><strong>{}</strong> {}</div>",
                role(&m.role),
                tpl::esc(&short)
            );
            visible += 1;
        }
        if info.included == 0 {
            html = "<p>只发送下一条问题，不携带历史问答。</p>".into();
        } else if visible < info.included {
            html.insert_str(
                0,
                &format!(
                    "<p>还有 {} 条较早的问答在此预览范围外。</p>",
                    info.included - visible
                ),
            );
        }
        if let Some(list) = self.el("context_list") {
            list.set_inner_html(&html);
        }
    }

    pub(super) fn branch_or_quote(
        &self,
        app: &Rc<Runtime>,
        s: &Snapshot,
        btn: &Element,
        quote: bool,
    ) {
        let Some(index) = btn
            .closest("article[data-index]")
            .ok()
            .flatten()
            .and_then(|node| node.get_attribute("data-index"))
            .and_then(|n| n.parse::<usize>().ok())
        else {
            return;
        };
        let Some(m) = s.messages.get(index) else {
            return;
        };
        if quote {
            self.insert(&format!(
                "{}\n\n",
                m.text
                    .lines()
                    .map(|line| format!("> {line}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
            app.paint();
        } else if let Some(original) = m.index {
            if s.busy {
                app.fail("请等待本轮结束后再创建分支。");
                return;
            }
            self.last.borrow_mut().branch = Some((original, s.version.clone()));
            self.txt(
                "branch_sample",
                &m.text.chars().take(260).collect::<String>(),
            );
            self.txt(
                "branch_note",
                if m.role == "user" {
                    "保留前面的问答，把这条问题放入新分支的输入框。"
                } else {
                    "保留截至本条回复的问答，从这里独立继续。"
                },
            );
            self.page(app, Page::Branch);
        }
    }

    pub(super) fn reveal(&self, app: &Runtime, index: usize) {
        self.page(app, Page::Chat);
        if let Some(old) = self.query("[data-match]") {
            let _ = old.remove_attribute("data-match");
        }
        if let Some(row) = self.query(&format!("article[data-index='{index}']")) {
            attr(&row, "data-match", "1");
            row.scroll_into_view_with_bool(true);
        }
    }
}
