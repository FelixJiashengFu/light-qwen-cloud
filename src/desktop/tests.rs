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
    /// Whether the system reports this window as the active one.
    focused: bool,
    commands: Vec<ViewportCommand>,
    copied: Option<String>,
    /// What a screen reader sees, when a test turns that on.
    nodes: Vec<accesskit::Node>,
}
impl Screen {
    fn new(w: f32, h: f32) -> Self {
        Self::open(tempfile::tempdir().unwrap(), vec2(w, h))
    }
    /// Close the window and start the app again with the same data.
    fn restart(self) -> Self {
        let Self {
            temp, app, size, ..
        } = self;
        drop(app);
        Self::open(temp, size)
    }
    fn open(temp: tempfile::TempDir, size: Vec2) -> Self {
        let ctx = Context::default();
        let store = Store::at(temp.path().join("app")).unwrap();
        let mut app = Desktop::new(&ctx, store, false).unwrap();
        app.app.access = Access::empty(&app.app.store.root);
        let mut this = Self {
            ctx,
            temp,
            app,
            size,
            labels: Vec::new(),
            time: 0.,
            focused: true,
            commands: Vec::new(),
            copied: None,
            nodes: Vec::new(),
        };
        this.frames();
        this
    }
    fn frame(&mut self, events: Vec<GuiEvent>) {
        self.frame_with_files(events, Vec::new());
    }
    fn frame_with_files(
        &mut self,
        events: Vec<GuiEvent>,
        dropped_files: Vec<egui::DroppedFileHandle>,
    ) {
        self.time += 0.12;
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            dropped_files,
            ..Default::default()
        };
        input.viewports.entry(ViewportId::ROOT).or_default().focused = Some(self.focused);
        let out = self.ctx.run_ui(input, |ui| {
            self.app.tick(ui.ctx());
            self.app.paint(ui)
        });
        for view in out.viewport_output.values() {
            self.commands.extend(view.commands.iter().cloned());
        }
        for command in &out.platform_output.commands {
            match command {
                OutputCommand::CopyText(text) => self.copied = Some(text.clone()),
                OutputCommand::OpenUrl(_) => panic!("nothing opens a browser by itself"),
                _ => {}
            }
        }
        if let Some(tree) = &out.platform_output.accesskit_update {
            self.nodes = tree.nodes.iter().map(|(_, node)| node.clone()).collect();
        }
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
        assert!(!self.has_text("use of widget ID"), "{:?}", self.labels);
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

#[cfg(windows)]
#[test]
fn windows_fonts_cover_symbols_in_replies() {
    let screen = Screen::new(940., 680.);
    screen.ctx.fonts_mut(|fonts| {
        for id in [font(14., false), font(18., true), FontId::monospace(13.)] {
            for c in "新对话推理强度✓✗✅❌⚠▶⇒∀→≤•🚀한국어".chars() {
                assert!(fonts.has_glyph(&id, c), "{c} {id:?}");
            }
        }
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
    let error = &screen.app.problems.last().unwrap().text;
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

/// Manual measurement, no timing assertion in the normal suite. The first
/// paint has no prior row height information. Keep each fixture distinct.
#[test]
#[ignore = "opt-in timing benchmark for large imported conversations"]
fn first_paint_benchmark() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(1140., 788.);
    let mut samples = Vec::new();
    for pass in 0..7 {
        let mut chat = Conversation::new(None, "auto");
        for n in 0..600 {
            let role = if n % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            };
            chat.messages.push(Message::new(role,format!(
                "第 {pass} 组 · 第 {n} 条\n\n**文件检查**\n\n~~~rust\nfn check_{n}() {{ assert_eq!(2 + 2, 4); }}\n~~~\n\n{}",
                "Review the model configuration and explain the code. ".repeat(5)
            )));
        }
        screen.app.app.chat = chat;
        let start = Instant::now();
        screen.frame(Vec::new());
        samples.push(start.elapsed().as_micros());
        screen.frames();
    }
    samples.sort_unstable();
    println!(
        "600 msgs / 7 first paints, median {} us: {:?}",
        samples[3], samples
    );
}

impl Screen {
    fn shortcut(&mut self, key: Key) {
        self.frame(vec![GuiEvent::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }]);
        self.frame(vec![GuiEvent::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }]);
        self.frames();
    }
    fn press(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![GuiEvent::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
        self.frames();
    }
    fn write(&mut self, text: &str) {
        self.frame(vec![GuiEvent::Text(text.into())]);
        self.frames();
    }
    /// Let some time pass without input.
    fn wait(&mut self, seconds: f64) {
        let end = self.time + seconds;
        while self.time < end {
            self.frame(vec![]);
        }
    }
    fn place_of(&self, label: &str) -> Option<Pos2> {
        self.labels
            .iter()
            .find(|(s, _)| s == label)
            .map(|(_, p)| *p)
    }
    fn trust(&mut self, name: &str) -> std::path::PathBuf {
        let path = self.temp.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        self.app.select_project(&path);
        self.frames();
        self.app.app.chat.project.clone().unwrap()
    }
    /// Wait until the project files were read on the other thread.
    fn listed(&mut self) {
        for _ in 0..1000 {
            if self.app.finder.ready() {
                self.frames();
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
            self.frame(vec![]);
        }
        panic!("the project was not listed");
    }
    fn scroll(&mut self, at: Pos2, by: f32) {
        self.frame(vec![
            GuiEvent::PointerMoved(at),
            GuiEvent::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0., by),
                phase: TouchPhase::Move,
                source: MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
        self.wait(1.5);
    }
    fn say(&mut self, role: light_qwen_cloud::model::Role, text: &str) {
        self.app.app.chat.messages.push(Message::new(role, text));
    }
    fn node(&self, role: accesskit::Role, name: &str) -> Option<&accesskit::Node> {
        self.nodes
            .iter()
            .find(|n| n.role() == role && n.label() == Some(name))
    }
    fn has_text(&self, part: &str) -> bool {
        self.labels.iter().any(|(s, _)| s.contains(part))
    }
    /// A running turn with a pending operation. Nothing is sent.
    fn ask(&mut self, preview: &str, question: bool, can_run: bool) {
        self.app.staged.get_or_insert_default();
        self.app.app.approval = Some(Approval {
            id: Uuid::new_v4(),
            tool: "demo".into(),
            label: "测试操作".into(),
            preview: preview.into(),
            question,
            can_run,
        });
    }
    fn decisions(&self) -> Vec<(bool, String)> {
        self.app.staged.clone().unwrap_or_default()
    }
    /// One half of a click, without the frames that `click` waits for.
    fn pointer(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![
            GuiEvent::PointerMoved(pos),
            GuiEvent::PointerButton {
                pos,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
                pressed,
            },
        ]);
    }
    fn focus_draft(&mut self) {
        self.app.set_focus = true;
        self.frames();
    }
    fn shown(&self, label: &str) -> bool {
        self.labels.iter().any(|(s, _)| s == label)
    }
}

#[test]
fn find_jumps_across_pages_and_back_to_tail() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(930., 700.);
    for i in 0..160 {
        screen
            .app
            .app
            .chat
            .messages
            .push(Message::new(Role::User, format!("路径 第 {i} 条消息")));
    }
    screen.frames();
    assert!(screen.shown("路径 第 159 条消息"));
    assert!(!screen.shown("路径 第 8 条消息"));
    screen.shortcut(Key::F);
    screen.frame(vec![GuiEvent::Text("第 8 条".into())]);
    screen.frames();
    assert!(
        screen
            .labels
            .iter()
            .any(|(s, _)| s.contains("1 条匹配消息"))
    );
    screen.click("路径 第 8 条消息");
    assert!(screen.app.overlay.is_none());
    assert!(screen.shown("路径 第 8 条消息"));
    screen.click("↓  回到最新");
    assert!(screen.shown("路径 第 159 条消息"));
    assert_eq!(screen.app.app.chat.messages.len(), 160);
}

#[test]
fn desktop_fork_preserves_old_draft_and_context_scope() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(1160., 788.);
    screen
        .app
        .app
        .key("sk-spd-synthetic-ui-fixture", false)
        .unwrap();
    screen.app.app.project(screen.temp.path()).unwrap();
    let mut c = Conversation::new(screen.app.app.chat.project.clone(), "auto");
    c.title = "原始会话".into();
    c.messages = vec![
        Message::new(Role::User, "第一个问题"),
        Message::new(Role::Assistant, "第一份回答"),
        Message::new(Role::User, "待修改的问题"),
    ];
    let original = c.id;
    screen.app.app.import(c).unwrap();
    screen.app.app.enable_yolo(original).unwrap();
    screen.app.draft = "原来的草稿".into();
    screen.frames();
    screen.shortcut(Key::L);
    screen.click("近 4 轮");
    screen.click("应用到本对话");
    assert_eq!(screen.app.app.chat.scope, HistoryScope::Recent4);
    screen.click("编辑");
    screen.click("创建分支");
    assert_eq!(screen.app.app.chat.branch_of, Some(original));
    assert_eq!(screen.app.app.chat.messages.len(), 2);
    assert_eq!(screen.app.app.prefs.mode, Mode::Review);
    assert_eq!(screen.app.draft, "待修改的问题");
    assert_eq!(screen.app.app.chat.usage.requests, 0);
    screen.click("原始会话");
    assert_eq!(screen.app.app.chat.scope, HistoryScope::Recent4);
    assert_eq!(screen.app.draft, "原来的草稿");
    assert_eq!(screen.app.app.chat.messages.len(), 3);
}

