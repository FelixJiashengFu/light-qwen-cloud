# 实现与验证

## 接入与记账

应用固定使用 [QwenCloud 新加坡个人 Token Plan](https://docs.qwencloud.com/token-plan/personal/token-plan-personal-overview)。个人版文本模型清单核对于 2027-01-01。套餐购买、续费、查账与密钥管理在官方控制台进行。

| 项目 | 处理方式 |
| --- | --- |
| 传输 | HTTPS，POST `https://token-plan.maas.qwencloudapi.com/compatible-mode/v1/chat/completions` |
| 认证 | 专属密钥仅用于请求头。拒绝普通按量密钥，不跟随重定向 |
| 输出 | 解析 SSE 增量，按 index 合并工具参数，收到完整结束标记后才提出操作 |
| 模型 | 8 个 Qwen 选项（含 Auto）、3 个 GLM、6 个 DeepSeek。Auto 省略 tool_choice、thinking_budget、reasoning_effort 和思考开关 |
| 推理 | [模型能力表](../src/thinking.rs) 同时驱动桌面、侧栏及请求编码。GLM-5.3/5.4 不发送关闭思考。Qwen3.7 使用预算，其余自选模型用有效的 reasoning_effort，二者互斥。[对照表](user-guide.md#effort) |
| 用量 | 读取 `prompt_tokens`、`completion_tokens` 以及可选 `prompt_tokens_details.cached_tokens`。计量缺失时标记未知，启用阈值后暂停下一次请求 |
| 输出上限 | `max_tokens` 按模型换算。Qwen4 Max、GLM-5.2/5.3 和 DeepSeek 的上限包含思考 tokens，因此按推理强度预留空间。以 `length` 结束的回复续写一次，其中未完成的工具调用不会执行 |
| 错误 | 按错误码和说明区分密钥、模型权限、额度、限流、上下文过长和超时，并附请求编号 |
| 重试 | 只重发服务端拒绝开始的请求（429 限流、503、连接未建立），最多 3 次，遵守 `Retry-After`。流式回复开始后不重发 |

- [密钥类型](https://docs.qwencloud.com/api-reference/preparation/api-key)、[服务地址](https://docs.qwencloud.com/developer-guides/getting-started/regions)、[个人套餐使用范围](https://docs.qwencloud.com/token-plan/token-plan-permissions-and-usage)
- [Chat Completions](https://docs.qwencloud.com/api-reference/chat/openai-chat)、[思考模式与工具调用](https://docs.qwencloud.com/developer-guides/text-generation/thinking)、[错误参考](https://docs.qwencloud.com/token-plan/token-plan-faq)
- [Credits 和重置时间](https://docs.qwencloud.com/token-plan/token-plan-usage-quota)。本地记录为手动快照，不能作为实时账单。

## 模块与数据流

- [桌面入口](../src/main.rs) 使用 [eframe](https://docs.rs/eframe/0.38.0/eframe/trait.App.html) 和 egui。两端使用系统字体。macOS 读取系统字体集合，按 PostScript 名称选取简体字形和字重，找不到固定路径的苹方时回退到冬青黑体等字体。Markdown 排版、首屏图形和审批卡均在本机绘制。
- [Controller](../src/controller.rs) 维护当前工作区、会话、用量和审批。[Agent](../src/agent.rs) 只运行本人提交的一轮任务。工具结果与推理仅用于本轮必要的上下文。重开会话从可见问答正文接续，必要时重新读取文件。
- [传输](../src/cloud.rs) 使用 [reqwest](https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html)。正式构建锁定专属域名，回环地址只存在于单元测试构建中并要求使用固定合成凭证。
- [项目工具](../src/actions.rs) 提供 10 个工具：`list_directory`、`find_files`、`read_file`、`search_text`（支持正则、大小写、glob 与 0–3 行上下文）、`git_inspect`、`create_file`（支持创建嵌套目录并校验全路径无符号链接）、`replace_text`、`multi_replace_text`（1–20 处原子顺序预览替换）、`run_command` 与 `ask_user`。在只读和逐项确认模式依次等待审批；`AutoRead`（读自动 · 写确认）自动执行只读工具，其余仍需确认；`YOLO` 仅授权当前对话且提问始终暂停。命令以当前用户权限运行，超时可配 30–600 秒（默认 120 秒），大输出采用头（12 KiB）+ 尾（24 KiB）保留并标注省略字节数。Windows 命令经由 PowerShell 执行，输入输出固定为 UTF-8，`npm` 等同时带有 `.ps1` 的命令改用 `.cmd`，不受执行策略影响。
- [文本编码](../src/encoding.rs) 识别 UTF-8、UTF-16 和 GB18030。只有能逐字节还原的文件才允许修改，写回时保持原编码和 BOM。
- [项目规则](../src/instructions.rs) 自动按优先级读取 `AGENTS.md` > `GEMINI.md` > `CLAUDE.md` > `.qwen/rules.md`（限 16 KiB、拒符号链接/密钥）并支持自定义指令（≤ 8 KiB）。
- [Antigravity MCP App](../src/mcp.rs) 通过独立二进制 `light-qwen-mcp`（stdio JSON-RPC 2.0）暴露 6 个宿主工具和 1 个 app-only `qwen_panel_rpc`，内嵌 esbuild 打包的单文件离线 UI（`antigravity/app/dist/app.html`），并隔离存储于 `antigravity` 数据目录及 `Antigravity Token Plan` 钥匙串账户。详情见 [docs/antigravity.md](antigravity.md)。
- [密钥管理](../src/access.rs) 默认仅使用内存，Mac 桌面可选 [系统钥匙串](https://developer.apple.com/documentation/security/keychain-services)，使用独立的通用密码项目，插件与离线启动检查不访问它。Windows 可选 [DPAPI 用户加密](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)。应用快照、记录和导出不含密钥设置。正文会尝试遮盖常见密钥样式，无法识别全部敏感信息。
- [记录](../src/storage.rs) 使用本地 UUID 文件与原子更新。运行中的回合会定期存盘，意外退出后保留已完成的步骤。设置中无法识别的单项会被跳过，其余保留，原文件另存备份。存盘移除工具正文，导出排除工具与通知。会话按规范化项目路径筛选，记录以明文保存。
- [Qwen Code 导入器](../src/import.rs) 处理 [0.32.0](https://github.com/QwenLM/qwen-code/releases/tag/v0.32.0) 和 [1.0.0-preview.2](https://github.com/QwenLM/qwen-code/releases/tag/v1.0.0-preview.2) 两种日志布局。选择时重新核对工作目录和文件内容。工具、思考和已离开的分支不导入。原 CLI 会话保持独立。
- [插件](../harness/package/README.md) 的宿主和界面逻辑编译为 Rust/Wasm。[wasm-bindgen](https://wasm-bindgen.github.io/wasm-bindgen/reference/cli.html) 生成加载绑定。原生助手通过标准输入输出接收[受限本机消息](harness-rpc.md)，不另开端口。与桌面版共用 Rust 源码，两个本地数据目录相互独立。

## 从源码构建

使用 Rust 1.101.0。Windows 原生构建需要 MSVC C++ 构建工具和 Windows SDK。Mac 需要 Xcode Command Line Tools。正式包开启 [trim-paths](https://doc.rust-lang.org/cargo/reference/profiles.html#trim-paths)。源码不包含生成的插件绑定、二进制和构建目录。

```powershell
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release --bins
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --desktop
```

Windows 桌面打包器启动 EXE 检查窗口，并回读 ZIP 与源文件逐一比对。Mac 执行上方最后一条命令前先安装两个原生目标，打包器会自动构建它们。一次构建 Mac 桌面通用包与插件时使用下列命令。

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --macos
```

[构建 Harness 插件](../harness/pack/README.md) · [通用应用打包器](../harness/pack/src/macos.rs)

<a id="v050"></a>
## v0.5.0 Windows 可靠性与长任务

- **命令**　PowerShell 启动方式重写，修正中文乱码、`npm`/`npx` 被执行策略拦截、语法错误无提示的问题。停止任务会结束整个进程树。
- **Git**　查看状态时不运行仓库配置中的外部程序（`fsmonitor`、`hooksPath`、过滤器、差异工具），也不获取可选锁。
- **长任务**　取消 15 分钟的总时长限制，改为检测连接是否停滞。回合运行中定期存盘。输出被截断时续写一次。
- **文件**　支持 GBK 和 UTF-16 文件并保持编码。替换失败时说明原因。撤销覆盖新建文件。
- **设置**　单项损坏不再重置全部设置。Windows 上文件被占用时重试写入。
- **发布**　Windows 程序静态链接 C 运行库。GitHub Actions 在 Windows 和 macOS 上运行检查并构建全部安装包。

- **桌面**　新增提示词模板、按文件名快速引用、每个对话单独保存的草稿。连续出现的审批各需一次新的决定，长命令须滚动到末尾才能允许。
- **侧栏与 Antigravity**　Harness 侧栏补齐重试、删除、导出、导入、文件引用、Git 差异和模板。Antigravity 页面断开后可以重新连接。

### 验证范围

2027-01-01 在 Windows 11 x64 上完成。

- 四个 Cargo 项目的单元测试、Clippy 和格式检查。网络部分使用本机模拟服务，覆盖流式分片、截断、断线、限流和错误码。
- Antigravity 页面在真实浏览器中连接真实的 `light-qwen-mcp`，走通发送、审批、设置和重连。
- 三个 Windows 安装包从源码构建。打包器启动桌面窗口，离线运行两个插件程序，并回读 ZIP 与源文件比对。`agy plugin validate --strict` 通过。

没有使用真实密钥发起付费请求，也没有在 Antigravity、DeepSeek Harness 的正式会话或真实 Mac 上手动操作。

## v0.4.0 引擎强化与 Antigravity 原生适配

- 新增 `Mode::AutoRead`（读自动 · 写确认）、`HistoryScope::Recent8`、`est_tokens` 估算、`Usage.cached` 缓存命中统计、可折叠 `Event::Reasoning`（`reasoning_content`，落盘与分支时清空）、多步 LIFO 撤销栈（最多 16 步）、失败通知一键重试、模板管理与编辑器草稿安全回写。
- 词法高亮 [code_color.rs](../src/code_color.rs) 扩展支持 `diff`/`patch`、`css`/`scss`、`zig`、`typst`、`dockerfile`、`makefile`、`nix`、`md`、`sql`、`lua`、`html`/`xml`/`svg` 与 `tex`/`latex`。
- `harness/pack` 新增 `--antigravity`：在 macOS 上构建通用 `light-qwen-mcp` 并 ad-hoc 签名，执行离线 MCP 握手/权限/草稿/模式/撤销/过期窗口烟雾测试，回读校验 ZIP 与可执行权限。
- 本机验证边界：未在真实 QwenCloud 账户上发起付费 API 调用；未使用原生 Windows 实机验证 PowerShell；未在本机安装 `wasm-bindgen-cli 0.2.130`，因此 DSH 侧栏仅运行 `harness/host`、`harness/client` 的单元测试与 `wasm32-unknown-unknown` Clippy 检查。

## v0.3.0 桌面与 Harness

### 实现

- [会话范围与分支](../src/context.rs)按用户问题划分轮次，选择历史范围时保留该轮的所有可见回答。新提交的问题单独追加。开分支只复制选择点之前的问答正文，选择回复时包含该回复。新记录不继承工具详情、权限、共享和用量。读取旧版记录时默认使用全部历史。
- [文件引用](../src/actions/excerpt.rs)在独立桌面端复用项目路径和文本检查，添加草稿前再次核对磁盘内容。文件引用不会自动发送。内置替换会记录最近一次修改的前后内容，用于主动确认的撤销。这部分只存在于进程内，不能通过模型工具调用。恢复前再次核对文件内容和当前权限。这里只能处理单个文本替换，不能回滚命令、新建文件或一系列操作。
- [消息列表](../src/desktop/transcript.rs)采用分页布局，桌面搜索可跨页定位。常见语言的轻量[词法高亮](../src/code_color.rs)由桌面和侧栏共用，未知语言和过大的代码段按纯文本显示。Markdown、语言标签和查找结果不作为可执行内容。
- [侧栏协议](harness-rpc.md)使用带实例标识的状态版本。无变化时不传输整段会话，变更后仍返回完整快照。旧版本的分支或发送操作会被拒绝。焦点切换触发嵌套表单事件时，已修复重复进入监听器造成的界面异常。
- [本地对照测试](performance.md)记录长会话首帧、切换工作区与空闲轮询的输入、测量边界和复现方法。

### 发布验证

| 检查 | 结果 |
| --- | --- |
| macOS 开发构建 | 应用核心 50 项、桌面 12 项、Wasm 客户端本地测试 11 项、宿主 6 项、打包器 3 项均通过，含可选检查和手动计时用例。格式与 Clippy 检查通过，含两个 Wasm 目标 |
| macOS Release | 在 Apple Silicon Mac 上，arm64 与 Rosetta 下的 x86_64 分别通过 62 项核心及桌面检查。只读挂载 DMG 校验应用签名、最低系统要求与资源，两个架构均启动成功。未在独立 Intel 硬件上验证 |
| macOS 与 Windows 插件 | 三个架构的成品助手各通过 144 次本地协议检查，覆盖 17 个模型选项、推理档位、历史范围、收藏、YOLO 授权复位与旧窗口操作。Windows 通过 Wine 运行 |
| Harness Web | 使用 0.4.0-rc.1 隔离配置和发布包，在本机 Chromium 内核浏览器检查输入提示、模型切换、收藏、历史管理、搜索、上下文、折行、分支、草稿保留和明暗主题。无页面异常和模型请求。此版本没有重启现用的 Harness 桌面窗口做在线验证 |
| Windows x64 | 交叉构建，Wine 11 中从 ZIP 解压后通过窗口启动检查。核心与桌面功能检查 56 项通过，2 项涉及 PowerShell 输出的检查未通过，另有 1 项可选性能计时未运行。Wine 自带的 PowerShell 独立执行也无预期输出。独立的 Windows 进程组与双输出管道检查、限制上下文的 YOLO 文件替换及撤销检查通过。尚需原生 Windows 验证 PowerShell |
| 云服务 | 仅用合成数据和本地回环服务测试请求、流式回复、权限与失败路径。未使用真实套餐调用，未核验任何账户的可用额度或模型权限 |

Mac 使用本地 ad-hoc 签名，未经 Apple 公证。Windows 包没有发布者签名。旧发布包保留在 [Releases](https://github.com/FelixJiashengFu/light-qwen-cloud/releases)。

## v0.2.2 密钥输入修复

旧版会把本地的前缀、长度和字符集校验失败合并为一条提示，无法由该提示判断账户或密钥的真实计费类型。新版在[桌面和侧栏共享的输入代码](../src/plan_key.rs)中处理常见包装、不可见字符和 [Bearer 字符](https://www.rfc-editor.org/rfc/rfc6750#section-2.1)。客户端现在识别 `sk-sp-` 与 `sk-spd-` 并保留各自的完整原值，聊天、草稿与工具输出防护同步覆盖两种前缀。仍只请求固定套餐地址。本地格式识别不能证明服务端认可该凭证。仅用合成测试数据和本机回环服务核对认证头的完整性，未使用真实密钥。客户端使用静态错误消息，不回显输入。只有用户主动提交任务，服务端才会验证权限。

- 60 项测试通过，覆盖核心 37 项、原生界面 7 项、插件宿主 6 项、客户端 7 项、打包器 3 项。包含使用合成数据的临时钥匙串测试。
- 验证 macOS 通用包的两种架构启动与签名，x86_64 经 Rosetta 运行。Mac 原生、Rosetta 和 Wine 下的三个助手各完成 132 次离线交互，包括切换模型、密钥配置与清除、跨窗口保护和退出。
- 隔离的 Harness Web 0.4.0-rc.1 中验证测试密钥的引号与 Bearer 包装、特殊符号、掩码及工作区密钥提示。桌面转发沿用 v0.2.1 的修复。没有提交真实套餐请求。
- Wine 11.0 下 Windows x64 应用启动检查通过，核心与界面测试 40 项通过 38 项。仍未通过的两项需要 PowerShell 命令输出，与下方 v0.2.0 的兼容性测试限制相同。未做原生 Windows 实机复测。

## Harness 插件 v0.2.1

v0.2.0 的侧栏已通过 Web 版测试，但安装到 macOS 桌面版后，Electron 转发的请求缺少浏览器 Origin，被原来的 Web 校验拦截。新版明确区分两条[本地消息通道](harness-rpc.md)，保留所有者认证和回环限制。此更新只涉及插件，原生助手、独立应用以及数据格式保持不变。

- **桌面版**　在 macOS 27.3.1 的 DeepSeek Harness 0.4.0-rc.1 中安装并重启。侧栏正常启动原生助手、跟随本机项目、显示可配置状态。没有发送付费任务。
- **Web 版**　在隔离的同版本 Web 环境测试 Qwen4 Max 超高、GLM-5.4 最高、按模型记忆，以及 YOLO 取消、确认和新建对话重置。
- **构建**　Rust 宿主、浏览器客户端和打包器包含 5、4、3 项测试。Mac 和 Windows 插件使用相同的新版 Wasm 和生成的绑定，沿用各平台 v0.2.0 的原生助手。Mac 通用包内两种架构的助手各通过 122 次离线消息交互。未在 Windows 桌面实机复测。
- **范围**　没有读取个人套餐密钥或调用真实云端推理。实际服务权限和扣费以官网为准。

## v0.2.0 验证范围

| 检查 | 结果与范围 |
| --- | --- |
| macOS 核心与桌面 | 32 项核心、6 项界面测试通过。包含真实钥匙串的独立临时条目、简体中文显示、模型档位编码、偏好恢复、临时 YOLO 授权和本机回环工具调用 |
| Harness | 宿主 4 项、客户端 4 项、打包器 2 项通过。宿主和客户端另做 Wasm 编译与 Clippy 检查 |
| 实际侧栏 | 在全新 Harness 0.4.0-rc.1 Web 配置中安装，验证工作区绑定、切换模型、记住档位、YOLO 取消和启用、新对话重置及草稿，无个人密钥 |
| Mac 通用安装包 | macOS 27.3.1 上挂载 DMG，检查签名、图标、系统依赖及最低系统版本 13.0。arm64 本机启动，x86_64 通过 Rosetta 启动。另用 Rosetta 跑完 38 项核心和界面测试，全部通过。没有使用 Intel 实机或 macOS 13 实机 |
| 三个助手 | 对解压后的 Mac arm64、Mac x86_64 和 Windows x64 助手分别进行 122 次标准输入输出交互，逐个切换模型及档位，检查草稿、YOLO 重置、旧窗口和正常退出 |
| Windows 兼容性 | 采用 Rust `x86_64-pc-windows-gnullvm` 与 LLVM-MinGW 20261215 交叉构建。在 Wine 11.0 中通过桌面启动和 ZIP 回读。核心与界面 34 项中 32 项通过，命令输出测试和包含 PowerShell 的 YOLO 回环测试未通过。Wine 自带 PowerShell 没有返回测试输出，v0.1.0 同一命令测试也复现。尚未在原生 Windows 上验证本版 |

所有付费调用均由模拟服务代替。未验证真实账户的授权、推理效果、额度或扣费。Mac 包使用 ad-hoc 签名，未用 Developer ID 签名或公证。Windows 包未做发布者签名。

在测试机上，以下命令会创建随机名称的临时钥匙串条目，使用合成数据验证后删除。普通 `cargo test --locked` 会跳过该项。

```sh
cargo test --locked --lib mac_keychain_roundtrip -- --ignored
```

## v0.1.0 历史验证范围

| 验证 | 已覆盖 |
| --- | --- |
| 原生核心 24 项 | 流式解析、断流、写入确认与拒绝、过期审批、命令结果、限额、DPAPI、项目隔离、导入与重开 |
| 原生界面 4 项 | 组件级鼠标操作、密钥格式、模型切换、仅对话、窄窗历史、复制和引用 |
| Harness 10 项 | 宿主 4 项、侧栏 4 项、打包器 2 项。含显式运行的调试助手测试 |
| 真实 Harness | 隔离安装 0.4.0-rc.1，验证注册、开关、项目、密钥、模型、旧窗口拦截与退出。部分回复和交互卡使用演示数据 |
| 真实 Qwen Code 0.32.0 | 3 个独立进程沿用同一 CLI 会话，5 次流式请求发往本机模拟服务，验证上下文顺序、拒绝与允许各一次写入、导入 6 条问答 |

以下可选集成测试使用官方 Windows 稳定版解压目录，其中含 `node`、`lib`、`manifest.json`。不需要个人密钥。该 CLI 仅用于兼容性测试，桌面和插件运行均不依赖它。

```powershell
cargo run --locked --example stable_probe -- "D:\tools\qwen-code"
cargo build --locked --bin qwen-panel
cargo test --locked --manifest-path harness/pack/Cargo.toml -- --include-ignored
```

v0.1.0 仅发布 Windows x64。各账号的模型可用性、推理行为和实际用量请以官方控制台为准。
