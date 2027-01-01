use super::*;

fn info(ui: &mut Ui, c: Palette, msg: impl Into<String>) {
    ui.label(RichText::new(msg.into()).size(13.5).color(c.hint));
}
fn title(ui: &mut Ui, c: Palette, label: &str) {
    ui.label(RichText::new(label).font(font(14., true)).color(c.ink));
}
fn thin(ui: &mut Ui, c: Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.), Sense::hover());
    ui.painter()
        .hline(r.x_range(), r.center().y, Stroke::new(1., c.edge));
}
fn row(ui: &mut Ui, c: Palette, g: Glyph, caption: &str, description: &str, chosen: bool) -> bool {
    let (r, res) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            if description.is_empty() { 37. } else { 58. },
        ),
        Sense::click(),
    );
    let hot = res.hovered() || res.has_focus();
    let p = ui.painter();
    if hot || chosen {
        p.rect_filled(r, 9, if chosen { c.tint } else { c.hover });
    }
    let col = if chosen { c.accent } else { c.ink };
    symbol(
        p,
        g,
        r.left_center() + vec2(20., 0.),
        17.,
        if hot || chosen { c.accent } else { c.hint },
    );
    clipped(
        p,
        rect(
            r.left() + 39.,
            r.top() + if description.is_empty() { 5. } else { 4. },
            r.width() - 76.,
            27.,
        ),
        caption,
        14.,
        chosen,
        col,
    );
    if !description.is_empty() {
        clipped(
            p,
            rect(r.left() + 39., r.top() + 28., r.width() - 66., 25.),
            description,
            12.8,
            false,
            c.hint,
        );
    }
    if chosen {
        symbol(
            p,
            Glyph::Check,
            r.right_center() - vec2(17., 0.),
            16.,
            c.accent,
        )
    }
    res.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
fn btn(ui: &mut Ui, c: Palette, caption: &str, g: Option<Glyph>, kind: Kind, w: f32) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(w, 37.), Sense::hover());
    button(ui, c, r, caption, g, kind)
}
fn wide(ui: &mut Ui, c: Palette, caption: &str, g: Option<Glyph>, kind: Kind) -> bool {
    btn(ui, c, caption, g, kind, ui.available_width())
}
fn outside(ui: &mut Ui, c: Palette, label: &str, url: &'static str) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover());
    link(ui, c, r.left() + 1., r.center().y, label, url)
}

