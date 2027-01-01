//! Only local markup and fixed URLs enter the DOM unescaped. Remote content
//! is text, never interpreted as HTML, Markdown links, images or attributes.
use crate::model::{Approval, Message, Summary, ThinkingOption};
use std::fmt::Write;

pub const PLAN: &str =
    "https://home.qwencloud.com/analytics/token-plan/individual?region=ap-southeast-1";
pub const KEYS: &str = "https://home.qwencloud.com/api-keys?region=ap-southeast-1";

fn icon(name: &str) -> String {
    let path = match name {
        "folder" => "M3 5h6l2 2h10v12H3z M3 10h18",
        "branch" => {
            "M6 3v12M18 9c0 5-3 9-9 9M9 18a3 3 0 1 1-6 0 3 3 0 1 1 6 0M21 6a3 3 0 1 1-6 0 3 3 0 1 1 6 0"
        }
        "star" => "m12 2 3 6.5 7 1-5.2 5 1.3 7L12 18l-6.1 3.5 1.3-7-5.2-5 7-1z",
        "quote" => "M5 6h5v6H5c0 4 1 5 4 6M15 6h5v6h-5c0 4 1 5 4 6",
        "find" => "M18 10a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0m-2 6 5 5",
        "history" => "M3 4v6h6 M3.5 10a8.5 8.5 0 1 1 .8 6 M12 7v5l3.5 2",
        "settings" => {
            "M4 7h5m4 0h7M4 17h10m4 0h2 M13 7a2 2 0 1 1-4 0 2 2 0 1 1 4 0 M18 17a2 2 0 1 1-4 0 2 2 0 1 1 4 0"
        }
        "new" => "M12 4v16M4 12h16",
        "right" => "m9 6 6 6-6 6",
        "back" => "m13 5-7 7 7 7M6 12h14",
        "external" => "M7 17 17 7M7 7h10v10",
        "send" => "M12 20V4m-7 7 7-7 7 7",
        "stop" => "M6 6h12v12H6z",
        "close" => "m6 6 12 12m0-12L6 18",
        "copy" => "M8 8h12v13H8z M4 16V4h11",
        "key" => "M13.5 10a5.5 5.5 0 1 1 2.8 3L13 16H9v4H4v-4z M17.5 7.5h.1",
        "code" => "m8 7-5 5 5 5m8-10 5 5-5 5m-2-13-4 16",
        "document" => "M5 3h10l4 4v14H5z M9 12h6m-6 4h4M14 3v5h5",
        "review" => "M18 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0m-2 5 5 6M8 10l2 2 4-4",
        "dot" => "M5 12h.1m6.9 0h.1m6.9 0h.1",
        _ => "M12 3a9 9 0 1 1-9 9c0-5 4-9 9-9z M13 14l7 7",
    };
    format!(
        r#"<svg class="lqc-icon" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></svg>"#
    )
}