#[test]
fn model_picker_filters_by_name_and_favorites_survive_reload() {
    let mut screen = Screen::new(760., 560.);
    let mut prefs = screen.app.app.prefs.clone();
    prefs.toggle_favorite("glm-5.4").unwrap();
    assert!(prefs.toggle_favorite("not-a-model").is_err());
    screen.app.app.settings(prefs).unwrap();
    assert_eq!(screen.app.app.store.preferences().0.favorites, ["glm-5.4"]);
    screen.shortcut(Key::K);
    assert!(screen.shown("已收藏"));
    screen.frame(vec![GuiEvent::Text("1214".into())]);
    screen.frames();
    assert!(screen.shown("deepseek-v4.1-flash-1214"));
    assert!(!screen.shown("glm-5.4"));
    screen.click("deepseek-v4.1-flash-1214");
    assert_eq!(screen.app.app.prefs.model, "deepseek-v4.1-flash-1214");
    assert!(screen.labels.iter().any(|(s, _)| s.starts_with("上下文")));
}

#[test]
fn file_drop_requires_preview_then_only_appends_visible_lines() {
    use std::{fs, path::PathBuf, sync::Arc};
    #[derive(Debug)]
    struct FileDrop(PathBuf);
    impl egui::DroppedFile for FileDrop {
        fn path(&self) -> &Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            panic!("manual quotations must use the guarded reader")
        }
    }
    let mut screen = Screen::new(1140., 788.);
    let project = dunce::canonicalize(screen.temp.path()).unwrap();
    screen.app.app.project(&project).unwrap();
    let file = project.join("demo.rs");
    fs::write(&file, "// first line\nlet value=2;\n// third line\n").unwrap();
    let drop_file = |s: &mut Screen| {
        s.frame_with_files(Vec::new(), vec![Arc::new(FileDrop(file.clone()))]);
        s.frames();
    };
    screen.app.draft = "我的问题".into();
    drop_file(&mut screen);
    assert!(screen.shown("加入草稿") && screen.shown("demo.rs"));
    screen.click("取消");
    assert_eq!(screen.app.draft, "我的问题");
    drop_file(&mut screen);
    screen.app.selection.as_mut().unwrap().set_test_range(2, 2);
    screen.frames();
    screen.click("加入草稿");
    assert!(screen.app.draft.starts_with("我的问题"));
    assert!(screen.app.draft.contains("let value=2;"));
    assert!(!screen.app.draft.contains("first line") && !screen.app.draft.contains("third line"));
    assert_eq!(screen.app.app.chat.usage.requests, 0);
    screen.app.app.prefs.mode = Mode::Chat;
    drop_file(&mut screen);
    assert!(screen.app.selection.is_none() && screen.app.overlay.is_none());
}