impl Desktop {
    pub(super) fn dialog(&mut self, ctx: &Context, c: Palette, kind: Overlay) {
        let (heading, w) = match kind {
            Overlay::Models => ("选择模型", 505.),
            Overlay::Context => ("发送上下文", 558.),
            Overlay::Find => ("搜索当前对话", 554.),
            Overlay::File => ("引用项目文件", 592.),
            Overlay::QuickFile => ("快速打开并引用文件", 540.),
            Overlay::Branch(_, _) => ("从这里开分支", 470.),
            Overlay::Settings => ("设置", 505.),
            Overlay::Usage => ("套餐与本机用量", 510.),
            Overlay::Project => ("选择项目", 505.),
            Overlay::Import => ("导入 Qwen Code 会话", 600.),
            Overlay::Delete(_) => ("删除本地会话", 410.),
            Overlay::Manage(_) => ("管理会话", 460.),
            Overlay::Approval => ("确认操作", 610.),
            Overlay::Undo(_) => ("撤销最近一次文本替换", 610.),
            Overlay::Mode => ("项目权限", 460.),
            Overlay::Yolo(_) => ("开启 YOLO 模式？", 462.),
            Overlay::Thinking => ("推理强度", 454.),
            Overlay::Guide => ("使用指南", 515.),
        };
        let bounds = ctx.content_rect();
        let frame = Frame::new()
            .corner_radius(18)
            .inner_margin(23)
            .fill(c.card)
            .stroke(Stroke::new(1., c.edge));
        // egui remembers the last measured area. The short Auto hint and
        // the no-project prompt must not constrain their full-size variants.
        let variant = match kind {
            Overlay::Thinking => Thinking::options(&self.app.prefs.model).len(),
            Overlay::Branch(_, index) => usize::from(
                self.app
                    .chat
                    .messages
                    .get(index)
                    .is_some_and(|m| m.role == light_qwen_cloud::model::Role::User),
            ),
            Overlay::Context => usize::from(self.app.chat.messages.is_empty()),
            Overlay::Yolo(_) => usize::from(self.app.chat.project.is_some()),
            _ => 0,
        };
        let id = Id::unique(("dialog", std::mem::discriminant(&kind), variant));
        let area = Modal::default_area(id)
            .default_size(vec2(w + 48., (bounds.height() - 32.).clamp(300., 740.)));
        let show = Modal::new(id)
            .area(area)
            .frame(frame)
            .backdrop_color(Color32::from_rgba_unmultiplied(15, 12, 40, 99))
            .show(ctx, |ui| {
                let w = f32::min(w, bounds.width() - 78.);
                ui.set_width(w);
                let (r, _) = ui.allocate_exact_size(vec2(w, 32.), Sense::hover());
                line(ui.painter(), r.left_center(), heading, 19., true, c.ink);
                if icon(ui, c, r.right_center() - vec2(14., 0.), Glyph::X, "关闭") {
                    self.close();
                    return;
                }
                if !self.error.is_empty() {
                    ui.label(RichText::new(&self.error).size(13.5).color(c.danger));
                }
                ui.add_space(3.);
                let h =
                    (bounds.height() - if self.error.is_empty() { 128. } else { 170. }).max(240.);
                ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .id_salt(("dialog-scroll", id))
                    .max_height(h.min(630.))
                    .show(ui, |ui| {
                        ui.set_width(w - 8.);
                        match kind {
                            Overlay::Settings => self.config_dialog(ui, c),
                            Overlay::Models => self.models(ui, c),
                            Overlay::Context => self.context_dialog(ui, c),
                            Overlay::Find => self.find_dialog(ui, c),
                            Overlay::File => self.file_dialog(ui, c),
                            Overlay::QuickFile => self.quick_file_dialog(ui, c),
                            Overlay::Branch(id, index) => self.branch_dialog(ui, c, id, index),
                            Overlay::Usage => self.usage_dialog(ui, c),
                            Overlay::Mode => self.permissions(ui, c),
                            Overlay::Thinking => self.thinking(ui, c),
                            Overlay::Yolo(id) => self.confirm_yolo(ui, c, id),
                            Overlay::Project => self.projects(ui, c),
                            Overlay::Manage(id) => self.manage(ui, c, id),
                            Overlay::Delete(id) => self.remove_dialog(ui, c, id),
                            Overlay::Approval => self.permission_card(ui, c),
                            Overlay::Undo(id) => self.undo_card(ui, c, id),
                            Overlay::Import => self.import_dialog(ui, c),
                            Overlay::Guide => self.guide(ui, c),
                        }
                    });
            });
        if show.should_close() && self.overlay == Some(kind) {
            self.close();
        }
    }
    fn config_dialog(&mut self, ui: &mut Ui, c: Palette) {
        let has_key = self.app.access.configured();
        let source = self.app.access.source;
        ui.horizontal(|ui| {
            title(ui, c, "Token Plan 专属密钥");
            ui.label(
                RichText::new(format!("·  {source}"))
                    .size(13.)
                    .color(if has_key { c.good } else { c.soft }),
            );
        });
        info(
            ui,
            c,
            "新加坡 · Individual Pro。仅连接 Token Plan 专属地址。",
        );
        let key = ui.add(
            TextEdit::singleline(&mut self.secret)
                .password(true)
                .frame(field(c))
                .font(font(15., false))
                .desired_width(f32::INFINITY)
                .hint_text(if has_key {
                    "输入新密钥以替换当前密钥"
                } else {
                    "sk-sp-… 或 sk-spd-…"
                }),
        );
        if key.changed() {
            self.error.clear();
        }
        if key.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !self.composing() {
            self.save_key();
        }
        if cfg!(any(windows, target_os = "macos")) {
            ui.checkbox(
                &mut self.save_secret,
                RichText::new(if cfg!(target_os = "macos") {
                    "保存到系统钥匙串"
                } else {
                    "使用 Windows 当前用户加密保存"
                })
                .color(c.hint)
                .size(13.5),
            );
        }
        ui.horizontal(|ui| {
            if btn(
                ui,
                c,
                if has_key {
                    "替换密钥"
                } else {
                    "使用密钥"
                },
                Some(Glyph::Key),
                Kind::Primary,
                122.,
            ) {
                self.save_key();
            }
            if has_key && btn(ui, c, "清除", None, Kind::Border, 75.) {
                let result = self.app.key("", false);
                if self.done(result).is_some() {
                    self.close();
                    self.alert(
                        if source == "环境变量" {
                            "本次已清除。下次启动会重新检查环境变量。"
                        } else {
                            "已删除本机保存的密钥。"
                        },
                        false,
                    );
                }
            }
            if btn(ui, c, "获取专属密钥", Some(Glyph::Link), Kind::Plain, 140.) {
                self.go(KEY_PAGE);
            }
        });
        thin(ui, c);
        ui.spacing_mut().item_spacing.y = 4.;
        if row(ui, c, Glyph::Model, "模型", &self.app.prefs.model, false) {
            self.open(Overlay::Models);
        }
        if row(
            ui,
            c,
            Glyph::Shield,
            "项目权限",
            self.app.prefs.mode.label(),
            false,
        ) {
            self.open(Overlay::Mode);
        }
        if row(
            ui,
            c,
            Glyph::Layers,
            "推理强度",
            if self.app.prefs.model == "auto" {
                "Auto · 选择具体模型后可调节"
            } else {
                self.app.prefs.thinking.label()
            },
            false,
        ) {
            self.open(Overlay::Thinking);
        }
        if row(
            ui,
            c,
            Glyph::Stats,
            "套餐与本机用量",
            "核对 Credits、限制单次输出和每轮请求次数",
            false,
        ) {
            self.open(Overlay::Usage);
        }
        if row(
            ui,
            c,
            Glyph::Book,
            "使用指南",
            "接入、会话记录、隐私和快捷键",
            false,
        ) {
            self.open(Overlay::Guide);
        }
        thin(ui, c);
        title(ui, c, "项目规则与命令超时");
        ui.horizontal(|ui| {
            ui.label(RichText::new("命令超时").color(c.hint).size(13.5));
            let mut timeout = self.app.prefs.command_timeout_secs;
            if ui
                .add(DragValue::new(&mut timeout).range(30..=600).suffix(" 秒"))
                .changed()
            {
                let mut p = self.app.prefs.clone();
                p.command_timeout_secs = timeout;
                let _ = self.app.settings(p);
            }
            let mut retry = self.app.prefs.auto_retry;
            if ui
                .checkbox(&mut retry, "繁忙时自动重试")
                .on_hover_text("仅在服务拒绝开始处理时重发（限流、繁忙或无法连接），最多 3 次。回复中断后不会重发。")
                .changed()
            {
                let mut p = self.app.prefs.clone();
                p.auto_retry = retry;
                let _ = self.app.settings(p);
            }
            let mut load_inst = self.app.prefs.load_project_instructions;
            if ui.checkbox(&mut load_inst, "自动加载项目规则").changed() {
                let mut p = self.app.prefs.clone();
                p.load_project_instructions = load_inst;
                let _ = self.app.settings(p);
            }
        });
        if let Some(inst) = self.app.project_instructions() {
            info(
                ui,
                c,
                format!("已检测到 {}（{} 字节）", inst.source, inst.bytes),
            );
        }
        info(ui, c, "自定义指令（随每轮系统提示附带，最多 8 KiB）");
        ui.add(
            TextEdit::multiline(&mut self.prefs.custom_instructions)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .frame(field(c))
                .hint_text("例如：优先使用简洁中文回复，改动后说明验证命令。"),
        );
        if btn(
            ui,
            c,
            "保存高级设置",
            Some(Glyph::Check),
            Kind::Primary,
            146.,
        ) {
            let mut p = self.app.prefs.clone();
            p.custom_instructions = self.prefs.custom_instructions.clone();
            self.settings(ui.ctx(), p);
        }
        thin(ui, c);
        let dir = self.app.store.root.clone();
        if btn(
            ui,
            c,
            "打开应用数据目录",
            Some(Glyph::Folder),
            Kind::Plain,
            169.,
        ) && open::that_detached(dir).is_err()
        {
            self.alert("无法打开应用数据目录。", true);
        }
    }
    fn guide(&mut self, ui: &mut Ui, c: Palette) {
        info(
            ui,
            c,
            concat!(
                "Light QwenCloud  ·  v",
                env!("CARGO_PKG_VERSION"),
                "  社区版"
            ),
        );
        for (s, detail) in [
            (
                "1   连接套餐",
                "进入新加坡 API Keys 页面，在 Token Plan 区域复制完整的个人专属密钥。支持 sk-sp- 和 sk-spd-，请勿改写前缀。应用不会读取浏览器的登录信息。",
            ),
            (
                "2   选择项目",
                "只打开你信任的文件夹。默认逐项确认。YOLO 会自动读写和执行命令，限当前对话。命令以当前用户权限运行，可以访问项目以外的内容。",
            ),
            (
                "3   继续会话",
                "从左侧选择本机对话可接续正文。导入 Qwen Code 会创建本地副本，保留可见正文，原 CLI 日志不变。",
            ),
            (
                "4   搜索与分支",
                "点击回复旁的分支或旧问题旁的编辑，保留原记录另开对话。上下文范围控制下次交给模型的历史，不会删除旧消息。",
            ),
            (
                "5   引用与撤销",
                "把项目里的文本文件拖入窗口，先预览行号再加入草稿。替换文本后，点击顶部的撤销图标可核对差异，确认后恢复最近一次替换。切换对话或退出后将清空撤销记录。",
            ),
            (
                "隐私与用量",
                "会话正文和操作摘要以明文保存在本机。发送时，正文与本轮工具结果会交由 QwenCloud 全球推理服务处理。实际 Credits 请在官网查看。",
            ),
            (
                "快捷键",
                if cfg!(target_os = "macos") {
                    "⌘ N  新对话      ⌘ O  选择项目      ⌘ B  侧栏\n⌘ F  对话搜索      ⌘ K  模型      ⌘ L  上下文\n⌘ P  快速引用文件      ⌘ Shift O  选文件      ⌘ ,  设置\nShift + Enter  换行      Esc  关闭弹窗"
                } else {
                    "Ctrl + N  新对话      Ctrl + O  选择项目      Ctrl + B  侧栏\nCtrl + F  对话搜索      Ctrl + K  模型      Ctrl + L  上下文\nCtrl + P  快速引用文件      Ctrl + Shift + O  选文件      Ctrl + ,  设置\nShift + Enter  换行      Esc  关闭弹窗"
                },
            ),
        ] {
            title(ui, c, s);
            info(ui, c, detail);
            ui.add_space(5.);
        }
        const REPOSITORY: &str = "https://github.com/FelixJiashengFu/light-qwen-cloud";
        if outside(ui, c, "在 GitHub 上点星", REPOSITORY) {
            self.go(REPOSITORY);
        }
        if outside(ui, c, "查看个人套餐官方说明", PLAN_DOC) {
            self.go(PLAN_DOC);
        }
        if wide(ui, c, "返回设置", None, Kind::Quiet) {
            self.open(Overlay::Settings)
        }
    }
    fn models(&mut self, ui: &mut Ui, c: Palette) {
        self.model_choices(ui, c);
        ui.add_space(5.);
        if outside(ui, c, "查看模型列表与套餐规则", PLAN_DOC) {
            self.go(PLAN_DOC);
        }
    }
    fn permissions(&mut self, ui: &mut Ui, c: Palette) {
        info(ui, c, "YOLO 只对当前对话生效。其他选项会保留到下次使用。");
        for (mode, g) in [
            (Mode::Chat, Glyph::Chat),
            (Mode::Read, Glyph::Eye),
            (Mode::AutoRead, Glyph::Search),
            (Mode::Review, Glyph::Shield),
            (Mode::Yolo, Glyph::Terminal),
        ] {
            if row(
                ui,
                c,
                g,
                mode.label(),
                mode.note(),
                self.app.prefs.mode == mode,
            ) {
                if mode == Mode::Yolo {
                    if self.app.prefs.mode == Mode::Yolo {
                        self.close();
                    } else {
                        self.open(Overlay::Yolo(self.app.chat.id));
                    }
                    return;
                }
                let mut p = self.app.prefs.clone();
                p.mode = mode;
                self.settings(ui.ctx(), p);
            }
        }
        thin(ui, c);
        info(
            ui,
            c,
            "命令以当前用户的权限运行。请核对完整命令、目标路径和可能发送到云端的内容。",
        );
    }
    fn confirm_yolo(&mut self, ui: &mut Ui, c: Palette, id: Uuid) {
        let Some(path) = self.app.chat.project.as_deref() else {
            info(
                ui,
                c,
                "请先选择可信任的项目。选好后，核对路径再决定是否开启。",
            );
            if wide(ui, c, "选择项目文件夹", Some(Glyph::Folder), Kind::Primary) {
                self.pick_project();
                if self.app.chat.project.is_some() {
                    self.open(Overlay::Yolo(self.app.chat.id));
                }
            }
            return;
        };
        title(ui, c, "当前项目");
        ui.label(
            RichText::new(path.display().to_string())
                .monospace()
                .size(13.)
                .color(c.hint),
        );
        thin(ui, c);
        ui.label(
            RichText::new("发送任务后，模型可以自动读写文件、执行命令，无需逐项确认。")
                .font(font(14., true))
                .color(c.danger),
        );
        info(
            ui,
            c,
            "命令使用你的系统权限，可访问项目外的文件和网络。工具结果会发送给模型，停止任务不会撤销已完成的操作。",
        );
        info(
            ui,
            c,
            "仅限当前对话。新建或切换对话、切换项目、重启应用后恢复逐项确认。",
        );
        ui.add_space(6.);
        ui.horizontal(|ui| {
            if btn(ui, c, "取消", None, Kind::Border, 100.) {
                self.close();
            }
            if btn(
                ui,
                c,
                "仅本次对话开启 YOLO",
                Some(Glyph::Terminal),
                Kind::Destructive,
                218.,
            ) {
                self.change(|app| app.enable_yolo(id));
            }
        });
    }
    fn thinking(&mut self, ui: &mut Ui, c: Palette) {
        let model = self.app.prefs.model.clone();
        title(ui, c, &model);
        info(ui, c, Thinking::hint(&model));
        if model == "auto" {
            if wide(ui, c, "选择具体模型", Some(Glyph::Model), Kind::Primary) {
                self.open(Overlay::Models);
            }
            return;
        }
        ui.spacing_mut().item_spacing.y = 3.;
        for &t in Thinking::options(&model) {
            if row(
                ui,
                c,
                Glyph::Layers,
                t.label(),
                &t.description(&model),
                self.app.prefs.thinking == t,
            ) {
                let mut p = self.app.prefs.clone();
                p.thinking = t;
                self.settings(ui.ctx(), p);
            }
        }
        thin(ui, c);
        info(ui, c, "各模型分别记住选择，下次发送时生效。");
    }
    fn projects(&mut self, ui: &mut Ui, c: Palette) {
        info(
            ui,
            c,
            "切换项目后会打开空白对话。已有会话可以从对应项目的记录中继续。",
        );
        if wide(ui, c, "选择项目文件夹", Some(Glyph::Folder), Kind::Primary) {
            self.pick_project();
        }
        if self.app.chat.project.is_some()
            && self.app.prefs.mode != Mode::Chat
            && row(
                ui,
                c,
                Glyph::Quote,
                "引用项目文件",
                "选取行号范围，预览后加入当前草稿",
                false,
            )
        {
            self.choose_file();
        }
        if row(
            ui,
            c,
            Glyph::Chat,
            "无项目对话",
            "查看没有绑定文件夹的会话，停用项目工具",
            self.app.chat.project.is_none() && self.app.prefs.mode == Mode::Chat,
        ) {
            self.change(Controller::detach_project);
        }
        let paths = self.app.prefs.projects.clone();
        if !paths.is_empty() {
            thin(ui, c);
            title(ui, c, "最近项目");
            for path in paths {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if row(
                    ui,
                    c,
                    Glyph::Folder,
                    &name,
                    &path.to_string_lossy(),
                    self.app.chat.project.as_ref() == Some(&path),
                ) {
                    self.select_project(&path);
                }
            }
        }
    }
    fn usage_dialog(&mut self, ui: &mut Ui, c: Palette) {
        let usage = self.app.chat.usage;
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.), Sense::hover());
        paint_box(ui.painter(), r, 12, c.rail, c.edge);
        let cols: [(&str, u64); 4] = [
            ("输入 tokens", usage.input),
            ("缓存命中", usage.cached),
            ("输出 tokens", usage.output),
            ("请求次数", usage.requests),
        ];
        for (i, (key, n)) in cols.iter().enumerate() {
            let x = r.left() + 16. + i as f32 * (r.width() - 12.) / 4.;
            line(
                ui.painter(),
                pos2(x, r.top() + 22.),
                key,
                12.,
                false,
                c.hint,
            );
            line(
                ui.painter(),
                pos2(x, r.top() + 52.),
                &count(*n),
                19.,
                true,
                c.ink,
            );
        }
        if let Some(report) = &self.app.chat.last_turn {
            title(ui, c, &format!("最近一轮  ·  {}", self.app.chat.model));
            info(ui, c, report.label());
        }
        if usage.unreported > 0 {
            ui.label(
                RichText::new(format!(
                    "{} 次请求缺少完整用量，实际消耗可能更高。",
                    usage.unreported
                ))
                .color(c.danger),
            );
        }
        title(ui, c, "Individual Pro  ·  个人套餐");
        info(
            ui,
            c,
            "上方只统计本机会话。Credits 以官网为准，可在下方手动记录，不会从 tokens 推算余额。",
        );
        if outside(ui, c, "打开新加坡区官方用量页", PLAN_PAGE) {
            self.go(PLAN_PAGE);
        }
        ui.horizontal(|ui| {
            info(ui, c, "已用");
            ui.add(
                TextEdit::singleline(&mut self.used)
                    .desired_width(95.)
                    .hint_text("未记录")
                    .char_limit(9)
                    .frame(field(c)),
            );
            info(ui, c, "总额度");
            ui.add(
                DragValue::new(&mut self.prefs.credit_limit)
                    .range(1..=100_000_000u64)
                    .speed(200.),
            );
            if btn(ui, c, "清空记录", None, Kind::Plain, 85.) {
                self.used.clear();
            }
        });
        if self.app.prefs.credit_updated > 0
            && let Some(u) = self.app.prefs.credit_used
        {
            info(
                ui,
                c,
                format!(
                    "{}  记录剩余 {} Credits",
                    local_time(self.app.prefs.credit_updated),
                    count(self.app.prefs.credit_limit.saturating_sub(u))
                ),
            );
        }
        thin(ui, c);
        title(ui, c, "本机请求限制");
        ui.horizontal(|ui| {
            ui.label("每轮最多请求");
            ui.add(DragValue::new(&mut self.prefs.max_rounds).range(1..=32));
            ui.label("单次输出上限");
            ui.add(
                DragValue::new(&mut self.prefs.max_output)
                    .range(256..=65536)
                    .speed(128.),
            );
        });
        ui.horizontal(|ui| {
            let mut enabled = self.prefs.token_stop > 0;
            if ui.checkbox(&mut enabled, "每个会话暂停阈值").changed() {
                self.prefs.token_stop = if enabled { 100_000 } else { 0 };
            }
            if enabled {
                ui.add(
                    DragValue::new(&mut self.prefs.token_stop)
                        .range(1..=100_000_000u64)
                        .speed(100.),
                );
                ui.label("tokens");
            }
        });
        info(
            ui,
            c,
            "阈值按每个会话分别累计。达到阈值或用量缺失后，暂停下一次请求。正在进行的请求可能超过设定值。",
        );
        ui.add_space(5.);
        if wide(ui, c, "保存用量设置", Some(Glyph::Check), Kind::Primary) {
            let mut p = self.prefs.clone();
            let parsed = self.used.trim().replace(',', "");
            p.credit_used = if parsed.is_empty() {
                None
            } else if let Ok(n) = parsed.parse::<u64>() {
                Some(n)
            } else {
                self.alert("已用 Credits 应为非负整数。", true);
                return;
            };
            if p.credit_used != self.app.prefs.credit_used
                || p.credit_limit != self.app.prefs.credit_limit
            {
                p.credit_updated = now();
            }
            self.settings(ui.ctx(), p);
        }
    }
    fn manage(&mut self, ui: &mut Ui, c: Palette, id: Uuid) {
        let Some(item) = self.app.history.iter().find(|h| h.id == id).cloned() else {
            info(ui, c, "本轮结束后可管理会话。");
            return;
        };
        info(
            ui,
            c,
            format!(
                "{}   ·   {}   ·   {} tokens",
                local_time(item.updated),
                item.model,
                count(item.total)
            ),
        );
        let res = ui.add(
            TextEdit::singleline(&mut self.title_edit)
                .char_limit(80)
                .desired_width(f32::INFINITY)
                .frame(field(c)),
        );
        if wide(ui, c, "保存名称", Some(Glyph::Pen), Kind::Primary)
            || (res.lost_focus() && !self.composing() && ui.input(|i| i.key_pressed(Key::Enter)))
        {
            let title = self.title_edit.clone();
            self.change(|a| a.rename(id, &title));
        }
        thin(ui, c);
        if row(
            ui,
            c,
            Glyph::Pin,
            if item.pinned {
                "取消置顶"
            } else {
                "置顶会话"
            },
            "",
            false,
        ) {
            self.change(|a| a.pin(id));
        }
        if row(ui, c, Glyph::Download, "导出 Markdown", "", false) {
            self.export(id);
        }
        if row(ui, c, Glyph::Trash, "删除本地会话", "", false) {
            self.open(Overlay::Delete(id));
        }
    }
    fn remove_dialog(&mut self, ui: &mut Ui, c: Palette, id: Uuid) {
        if let Some(item) = self.app.history.iter().find(|h| h.id == id) {
            title(ui, c, &item.title);
        }
        info(
            ui,
            c,
            "此操作会删除本机保存的对话，删除后无法恢复。导出的文件和原始 CLI 日志不受影响。",
        );
        ui.add_space(6.);
        ui.horizontal(|ui| {
            if btn(ui, c, "返回", None, Kind::Border, 110.) {
                self.open(Overlay::Manage(id));
            }
            if btn(
                ui,
                c,
                "确认删除",
                Some(Glyph::Trash),
                Kind::Destructive,
                140.,
            ) {
                self.change(|a| a.remove(id));
                if !self.app.history.iter().any(|h| h.id == id) {
                    self.drafts.forget(&drafts::Place::Chat(id));
                }
            }
        });
    }
    fn import_dialog(&mut self, ui: &mut Ui, c: Palette) {
        info(
            ui,
            c,
            "只读取当前项目的本机记录。导入会创建新的会话副本，保留可见的问答正文，不会运行旧工具或自动发送消息。",
        );
        if self.candidates.is_empty() {
            info(
                ui,
                c,
                "未找到匹配的 Qwen Code 记录。请核对当前项目和本机 Qwen Code 的工作目录。",
            );
            if wide(ui, c, "选择其他项目", Some(Glyph::Folder), Kind::Border) {
                self.open(Overlay::Project);
            }
            if wide(ui, c, "刷新", Some(Glyph::Refresh), Kind::Quiet) {
                self.import_list();
            }
            return;
        }
        ScrollArea::vertical()
            .max_height(192.)
            .id_salt("qwen-history")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                for (i, s) in self.candidates.iter().enumerate() {
                    let h = format!(
                        "{}  ·  {}  ·  {} 条消息",
                        s.source,
                        local_time(s.updated),
                        s.count
                    );
                    if row(ui, c, Glyph::Chat, &s.title, &h, i == self.selected) {
                        self.selected = i;
                    }
                }
            });
        thin(ui, c);
        let selected = &self.candidates[self.selected];
        title(ui, c, "对话预览");
        info(ui, c, format!("原会话 ID   {}", selected.id));
        ScrollArea::vertical()
            .id_salt(("import-preview", self.selected))
            .max_height(166.)
            .show(ui, |ui| {
                ui.add(Label::new(&selected.preview).wrap().selectable(true));
            });
        ui.add_space(5.);
        if wide(ui, c, "导入并继续", Some(Glyph::Arrow), Kind::Primary) {
            let Some(path) = self.app.chat.project.as_deref() else {
                return;
            };
            let result = light_qwen_cloud::import::load(path, selected, &self.app.prefs.model);
            if let Some(conversation) = self.done(result) {
                self.change(|a| a.import(conversation));
                self.candidates.clear();
            }
        }
    }
    fn permission_card(&mut self, ui: &mut Ui, c: Palette) {
        let Some(card) = self.app.approval.clone() else {
            self.close();
            return;
        };
        title(ui, c, &card.label);
        if let Some(p) = self.app.chat.project.as_ref() {
            info(ui, c, format!("项目   {}", p.display()));
        }
        let cmd = card.can_run;
        preview_card(ui, c, &card);
        if card.question {
            ui.add(
                TextEdit::multiline(&mut self.answer)
                    .desired_rows(2)
                    .font(font(14., false))
                    .desired_width(f32::INFINITY)
                    .frame(field(c))
                    .hint_text("填写你的回答…"),
            );
        } else if cmd {
            ui.label(
                RichText::new("命令可以访问项目外的文件和网络。仅在理解命令后允许。")
                    .color(c.danger)
                    .size(13.5),
            );
        }
        info(
            ui,
            c,
            "本次决定及操作结果将发送给所选模型。关闭窗口只会收起这条确认。",
        );
        ui.add_space(4.);
        let mut decision = None;
        ui.horizontal(|ui| {
            if btn(ui, c, "停止本轮", Some(Glyph::Stop), Kind::Plain, 118.) {
                let r = self.app.stop();
                self.done(r);
                self.close();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if btn(
                    ui,
                    c,
                    if card.question {
                        "提交回答"
                    } else {
                        "仅允许这次"
                    },
                    Some(Glyph::Check),
                    Kind::Primary,
                    142.,
                ) {
                    decision = Some(true)
                }
                if btn(ui, c, "拒绝", None, Kind::Border, 92.) {
                    decision = Some(false)
                }
            });
        });
        if let Some(allow) = decision {
            let result = self.app.decide(card.id, allow, &self.answer);
            if self.done(result).is_some() {
                self.answer.clear();
                self.close();
            }
        }
    }
}

