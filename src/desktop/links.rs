//! Addresses in replies. They are data until the user has seen the whole
//! address and asks for it to be copied or opened.
use super::*;
use eframe::egui::text::LayoutJob;
use light_qwen_cloud::access::{has_plan_key, redact};
use std::{ops::Range, sync::Arc};

const MAX_ADDRESS: usize = 2048;

/// Formatted text with the addresses behind some of its characters.
pub(super) struct Rich {
    job: Arc<LayoutJob>,
    links: Vec<Link>,
}
struct Link {
    chars: Range<usize>,
    url: String,
}

/// Web addresses written without Markdown syntax, as byte ranges.
fn bare(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("http") {
        let start = from + at;
        let rest = &text[start..];
        let Some(scheme) = ["https://", "http://"]
            .into_iter()
            .find(|s| rest.starts_with(s))
        else {
            from = start + 4;
            continue;
        };
        // Chinese text often follows an address without a space.
        let len = rest
            .find(|ch: char| !ch.is_ascii_graphic() || "<>\"'`|\\^{}".contains(ch))
            .unwrap_or(rest.len());
        let mut address = &rest[..len];
        let count = |ch| rest[..len].matches(ch).count();
        let mut round = count(')').saturating_sub(count('('));
        let mut square = count(']').saturating_sub(count('['));
        while let Some(last) = address.chars().last() {
            match last {
                '.' | ',' | ';' | ':' | '!' | '?' | '*' | '~' => {}
                ')' if round > 0 => round -= 1,
                ']' if square > 0 => square -= 1,
                _ => break,
            }
            address = &address[..address.len() - 1];
        }
        if address.len() > scheme.len() {
            out.push(start..start + address.len());
        }
        from = start + len;
    }
    out
}

impl Rich {
    /// `links` are byte ranges in `line`, in order and without overlap.
    pub fn new(line: LayoutJob, links: Vec<(Range<usize>, String)>, c: Palette) -> Self {
        let mut found = links;
        for range in bare(&line.text) {
            let i = found.partition_point(|(r, _)| r.end <= range.start);
            if found.get(i).is_none_or(|(r, _)| r.start >= range.end) {
                let url = line.text[range.clone()].to_owned();
                found.insert(i, (range, url));
            }
        }
        if found.is_empty() {
            return Self {
                job: Arc::new(line),
                links: Vec::new(),
            };
        }
        let mut job = LayoutJob::default();
        let mut next = 0;
        for section in &line.sections {
            let (mut at, end) = (section.byte_range.start.0, section.byte_range.end.0);
            while at < end {
                while found.get(next).is_some_and(|(r, _)| r.end <= at) {
                    next += 1;
                }
                let mut format = section.format.clone();
                let stop = match found.get(next) {
                    Some((r, _)) if r.start <= at => {
                        format.color = c.accent;
                        format.underline = Stroke::new(1., c.accent.gamma_multiply(0.45));
                        r.end
                    }
                    Some((r, _)) => r.start,
                    None => end,
                }
                .min(end);
                job.append(&line.text[at..stop], 0., format);
                at = stop;
            }
        }
        let (mut byte, mut chars) = (0, 0);
        let mut position = |to: usize| {
            chars += line.text[byte..to].chars().count();
            byte = to;
            chars
        };
        let links = found
            .into_iter()
            .map(|(r, url)| Link {
                chars: position(r.start)..position(r.end),
                url,
            })
            .collect();
        Self {
            job: Arc::new(job),
            links,
        }
    }

    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.job.text
    }

    /// Selectable text. Returns the address that was clicked.
    pub fn show(&self, ui: &mut Ui, c: Palette) -> Option<String> {
        if self.links.is_empty() {
            ui.add(Label::new(self.job.clone()).wrap().selectable(true));
            return None;
        }
        let mut job = (*self.job).clone();
        job.wrap.max_width = ui.available_width();
        let galley = ui.painter().layout_job(job);
        let label = ui.add(Label::new(galley.clone()).selectable(true));
        let origin = label.rect.min.to_vec2();
        let mut clicked = None;
        let (mut first, mut next) = (0, 0);
        for (n, row) in galley.rows.iter().enumerate() {
            let end = first + row.glyphs.len();
            while let Some(link) = self.links.get(next).filter(|l| l.chars.start < end) {
                let from = link.chars.start.max(first) - first;
                let to = link.chars.end.min(end).saturating_sub(first);
                if from < to {
                    let r = Rect::from_min_max(
                        pos2(row.pos.x + row.glyphs[from].pos.x, row.rect().top()),
                        pos2(row.pos.x + row.glyphs[to - 1].max_x(), row.rect().bottom()),
                    )
                    .translate(origin);
                    // A link that wraps is one stop for the Tab key.
                    let starts = link.chars.start >= first;
                    let res = ui.interact(
                        r,
                        label.id.with(("link", next, n)),
                        if starts { Sense::click() } else { Sense::CLICK },
                    );
                    if starts {
                        res.widget_info(|| {
                            let text = galley.text().chars();
                            let text = text.skip(link.chars.start).take(link.chars.len());
                            WidgetInfo::labeled(
                                accesskit::Role::Link,
                                true,
                                text.collect::<String>(),
                            )
                        });
                    }
                    if hot(&res) {
                        ui.painter().hline(
                            r.x_range(),
                            r.bottom() - 2.,
                            Stroke::new(1.5, c.accent),
                        );
                    }
                    if res
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(short(&link.url, 300))
                        .clicked()
                    {
                        clicked = Some(link.url.clone());
                    }
                }
                if link.chars.end > end {
                    break;
                }
                next += 1;
            }
            first += row.char_count_including_newline().0;
        }
        clicked
    }
}