#[test]
fn v04_desktop_autoread_recent8_quickfile_and_reasoning() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(1160., 788.);
    let project = dunce::canonicalize(screen.temp.path()).unwrap();
    std::fs::write(project.join("alpha.rs"), "fn main() {}\n").unwrap();
    screen.app.app.key("sk-sp-loopback-only", false).unwrap();
    screen.app.select_project(&project);
    screen.frames();
    screen.click("逐项确认");
    screen.click("读自动 · 写确认");
    assert_eq!(screen.app.app.prefs.mode, Mode::AutoRead);
    screen.shortcut(Key::L);
    screen.click("近 8 轮");
    screen.click("应用到本对话");
    assert_eq!(screen.app.app.chat.scope, HistoryScope::Recent8);
    screen.shortcut(Key::P);
    screen.listed();
    assert!(screen.shown("alpha.rs"));
    screen.click("alpha.rs");
    assert!(screen.shown("加入草稿"));
    screen.click("取消");
    let mut msg = Message::new(Role::Assistant, "最终结论");
    msg.reasoning = "内部思考步骤".into();
    screen.app.app.chat.messages.push(msg);
    screen.frames();
    assert!(screen.labels.iter().any(|(s, _)| s.contains("思考过程")));
    assert!(!screen.shown("内部思考步骤"));
}

#[test]
fn shift_enter_adds_a_line_and_plain_enter_sends() {
    let mut screen = Screen::new(1140., 788.);
    screen.focus_draft();
    screen.write("a");
    screen.press(Key::Enter, Modifiers::SHIFT);
    assert_eq!(screen.app.draft, "a\n");
    assert!(screen.app.overlay.is_none());
    screen.write("b");
    // Sending without a key leads to the settings. Nothing reaches the service.
    screen.press(Key::Enter, Modifiers::NONE);
    assert!(screen.app.overlay == Some(Overlay::Settings));
    assert_eq!(screen.app.draft, "a\nb");
}

#[test]
fn clicking_away_from_a_composition_keeps_shortcuts_working() {
    let mut screen = Screen::new(1140., 788.);
    let compose = |text: &str| {
        vec![GuiEvent::Ime(ImeEvent::Preedit {
            text: text.into(),
            active_range_chars: None,
        })]
    };
    screen.focus_draft();
    screen.frame(compose("ce"));
    assert!(screen.app.composing());
    screen.shortcut(Key::K);
    assert!(screen.app.overlay.is_none());
    // Microsoft Pinyin reports nothing when a click ends the composition.
    screen.click("Token Plan");
    assert!(screen.app.overlay == Some(Overlay::Usage));
    assert!(!screen.app.composing());
    screen.press(Key::Escape, Modifiers::NONE);
    screen.shortcut(Key::K);
    assert!(screen.app.overlay == Some(Overlay::Models));
    screen.press(Key::Escape, Modifiers::NONE);
    screen.focus_draft();
    screen.frame(compose("ni"));
    screen.frame(vec![GuiEvent::WindowFocused(false)]);
    assert!(!screen.app.composing());
}

#[test]
fn unsent_drafts_belong_to_their_conversation_or_project() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(1140., 788.);
    let dir = |name: &str| {
        let path = screen.temp.path().join(name);
        std::fs::create_dir(&path).unwrap();
        path
    };
    let (first, second) = (dir("甲"), dir("乙"));
    // Written before a project is chosen, then carried into it.
    screen.app.draft = "整理数据".into();
    screen.app.select_project(&first);
    assert_eq!(screen.app.draft, "整理数据");
    let mut old = Conversation::new(screen.app.app.chat.project.clone(), "auto");
    old.title = "旧对话".into();
    old.messages.push(Message::new(Role::User, "测试"));
    let old_id = old.id;
    screen.app.change(|a| a.import(old));
    assert_eq!(screen.app.draft, "");
    screen.app.draft = "追问".into();
    screen.frames();
    screen.click("新对话");
    assert_eq!(screen.app.draft, "整理数据");
    screen.click("旧对话");
    assert_eq!(screen.app.draft, "追问");
    screen.app.select_project(&second);
    assert_eq!(screen.app.draft, "");
    screen.app.draft = "另一个项目".into();
    let mut screen = screen.restart();
    assert_eq!(screen.app.draft, "另一个项目");
    screen.app.select_project(&first);
    assert_eq!(screen.app.draft, "整理数据");
    screen.app.change(|a| a.resume(old_id));
    assert_eq!(screen.app.draft, "追问");
    // A new conversation has its own undo history.
    screen.frames();
    screen.click("新对话");
    screen.shortcut(Key::Z);
    assert_eq!(screen.app.draft, "整理数据");
    let text = "sk-spd-SYNTHETIC-never-stored";
    screen.app.draft = text.into();
    let screen = screen.restart();
    assert_eq!(screen.app.draft, "");
    let disk = std::fs::read_to_string(screen.temp.path().join("app/drafts.json")).unwrap();
    assert!(disk.contains("追问") && !disk.contains("SYNTHETIC"));
}

#[test]
fn a_plain_conversation_keeps_its_draft_when_a_project_is_chosen() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(1140., 788.);
    screen.app.change(Controller::detach_project);
    screen.say(Role::User, "已有的对话");
    screen.app.draft = "这里的追问".into();
    screen.frames();
    let place = screen.app.place();
    let path = screen.temp.path().join("项目");
    std::fs::create_dir(&path).unwrap();
    screen.app.select_project(&path);
    assert_eq!(screen.app.draft, "");
    assert_eq!(screen.app.drafts.get(&place), "这里的追问");
}