fn preview_card(ui: &mut Ui, c: Palette, card: &Approval) {
    let panel = Frame::new()
        .inner_margin(14)
        .fill(c.rail)
        .corner_radius(10)
        .stroke(Stroke::new(1., c.edge));
    panel.show(ui, |ui| {
        ui.set_min_width((ui.available_width() - 1.).max(240.));
        ScrollArea::vertical()
            .max_height(206.)
            .id_salt(("review", card.id))
            .show(ui, |ui| {
                let mut job = egui::text::LayoutJob::default();
                for part in card.preview.split_inclusive('\n') {
                    let is_diff = matches!(
                        card.tool.as_str(),
                        "replace_text" | "multi_replace_text" | "undo_edit"
                    );
                    let (col, bg) = if is_diff && part.starts_with("- ") {
                        (c.danger, c.danger.gamma_multiply(0.11))
                    } else if is_diff && part.starts_with("+ ") {
                        (c.good, c.good.gamma_multiply(0.11))
                    } else {
                        (c.ink, Color32::TRANSPARENT)
                    };
                    job.append(
                        part,
                        0.,
                        TextFormat {
                            color: col,
                            background: bg,
                            font_id: FontId::monospace(13.5),
                            ..Default::default()
                        },
                    );
                }
                ui.add(Label::new(job).wrap().selectable(true));
            });
    });
}

