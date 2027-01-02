# 在 Antigravity 中使用 Light QwenCloud

Light QwenCloud 提供原生 Rust **Antigravity 插件 + MCP App**，由单一静态编译的 `light-qwen-mcp`（stdio JSON-RPC 2.0）与内嵌离线单文件前端（`antigravity/app/dist/app.html`）组成。无需安装 Node.js、Electron 或 DeepSeek Harness 即可在 Antigravity 侧栏（`aux_pane`）和全屏页面（`global`）中直接使用。

## 安装方式

### 1. 从预构建目录或发行包安装

打包产物包括：

- 可安装目录：`dist/light-qwen-cloud-antigravity/`
- Windows 发行 ZIP：`dist/antigravity-light-qwen-cloud-v0.5.0-Windows-x64.zip`
- macOS 发行 ZIP：`dist/antigravity-light-qwen-cloud-v0.5.0-macOS-universal.zip`

ZIP 解压后的目录名为 `light-qwen-cloud`，可通过 Antigravity CLI 或插件目录安装。从源码构建时，把路径换成上面的可安装目录：

```sh
# 方式 A：使用本地 CLI 安装/校验
agy plugin validate /path/to/light-qwen-cloud --strict --json
agy plugin install /path/to/light-qwen-cloud

# 方式 B：手动复制到 Antigravity 插件目录（macOS）
cp -R /path/to/light-qwen-cloud ~/.gemini/config/plugins/light-qwen-cloud
chmod +x ~/.gemini/config/plugins/light-qwen-cloud/bin/light-qwen-mcp \
         ~/.gemini/config/plugins/light-qwen-cloud/antigravity/launch.sh
```

Windows 在 PowerShell 中安装，路径换成实际的解压位置：

```powershell
agy plugin install "D:\Apps\light-qwen-cloud"
```

Windows 包里的 `mcp_config.json` 以插件目录为工作目录启动 `bin\light-qwen-mcp.exe`，不需要 `launch.sh` 和 `chmod`。

> 插件使用独立的本地数据目录（`${PLUGIN_DATA}`，未指定时回退到 `antigravity` 子目录）和隔离的系统钥匙串账户（`Antigravity Token Plan`），与独立桌面版及 DeepSeek Harness 侧栏互不覆盖。

### 2. 从源码构建与打包

```sh
# 修改前端 UI 后重新构建并校验离线单文件（已提交 dist/app.html，仅改 Rust 时无需 Node）
cd antigravity/app && npm ci && npm run build && npm run verify && cd ../..

# 在真实浏览器中测试面板（离线，使用临时数据目录；需要 Node.js 22 以上和本机已安装的 Chrome 或 Edge，找不到浏览器时跳过）
cargo build --locked --bin light-qwen-mcp
cd antigravity/app && npm run test:app && cd ../..

# 为当前系统打包，并按包内配置启动服务做离线协议自检
# macOS 生成通用二进制，需先安装两个目标：
# rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --antigravity
```

### 3. 手动挂载 MCP 服务器（不走插件）

如果只想把 `light-qwen-mcp` 挂到任意支持 MCP / SEP-1865 的宿主中，可直接配置 stdio 命令：

```json
{
  "mcpServers": {
    "qwen": {
      "command": "/abs/path/to/light-qwen-mcp",
      "args": ["--data-dir=/abs/path/to/data"]
    }
  }
}
```

也支持环境变量 `LIGHT_QWEN_DATA_DIR` 或 `PLUGIN_DATA` 指定数据目录。数据目录必须是绝对路径；相对路径和宿主未展开的占位符（如 `${PLUGIN_DATA}`）会被忽略，并依次尝试下一个来源。另有 `LIGHT_QWEN_APP_HTML`（仅开发调试用）覆盖内嵌 UI HTML。

## 暴露的工具

### 宿主模型工具（6 个，严禁自动花费额度）

| 工具 | 作用 | 权限边界 |
| --- | --- | --- |
| `qwen_open` | 打开侧栏（`aux_pane`，隐藏底部悬浮输入框）或全屏页（`global`）。支持可选 `workspace`、`model`、`draft`、`tab`（`chat`/`files`/`git`/`history`/`usage`/`settings`）。 | 仅打开面板与预填草稿，绝不自动发送。 |
| `qwen_draft` | 向 Light QwenCloud 草稿框填入任务文本，可选 `files`（最多 8 段 `{path, startLine, endLine}` 安全引用）。 | 拒绝包含疑似 API Key 的内容，需本人在面板确认发送。 |
| `qwen_status` | 只读查询当前项目、模型、推理强度、权限模式、忙闲、用量（含缓存命中）、Git 分支/脏标记、共享状态、待审批项与撤销栈深度。 | 只读，不返回密钥或未共享对话正文。 |
| `qwen_models` | 列出 17 个新加坡区个人 Token Plan 模型、收藏状态、按模型记住的推理档位与可选强度。 | 只读。 |
| `qwen_read` | 读取最近可见的 10 条用户/助手消息。 | **默认拒绝**，仅在用户手动勾选 `共享正文给 Antigravity` 后可读。 |
| `qwen_interrupt` | 安全停止当前进行中的 Qwen 回合。 | 仅中止后续请求，不回滚已完成的文件改动。 |