#[test]
fn retry_keeps_the_next_draft() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(1140., 788.);
    screen.app.app.prefs.mode = Mode::Chat;
    for (role, text) in [(Role::User, "上一个问题"), (Role::Notice, "服务繁忙。")] {
        screen.app.app.chat.messages.push(Message::new(role, text));
    }
    screen.app.draft = "下一条消息".into();
    screen.frames();
    screen.click("重试上条");
    assert!(screen.app.overlay == Some(Overlay::Settings));
    screen.press(Key::Escape, Modifiers::NONE);
    // The local usage limit stops the request before it leaves the machine.
    screen.app.app.key("sk-sp-loopback-only", false).unwrap();
    screen.app.app.prefs.token_stop = 1;
    screen.app.app.chat.usage.input = 10;
    screen.click("重试上条");
    assert!(!screen.app.app.busy());
    assert_eq!(screen.app.draft, "下一条消息");
    assert_eq!(screen.app.app.chat.messages.len(), 2);
}

#[test]
fn approval_waits_for_a_pause_and_gives_the_focus_back() {
    let mut screen = Screen::new(1140., 788.);
    screen.focus_draft();
    screen.write("下一步");
    screen.ask("读取 a.rs", false, false);
    screen.frame(vec![GuiEvent::Text("先".into())]);
    assert!(screen.app.overlay.is_none());
    assert!(screen.shown("等待审批  ·  点击处理"));
    screen.wait(1.5);
    assert!(screen.app.overlay == Some(Overlay::Approval));
    assert_eq!(screen.app.draft, "下一步先");
    // No button has the focus, so a stray key decides nothing.
    screen.press(Key::Enter, Modifiers::NONE);
    screen.press(Key::Space, Modifiers::NONE);
    assert!(screen.decisions().is_empty());
    screen.click("仅允许这次");
    assert_eq!(screen.decisions(), [(true, String::new())]);
    screen.write("继续");
    assert_eq!(screen.app.draft, "下一步先继续");
    // A second approval in the same turn behaves the same way.
    screen.ask("读取 b.rs", false, false);
    screen.wait(1.5);
    screen.click("拒绝");
    screen.write("。");
    assert_eq!(screen.app.draft, "下一步先继续。");
    assert_eq!(screen.decisions()[1], (false, String::new()));
}

#[test]
fn the_next_approval_needs_its_own_decision() {
    // Local operations of one reply follow each other within milliseconds.
    let mut screen = Screen::new(1140., 788.);
    screen.ask("写入 a.rs", false, false);
    screen.wait(0.5);
    let allow = screen.place_of("仅允许这次").unwrap();
    let reject = screen.place_of("拒绝").unwrap();
    for (button, next) in [(allow, "删除 b.rs"), (reject, "删除 c.rs")] {
        let before = screen.decisions().len();
        screen.wait(1.);
        for pressed in [true, false] {
            screen.pointer(button, pressed);
        }
        assert_eq!(screen.decisions().len(), before + 1);
        // The second half of a double click meets the next card.
        screen.ask(next, false, false);
        for pressed in [true, false] {
            screen.pointer(button, pressed);
        }
        assert!(screen.app.overlay == Some(Overlay::Approval));
        assert_eq!(screen.decisions().len(), before + 1);
    }
    // The same with the keyboard: Enter on the button that was chosen before.
    let enter = |repeat| {
        vec![GuiEvent::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: Modifiers::NONE,
        }]
    };
    let reach = |screen: &mut Screen, button: Pos2| {
        for _ in 0..9 {
            let id = screen.ctx.memory(|m| m.focused());
            let res = id.and_then(|id| screen.ctx.read_response(id));
            if res.is_some_and(|r| r.rect.contains(button)) {
                return;
            }
            screen.press(Key::Tab, Modifiers::NONE);
        }
        panic!("the button cannot be reached with Tab");
    };
    for (button, choice, next) in [(allow, true, "删除 d.rs"), (reject, false, "删除 e.rs")] {
        let before = screen.decisions().len();
        reach(&mut screen, button);
        screen.frame(enter(false));
        assert_eq!(screen.decisions()[before..], [(choice, String::new())]);
        screen.ask(next, false, false);
        for _ in 0..10 {
            screen.frame(enter(true));
        }
        assert!(screen.app.overlay == Some(Overlay::Approval));
        assert_eq!(screen.decisions().len(), before + 1);
    }
    screen.click("仅允许这次");
    assert_eq!(screen.decisions().len(), 5);
}

#[test]
fn a_question_does_not_take_what_is_typed_elsewhere() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(1140., 788.);
    let mut old = Conversation::new(Some(screen.trust("项目")), "auto");
    old.messages.push(Message::new(Role::User, "测试"));
    screen.app.change(|a| a.import(old));
    screen.frames();
    screen.click("搜索标题或摘要");
    screen.write("能");
    screen.ask("删除哪一个文件？", true, false);
    for part in ["量", "换"] {
        screen.frame(vec![GuiEvent::Text(part.into())]);
    }
    screen.press(Key::Enter, Modifiers::NONE);
    assert_eq!(screen.app.filter, "能量换");
    assert!(screen.decisions().is_empty());
    screen.wait(1.5);
    screen.write("第一个");
    screen.press(Key::Enter, Modifiers::NONE);
    assert_eq!(screen.decisions(), [(true, "第一个".to_owned())]);
}

#[test]
fn an_approval_opened_by_hand_can_be_put_aside() {
    let mut screen = Screen::new(1140., 788.);
    screen.focus_draft();
    screen.write("下一步");
    screen.ask("读取 a.rs", false, false);
    screen.frame(vec![GuiEvent::Text("先".into())]);
    let status = screen.place_of("等待审批  ·  点击处理").unwrap();
    for pressed in [true, false] {
        screen.pointer(status, pressed);
    }
    assert!(screen.app.overlay == Some(Overlay::Approval));
    screen.wait(1.5);
    screen.press(Key::Escape, Modifiers::NONE);
    screen.wait(1.5);
    assert!(screen.app.overlay.is_none() && screen.app.app.approval.is_some());
}