fn mark() -> String {
    // The package icon follows the arc intersections and four-point glint
    // of the native mark. Unique ids let multiple Harness tabs coexist.
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NUMBER: AtomicUsize = AtomicUsize::new(1);
    let id = NUMBER.fetch_add(1, Ordering::Relaxed);
    include_str!("../../package/icon.svg")
        .replace("lqc-glint", &format!("lqc-glint-{id}"))
        .replacen("<svg ", r#"<svg class="lqc-logo" aria-hidden="true" "#, 1)
}
fn hero() -> String {
    let mut art = String::from(
        r#"<svg class="lqc-wave" aria-hidden="true" viewBox="0 0 300 50" fill="none" stroke="currentColor" stroke-width="1.15" stroke-linecap="round" stroke-dasharray=".1 3.2">"#,
    );
    for n in 0..8 {
        let d = n as f32 - 3.5;
        let _ = write!(
            art,
            r#"<path d="M1 25C36 {} 41 {} 76 25S126 {} 149 25S192 {} 224 25S269 {} 299 25"/>"#,
            28. + d * 3.,
            42. + d * 3.,
            9. + d * 4.,
            42. + d * 4.,
            11. + d * 3.
        );
    }
    art.push_str("</svg>");
    art.push_str(&mark());
    art
}
fn icon_btn(action: &str, glyph: &str, label: &str) -> String {
    format!(
        r#"<button type="button" class="lqc-icon-btn" data-act="{action}" aria-label="{label}" title="{label}">{}</button>"#,
        icon(glyph)
    )
}
fn external(url: &str, label: &str) -> String {
    format!(
        r#"<a class="lqc-ext" href="{url}" target="_blank" rel="noopener noreferrer" referrerpolicy="no-referrer">{label}{}</a>"#,
        icon("external")
    )
}
pub fn toggle() -> String {
    format!(
        r#"<button type="button" class="lqc-trigger" data-act="toggle" title="打开 Light QwenCloud" aria-label="打开 Light QwenCloud" aria-pressed="false">{}Qwen<small data-ui="attention" hidden>!</small></button>"#,
        mark()
    )
}
pub fn panel() -> String {
    let mut html = String::with_capacity(9500);
    let _ = write!(
        html,
        r#"<div class="lqc-head">
      <span class="lqc-brand">{}</span>
      <div class="lqc-wordmark"><strong>Light QwenCloud</strong><span class="lqc-status" role="status" data-ui="status">正在连接…</span></div>
      <div class="lqc-head-actions">{}{}{}{}</div>
    </div>
    <div class="lqc-alert" data-ui="error" role="alert" hidden><span data-ui="error_text"></span>{}</div>
    <div class="lqc-screen lqc-rebind" data-ui="other" hidden>
      <div class="lqc-notice-hero">{}</div><h2>切换到当前项目</h2>
      <p data-ui="other_hint">侧栏正在服务另一条主聊天。切换后只显示当前项目的记录。</p>
      <button type="button" class="lqc-primary" data-act="bind">跟随当前项目</button>
    </div>"#,
        mark(),
        icon_btn("new", "new", "新建对话"),
        icon_btn("find", "find", "搜索当前对话"),
        icon_btn("records", "history", "会话记录"),
        icon_btn("settings", "settings", "连接与设置"),
        icon_btn("dismiss", "close", "关闭通知"),
        icon("folder")
    );

    let _ = write!(
        html,
        r#"<div class="lqc-screen lqc-chat" data-ui="chat">
      <div class="lqc-project">
        <button type="button" data-act="bind" title="跟随当前项目">{}<span data-ui="project">跟随当前项目</span></button>
        <span data-ui="branch_badge" class="lqc-branch" hidden>分支</span>
        <span class="lqc-meter" data-ui="tokens">本机 0 tokens</span>
      </div>
      <div class="lqc-flow" data-ui="flow" role="region" aria-label="QwenCloud 对话" tabindex="0">
        <div class="lqc-welcome" data-ui="welcome">
          <div class="lqc-hero">{}</div><h2 data-ui="headline">连接 QwenCloud</h2>
          <p data-ui="intro">使用新加坡个人 Token Plan。</p>
          <button type="button" data-act="connect" class="lqc-primary lqc-connect">{}配置专属密钥</button>
          <div class="lqc-suggestions" data-ui="suggestions">
            <button type="button" data-act="structure">{}了解项目结构{}</button>
            <button type="button" data-act="review">{}审查当前改动{}</button>
            <button type="button" data-act="tests">{}补充单元测试{}</button>
          </div>
        </div>
        <div data-ui="messages"></div>
        <div data-ui="progress" hidden class="lqc-progress"><span></span><span data-ui="progress_text"></span></div>
      </div>
      <div class="lqc-pending" data-ui="pending" hidden></div>
      <button class="lqc-undo-link" data-act="undo" type="button" hidden>撤销最近一次文本替换</button>
      <div class="lqc-draft" data-ui="incoming" hidden>
        <strong>主聊天发来草稿</strong><div data-ui="incoming_text"></div>
        <div class="lqc-row"><button type="button" data-act="rejectdraft">忽略</button><button type="button" class="lqc-soft" data-act="acceptdraft">加入输入框</button></div>
      </div>
      <div class="lqc-compose">
        <div class="lqc-editor">
            <textarea data-ui="prompt" aria-label="给 QwenCloud 的任务" title="Enter 发送，Shift + Enter 换行" rows="3" placeholder="描述任务或粘贴代码…" spellcheck="false" maxlength="60000"></textarea>
            <div class="lqc-toolbar">
              <select data-ui="model" aria-label="模型" title="个人套餐模型"><option>auto</option></select>
              {}
              <select data-ui="mode" aria-label="项目权限" title="项目权限">
                <option value="Review">逐项确认</option>
                <option value="AutoRead">读自动 · 写确认</option>
                <option value="Yolo">YOLO</option>
                <option value="Read">只读分析</option>
                <option value="Chat">仅对话</option>
              </select>
              <button type="button" data-act="stop" class="lqc-stop" title="停止当前回合" aria-label="停止当前回合" hidden>{}</button>
              <button type="button" data-act="send" class="lqc-send" title="发送 · Enter" aria-label="发送任务" disabled>{}</button>
            </div>
        </div>
        <div class="lqc-foot">
          <label class="lqc-effort">推理强度<select data-ui="effort" aria-label="推理强度"></select></label>
          <button type="button" class="lqc-scope" data-act="context" title="调整下条消息携带的历史">上下文 · <span data-ui="scope_label">全部</span></button>
          <span class="lqc-shortcut">Shift + Enter 换行</span>
          <span data-ui="yolo_badge" class="lqc-risk" hidden>YOLO · 自动执行</span>
          {}
        </div>
      </div>
    </div>"#,
        icon("folder"),
        hero(),
        icon("key"),
        icon("folder"),
        icon("right"),
        icon("review"),
        icon("right"),
        icon("code"),
        icon("right"),
        icon_btn("favorite", "star", "收藏当前模型"),
        icon("stop"),
        icon("send"),
        external(PLAN, "官方 Credits")
    );

    let _ = write!(
        html,
        r#"<div class="lqc-screen lqc-inner" data-ui="settings" hidden>
      <div class="lqc-subhead">{}<h2>连接与设置</h2></div>
      <div class="lqc-scroll">
        <section class="lqc-block">
         <div class="lqc-row"><strong>Token Plan · 个人版</strong>{}</div>
         <p>新加坡 · ap-southeast-1</p>
         <div data-ui="source" class="lqc-code"></div>
         <label><span>专属 API Key</span>
           <input type="password" aria-label="Token Plan 专属密钥" data-ui="secret" autocomplete="off" autocapitalize="off" spellcheck="false" placeholder="sk-sp-… 或 sk-spd-…"/>
         </label>
         <p>仅本次运行有效。请勿在主聊天发送密钥。</p>
         <div class="lqc-row lqc-actions"><button type="button" data-act="forget">清除密钥</button><button type="button" data-act="save" class="lqc-primary">本次使用</button></div>
        </section>
        <section class="lqc-block">
         <strong>推理与权限</strong>
         <label class="lqc-row"><span>推理强度</span>
           <select aria-label="推理强度设置" data-ui="thinking"></select>
         </label>
         <p data-ui="thinking_hint"></p>
         <p data-ui="thinking_detail" class="lqc-code"></p>
         <p data-ui="policy"></p>
         <label class="lqc-check"><input type="checkbox" data-ui="share"/><span>允许当前主聊天读取会话正文</span></label>
         <p>主聊天可以提供草稿，只有你能在侧栏发送或批准操作。</p>
        </section>
        <section class="lqc-block">
         <div class="lqc-row"><strong>本机会话用量</strong>{}</div>
         <p data-ui="usage"></p>
         <p class="lqc-turn-report" data-ui="turn_report"></p>
         <p>本机记录的是模型报告的 token 数。实际 Credits 以官方控制台为准。</p>
        </section>
      </div>
    </div>
    <div class="lqc-screen lqc-inner" data-ui="context" hidden>
      <div class="lqc-subhead">{}<h2>发送上下文</h2></div>
      <div class="lqc-scroll">
        <section class="lqc-block">
          <label class="lqc-row"><strong>历史范围</strong>
            <select data-ui="scope" aria-label="历史范围">
              <option value="All">全部</option><option value="Recent12">近 12 轮</option>
              <option value="Recent8">近 8 轮</option>
              <option value="Recent4">近 4 轮</option><option value="Current">仅本条</option>
            </select>
          </label>
          <p>选择立即保存，仅影响本次对话。旧消息仍保存在本机。</p>
          <strong data-ui="context_count"></strong>
          <p data-ui="context_bytes"></p>
          <div class="lqc-context-list" data-ui="context_list"></div>
          <p>仅预览侧栏内可见的历史问答摘要。旧工具输出与推理内容不会带入下一轮。</p>
        </section>
      </div>
    </div>
    <div class="lqc-screen lqc-inner" data-ui="find" hidden>
      <div class="lqc-subhead">{}<h2>搜索当前对话</h2></div>
      <div class="lqc-search"><input type="search" data-ui="find_text" maxlength="128" autocomplete="off" aria-label="搜索消息和代码" placeholder="搜索侧栏内的消息与代码"/></div>
      <div data-ui="find_count" class="lqc-find-count"></div>
      <div class="lqc-scroll lqc-history" data-ui="find_results"></div>
    </div>
    <div class="lqc-screen lqc-inner" data-ui="branch" hidden>
      <div class="lqc-subhead">{}<h2>从这里开分支</h2></div>
      <div class="lqc-scroll">
        <section class="lqc-block">
          <div class="lqc-branch-sample" data-ui="branch_sample"></div>
          <strong data-ui="branch_note"></strong>
          <p>原对话保持不变。新分支单独统计用量，不继承工具结果、YOLO 或正文共享权限。</p>
          <button type="button" data-act="create_branch" class="lqc-primary">创建分支</button>
          <button type="button" data-ui="branch_cancel" data-act="back">取消</button>
        </section>
      </div>
    </div>
    <div class="lqc-screen lqc-inner" data-ui="undo_page" hidden>
      <div class="lqc-subhead">{}<h2>撤销最近一次文本替换</h2></div>
      <div class="lqc-scroll">
        <section class="lqc-block">
          <strong data-ui="undo_label"></strong>
          <pre data-ui="undo_preview" tabindex="0"></pre>
          <p>仅恢复这次内置替换。文件内容若有变化，将停止操作。不能撤销命令或新建文件。</p>
          <p data-ui="undo_note" class="lqc-risk"></p>
          <button type="button" data-act="confirm_undo" class="lqc-destructive">确认撤销</button>
          <button type="button" data-ui="undo_cancel" data-act="back">取消</button>
        </section>
      </div>
    </div>
    <div class="lqc-screen lqc-inner" data-ui="rename" hidden>
      <div class="lqc-subhead">{}<h2>修改会话名称</h2></div>
      <div class="lqc-scroll">
        <section class="lqc-block">
          <input type="text" data-ui="rename_text" maxlength="80" autocomplete="off" aria-label="会话名称"/>
          <button type="button" data-act="save_title" class="lqc-primary">保存名称</button>
        </section>
      </div>
    </div>
    <div class="lqc-screen lqc-inner" data-ui="yolo" hidden>
      <div class="lqc-subhead"><h2>开启 YOLO 模式？</h2></div>
      <div class="lqc-scroll">
        <section class="lqc-block">
          <strong>当前项目</strong><div data-ui="yolo_project" class="lqc-code"></div>
          <strong class="lqc-risk">自动读写文件和执行命令，跳过逐项确认。</strong>
          <p>命令使用你的系统权限，可访问项目外的文件和网络。工具结果会发送给模型。停止任务不会撤销已完成的操作。</p>
          <p>仅对当前对话生效。新建或切换对话、更换项目或重启助手后恢复逐项确认。</p>
          <button type="button" data-act="yolo_on" class="lqc-destructive">仅本次对话开启 YOLO</button>
          <button type="button" data-ui="yolo_cancel" data-act="back">取消</button>
        </section>
      </div>
    </div>
    <div class="lqc-screen lqc-inner" data-ui="records" hidden>
      <div class="lqc-subhead">{}<h2>项目会话记录</h2></div>
      <div class="lqc-search"><input type="search" autocomplete="off" data-ui="search" aria-label="搜索会话" placeholder="搜索标题或最近消息"/></div>
      <div class="lqc-scroll lqc-history" data-ui="list"></div>
    </div>"#,
        icon_btn("back", "back", "返回对话"),
        external(KEYS, "获取密钥"),
        external(PLAN, "查看 Credits"),
        icon_btn("back", "back", "返回对话"),
        icon_btn("back", "back", "返回对话"),
        icon_btn("back", "back", "返回对话"),
        icon_btn("back", "back", "返回对话"),
        icon_btn("back", "back", "返回对话"),
        icon_btn("back", "back", "返回对话")
    );
    html
}

pub fn esc(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '"' => result.push_str("&quot;"),
            '\'' => result.push_str("&#39;"),
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => {
                let _ = write!(result, "[U+{:04X}]", ch as u32);
            }
            ch => result.push(ch),
        }
    }
    result
}