impl Desktop {
    fn undo_card(&mut self, ui: &mut Ui, c: Palette, id: Uuid) {
        let Some(card) = self.app.undo_preview().filter(|v| v.id == id) else {
            self.close();
            return;
        };
        title(ui, c, &card.label);
        info(
            ui,
            c,
            "以下差异将恢复上一次替换前的内容。文件若已变化，操作会停止。",
        );
        preview_card(ui, c, card);
        info(
            ui,
            c,
            "仅撤销这一次内置文本替换，不撤销命令或新建文件。不会发送模型请求。",
        );
        if !self.app.prefs.mode.can_write() {
            ui.label(RichText::new("当前模式不允许写入，切换到逐项确认后可恢复。").color(c.danger));
            return;
        }
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
        if button(
            ui,
            c,
            rect(r.left(), r.top(), 92., 38.),
            "取消",
            None,
            Kind::Border,
        ) {
            self.close();
        }
        if button(
            ui,
            c,
            rect(r.right() - 157., r.top(), 157., 38.),
            "确认撤销",
            Some(Glyph::Refresh),
            Kind::Destructive,
        ) {
            let result = self.app.undo_edit(id);
            if self.done(result).is_some() {
                self.close();
                self.alert("已恢复这次替换前的文件内容。", false);
            }
        }
    }