#[test]
fn a_late_click_on_stop_does_not_send_the_next_draft() {
    let mut screen = Screen::new(1140., 788.);
    screen.ctx.enable_accesskit();
    screen.app.staged = Some(Vec::new());
    screen.app.draft = "写到一半".into();
    screen.frames();
    let stop = screen.node(accesskit::Role::Button, "停止本轮").unwrap();
    let area = stop.bounds().unwrap();
    let at = pos2(area.x0 as f32 + 18., area.y0 as f32 + 18.);
    screen.pointer(at, true);
    // The turn ends while the button is held down.
    screen.app.staged = None;
    screen.pointer(at, false);
    for pressed in [true, false] {
        screen.pointer(at, pressed);
    }
    assert!(screen.app.overlay.is_none());
    screen.wait(1.);
    for pressed in [true, false] {
        screen.pointer(at, pressed);
    }
    // Sending without a key leads to the settings.
    assert!(screen.app.overlay == Some(Overlay::Settings));
    assert_eq!(screen.app.draft, "写到一半");
}

#[test]
fn approval_never_replaces_an_open_dialog() {
    let mut screen = Screen::new(1140., 788.);
    screen.app.open(Overlay::Usage);
    screen.app.used = "852".into();
    screen.ask("读取 a.rs", false, false);
    screen.wait(1.5);
    assert!(screen.app.overlay == Some(Overlay::Usage));
    assert!(screen.shown("有操作等待审批，关闭此窗口后处理。"));
    assert_eq!(screen.app.used, "852");
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(screen.app.overlay == Some(Overlay::Approval));
    // Closing it only puts it aside.
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(screen.app.overlay.is_none() && screen.app.app.approval.is_some());
    screen.click("等待审批  ·  点击处理");
    assert!(screen.app.overlay == Some(Overlay::Approval));
}

#[test]
fn a_long_command_is_allowed_only_after_its_end_was_shown() {
    let long: String = (1..=80).map(|n| format!("echo {n}\n")).collect();
    let mut screen = Screen::new(940., 620.);
    screen.ask(&long, false, true);
    screen.wait(0.5);
    assert!(screen.has_text("共 80 行，当前显示到第"));
    assert!(screen.has_text("滚动到末尾后可以允许"));
    screen.click("仅允许这次");
    assert!(screen.decisions().is_empty());
    screen.press(Key::PageDown, Modifiers::NONE);
    screen.click("仅允许这次");
    assert!(screen.decisions().is_empty());
    screen.press(Key::End, Modifiers::NONE);
    // Scrolling back keeps the button available.
    screen.press(Key::Home, Modifiers::NONE);
    assert!(screen.has_text("共 80 行，当前显示到第"));
    screen.click("仅允许这次");
    assert_eq!(screen.decisions(), [(true, String::new())]);
    // The next command has to be read again. A diff never has to.
    screen.ask(&long, false, true);
    screen.wait(0.5);
    screen.click("仅允许这次");
    assert_eq!(screen.decisions().len(), 1);
    screen.ask(&long, false, false);
    screen.wait(0.5);
    screen.click("仅允许这次");
    assert_eq!(screen.decisions().len(), 2);
}

#[test]
fn rejections_carry_a_reason_and_questions_an_answer() {
    let mut screen = Screen::new(1140., 788.);
    screen.ask("del build", false, true);
    screen.wait(0.5);
    screen.click("拒绝理由（可选），会告诉模型");
    screen.press(Key::Enter, Modifiers::NONE);
    assert!(screen.decisions().is_empty());
    screen.click("拒绝理由（可选），会告诉模型");
    screen.write("目录不对");
    screen.press(Key::Enter, Modifiers::NONE);
    assert_eq!(screen.decisions(), [(false, "目录不对".to_owned())]);
    // A reason that was typed but not used is not sent with an approval.
    screen.ask("del build", false, true);
    screen.wait(0.5);
    assert!(screen.app.answer.is_empty());
    screen.app.answer = "目录不对".into();
    screen.click("仅允许这次");
    assert_eq!(screen.decisions()[1], (true, String::new()));
    // The answer box of a question is ready for typing.
    screen.ask("保留哪个文件？", true, false);
    screen.wait(0.5);
    screen.write("第一个");
    screen.press(Key::Enter, Modifiers::SHIFT);
    screen.write("其余删除");
    screen.press(Key::Enter, Modifiers::NONE);
    assert_eq!(screen.decisions()[2], (true, "第一个\n其余删除".to_owned()));
}

#[test]
fn a_background_window_asks_for_attention_once_per_event() {
    let asked = |screen: &mut Screen| {
        screen
            .commands
            .drain(..)
            .filter(|c| matches!(c, ViewportCommand::RequestUserAttention(_)))
            .count()
    };
    let mut screen = Screen::new(1140., 788.);
    screen.ask("读取 a.rs", false, false);
    screen.wait(0.5);
    assert_eq!(asked(&mut screen), 0);
    screen.focused = false;
    screen.ask("读取 b.rs", false, false);
    screen.wait(2.);
    assert_eq!(asked(&mut screen), 1);
    screen.app.app.approval = None;
    screen.app.staged = None;
    screen.wait(2.);
    assert_eq!(asked(&mut screen), 1);
    screen.wait(2.);
    assert_eq!(asked(&mut screen), 0);
}

#[test]
fn stopping_with_escape_needs_two_presses_in_the_conversation() {
    let mut screen = Screen::new(1140., 788.);
    screen.focus_draft();
    screen.app.staged = Some(Vec::new());
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(screen.app.busy());
    assert!(screen.shown("再按一次 Esc 停止本轮"));
    // Too late, so this counts as a first press again.
    screen.wait(2.5);
    assert!(!screen.shown("再按一次 Esc 停止本轮"));
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(screen.app.busy());
    // The input box keeps the focus in between.
    screen.write("继续写");
    assert_eq!(screen.app.draft, "继续写");
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(!screen.app.busy());
    // A dialog and a composition use Esc for themselves.
    screen.app.staged = Some(Vec::new());
    screen.wait(2.5);
    screen.shortcut(Key::K);
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(screen.app.overlay.is_none());
    assert!(screen.app.busy() && !screen.app.stop_armed());
    screen.focus_draft();
    screen.frame(vec![GuiEvent::Ime(ImeEvent::Preedit {
        text: "ce".into(),
        active_range_chars: None,
    })]);
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(!screen.app.stop_armed());
    // Without a running turn nothing is announced.
    screen.app.staged = None;
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(!screen.app.stop_armed());
}