pub(super) struct Address {
    full: String,
    host: String,
    query: bool,
    /// Why this address can only be copied.
    refused: Option<&'static str>,
}

/// Only complete web addresses can be opened. Parsing also turns look-alike
/// letters into plain ASCII, so that what is shown is where it leads.
pub(super) fn address(raw: &str) -> Address {
    let raw = raw.trim();
    let url = reqwest::Url::parse(raw)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host());
    let Some(url) = url else {
        // Direction marks could make the shown text read differently.
        let plain = |ch: &char| {
            !ch.is_control()
                && !matches!(ch, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        };
        return Address {
            full: redact(&raw.chars().filter(plain).collect::<String>()),
            host: String::new(),
            query: false,
            refused: Some("这不是完整的网页地址，只能复制。"),
        };
    };
    // What is opened is what is shown, so a hidden part cannot be opened.
    let full = redact(url.as_str());
    let refused = if has_plan_key(raw) || full != url.as_str() {
        Some("地址中含有疑似密钥，不能打开。")
    } else if !url.username().is_empty() || url.password().is_some() {
        Some("地址中带有用户名，容易与其他网站混淆，只能复制。")
    } else if url.as_str().len() > MAX_ADDRESS {
        Some("地址过长，只能复制。")
    } else {
        None
    };
    Address {
        full,
        host: url.host_str().unwrap_or_default().to_owned(),
        query: url.query().is_some(),
        refused,
    }
}

impl Desktop {
    pub(super) fn show_link(&mut self, raw: &str) {
        self.link = Some(address(raw));
        self.open(Overlay::Link);
    }

    pub(super) fn link_dialog(&mut self, ui: &mut Ui, c: Palette) {
        let Some(link) = &self.link else {
            self.close();
            return;
        };
        if !link.host.is_empty() {
            heading(ui, c, &link.host);
        }
        let height = (ui.ctx().content_rect().height() - 330.).clamp(60., 260.);
        Frame::new()
            .fill(c.rail)
            .corner_radius(10)
            .inner_margin(13)
            .stroke(Stroke::new(1., c.edge))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ScrollArea::vertical()
                    .id_salt("address")
                    .max_height(height)
                    .show(ui, |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(&link.full)
                                    .monospace()
                                    .size(13.5)
                                    .color(c.ink),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    });
            });
        match link.refused {
            Some(why) => {
                ui.label(RichText::new(why).size(13.5).color(c.danger));
            }
            None => info(
                ui,
                c,
                "链接来自模型的回复。核对完整地址后，再用系统浏览器打开。",
            ),
        }
        if link.query {
            info(ui, c, "地址带有参数，打开后对方会收到这些内容。");
        }
        ui.add_space(6.);
        let (full, can_open) = (link.full.clone(), link.refused.is_none());
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
        if button(
            ui,
            c,
            rect(r.left(), r.top(), 84., 38.),
            "取消",
            None,
            Kind::Border,
        ) {
            self.close();
        }
        let copy = r.right() - if can_open { 288. } else { 122. };
        if button(
            ui,
            c,
            rect(copy, r.top(), 122., 38.),
            "复制地址",
            Some(Glyph::Copy),
            Kind::Border,
        ) {
            ui.ctx().copy_text(full.clone());
            self.close();
            self.success("已复制地址。");
        }
        if can_open
            && button(
                ui,
                c,
                rect(r.right() - 158., r.top(), 158., 38.),
                "在浏览器中打开",
                Some(Glyph::Link),
                Kind::Primary,
            )
        {
            self.close();
            self.go(&full);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_end_where_the_sentence_continues() {
        let found = |text: &str| {
            bare(text)
                .into_iter()
                .map(|r| text[r].to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            found("见https://a.example/x_(y)，或 (http://b.example/?q=1)。https://，http"),
            ["https://a.example/x_(y)", "http://b.example/?q=1"]
        );
        assert_eq!(
            found("<a href=\"https://c.example/d\">https://c.example/d.</a>"),
            ["https://c.example/d", "https://c.example/d"]
        );
        // Trimming stays linear for a hostile reply.
        assert!(found(&format!("https://{}", ")".repeat(200_000))).is_empty());
    }

    #[test]
    fn only_complete_web_addresses_can_be_opened() {
        let good = address("HTTPS://Docs.Example/a b?x=1#y");
        assert_eq!(good.full, "https://docs.example/a%20b?x=1#y");
        assert!(good.refused.is_none() && good.query);
        // A Cyrillic letter is shown in its ASCII form.
        let other = address("https://ex\u{0430}mple.com/");
        assert!(other.host.starts_with("xn--") && other.full.contains("xn--"));
        for bad in [
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            "ms-settings:display",
            "\\\\server\\share\\run.exe",
            "docs/readme.md",
            "https://qwencloud.com@evil.example/",
            "https://",
            "",
        ] {
            assert!(address(bad).refused.is_some(), "{bad}");
        }
        assert!(
            address(&format!("https://a.example/{}", "x".repeat(3000)))
                .refused
                .is_some()
        );
        let secret = format!("https://a.example/?k=sk-sp-{}", "a1B2c3D4".repeat(5));
        let secret = address(&secret);
        assert!(secret.refused.is_some() && !secret.full.contains("a1B2c3D4"));
        // Also for keys of other services, which are hidden in the same way.
        let other = address(&format!(
            "https://a.example/?t=ghp_{}",
            "a1B2c3D4".repeat(5)
        ));
        assert!(other.refused.is_some() && !other.full.contains("a1B2c3D4"));
        assert_eq!(address("a\u{202e}b").full, "ab");
    }
}
