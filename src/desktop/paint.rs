use eframe::egui::{self, *};

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub page: Color32,
    pub rail: Color32,
    pub card: Color32,
    pub ink: Color32,
    pub hint: Color32,
    pub soft: Color32,
    pub accent: Color32,
    pub action: Color32,
    pub tint: Color32,
    pub hover: Color32,
    pub edge: Color32,
    pub bar: Color32,
    pub danger: Color32,
    pub good: Color32,
}
pub fn hex(x: u32) -> Color32 {
    Color32::from_rgb((x >> 16) as u8, (x >> 8) as u8, x as u8)
}
impl Palette {
    pub fn new(dark: bool) -> Self {
        let color = |day, night| hex(if dark { night } else { day });
        Self {
            dark,
            page: color(0xffffff, 0x17181e),
            rail: color(0xf7f7fb, 0x111217),
            card: color(0xffffff, 0x21222a),
            ink: color(0x1c1b2c, 0xf0effa),
            hint: color(0x626476, 0xb3b3c8),
            soft: color(0x76798c, 0x9d9eb2),
            accent: color(0x6440db, 0xb7a2ff),
            action: color(0x6942e8, 0x7b55eb),
            tint: color(0xefeaff, 0x322a4b),
            hover: color(0xececf4, 0x292a35),
            edge: color(0xe6e6ef, 0x30313d),
            bar: color(0xd3d4e1, 0x46485b),
            danger: color(0xb3384f, 0xff93a6),
            good: color(0x167b60, 0x6edec1),
        }
    }
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w.max(0.), h.max(0.)))
}
pub fn font(size: f32, bold: bool) -> FontId {
    if bold {
        FontId::new(size, FontFamily::Name("heading".into()))
    } else {
        FontId::proportional(size)
    }
}
type Face = Option<std::sync::Arc<FontData>>;

#[cfg(not(target_os = "macos"))]
fn system_faces() -> [Face; 4] {
    let root = std::env::var("WINDIR").unwrap_or_else(|_| "C:/Windows".into());
    let load = |paths: &[&str]| {
        paths
            .iter()
            .find_map(|p| std::fs::read(p).ok())
            .map(|b| FontData::from_owned(b).into())
    };
    let regular = load(&[
        &format!("{root}/Fonts/segoeui.ttf"),
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ]);
    let semibold = load(&[
        &format!("{root}/Fonts/seguisb.ttf"),
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ]);
    let cjk = load(&[
        &format!("{root}/Fonts/msyh.ttc"),
        &format!("{root}/Fonts/simhei.ttf"),
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    ]);
    let cjk_bold = load(&[
        &format!("{root}/Fonts/msyhbd.ttc"),
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
    ]);
    [regular, semibold, cjk, cjk_bold]
}

// Newer releases keep PingFang in a versioned MobileAsset directory.
// Use the built-in GB collection if necessary. TTC face order varies by
// OS release, so choose Simplified Chinese weights by PostScript name.
#[cfg(target_os = "macos")]
fn system_faces() -> [Face; 4] {
    use skrifa::{FontRef, MetadataProvider, string::StringId};
    let root = std::path::Path::new("/System/Library/Fonts");
    let regular: Face = std::fs::read(root.join("SFNS.ttf"))
        .ok()
        .map(|bytes| FontData::from_owned(bytes).into());
    let semibold = regular.as_ref().map(|face| {
        let mut heading = (**face).clone();
        heading.tweak.coords.push(b"wght", 600.);
        heading.into()
    });
    for (path, normal, bold) in [
        ("PingFang.ttc", "PingFangSC-Regular", "PingFangSC-Semibold"),
        (
            "Hiragino Sans GB.ttc",
            "HiraginoSansGB-W3",
            "HiraginoSansGB-W6",
        ),
        ("STHeiti Light.ttc", "STHeitiSC-Light", "STHeitiSC-Light"),
        (
            "Supplemental/Arial Unicode.ttf",
            "ArialUnicodeMS",
            "ArialUnicodeMS",
        ),
    ] {
        let Ok(bytes) = std::fs::read(root.join(path)) else {
            continue;
        };
        let data = FontData::from_owned(bytes);
        let face = |name: &str| -> Face {
            (0..64)
                .map_while(|index| {
                    FontRef::from_index(data.bytes(), index)
                        .ok()
                        .map(|font| (index, font))
                })
                .find(|(_, font)| {
                    font.localized_strings(StringId::POSTSCRIPT_NAME)
                        .any(|s| s.to_string() == name)
                })
                .map(|(index, _)| FontData::from_blob(data.font.clone(), index).into())
        };
        if let Some(cjk) = face(normal) {
            return [regular, semibold, Some(cjk), face(bold)];
        }
    }
    [regular, semibold, None, None]
}