### 应用内专用通道（1 个，`_meta.ui.visibility = ["app"]`）

- `qwen_panel_rpc`：供 MCP App 网页视图使用，桥接全部 `Panel` 动作，以及：
  - `pick_folder`：打开系统的文件夹窗口（macOS、Windows）。窗口打开期间其他请求照常处理，面板分步询问结果。Linux 使用内置目录浏览器，其中可以直接输入路径，Windows 上还可以切换磁盘。
  - `reconnect`：仅在数据目录此前被其他窗口占用时重新连接。面板正常时不会重建，进行中的回合不受影响。

这个工具由服务端校验来源，不依赖宿主遵守 `visibility`。每个数据目录有一个随机令牌（`panel-token` 文件），只写入 `resources/read` 返回的页面（`<html data-panel-token="…">`），面板每次调用都以 `panelToken` 参数带回。缺少或不符的调用在执行任何动作之前就会被拒绝，并提示重新打开面板。令牌不会出现在工具结果或错误信息中。`action: "tool"` 仍被拦截，防止面板反向调用宿主工具。

### 协议

标准输入输出上每行一条 JSON-RPC 消息，单行上限 2 MiB。无法解析或不是 UTF-8 的行会得到错误回复，服务不会退出。仅在协商版本为 `2025-03-26` 时接受批量请求，其他版本的协议没有批量请求。

## 侧栏与全屏界面能力

- **对话**：完整流式回复、可折叠 `思考过程`（`reasoning_content`）、代码块语法高亮/复制/一键附加到 Antigravity 上下文、消息引用/分支/复制、发送回复或新建 Antigravity 会话、失败通知一键 **重试上条**（不重复提问，也不改动输入框中的草稿）、拒绝操作时可附原因并告知模型、中文输入法 `compositionstart/end` 防抖、面板内搜索（`⌘F` / `Ctrl+F`）及快捷提示模板。
- **文件**：按名称或 glob 查找项目文件、安全行范围预览、一键 **在 Antigravity 打开**（调用 `com.google.antigravity/toggle-aux-pane`，失败自动回退内置预览）与安全插入草稿。
- **Git**：分支与暂存/未暂存/未跟踪汇总，按文件查看 Diff（支持切换已暂存）。Git 出错时显示原因，而不是空白差异。
- **历史**：搜索、置顶、改名、删除、导出 Markdown、预览并导入本机 Qwen Code 会话副本。
- **用量**：展示输入 / **缓存命中** / 输出 / 请求次数与上轮统计，支持手动记录 Individual Pro Credits 快照、每轮请求上限、单次输出上限和会话暂停阈值。
- **设置**：密钥录入与隔离钥匙串持久化（默认仅内存）、项目规则文件开关（`AGENTS.md` > `GEMINI.md` > `CLAUDE.md` > `.qwen/rules.md`）、自定义指令（≤ 8 KiB）、命令超时（30–600 秒）、**繁忙时自动重试**（仅在服务拒绝开始处理时重发，最多 3 次；回复中断后不会重发）、模型筛选与最近项目快速切换。

## 安全模型

1. **固定套餐端点**：仍硬编码新加坡个人 Token Plan 端点 `https://token-plan.maas.qwencloudapi.com/compatible-mode/v1`，无按量付费回退。
2. **人工在环**：宿主工具绝不能自动发送回合、开启 `YOLO`、批准写入/命令或读取原始 API Key。面板专用工具另有令牌校验，模型直接调用会被拒绝。这项校验的边界是页面本身：如果宿主允许模型读取 `ui://` 资源正文或数据目录中的 `panel-token` 文件，令牌就不再保密，因此不要给予这类权限。
3. **离线自包含 UI**：`app.html` 由 esbuild 打包为单文件，无外部 script/stylesheet，不使用 `localStorage`/`sessionStorage`/`indexedDB`；草稿保存在本机 Rust 引擎的内存中并自动拒绝包含密钥的文本，新对话中未发送的文字会留给同一项目的下一个新对话，服务退出后不保留。宿主不允许写入剪贴板时，面板会显示待复制的文本，不会误报已复制。
4. **隔离存储与权限**：`YOLO` 严格绑定单次对话并在新建/恢复/分支/导入/切项目/重启后归零；`ask_user` 即使在 YOLO 下仍会暂停。文件工具拒绝 `..`、符号链接和敏感路径，所有输出统一经过密钥脱敏。