pub fn options(models: &[String], favorites: &[String]) -> String {
    let mut out = String::new();
    let mut sorted = models.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|m| {
        if *m == "auto" {
            0
        } else if favorites.contains(*m) {
            1
        } else {
            2
        }
    });
    for model in sorted {
        let label = if favorites.contains(model) {
            "★ "
        } else {
            ""
        };
        let m = esc(model);
        let _ = write!(out, r#"<option value="{m}">{label}{m}</option>"#);
    }
    out
}

pub fn thinking_options(items: &[ThinkingOption]) -> String {
    let mut out = String::new();
    for item in items {
        let _ = write!(
            out,
            r#"<option value="{}" title="{}">{}</option>"#,
            esc(&item.value),
            esc(&item.description),
            esc(&item.label)
        );
    }
    out
}

pub fn diff_preview(a: &Approval) -> String {
    if !matches!(
        a.tool.as_str(),
        "replace_text" | "multi_replace_text" | "undo_edit"
    ) {
        return esc(&a.preview);
    }
    let mut html = String::new();
    for line in a.preview.split_inclusive('\n') {
        let kind = if line.starts_with("- ") {
            "removed"
        } else if line.starts_with("+ ") {
            "added"
        } else {
            "meta"
        };
        let _ = write!(
            html,
            r#"<span class="lqc-diff-{kind}">{}</span>"#,
            esc(line)
        );
    }
    html
}

