//! Debug-only screenshot driver with an empty, disposable data directory.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
pub(super) struct Capture {
    frames: usize,
    name: String,
    sent: bool,
    /// Input time of the first frame.
    since: f64,
    complete: Arc<AtomicBool>,
}
pub(super) fn configure(app: &mut Desktop, ctx: &Context) {
    let Ok(name) = std::env::var("LQC_PREVIEW") else {
        return;
    };
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return;
    }
    let dark = name.contains("dark");
    if dark {
        app.app.prefs.dark = true;
        theme(ctx, Palette::new(true));
    }
    if name.starts_with("welcome-recognized") {
        app.secret = "Bearer sk-spd-local-preview+example/abc==".to_owned();
    }
    if !name.starts_with("welcome") {
        app.app.key("sk-sp-local-preview-only", false).unwrap();
        app.app.chat.project = Some(std::path::PathBuf::from(if cfg!(windows) {
            "D:/Projects/OrbitalLab"
        } else {
            "/Users/demo/Projects/OrbitalLab"
        }));
        app.app.prefs.model = "qwen4-max".into();
        app.app.chat.model = "qwen4-max".into();
        for title in [
            "读取轨道能量文件",
            "分析苯分子的对称性",
            "给积分模块补充单元测试",
            "检查绘图脚本",
        ] {
            let mut s = app.app.chat.summary();
            s.id = Uuid::new_v4();
            s.title = title.into();
            app.app.history.push(s);
        }
        if !name.starts_with("ready") {
            let c = &mut app.app.chat;
            c.title = "轨道能级的单位换算".into();
            c.messages.push(Message::new(
                light_qwen_cloud::model::Role::User,
                "这个项目把轨道能量从 Hartree 转换成 eV。帮我检查换算，并写一个最小测试。",
            ));
            c.messages.push(Message::new(
                light_qwen_cloud::model::Role::Tool,
                "读取 · src/energy.rs",
            ));
            c.messages.push(Message::new(light_qwen_cloud::model::Role::Assistant,"换算方向正确。建议把换算常量放在一处，让绘图和导出结果使用同一个值。\n\n### 用已知数值检验\n\n当输入为 `-0.25` Hartree 时，输出应当约为 **-6.803 eV**。测试可以写成这样。\n\n```rust\n#[test]\nfn converts_hartree_to_ev() {\n    let ev = to_ev(-0.25);\n    assert!((ev + 6.802_846_56).abs() < 1e-6);\n}\n```\n\n再用零值检查一次，可以排除额外偏移量的影响。"));
            c.usage = Usage {
                input: 1850,
                output: 352,
                cached: 0,
                requests: 2,
                unreported: 0,
            };
            app.app.history.insert(0, c.summary());
        }
        if name.starts_with("context") || name.starts_with("find") {
            use light_qwen_cloud::model::Role;
            let mut sample = Vec::new();
            for (prompt, answer) in [
                (
                    "这个项目的入口在哪里？",
                    "命令行入口在 src/main.rs，数值计算由 energy 模块处理。",
                ),
                (
                    "解释一下输入文件的几列。",
                    "每列对应轨道编号、占据数和以 Hartree 表示的能量。",
                ),
                (
                    "检查空输入的处理。",
                    "文件为空时返回空向量，导出前需要显式检查。",
                ),
                (
                    "能量单位定义在哪个文件里？",
                    "当前换算逻辑在 src/energy.rs。",
                ),
                (
                    "测试对负数的覆盖够吗？",
                    "还缺少接近零的负数输入，建议加入边界测试。",
                ),
                (
                    "能否复用现有的导出函数？",
                    "可以，在调用导出函数前统一换算即可。",
                ),
            ] {
                sample.push(Message::new(Role::User, prompt));
                sample.push(Message::new(Role::Assistant, answer));
            }
            sample.append(&mut app.app.chat.messages);
            app.app.chat.messages = sample;
            app.app.prefs.thinking = Thinking::High;
            if name.starts_with("find") {
                app.open(Overlay::Find);
                app.search.query = "能量".into();
            } else {
                app.open(Overlay::Context);
                app.scope_edit = HistoryScope::Recent4;
            }
        }
        if name.starts_with("fork") {
            app.open(Overlay::Branch(app.app.chat.id, 0));
        }
        if name.starts_with("effort") {
            app.app.prefs.thinking = Thinking::XHigh;
            app.open(Overlay::Thinking);
        }
        if name.starts_with("yolo") {
            app.open(Overlay::Yolo(app.app.chat.id));
        }
        if name.starts_with("active-yolo") {
            app.app.prefs.mode = Mode::Yolo;
            app.app.prefs.thinking = Thinking::XHigh;
        }
        if name.starts_with("mac") {
            app.app.prefs.thinking = Thinking::High;
        }
        if name.starts_with("usage") {
            app.app.chat.last_turn = Some(light_qwen_cloud::model::TurnReport {
                elapsed_ms: 12_630,
                usage: app.app.chat.usage,
                tools: 1,
                thinking: Thinking::High,
                completed: true,
                stopped: false,
            });
            app.app.prefs.thinking = Thinking::High;
            app.open(Overlay::Usage);
        }
        if name.starts_with("models") {
            app.app.prefs.favorites = vec!["qwen4-max".into(), "deepseek-v4.1-flash".into()];
            app.app.prefs.thinking = Thinking::XHigh;
            app.app
                .prefs
                .thinking_by_model
                .insert("deepseek-v4.1-flash".into(), Thinking::Max);
            app.open(Overlay::Models);
        }
        if name.starts_with("settings") {
            app.open(Overlay::Settings);
        }
        if name.starts_with("file") {
            let root = dunce::canonicalize(&app.app.store.root).unwrap();
            let src = root.join("src");
            std::fs::create_dir_all(&src).unwrap();
            let file = src.join("energy.rs");
            std::fs::write(&file,"//! Orbital energy conversion\n\nconst HARTREE_TO_EV: f64 = 27.211_386_24;\n\npub fn to_ev(hartree: f64) -> f64 {\n    hartree * HARTREE_TO_EV\n}\n\n#[test]\nfn converts_hartree_to_ev() {\n    let ev = to_ev(-0.25);\n    assert!((ev + 6.802_846_56).abs() < 1e-6);\n}\n").unwrap();
            app.show_excerpt(
                light_qwen_cloud::actions::excerpt::Excerpt::open(&root, &file).unwrap(),
            );
        }
        if name.starts_with("approve") {
            let proposal=Approval{id:Uuid::new_v4(),tool:"replace_text".into(),label:"修改 · src/energy.rs".into(),
                preview:"src/energy.rs\n第 18 行，第 5 列起  ·  原片段 1 行  →  新片段 1 行\n\n-   18  │ let energy_ev = hartree * 27.2;\n+   18  │ let energy_ev = hartree * HARTREE_TO_EV;".into(),question:false,can_run:false};
            app.app.approval = Some(proposal);
        }
        if name.starts_with("command") || name.starts_with("question") {
            let question = name.starts_with("question");
            let script: String = [
                "$ErrorActionPreference = 'Stop'",
                "$out = Join-Path $PWD 'build'",
                "New-Item -ItemType Directory -Force $out | Out-Null",
                "foreach ($name in 'energy', 'orbital', 'export', 'plot') {",
                "    $file = Join-Path $out \"$name.csv\"",
                "    if (Test-Path $file) { Remove-Item $file }",
                "    cargo run --release -- $name --format csv | Set-Content $file",
                "}",
            ]
            .iter()
            .cycle()
            .take(48)
            .map(|line| format!("{line}\n"))
            .collect();
            app.staged = Some(Vec::new());
            app.app.status = "等待审批".into();
            app.app.approval = Some(Approval {
                id: Uuid::new_v4(),
                tool: if question { "ask_user" } else { "run_command" }.into(),
                label: if question {
                    "需要确认"
                } else {
                    "运行 PowerShell"
                }
                .into(),
                preview: if question {
                    "导出的能量保留几位小数？现有的绘图脚本使用 4 位。".into()
                } else {
                    script
                },
                question,
                can_run: !question,
            });
        }
        if name.starts_with("template") {
            for (title, text) in [
                (
                    "代码审查",
                    "检查这次改动的正确性、边界情况和测试覆盖，按严重程度列出问题。",
                ),
                ("补充测试", "为当前模块补充最小的单元测试，说明如何运行。"),
                (
                    "整理提交说明",
                    "根据当前 Git 改动写一段提交说明，第一行不超过 60 个字符。",
                ),
            ] {
                app.app.set_template(None, title, text).unwrap();
            }
            app.draft = "先看 src/energy.rs 里的换算。".into();
            app.open(Overlay::Templates);
            if name.contains("edit") {
                app.edit_first_template();
            }
        }
        if name.starts_with("quick") {
            let root = dunce::canonicalize(&app.app.store.root).unwrap();
            for file in [
                "Cargo.toml",
                "README.md",
                "src/main.rs",
                "src/energy.rs",
                "src/energy/export.rs",
                "src/energy/units.rs",
                "src/orbital/basis.rs",
                "tests/energy.rs",
                "scripts/plot_energy.py",
            ] {
                let file = root.join("project").join(file);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "\n").unwrap();
            }
            let root = root.join("project");
            app.app.chat.project = Some(root.clone());
            app.finder.start(&root, ctx);
            app.open(Overlay::QuickFile);
            app.finder.demo("energy");
        }
        if name.starts_with("link") {
            app.app.chat.messages.push(Message::new(
                light_qwen_cloud::model::Role::Assistant,
                "换算常量可以核对 [NIST 的推荐值](https://physics.nist.gov/cgi-bin/cuu/Value?hrev)，写法见 https://doc.rust-lang.org/std/primitive.f64.html。\n\n| 来源 | 地址 |\n| --- | --- |\n| 说明 | https://docs.rs/approx/latest/approx/ |\n| 本地 | [readme](docs/readme.md) |",
            ));
            if name.contains("open") {
                app.show_link("https://physics.nist.gov/cgi-bin/cuu/Value?hrev");
            }
        }
        if name.starts_with("problem") {
            app.problem(Topic::Other, "无法保存本地记录，请检查可用磁盘空间。");
            app.problem(
                Topic::Send,
                "无法连接 QwenCloud。请检查网络或代理设置，然后重试。已完成的操作保留在记录中，当前草稿没有变化。",
            );
        }
        if name.starts_with("running") {
            app.staged = Some(Vec::new());
            app.app.status = "正在回复".into();
            app.stop_asked = Some(1e9);
        }
    }
    app.capture = Some(Capture {
        frames: 0,
        name,
        sent: false,
        since: 0.,
        complete: Arc::new(AtomicBool::new(false)),
    });
}
pub(super) fn step(app: &mut Desktop, ctx: &Context) {
    let Some(capture) = app.capture.as_mut() else {
        return;
    };
    let time = ctx.input(|i| i.time);
    if capture.frames == 0 {
        capture.since = time;
    }
    capture.frames += 1;
    if capture.complete.load(Ordering::Acquire) || capture.frames > 400 {
        ctx.send_viewport_cmd(ViewportCommand::Close);
        return;
    }
    // A new approval can be allowed after half a second. Show it like that.
    if capture.frames >= 10 && time - capture.since > 1. && !capture.sent {
        capture.sent = true;
        let done = capture.complete.clone();
        let path = format!("preview-{}.png", capture.name);
        let cb = ScreenshotCallback::new(move |img| {
            let file = std::fs::File::create(path).unwrap();
            let mut encoder = png::Encoder::new(
                std::io::BufWriter::new(file),
                img.resolution()[0] as u32,
                img.resolution()[1] as u32,
            );
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut png = encoder.write_header().unwrap();
            let bytes: Vec<u8> = img.pixels().iter().flat_map(|p| p.to_array()).collect();
            png.write_image_data(&bytes).unwrap();
            png.finish().unwrap();
            done.store(true, Ordering::Release);
        });
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(cb));
    }
    ctx.request_repaint_after(Duration::from_millis(30));
}
