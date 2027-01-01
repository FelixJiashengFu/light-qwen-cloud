//! What a person has done to the page survives a redraw: keyboard focus,
//! opened details, wrapped code and scroll positions.
use super::*;

/// Names one control without holding the element, which a redraw may replace.
pub(super) struct Mark {
    selector: String,
    nth: u32,
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}
fn all(root: &Element, selector: &str) -> Vec<Element> {
    let mut found = Vec::new();
    if let Ok(list) = root.query_selector_all(selector) {
        for i in 0..list.length() {
            if let Some(el) = list.item(i).and_then(|n| n.dyn_into().ok()) {
                found.push(el);
            }
        }
    }
    found
}
fn usable(el: &Element) -> bool {
    el.is_connected() && !el.has_attribute("disabled") && matches!(el.closest("[hidden]"), Ok(None))
}
/// The reader may have scrolled away from the control, so do not scroll back.
fn focus_in_place(el: &Element) {
    if let Some(el) = el.dyn_ref::<HtmlElement>() {
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        let _ = el.focus_with_options(&options);
    }
}
fn active() -> Option<Element> {
    web_sys::window()?.document()?.active_element()
}

pub(super) fn wrap(block: &Element, on: bool) {
    flag(block, "data-wrapped", on);
    if let Ok(Some(btn)) = block.query_selector("[data-act=wrap]") {
        attr(&btn, "aria-pressed", if on { "true" } else { "false" });
        btn.set_text_content(Some(if on { "横滚" } else { "折行" }));
    }
}

/// State of one message, by position inside it. A reply only grows.
pub(super) struct Kept {
    open: Vec<bool>,
    wrapped: Vec<bool>,
    scroll: Vec<(i32, i32)>,
}
impl Kept {
    fn details(el: &Element) -> Vec<Element> {
        if el.tag_name().eq_ignore_ascii_case("details") {
            vec![el.clone()]
        } else {
            all(el, "details")
        }
    }
    pub(super) fn of(el: &Element) -> Self {
        let has =
            |list: Vec<Element>, name: &str| list.iter().map(|e| e.has_attribute(name)).collect();
        Self {
            open: has(Self::details(el), "open"),
            wrapped: has(all(el, ".lqc-fence"), "data-wrapped"),
            scroll: all(el, "pre")
                .iter()
                .map(|p| (p.scroll_left(), p.scroll_top()))
                .collect(),
        }
    }
    pub(super) fn apply(&self, el: &Element) {
        for (item, on) in Self::details(el).iter().zip(&self.open) {
            flag(item, "open", *on);
        }
        for (block, on) in all(el, ".lqc-fence").iter().zip(&self.wrapped) {
            if *on {
                wrap(block, true);
            }
        }
        for (pre, (left, top)) in all(el, "pre").iter().zip(&self.scroll) {
            if (*left, *top) != (0, 0) {
                pre.set_scroll_left(*left);
                pre.set_scroll_top(*top);
            }
        }
    }
}

impl View {
    /// Replace generated markup only when it differs, so that a quiet poll
    /// leaves focus and selection alone.
    pub(super) fn fill(&self, key: &'static str, html: &str) {
        let mark = hash(html);
        if self.filled.borrow().get(key) != Some(&mark)
            && let Some(el) = self.el(key)
        {
            el.set_inner_html(html);
            self.filled.borrow_mut().insert(key, mark);
        }
    }

    pub(super) fn focused(&self) -> Option<Mark> {
        let el = active().filter(|el| el != &self.root && self.root.contains(Some(el)))?;
        if let Some(key) = el.get_attribute("data-ui") {
            return Some(Mark {
                selector: format!("[data-ui={}]", quoted(&key)),
                nth: 0,
            });
        }
        if let Ok(Some(message)) = el.closest("[data-message]") {
            let key = message.get_attribute("data-message")?;
            let selector = format!("[data-message={}] :is(button,summary,pre)", quoted(&key));
            let nth = all(&self.root, &selector).iter().position(|e| e == &el)?;
            return Some(Mark {
                selector,
                nth: nth as u32,
            });
        }
        let mut selector = String::new();
        // A key press meant for one operation must not reach the next one.
        if let Ok(Some(card)) = el.closest("[data-approval]") {
            selector = format!(
                "[data-approval={}] ",
                quoted(&card.get_attribute("data-approval")?)
            );
        }
        for name in ["data-act", "data-id", "data-path", "data-index"] {
            if let Some(value) = el.get_attribute(name) {
                selector.push_str(&format!("[{name}={}]", quoted(&value)));
            }
        }
        Some(Mark { selector, nth: 0 })
    }

    /// Put focus back when the redraw removed, hid or disabled the control.
    /// A control disabled by a running request is waited for.
    pub(super) fn refocus(&self, app: &Runtime, before: Option<Mark>) {
        if before.is_some() {
            self.held.replace(before);
        }
        let lost = active().is_none_or(|el| {
            el.tag_name().eq_ignore_ascii_case("body")
                || self.root.contains(Some(&el)) && !usable(&el)
        });
        let Some(mark) = self.held.take().filter(|_| lost) else {
            return;
        };
        let control = all(&self.root, &mark.selector)
            .into_iter()
            .nth(mark.nth as usize);
        if let Some(el) = control.as_ref().filter(|el| usable(el)) {
            return focus_in_place(el);
        }
        if app.waiting.get() {
            self.held.replace(Some(mark));
            return;
        }
        // A save button is disabled once there is nothing left to save. Its
        // section is closer than the first field of the page.
        let section = control
            .and_then(|el| el.closest("details").ok().flatten())
            .and_then(|el| el.query_selector("summary").ok().flatten())
            .filter(usable);
        let page = self.last.borrow().page;
        let next = if mark.selector.starts_with("[data-approval") {
            self.el("flow")
        } else {
            section.or_else(|| self.el(page.landing()))
        };
        if let Some(el) = next {
            focus_in_place(&el);
        }
    }
}