/// Check marks, warning signs, arrows and Korean are missing from both UI
/// fonts on Windows. Without these files a pass looks the same as a failure.
#[cfg(windows)]
fn symbol_faces() -> Vec<(&'static str, FontData)> {
    let root = std::env::var("WINDIR").unwrap_or_else(|_| "C:/Windows".into());
    [("symbols", "seguisym.ttf"), ("korean", "malgun.ttf")]
        .into_iter()
        .filter_map(|(name, file)| {
            let bytes = std::fs::read(format!("{root}/Fonts/{file}")).ok()?;
            Some((name, FontData::from_owned(bytes)))
        })
        .collect()
}
#[cfg(not(windows))]
fn symbol_faces() -> Vec<(&'static str, FontData)> {
    Vec::new()
}

pub fn setup_fonts(ctx: &Context) {
    let mut f = FontDefinitions::default();
    let mut normal = Vec::new();
    let mut bold = Vec::new();
    let [regular, semibold, cjk, cjk_bold] = system_faces();
    if let Some(data) = regular {
        f.font_data.insert("ui".into(), data);
        normal.push("ui".into());
    }
    if let Some(data) = semibold {
        f.font_data.insert("semibold".into(), data);
        bold.push("semibold".into());
    }
    if let Some(data) = cjk {
        f.font_data.insert("cjk".into(), data);
        normal.push("cjk".into());
        f.families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("cjk".into());
    }
    if let Some(data) = cjk_bold {
        f.font_data.insert("bold-cjk".into(), data);
        bold.push("bold-cjk".into());
    }
    normal.extend(f.families[&FontFamily::Proportional].clone());
    for (name, data) in symbol_faces() {
        f.font_data.insert(name.into(), data.into());
        normal.push(name.into());
        f.families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(name.into());
    }
    bold.extend(normal.clone());
    f.families.insert(FontFamily::Proportional, normal);
    f.families.insert(FontFamily::Name("heading".into()), bold);
    ctx.set_fonts(f);
}

pub fn theme(ctx: &Context, c: Palette) {
    ctx.set_theme(if c.dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    });
    let mut v = if c.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.override_text_color = Some(c.ink);
    v.panel_fill = c.page;
    v.window_fill = c.card;
    v.window_stroke = Stroke::new(1., c.edge);
    v.extreme_bg_color = c.card;
    v.faint_bg_color = c.rail;
    v.selection.bg_fill = c.action.gamma_multiply(0.3);
    v.selection.stroke = Stroke::new(1.5, c.accent);
    v.hyperlink_color = c.accent;
    v.widgets.inactive.bg_fill = c.card;
    v.widgets.inactive.weak_bg_fill = c.card;
    v.widgets.inactive.bg_stroke = Stroke::new(1., c.edge);
    v.widgets.inactive.fg_stroke = Stroke::new(1.5, c.hint);
    v.widgets.active.bg_fill = c.tint;
    v.widgets.active.fg_stroke = Stroke::new(1.6, c.accent);
    v.widgets.active.bg_stroke = Stroke::new(1., c.accent);
    v.widgets.hovered.bg_fill = c.hover;
    v.widgets.hovered.weak_bg_fill = c.hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1., c.bar);
    v.widgets.hovered.fg_stroke = Stroke::new(1.5, c.ink);
    ctx.set_visuals(v);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = vec2(8., 8.);
        style.spacing.button_padding = vec2(11., 7.);
        style.spacing.interact_size = vec2(28., 30.);
        style.text_styles.insert(TextStyle::Body, font(14., false));
        style
            .text_styles
            .insert(TextStyle::Button, font(14., false));
        style.text_styles.insert(TextStyle::Small, font(12., false));
        style
            .text_styles
            .insert(TextStyle::Monospace, FontId::monospace(13.));
    });
}
pub fn paint_box(p: &Painter, r: Rect, radius: u8, fill: Color32, border: Color32) {
    p.rect_filled(r, radius, fill);
    if border != Color32::TRANSPARENT {
        p.rect_stroke(r, radius, Stroke::new(1., border), StrokeKind::Inside);
    }
}
pub fn text(
    p: &Painter,
    at: Pos2,
    align: Align2,
    s: &str,
    size: f32,
    bold: bool,
    color: Color32,
) -> Rect {
    p.text(at, align, s, font(size, bold), color)
}
pub fn line(p: &Painter, at: Pos2, s: &str, size: f32, bold: bool, color: Color32) -> Rect {
    text(p, at, Align2::LEFT_CENTER, s, size, bold, color)
}
pub fn clipped(p: &Painter, r: Rect, s: &str, size: f32, bold: bool, color: Color32) {
    let job = egui::text::LayoutJob::simple_singleline(
        s.replace(['\n', '\r'], " "),
        font(size, bold),
        color,
    );
    clipped_job(p, r, job, color);
}

