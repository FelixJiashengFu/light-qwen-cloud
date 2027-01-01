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
        let out = self.ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                time: Some(self.time),
                events,
                dropped_files,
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
    assert_eq!(
        screen.app.app.store.preferences().unwrap().favorites,
        ["glm-5.4"]
    );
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