#[test]
fn errors_stay_until_closed_or_solved() {
    let mut screen = Screen::new(760., 560.);
    screen.app.problem(Topic::Other, "第一个错误");
    screen.app.problem(Topic::Key, "第二个错误");
    screen.app.problem(Topic::Key, "第二个错误");
    screen.wait(20.);
    assert!(screen.shown("第二个错误") && screen.shown("关闭后还有 1 条"));
    screen.app.settled(Topic::Key);
    screen.frames();
    assert!(screen.shown("第一个错误") && !screen.shown("第二个错误"));
    screen.app.success("完成");
    screen.frames();
    assert!(screen.shown("完成") && screen.shown("第一个错误"));
}

#[test]
fn unreported_usage_and_plan_size_are_set_in_the_usage_dialog() {
    let mut screen = Screen::new(1140., 788.);
    screen.app.app.key("sk-sp-loopback-only", false).unwrap();
    screen.app.app.chat.usage.unreported = 2;
    screen.app.open(Overlay::Usage);
    screen.frames();
    screen.click("Standard");
    assert_eq!(screen.app.prefs.credit_limit, 80_000);
    screen.click("核对用量并继续");
    assert_eq!(screen.app.app.chat.usage.unreported, 0);
    assert!(screen.app.overlay.is_none());
    assert!(screen.shown("Pro"));
}

#[test]
fn new_messages_do_not_move_the_text_being_read() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(1140., 788.);
    let mut n = 0;
    let mut add = |screen: &mut Screen| {
        n += 1;
        screen.say(Role::Assistant, &format!("第 {n} 条"));
    };
    for _ in 0..80 {
        add(&mut screen);
    }
    screen.wait(1.);
    assert!(screen.shown("第 80 条"));
    // At the end new messages come into view.
    add(&mut screen);
    screen.wait(0.5);
    assert!(screen.shown("第 81 条") && !screen.shown("回到最新"));
    let middle = pos2(700., 300.);
    screen.scroll(middle, 1200.);
    let seen: Vec<_> = screen
        .labels
        .iter()
        .filter(|(s, _)| s.starts_with('第'))
        .cloned()
        .collect();
    assert!(seen.len() > 3 && !screen.shown("第 81 条"));
    for _ in 0..60 {
        add(&mut screen);
        screen.frame(vec![]);
        for (text, at) in &seen {
            assert_eq!(screen.place_of(text), Some(*at), "{text}");
        }
    }
    assert!(!screen.has_text("查看后续消息"));
    screen.click("↓  回到最新");
    assert!(screen.shown("第 141 条") && !screen.shown("↓  回到最新"));
    add(&mut screen);
    screen.frames();
    assert!(screen.shown("第 142 条"));
    // Scrolling back to the end by hand follows new messages as well.
    screen.scroll(middle, 600.);
    add(&mut screen);
    screen.frames();
    assert!(!screen.shown("第 143 条"));
    screen.scroll(middle, -900.);
    assert!(screen.shown("第 143 条"));
    add(&mut screen);
    screen.frames();
    assert!(screen.shown("第 144 条"));
    // Older pages open next to the message that led there.
    screen.scroll(middle, 50_000.);
    screen.click("↑  查看更早的消息  ·  前面还有 96 条");
    assert!(screen.shown("第 96 条"));
    let at = screen.place_of("第 96 条");
    add(&mut screen);
    screen.frames();
    assert_eq!(screen.place_of("第 96 条"), at);
}

#[test]
fn a_link_shows_its_address_before_anything_opens() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(1140., 788.);
    screen.say(
        Role::Assistant,
        "[官方说明](https://docs.example/a?from=reply)",
    );
    screen.frames();
    screen.click("官方说明");
    assert!(screen.app.overlay == Some(Overlay::Link));
    assert!(screen.shown("docs.example"));
    assert!(screen.shown("https://docs.example/a?from=reply"));
    assert!(screen.shown("地址带有参数，打开后对方会收到这些内容。"));
    screen.click("复制地址");
    assert_eq!(
        screen.copied.as_deref(),
        Some("https://docs.example/a?from=reply")
    );
    assert!(screen.app.opened.is_empty());
    screen.click("官方说明");
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(screen.app.overlay.is_none() && screen.app.opened.is_empty());
    screen.click("官方说明");
    screen.click("在浏览器中打开");
    assert_eq!(screen.app.opened, ["https://docs.example/a?from=reply"]);
    // Other addresses are shown and can only be copied.
    screen.say(
        Role::Assistant,
        "[运行](file:///C:/Windows/System32/calc.exe)",
    );
    screen.say(
        Role::Assistant,
        "| 来源 | 说明 |\n| --- | --- |\n| https://table.example/x | 文档 |\n| https://table.example/y | 源码 |",
    );
    screen.frames();
    screen.click("运行");
    assert!(screen.shown("这不是完整的网页地址，只能复制。"));
    assert!(!screen.shown("在浏览器中打开"));
    screen.click("取消");
    screen.click("https://table.example/x");
    assert!(screen.shown("table.example"));
}