pub fn clipped_job(p: &Painter, r: Rect, mut job: egui::text::LayoutJob, color: Color32) {
    job.wrap.max_width = r.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    p.with_clip_rect(r.intersect(p.clip_rect())).galley(
        pos2(r.left(), r.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
}
pub fn sub(ui: &mut Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(r)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(r.intersect(ui.clip_rect()));
    child
}

#[derive(Clone, Copy)]
pub enum Glyph {
    Star,
    Plus,
    Import,
    Folder,
    Chevron,
    Right,
    Arrow,
    Link,
    Search,
    Sun,
    Moon,
    Settings,
    Dots,
    Chat,
    Pin,
    Copy,
    Trash,
    Key,
    Check,
    X,
    Send,
    Stop,
    Model,
    Layers,
    Pen,
    Stats,
    Quote,
    Terminal,
    Book,
    Shield,
    Eye,
    Download,
    Panel,
    Clock,
    Refresh,
    Branch,
    Template,
}
pub fn symbol(p: &Painter, g: Glyph, at: Pos2, size: f32, col: Color32) {
    let k = size / 24.;
    let a = at - vec2(size / 2., size / 2.);
    let pt = |x: f32, y: f32| a + vec2(x * k, y * k);
    let pen = Stroke::new((size * 0.079).max(1.25), col);
    let path = |v: &[(f32, f32)]| {
        p.line(v.iter().map(|&(x, y)| pt(x, y)).collect(), pen);
    };
    let circle = |x, y, r| {
        p.circle_stroke(pt(x, y), r * k, pen);
    };
    let dot = |x, y| {
        p.circle_filled(pt(x, y), 1.68 * k, col);
    };
    let square = |x, y, w: f32, h: f32| {
        p.rect_stroke(
            Rect::from_min_size(pt(x, y), vec2(w * k, h * k)),
            2,
            pen,
            StrokeKind::Middle,
        );
    };
    use Glyph::*;
    match g {
        Star => {
            let v = (0..=10)
                .map(|i| {
                    let theta = std::f32::consts::PI * (i as f32 / 5. - 0.5);
                    let radius = if i % 2 == 0 { 9.3 } else { 4.45 };
                    pt(12. + theta.cos() * radius, 12. + theta.sin() * radius)
                })
                .collect();
            p.line(v, pen);
        }
        Plus => {
            path(&[(4., 12.), (20., 12.)]);
            path(&[(12., 4.), (12., 20.)])
        }
        Chevron => path(&[(6., 9.), (12., 15.), (18., 9.)]),
        Right => path(&[(9., 6.), (15., 12.), (9., 18.)]),
        Arrow => {
            path(&[(3., 12.), (20., 12.)]);
            path(&[(13., 5.), (20., 12.), (13., 19.)])
        }
        Folder => {
            path(&[
                (2., 18.),
                (2., 5.),
                (3., 4.),
                (9., 4.),
                (11.5, 7.),
                (21., 7.),
                (22., 8.),
                (22., 19.),
                (21., 20.),
                (3., 20.),
                (2., 18.),
            ]);
            path(&[(2., 10.), (22., 10.)])
        }
        Link => {
            path(&[(6., 18.), (18., 6.)]);
            path(&[(7., 6.), (18., 6.), (18., 17.)])
        }
        Search => {
            circle(10., 10., 7.);
            path(&[(15., 15.), (21., 21.)])
        }
        Moon => path(&[
            (20., 15.),
            (18., 18.5),
            (14., 21.),
            (10., 21.),
            (6., 19.),
            (3., 15.),
            (3., 10.),
            (5., 6.),
            (9., 3.5),
            (12., 3.),
            (10., 6.),
            (10., 10.),
            (12., 13.5),
            (16., 15.5),
            (20., 15.),
        ]),
        Sun => {
            circle(12., 12., 4.);
            for i in 0..8 {
                let u = Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
                p.line_segment([at + u * (7. * k), at + u * (10.5 * k)], pen);
            }
        }
        Settings => {
            circle(12., 12., 3.);
            let mut points = vec![];
            for i in 0..8 {
                for (da, r) in [
                    (-0.37, 7.6),
                    (-0.2, 7.6),
                    (-0.13, 10.),
                    (0.13, 10.),
                    (0.2, 7.6),
                ] {
                    points.push(
                        at + Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4 + da) * (r * k),
                    )
                }
            }
            p.add(Shape::closed_line(points, pen));
        }
        Chat => path(&[
            (3., 15.),
            (3., 6.),
            (5., 4.),
            (19., 4.),
            (21., 6.),
            (21., 16.),
            (19., 18.),
            (9., 18.),
            (4., 21.),
            (4., 17.),
            (3., 15.),
        ]),
        Dots => {
            dot(5., 12.);
            dot(12., 12.);
            dot(19., 12.)
        }
        Pin => {
            path(&[
                (10., 4.),
                (20., 14.),
                (16., 14.),
                (12., 18.),
                (6., 12.),
                (10., 8.),
                (10., 4.),
            ]);
            path(&[(9., 15.), (3., 21.)])
        }
        Copy => {
            square(8., 8., 13., 13.);
            path(&[(5., 16.), (3., 16.), (3., 3.), (16., 3.), (16., 5.)])
        }
        Trash => {
            path(&[(3., 6.), (21., 6.)]);
            path(&[(6., 6.), (7., 21.), (17., 21.), (18., 6.)]);
            path(&[(9., 6.), (9., 3.), (15., 3.), (15., 6.)]);
            path(&[(10., 10.), (10., 17.)]);
            path(&[(14., 10.), (14., 17.)])
        }
        Key => {
            circle(8., 15.5, 5.);
            path(&[(11.5, 12.), (20., 3.5), (22., 5.5)]);
            path(&[(16.5, 7.), (19.5, 10.)]);
            dot(7., 16.5)
        }
        Check => path(&[(4., 12.), (10., 18.), (21., 6.)]),
        X => {
            path(&[(5., 5.), (19., 19.)]);
            path(&[(5., 19.), (19., 5.)])
        }
        Send => {
            path(&[(5., 11.), (12., 4.), (19., 11.)]);
            path(&[(12., 4.), (12., 21.)])
        }
        Stop => {
            p.rect_filled(Rect::from_center_size(at, Vec2::splat(k * 13.)), 2, col);
        }
        Model => path(&[
            (12., 2.),
            (14.7, 9.3),
            (22., 12.),
            (14.7, 14.7),
            (12., 22.),
            (9.3, 14.7),
            (2., 12.),
            (9.3, 9.3),
            (12., 2.),
        ]),
        Layers => {
            path(&[(2., 8.), (12., 3.), (22., 8.), (12., 13.), (2., 8.)]);
            for y in [12., 16.] {
                path(&[(2., y), (12., y + 5.), (22., y)])
            }
        }
        Pen => {
            path(&[
                (4., 16.),
                (16.5, 3.5),
                (20.5, 7.5),
                (8., 20.),
                (3., 21.),
                (4., 16.),
            ]);
            path(&[(14., 6.), (18., 10.)])
        }
        Stats => {
            for (x, y) in [(5., 13.), (12., 4.), (19., 9.)] {
                path(&[(x, y), (x, 20.)])
            }
        }
        Quote => {
            path(&[
                (10., 6.),
                (5., 10.),
                (5., 18.),
                (10., 18.),
                (10., 13.),
                (5., 13.),
            ]);
            path(&[
                (20., 6.),
                (15., 10.),
                (15., 18.),
                (20., 18.),
                (20., 13.),
                (15., 13.),
            ])
        }
        Terminal => {
            square(2., 4., 20., 16.);
            path(&[(6., 9.), (9., 12.), (6., 15.)]);
            path(&[(12., 15.), (17., 15.)])
        }
        Template => {
            square(4., 3., 16., 18.);
            path(&[(8., 8.), (16., 8.)]);
            path(&[(8., 12.), (16., 12.)]);
            path(&[(8., 16.), (13., 16.)])
        }
        Book => path(&[
            (12., 6.),
            (8., 4.),
            (2., 4.),
            (2., 18.),
            (8., 18.),
            (12., 20.),
            (16., 18.),
            (22., 18.),
            (22., 4.),
            (16., 4.),
            (12., 6.),
            (12., 20.),
        ]),
        Shield => {
            path(&[
                (12., 2.),
                (20., 5.),
                (20., 12.),
                (18., 17.),
                (12., 22.),
                (6., 17.),
                (4., 12.),
                (4., 5.),
                (12., 2.),
            ]);
            path(&[(8., 11.5), (11., 14.5), (16., 9.)])
        }
        Eye => {
            circle(12., 12., 3.);
            path(&[
                (2., 12.),
                (6., 7.5),
                (12., 5.5),
                (18., 7.5),
                (22., 12.),
                (18., 16.5),
                (12., 18.5),
                (6., 16.5),
                (2., 12.),
            ])
        }
        Import | Download => {
            path(&[(3., 14.), (3., 20.), (21., 20.), (21., 14.)]);
            path(&[(12., 3.), (12., 15.)]);
            path(&[(7., 10.), (12., 15.), (17., 10.)])
        }
        Panel => {
            square(2., 4., 20., 16.);
            path(&[(9., 4.), (9., 20.)])
        }
        Clock => {
            circle(12., 12., 9.);
            path(&[(12., 6.), (12., 12.), (16., 14.)])
        }
        Refresh => {
            path(&[(21., 4.), (21., 10.), (15., 10.)]);
            path(&[
                (21., 10.),
                (18., 5.),
                (12., 3.),
                (6., 5.),
                (3., 10.),
                (4., 16.),
                (8., 20.),
                (14., 21.),
                (20., 17.),
            ])
        }
        Branch => {
            circle(6., 5., 2.5);
            circle(18., 5., 2.5);
            circle(6., 19., 2.5);
            path(&[(6., 7.5), (6., 16.5)]);
            path(&[(18., 7.5), (18., 10.), (16., 12.), (9., 12.), (6., 15.)])
        }
    }
}

/// A clickable area. `name` is what a screen reader announces, because
/// painted text is not part of the accessibility tree.
pub fn hit(
    ui: &mut Ui,
    r: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    name: &str,
) -> Response {
    let res = ui
        .interact(r, ui.scope_id().with(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    named(&res, name);
    res
}
pub fn named(res: &Response, name: &str) {
    res.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
}
/// Whether this is the current one of several choices.
pub fn chosen(res: &Response, on: bool) {
    res.ctx
        .accesskit_node_builder(res.id, |n| n.set_toggled(on.into()));
}
pub fn expanded(res: &Response, open: bool) {
    res.ctx
        .accesskit_node_builder(res.id, |n| n.set_expanded(open));
}
pub fn hot(res: &Response) -> bool {
    res.hovered() || res.has_focus()
}
/// The text painted in `r`, for a screen reader.
pub fn said(ui: &Ui, r: Rect, role: Role, text: &str) {
    let res = ui.interact(r, ui.scope_id().with(("said", text)), Sense::hover());
    res.widget_info(|| WidgetInfo::labeled(role, true, text));
}
/// Painted text that is read out when it changes.
pub fn announced(ui: &Ui, r: Rect, id: &str, role: Role, text: &str) {
    let res = ui.interact(r, ui.scope_id().with(id), Sense::hover());
    res.widget_info(|| WidgetInfo::labeled(role, true, text));
    ui.ctx().accesskit_node_builder(res.id, |n| {
        n.set_live(if role == Role::Alert {
            accesskit::Live::Assertive
        } else {
            accesskit::Live::Polite
        });
    });
}
pub fn icon(ui: &mut Ui, c: Palette, at: Pos2, g: Glyph, name: &str) -> bool {
    let r = Rect::from_center_size(at, vec2(32., 32.));
    let response = hit(ui, r, name, name).on_hover_text(name);
    if hot(&response) {
        ui.painter().rect_filled(r, 8, c.hover);
    }
    symbol(
        ui.painter(),
        g,
        at,
        18.,
        if hot(&response) { c.accent } else { c.hint },
    );
    response.clicked()
}
#[derive(Copy, Clone)]
pub enum Kind {
    Primary,
    Quiet,
    Plain,
    Border,
    Destructive,
}
pub fn button(ui: &mut Ui, c: Palette, r: Rect, label: &str, g: Option<Glyph>, kind: Kind) -> bool {
    button_if(ui, c, r, label, g, kind, true)
}
pub fn button_if(
    ui: &mut Ui,
    c: Palette,
    r: Rect,
    label: &str,
    g: Option<Glyph>,
    kind: Kind,
    on: bool,
) -> bool {
    let res = if on {
        hit(ui, r, label, label)
    } else {
        let res = ui.interact(r, ui.scope_id().with(label), Sense::hover());
        res.widget_info(|| WidgetInfo::labeled(Role::Button, false, label));
        res
    };
    let hot = hot(&res);
    let clear = Color32::TRANSPARENT;
    let (bg, stroke, fg) = match kind {
        _ if !on => (c.hover, clear, c.soft),
        Kind::Primary => (
            if hot { hex(0x5630cf) } else { c.action },
            clear,
            Color32::WHITE,
        ),
        Kind::Quiet => (if hot { c.hover } else { c.tint }, clear, c.accent),
        Kind::Border => (
            if hot { c.hover } else { c.card },
            c.edge,
            if hot { c.accent } else { c.ink },
        ),
        Kind::Plain => (
            if hot { c.hover } else { clear },
            clear,
            if hot { c.accent } else { c.hint },
        ),
        Kind::Destructive => (
            if hot { hex(0xad2e45) } else { hex(0xc73851) },
            clear,
            Color32::WHITE,
        ),
    };
    let p = ui.painter();
    paint_box(p, r, 9, bg, stroke);
    let f = font(
        14.,
        matches!(kind, Kind::Primary | Kind::Destructive | Kind::Quiet),
    );
    let galley = p.layout_no_wrap(label.into(), f, fg);
    let size = galley.size();
    let offset = if g.is_some() { 12. } else { 0. };
    if let Some(g) = g {
        symbol(
            p,
            g,
            pos2(r.center().x - size.x * 0.5 - 5., r.center().y),
            17.,
            fg,
        )
    }
    p.galley(r.center() - size * 0.5 + vec2(offset, 0.), galley, fg);
    on && res.clicked()
}

pub fn link(ui: &mut Ui, c: Palette, x: f32, y: f32, label: &str, url: &'static str) -> bool {
    let r = line(ui.painter(), pos2(x, y), label, 13., false, c.accent);
    symbol(
        ui.painter(),
        Glyph::Link,
        r.right_center() + vec2(10., 0.),
        14.,
        c.accent,
    );
    let response = hit(
        ui,
        r.expand2(vec2(10., 5.)).translate(vec2(8., 0.)),
        (url, label),
        label,
    );
    if hot(&response) {
        ui.painter().line_segment(
            [r.left_bottom(), r.right_bottom()],
            Stroke::new(1., c.accent),
        );
    }
    response.clicked()
}
pub fn field(c: Palette) -> Frame {
    Frame::new()
        .inner_margin(Margin::symmetric(12, 9))
        .fill(c.card)
        .corner_radius(9)
        .stroke(Stroke::new(1., c.bar))
}
pub fn brand(p: &Painter, texture: TextureId, r: Rect) {
    p.image(
        texture,
        r,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
}
