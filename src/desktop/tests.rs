//! Pure egui input tests. No native file dialog or cloud connection.
use super::*;
use eframe::egui::Event as GuiEvent;
use light_qwen_cloud::access::Access;

struct Screen {
    temp: tempfile::TempDir,
    ctx: Context,
    app: Desktop,
    size: Vec2,
    labels: Vec<(String, Pos2)>,
    time: f64,
}
impl Screen {
    fn new(w: f32, h: f32) -> Self {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let store = Store::at(temp.path().join("app")).unwrap();
        let mut app = Desktop::new(&ctx, store, false).unwrap();
        app.app.access = Access::empty(&app.app.store.root);
        let mut this = Self {
            ctx,
            temp,
            app,
            size: vec2(w, h),
            labels: Vec::new(),
            time: 0.,
        };
        this.frames();
        this
    }
    fn frame(&mut self, events: Vec<GuiEvent>) {
        self.time += 0.12;
        let out = self.ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| {
                self.app.tick(ui.ctx());
                self.app.paint(ui)
            },
        );
        self.labels = out
            .shapes
            .iter()
            .filter_map(|s| {
                if let Shape::Text(t) = &s.shape {
                    let point = t.pos + t.galley.size() * 0.5;
                    if s.clip_rect.contains(point) {
                        return Some((t.galley.job.text.clone(), point));
                    }
                }
                None
            })
            .collect();
        out.drop_without_applying_deltas();
    }
    fn frames(&mut self) {
        for _ in 0..4 {
            self.frame(vec![])
        }
    }
    fn click(&mut self, label: &str) {
        let pos = self
            .labels
            .iter()
            .rev()
            // An empty chat also has a non-interactive header "新对话".
            .find(|(s, p)| s == label && (label != "新对话" || p.x < 200.))
            .unwrap_or_else(|| panic!("Missing {label} in {:?}", self.labels))
            .1;
        let press = |pressed| GuiEvent::PointerButton {
            pos,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
            pressed,
        };
        self.frame(vec![GuiEvent::PointerMoved(pos)]);
        self.frame(vec![press(true)]);
        self.frame(vec![press(false)]);
        self.frames();
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_system_fonts_cover_chinese_ui_and_code() {
    let screen = Screen::new(940., 680.);
    screen.ctx.fonts_mut(|fonts| {
        for id in [font(14., false), font(18., true), FontId::monospace(13.)] {
            assert!(
                fonts.has_glyphs(&id, "新对话连接项目密钥推理强度"),
                "{id:?}"
            );
        }
        assert!(fonts.has_glyph(&font(12., false), '⌘'));
    });
}

#[test]
fn onboarding_and_selecting_models_do_not_spend() {
    let mut screen = Screen::new(1140., 788.);
    screen.app.secret = "sk-ws-invalid-pay-as-you-go".into();
    screen.click("使用密钥");
    assert!(!screen.app.app.access.configured());
    screen.app.secret = "sk-sp-loopback-only".into();
    screen.click("使用密钥");
    assert!(screen.app.app.access.configured());
    assert!(screen.app.secret.is_empty());
    screen.click("仅对话");
    assert_eq!(screen.app.app.prefs.mode, Mode::Chat);
    screen.click("Auto");
    screen.click("qwen4-max");
    assert_eq!(screen.app.app.prefs.model, "qwen4-max");
    screen.click("解释代码");
    assert!(screen.app.draft.contains("逐步解释"));
    assert_eq!(screen.app.app.chat.usage.requests, 0);
    assert!(screen.app.app.chat.messages.is_empty());
    screen.click("Token Plan");
    screen.app.used = "852".into();
    screen.click("保存用量设置");
    assert_eq!(screen.app.app.prefs.credit_used, Some(852));
    assert_eq!(screen.app.app.chat.usage.total(), 0);
    let settings = std::fs::read_to_string(screen.temp.path().join("app/settings.json")).unwrap();
    assert!(!settings.contains("sk-sp"));
}

#[test]
fn onboarding_cleans_single_key_and_reports_mask_without_leaking_it() {
    let mut screen = Screen::new(1160., 788.);
    screen.app.secret = "sk-sp-SYNTHETIC***hidden".to_owned();
    screen.click("使用密钥");
    let error = &screen.app.notice.as_ref().unwrap().0;
    assert!(error.contains("掩码") && !error.contains("SYNTHETIC"));
    assert!(!screen.app.app.access.configured());
    screen.app.secret = "\u{feff}Bearer \"sk-spd-SYNTHETIC.part+aa/b_~==\"".to_owned();
    screen.frames();
    assert!(screen.labels.iter().any(|(s, _)| s.contains("格式已识别")));
    assert!(!screen.app.app.access.configured());
    screen.click("使用密钥");
    assert!(screen.app.secret.is_empty());
    assert!(screen.app.app.access.configured());
    assert!(
        screen.app.app.access.credential().unwrap().as_str() == "sk-spd-SYNTHETIC.part+aa/b_~=="
    );
    assert_eq!(screen.app.app.chat.usage.requests, 0);
    assert!(!screen.app.app.chat.markdown().contains("SYNTHETIC"));
    assert!(!screen.labels.iter().any(|(s, _)| s.contains("SYNTHETIC")));
}

#[test]
fn compact_window_history_is_scoped_to_project() {
    let mut screen = Screen::new(760., 560.);
    let path = screen.temp.path().join("中文项目");
    std::fs::create_dir(&path).unwrap();
    screen.app.app.key("sk-sp-loopback-only", false).unwrap();
    screen.app.select_project(&path);
    screen.frames();
    screen.click("了解项目");
    assert!(screen.app.draft.contains("项目结构"));
    let mut demo = Conversation::new(screen.app.app.chat.project.clone(), "qwen4-max");
    demo.title = "已保存的对话".into();
    demo.messages
        .push(Message::new(light_qwen_cloud::model::Role::User, "测试"));
    screen.app.app.import(demo).unwrap();
    screen.frames();
    screen.click("新对话");
    assert!(screen.app.app.chat.messages.is_empty());
    screen.click("已保存的对话");
    assert_eq!(screen.app.app.chat.messages.len(), 1);
    assert_eq!(screen.app.app.chat.messages[0].text, "测试");
    screen.app.open(Overlay::Project);
    screen.frames();
    screen.click("无项目对话");
    assert_eq!(screen.app.app.prefs.mode, Mode::Chat);
    assert!(screen.app.app.chat.project.is_none());
    assert!(screen.app.app.history.is_empty());
}

#[test]
fn selectable_effort_and_yolo_require_explicit_input() {
    let mut screen = Screen::new(1140., 788.);
    let path = screen.temp.path().join("可信项目");
    std::fs::create_dir(&path).unwrap();
    screen.app.app.key("sk-sp-loopback-only", false).unwrap();
    screen.app.select_project(&path);
    screen.frames();
    screen.click("推理强度");
    screen.click("选择具体模型");
    screen.click("qwen4-max");
    screen.click("推理强度");
    assert!(!screen.labels.iter().any(|(s, _)| s == "中"));
    screen.click("超高");
    assert_eq!(screen.app.app.prefs.thinking, Thinking::XHigh);
    screen.click("qwen4-max");
    screen.click("qwen3.8-flash");
    screen.click("推理强度");
    screen.click("中");
    assert_eq!(screen.app.app.prefs.thinking, Thinking::Medium);
    screen.click("qwen3.8-flash");
    screen.click("qwen4-max");
    assert_eq!(screen.app.app.prefs.thinking, Thinking::XHigh);
    screen.click("逐项确认");
    screen.click("YOLO");
    assert_eq!(screen.app.app.prefs.mode, Mode::Review);
    screen.click("取消");
    assert_eq!(screen.app.app.prefs.mode, Mode::Review);
    screen.click("逐项确认");
    screen.click("YOLO");
    screen.click("仅本次对话开启 YOLO");
    assert_eq!(screen.app.app.prefs.mode, Mode::Yolo);
    assert!(
        screen
            .labels
            .iter()
            .any(|(s, _)| s.contains("YOLO · 自动执行"))
    );
    let old_id = screen.app.app.chat.id;
    screen.click("新对话");
    assert_ne!(screen.app.app.chat.id, old_id);
    assert_eq!(screen.app.app.prefs.mode, Mode::Review);
    assert_eq!(screen.app.app.chat.usage.requests, 0);
}