#[test]
fn a_screen_reader_finds_the_controls_by_name() {
    use accesskit::{Live, Role, Toggled};
    let mut screen = Screen::new(1140., 788.);
    screen.ctx.enable_accesskit();
    // The key that is being typed stays hidden here as well.
    screen.app.secret = "sk-sp-SYNTHETIC".into();
    screen.frames();
    let field = |n: &&accesskit::Node| n.label() == Some("Token Plan 专属密钥");
    assert!(screen.nodes.iter().any(|n| field(&n)));
    assert!(!format!("{:?}", screen.nodes).contains("SYNTHETIC"));
    screen.app.secret.clear();
    let path = screen.temp.path().join("可信项目");
    std::fs::create_dir(&path).unwrap();
    screen.app.select_project(&path);
    screen.say(
        light_qwen_cloud::model::Role::Assistant,
        "见 [官方说明](https://docs.example/)",
    );
    screen.frames();
    for name in [
        "新对话",
        "导入 Qwen Code",
        "当前项目 可信项目",
        "未设置密钥",
        "设置",
        "切换外观",
        "模型 Auto",
        "项目权限 逐项确认",
        "发送",
        "复制整条消息",
    ] {
        assert!(screen.node(Role::Button, name).is_some(), "{name}");
    }
    assert!(screen.node(Role::Link, "官方说明").is_some());
    let status = screen.node(Role::Status, "就绪").unwrap();
    assert_eq!(status.live(), Some(Live::Polite));
    assert!(
        screen
            .nodes
            .iter()
            .any(|n| n.role() == Role::MultilineTextInput && n.label() == Some("消息草稿"))
    );
    // Every button has a name.
    let unnamed = |screen: &Screen| {
        screen
            .nodes
            .iter()
            .filter(|n| n.role() == Role::Button && n.label().is_none_or(str::is_empty))
            .count()
    };
    assert_eq!(unnamed(&screen), 0);
    let long: String = (1..=80).map(|n| format!("echo {n}\n")).collect();
    screen.ask(&long, false, true);
    screen.wait(0.5);
    assert!(screen.node(Role::Dialog, "确认操作").is_some());
    assert!(screen.node(Role::Button, "拒绝").is_some());
    assert!(screen.node(Role::Button, "停止本轮").is_some());
    let allow = screen.node(Role::Button, "仅允许这次").unwrap();
    assert!(allow.is_disabled());
    screen.press(Key::End, Modifiers::NONE);
    screen.frames();
    let allow = screen.node(Role::Button, "仅允许这次").unwrap();
    assert!(!allow.is_disabled());
    screen.app.stop();
    screen.app.close();
    // Choices say which one is current.
    screen.app.open(Overlay::Mode);
    screen.frames();
    let current = format!("{}  {}", Mode::Review.label(), Mode::Review.note());
    let current = screen.node(Role::Button, &current).unwrap();
    assert_eq!(current.toggled(), Some(Toggled::True));
    for overlay in [
        Overlay::Settings,
        Overlay::Models,
        Overlay::Usage,
        Overlay::Project,
        Overlay::Context,
        Overlay::Find,
        Overlay::QuickFile,
        Overlay::Guide,
    ] {
        screen.app.open(overlay);
        screen.frames();
        assert_eq!(unnamed(&screen), 0);
    }
    screen.app.close();
    screen.app.problem(Topic::Other, "测试错误");
    screen.frames();
    assert!(screen.node(Role::Alert, "测试错误").is_some());
}

#[test]
fn file_dialogs_answer_to_the_conversation_that_asked() {
    use light_qwen_cloud::model::Role;
    let mut screen = Screen::new(1140., 788.);
    let first = screen.temp.path().join("第一个项目");
    std::fs::create_dir(&first).unwrap();
    std::fs::write(first.join("说明.txt"), "一\n二\n").unwrap();
    screen.focus_draft();
    screen.write("先写一句");
    screen.shortcut(Key::O);
    assert!(screen.app.picker_wanted());
    // A second request waits for the first one.
    screen.app.pick_project();
    screen.frames();
    assert!(screen.shown("请先完成已打开的文件选择窗口。"));
    screen.app.answer_picker(&first);
    screen.frames();
    let root = screen.app.app.chat.project.clone().unwrap();
    assert_eq!(screen.app.draft, "先写一句");

    screen.app.choose_file();
    screen.app.answer_picker(&root.join("说明.txt"));
    screen.frames();
    assert!(screen.app.overlay == Some(Overlay::File) && screen.shown("说明.txt"));
    screen.app.close();
    // The conversation changed while the dialog was open.
    screen.app.choose_file();
    screen.app.change(Controller::new_chat);
    screen.app.answer_picker(&root.join("说明.txt"));
    screen.frames();
    assert!(screen.app.overlay.is_none());
    assert!(screen.shown("对话已切换，请重新选择要引用的文件。"));

    // Exporting works during a turn and writes what was asked for.
    screen.say(Role::User, "导出这一句");
    screen.app.staged = Some(Vec::new());
    screen.app.export(screen.app.app.chat.id);
    screen.say(Role::Assistant, "之后的回复");
    let file = screen.temp.path().join("记录.md");
    std::fs::write(&file, "旧内容").unwrap();
    screen.app.answer_picker(&file);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("导出这一句") && !text.contains("之后的回复"));
    assert!(!text.contains("旧内容"));
    screen.app.staged = None;

    // YOLO still asks after the project was chosen.
    screen.app.change(Controller::detach_project);
    screen.app.open(Overlay::Yolo(screen.app.app.chat.id));
    screen.frames();
    screen.click("选择项目文件夹");
    screen.app.answer_picker(&root);
    screen.frames();
    assert!(screen.app.overlay == Some(Overlay::Yolo(screen.app.app.chat.id)));
    assert!(screen.app.app.prefs.mode != Mode::Yolo);
}