pub fn approval(a: &Approval) -> String {
    let variant = if a.can_run {
        "command"
    } else if a.question {
        "question"
    } else {
        "review"
    };
    let field = if a.question {
        r#"<textarea rows="2" aria-label="回答问题" data-ui="answer" maxlength="8192" placeholder="输入你的回答…"></textarea>"#
    } else {
        ""
    };
    let yes = if a.question {
        "提交回答"
    } else {
        "允许一次"
    };
    let no = if a.question { "跳过" } else { "拒绝" };
    format!(
        r#"<div class="lqc-approval" data-type="{variant}" data-approval="{}"><strong>{}</strong><pre tabindex="0">{}</pre>{field}<div class="lqc-row lqc-actions"><button type="button" data-act="deny">{no}</button><button type="button" class="lqc-primary" data-act="allow">{yes}</button></div></div>"#,
        esc(&a.id),
        esc(&a.label),
        diff_preview(a)
    )
}

fn emphasis(s: &str) -> String {
    let mut out = String::new();
    let mut inline = false;
    for (i, part) in s.split('\u{60}').enumerate() {
        if i > 0 {
            out.push_str(if inline { "</code>" } else { "<code>" });
            inline = !inline;
        }
        if inline {
            out.push_str(&esc(part));
            continue;
        }
        let mut strong = false;
        for (j, section) in part.split("**").enumerate() {
            if j > 0 {
                out.push_str(if strong { "</strong>" } else { "<strong>" });
                strong = !strong;
            }
            out.push_str(&esc(section));
        }
        if strong {
            out.push_str("</strong>")
        }
    }
    if inline {
        out.push_str("</code>")
    }
    out
}
fn fence(out: &mut String, language: &str, body: &str) {
    use crate::code_color::{Ink, spans};
    let lang = language.split_whitespace().next().unwrap_or("代码");
    let _ = write!(
        out,
        r#"<div class="lqc-fence"><div class="lqc-row"><span>{} · {} 行</span><span class="lqc-message-actions"><button type="button" data-act="wrap" aria-pressed="false" title="切换代码折行">折行</button>{}</span></div><pre tabindex="0"><code>"#,
        esc(lang),
        body.lines().count(),
        icon_btn("copycode", "copy", "复制代码")
    );
    for (ink, part) in spans(lang, body) {
        let class = match ink {
            Ink::Plain => {
                out.push_str(&esc(part));
                continue;
            }
            Ink::Word => "word",
            Ink::Literal => "string",
            Ink::Number => "number",
            Ink::Comment => "comment",
            Ink::Function => "fn",
            Ink::Type => "type",
        };
        let _ = write!(out, r#"<span class="lqc-ink-{class}">{}</span>"#, esc(part));
    }
    out.push_str("</code></pre></div>");
}

/// Query is already lowercase. Map expanded Unicode characters back to
/// the original string before escaping the three parts independently.
pub fn search_excerpt(text: &str, query: &str) -> Option<String> {
    let take = |s: &str| esc(&s.chars().take(88).collect::<String>());
    if query.is_empty() {
        return Some(take(text));
    }
    let at = text.to_lowercase().find(query)?;
    let mut offset = 0;
    let mut start = 0;
    for (idx, ch) in text.char_indices() {
        if offset <= at {
            start = idx;
        }
        offset += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        if offset >= at + query.len() {
            let end = idx + ch.len_utf8();
            let cut = text[..start]
                .char_indices()
                .rev()
                .nth(11)
                .map_or(0, |(i, _)| i);
            return Some(format!(
                "{}{}<mark>{}</mark>{}",
                if cut > 0 { "…" } else { "" },
                esc(&text[cut..start]),
                esc(&text[start..end]),
                take(&text[end..])
            ));
        }
    }
    None
}

fn markdown(s: &str) -> String {
    let mut out = String::new();
    let mut source = String::new();
    let mut block = None;
    for line in s.split_inclusive('\n') {
        let text = line.trim_end_matches(['\n', '\r']);
        let lead = text.trim_start();
        if let Some((mark, language)) = block {
            if lead.trim_end() == mark {
                fence(&mut out, language, &source);
                source.clear();
                block = None;
            } else {
                source.push_str(line);
            }
            continue;
        }
        if let Some(mark) = ["```", "~~~"].into_iter().find(|m| lead.starts_with(m)) {
            block = Some((mark, lead[3..].trim()));
            continue;
        }
        let trimmed = text.trim_start_matches('#');
        if trimmed.len() < text.len() && trimmed.starts_with(' ') {
            let _ = write!(out, "<h3>{}</h3>", emphasis(trimmed.trim()));
        } else if let Some(rest) = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")) {
            let _ = write!(out, r#"<div class="lqc-bullet">{}</div>"#, emphasis(rest));
        } else {
            out.push_str(&emphasis(text));
            if line.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    if let Some((_, language)) = block {
        fence(&mut out, language, &source);
    }
    out
}
pub fn message(m: &Message, index: usize) -> String {
    let actions = |user: bool| {
        format!(
            r#"<span class="lqc-message-actions">{}{}{}</span>"#,
            icon_btn(
                "branch",
                "branch",
                if user {
                    "在新分支编辑问题"
                } else {
                    "从这条回复开分支"
                }
            ),
            icon_btn("quote", "quote", "引用到输入框"),
            icon_btn("copy", "copy", if user { "复制问题" } else { "复制回复" })
        )
    };
    match m.role.as_str() {
        "user" => format!(
            r#"<article class="lqc-question" data-index="{index}"><div class="lqc-user">{}</div>{}</article>"#,
            esc(&m.text),
            actions(true)
        ),
        "assistant" => {
            let reasoning = if m.reasoning.trim().is_empty() {
                String::new()
            } else {
                format!(
                    r#"<details class="lqc-action"><summary>思考过程 · {} 字</summary><pre>{}</pre></details>"#,
                    m.reasoning.chars().count(),
                    esc(&m.reasoning)
                )
            };
            format!(
                r#"<article class="lqc-reply" data-index="{index}"><div class="lqc-row"><strong>QwenCloud</strong>{}</div>{reasoning}<div class="lqc-answer">{}</div></article>"#,
                actions(false),
                markdown(&m.text)
            )
        }
        "tool" if !m.detail.is_empty() => format!(
            r#"<details class="lqc-action"><summary>{}</summary><pre>{}</pre></details>"#,
            esc(&m.text),
            esc(&m.detail)
        ),
        "tool" => format!(r#"<div class="lqc-action">{}</div>"#, esc(&m.text)),
        _ => format!(r#"<div class="lqc-note">{}</div>"#, esc(&m.text)),
    }
}

pub fn record(item: &Summary, date: &str, current: bool) -> String {
    let title = esc(&item.title);
    let prefix = if item.pinned { "置顶 · " } else { "" };
    let suffix = if current { "当前" } else { "恢复" };
    let id = esc(&item.id);
    let pin = if item.pinned {
        "取消置顶"
    } else {
        "置顶"
    };
    format!(
        r#"<div class="lqc-record-group"><button type="button" class="lqc-record" data-act="resume" data-id="{id}" {}><span class="lqc-row"><strong>{prefix}{title}</strong><em>{suffix}</em></span><span class="lqc-snippet">{}</span><small>{} · {} · {} 条</small></button><div class="lqc-record-tools"><button type="button" data-act="pin" data-id="{id}">{pin}</button><button type="button" data-act="rename" data-id="{id}">改名</button></div></div>"#,
        if current { "disabled" } else { "" },
        esc(&item.snippet),
        esc(date),
        esc(&item.model),
        item.messages
    )
}
pub fn grouped(value: u64) -> String {
    let mut out = String::new();
    let s = value.to_string();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',')
        }
        out.push(c)
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_highlights_original_text_without_rendering_tags() {
        assert_eq!(
            search_excerpt("İ中<A>!", "<a>").unwrap(),
            "İ中<mark>&lt;A&gt;</mark>!"
        );
        assert_eq!(search_excerpt("aİb", "i").unwrap(), "a<mark>İ</mark>b");
        assert_eq!(search_excerpt("能量", "").unwrap(), "能量");
        assert!(search_excerpt("能量", "x").is_none());
    }
    #[test]
    fn escaping() {
        let html = markdown(
            "**重要** <img src=x onerror=alert(1)>\n\u{60}\u{60}\u{60}html\n</pre><script>bad()</script>\n\u{60}\u{60}\u{60}",
        );
        assert!(html.contains("<strong>重要</strong>"));
        assert!(!html.contains("<script>") && !html.contains("<img"));
        assert_eq!(esc("\"'\u{202E}"), "&quot;&#39;[U+202E]");
        assert!(
            !approval(&Approval {
                preview: "</pre><img>".into(),
                question: true,
                ..Default::default()
            })
            .contains("<img>")
        );
        assert!(!options(&["<a>".into()], &[]).contains("<a>"));
        let opts = thinking_options(&[ThinkingOption {
            value: "XHigh".into(),
            label: "超高".into(),
            description: "<description>".into(),
        }]);
        assert!(
            opts.contains("超高") && opts.contains("XHigh") && opts.contains("&lt;description&gt;")
        );
        assert!(
            !message(
                &Message {
                    role: "user".into(),
                    text: "<svg>".into(),
                    ..Default::default()
                },
                0
            )
            .contains("<svg>")
        );
        assert!(
            !record(
                &Summary {
                    title: "<img>".into(),
                    ..Default::default()
                },
                "today",
                false
            )
            .contains("<img>")
        );
    }
    #[test]
    fn local_diffs_escape_both_sides_and_separate_tones() {
        let diff = diff_preview(&Approval {
            tool: "undo_edit".into(),
            preview: "line 2\n- <old>\n+ <new>".into(),
            ..Default::default()
        });
        assert!(
            diff.contains("lqc-diff-removed")
                && diff.contains("lqc-diff-added")
                && diff.contains("&lt;new&gt;")
                && !diff.contains("<old>")
        );
    }
    #[test]
    fn every_text_replacement_is_coloured() {
        for (tool, toned) in [
            ("replace_text", true),
            ("multi_replace_text", true),
            ("undo_edit", true),
            ("run_command", false),
        ] {
            let html = diff_preview(&Approval {
                tool: tool.into(),
                preview: "a.rs\n- <old>\n+ new\n\na.rs\n- x\n+ y".into(),
                ..Default::default()
            });
            assert_eq!(
                html.matches("lqc-diff-removed").count(),
                if toned { 2 } else { 0 }
            );
            assert!(html.contains("&lt;old&gt;") && !html.contains("<old>"));
        }
    }
    #[test]
    fn highlighted_fences_keep_markup_escaped_while_streaming() {
        let body = markdown("~~~python\nprint('<tag>') # comment\n~~~\nnext");
        assert!(body.contains("lqc-ink-string") && body.contains("lqc-ink-comment"));
        assert!(!body.contains("<tag>") && body.contains("&lt;tag&gt;"));
        let partial = markdown("~~~rust\nfn main() {");
        assert!(partial.contains("lqc-ink-word") && partial.ends_with("</code></pre></div>"));
    }
    #[test]
    fn controls_present() {
        let p = panel();
        for attr in [
            "prompt",
            "secret",
            "thinking",
            "effort",
            "share",
            "model",
            "mode",
            "pending",
            "yolo",
            "yolo_badge",
        ] {
            assert!(p.contains(&format!("data-ui=\"{attr}\"")))
        }
        assert!(p.contains(PLAN) && p.contains(KEYS) && p.contains("type=\"password\""));
        assert!(toggle().contains("data-act=\"toggle\""));
        assert_eq!(grouped(1250000), "1,250,000");
    }
}