    fn quick_file_dialog(&mut self, ui: &mut Ui, c: Palette) {
        let Some(root) = self.app.chat.project.clone() else {
            info(ui, c, "请先选择项目文件夹。");
            return;
        };
        let res = ui.add(
            TextEdit::singleline(&mut self.quick_file_query)
                .desired_width(f32::INFINITY)
                .frame(field(c))
                .hint_text("输入文件名或 glob（例如 *.rs、src/）"),
        );
        if std::mem::take(&mut self.focus_filter) {
            res.request_focus();
        }
        // Walk the project once per query, not once per frame.
        if self
            .quick_files
            .as_ref()
            .is_none_or(|(query, _)| query != &self.quick_file_query)
        {
            let found =
                light_qwen_cloud::actions::list_project_files(&root, &self.quick_file_query, 120)
                    .unwrap_or_default();
            self.quick_files = Some((self.quick_file_query.clone(), found));
        }
        let files = self
            .quick_files
            .as_ref()
            .map(|(_, files)| files.clone())
            .unwrap_or_default();
        info(ui, c, format!("匹配 {} 个项目文件", files.len()));
        let mut chosen = None;
        ScrollArea::vertical()
            .max_height(320.)
            .id_salt("quick-file-list")
            .show(ui, |ui| {
                for rel in files {
                    if row(ui, c, Glyph::Book, &rel, "", false) {
                        chosen = Some(root.join(rel));
                    }
                }
            });
        if let Some(full) = chosen {
            self.quick_files = None;
            self.preview_file(&full);
        }
    }
}