#[test]
fn quick_open_lists_once_and_is_driven_from_the_keyboard() {
    let mut screen = Screen::new(1140., 788.);
    let root = screen.trust("项目");
    std::fs::create_dir_all(root.join("src/energy")).unwrap();
    for file in [
        "src/energy/notes.md",
        "src/lib.rs",
        "docs-energy.md",
        "energy.rs",
    ] {
        std::fs::write(root.join(file), "内容\n").unwrap();
    }
    for n in 0..60 {
        std::fs::write(root.join(format!("z{n:02}.csv")), "1\n").unwrap();
    }
    screen.shortcut(Key::P);
    screen.listed();
    assert!(screen.shown("匹配 64 个，共 64 个文件"));
    // Enter opens the selected file, which starts with the best name match.
    screen.write("energy");
    screen.frames();
    assert!(screen.shown("匹配 3 个，共 64 个文件"));
    screen.press(Key::Enter, Modifiers::NONE);
    assert!(screen.app.overlay == Some(Overlay::File) && screen.shown("energy.rs"));
    screen.app.close();
    screen.frames();
    // Windows paths are typed with a backslash and lead into subfolders.
    #[cfg(windows)]
    {
        screen.shortcut(Key::P);
        screen.listed();
        screen.write(r"src\energy\");
        assert!(screen.shown("匹配 1 个，共 64 个文件"));
        screen.press(Key::Enter, Modifiers::NONE);
        assert!(screen.app.overlay == Some(Overlay::File));
        assert!(screen.shown("src/energy/notes.md"));
        screen.app.close();
        screen.frames();
    }
    // The arrow keys move the selection and keep it in view.
    screen.shortcut(Key::P);
    screen.listed();
    screen.write("*.csv");
    for _ in 0..40 {
        screen.press(Key::ArrowDown, Modifiers::NONE);
    }
    assert!(screen.shown("z40.csv") && !screen.shown("z00.csv"));
    // Enter that confirms an input method does not open anything.
    screen.frame(vec![GuiEvent::Ime(ImeEvent::Preedit {
        text: "ce".into(),
        active_range_chars: None,
    })]);
    let enter = |pressed| GuiEvent::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    screen.frame(vec![
        GuiEvent::Ime(ImeEvent::Commit(String::new())),
        enter(true),
    ]);
    screen.frame(vec![enter(false)]);
    assert!(screen.app.overlay == Some(Overlay::QuickFile));
    screen.press(Key::Enter, Modifiers::NONE);
    assert!(screen.app.overlay == Some(Overlay::File) && screen.shown("z40.csv"));
    screen.app.close();
    // Folders that are nested too deeply are left out, which is said.
    assert!(!screen.has_text("这里只列出了一部分"));
    std::fs::create_dir_all(root.join("d/".repeat(26))).unwrap();
    screen.shortcut(Key::P);
    screen.listed();
    assert!(screen.has_text("这里只列出了一部分"));
    screen.app.close();
    screen.frames();
    // A folder that went away is reported, not shown as an empty project.
    std::fs::remove_dir_all(&root).unwrap();
    screen.shortcut(Key::P);
    screen.listed();
    assert!(screen.has_text("未能读取项目文件。"));
}

#[test]
fn unsaved_settings_survive_escape() {
    let mut screen = Screen::new(1140., 788.);
    let show = |screen: &mut Screen| {
        screen.app.open(Overlay::Settings);
        screen.frames();
        screen.scroll(pos2(570., 400.), -2000.);
    };
    show(&mut screen);
    screen.click("例如：优先使用简洁中文回复，改动后说明验证命令。");
    screen.write("先运行测试");
    screen.press(Key::Escape, Modifiers::NONE);
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(screen.app.overlay.is_none());
    assert!(screen.has_text("自定义指令还没有保存"));
    assert!(screen.app.app.prefs.custom_instructions.is_empty());
    show(&mut screen);
    assert!(screen.shown("先运行测试") && screen.shown("有未保存的修改"));
    screen.click("保存自定义指令");
    assert_eq!(screen.app.app.prefs.custom_instructions, "先运行测试");
    // The timeout is stored once, when the value is settled.
    screen.app.open(Overlay::Settings);
    screen.frames();
    let file = screen.temp.path().join("app/settings.json");
    let before = std::fs::read(&file).unwrap();
    screen.frames();
    assert_eq!(std::fs::read(&file).unwrap(), before);
    screen.app.prefs.command_timeout_secs = 90;
    screen.app.close();
    assert_eq!(screen.app.app.prefs.command_timeout_secs, 90);
    assert_ne!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn templates_are_managed_here_and_only_change_the_draft() {
    let mut screen = Screen::new(1140., 788.);
    screen.focus_draft();
    screen.write("检查 energy.rs");
    screen.shortcut(Key::T);
    screen.click("把当前草稿存为模板");
    screen.click("保存模板");
    assert!(screen.shown("模板名称和内容不能为空。"));
    screen.click("名称，例如：代码审查");
    screen.write("审查");
    // Esc keeps what was written.
    screen.press(Key::Escape, Modifiers::NONE);
    screen.press(Key::Escape, Modifiers::NONE);
    assert!(screen.app.overlay.is_none() && screen.app.app.prefs.templates.is_empty());
    screen.shortcut(Key::T);
    screen.frames();
    assert!(screen.shown("审查"));
    screen.click("保存模板");
    let saved = screen.app.app.prefs.templates.clone();
    assert_eq!(
        (saved[0].name.as_str(), saved[0].text.as_str()),
        ("审查", "检查 energy.rs")
    );
    screen.app.close();
    screen.app.draft = "上文".into();
    screen.shortcut(Key::T);
    screen.click("审查");
    assert!(screen.app.overlay.is_none());
    assert_eq!(screen.app.draft, "上文\n\n检查 energy.rs");
    assert!(screen.app.app.chat.messages.is_empty());
    // Typing continues after the inserted text.
    screen.write("。");
    assert!(screen.app.draft.contains('。'));
    // Deleting asks first.
    let mut restarted = screen.restart();
    let screen = &mut restarted;
    screen.app.templates_remove(&saved[0].id);
    screen.app.open(Overlay::Templates);
    screen.app.templates_remove(&saved[0].id);
    screen.frames();
    screen.click("保留");
    assert_eq!(screen.app.app.prefs.templates.len(), 1);
    screen.app.templates_remove(&saved[0].id);
    screen.frames();
    screen.click("删除");
    assert!(screen.app.app.prefs.templates.is_empty());
}
