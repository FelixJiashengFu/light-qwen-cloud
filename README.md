<p align="center">
  <img src="harness/package/icon.svg" width="74" alt="Light QwenCloud">
</p>

<h1 align="center">Light QwenCloud</h1>

<p align="center">
  用 QwenCloud 个人 Token Plan 阅读、修改和测试本地项目。<br>
  Rust 原生桌面应用、Antigravity 原生 MCP App 与 DeepSeek Harness 侧栏，支持 macOS 和 Windows。
</p>

<p align="center">
  <a href="https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.5.0/Light-QwenCloud-v0.5.0-Windows-x64.zip"><strong>下载 Windows 版</strong></a> ·
  <a href="https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.5.0/Light-QwenCloud-v0.5.0-macOS-universal.dmg"><strong>下载 Mac 通用版</strong></a> ·
  <a href="docs/antigravity.md">Antigravity 指南</a> ·
  <a href="docs/user-guide.md">使用指南</a> ·
  <a href="docs/protocol.md">开发与验证</a>
</p>

<p align="center"><a href="https://github.com/FelixJiashengFu/light-qwen-cloud#start-of-content" title="打开仓库后，点击右上角的 Star"><img src=".github/star-zh.svg" width="182" height="36" alt="在 GitHub 点星 · light-qwen-cloud"></a></p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/mac-dark.png">
    <img src="docs/images/mac.png" width="1024" alt="Mac 桌面应用核对能量单位换算，输入框下方可选择模型、项目权限、推理强度和上下文范围">
  </picture>
</p>

<a id="downloads"></a>
## 下载与产物

**v0.5.0** 让 Windows 版用起来更可靠，也更适合长时间的任务。

- **Windows**　命令输出不再乱码，`npm`、`npx` 可以直接运行，不需要另装 Visual C++ 组件。桌面版、Antigravity 插件和 Harness 侧栏都提供 Windows 安装包。
- **长任务**　推理超过 15 分钟不会被中断，回合运行中会定期存盘。回复被输出上限截断时自动接着写一次。
- **文件**　可以读取和修改 GBK、UTF-16 编码的文件，保存时保持原编码。新建的文件也能撤销。
- **网络**　使用系统代理。服务繁忙或限流时按倒计时重试，错误提示会说明具体原因。

[完整改动与验证范围](docs/protocol.md#v050)

| 入口 | Windows x64 | macOS 13+ 通用 |
| --- | --- | --- |
| **桌面版** | [ZIP](https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.5.0/Light-QwenCloud-v0.5.0-Windows-x64.zip) | [DMG](https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.5.0/Light-QwenCloud-v0.5.0-macOS-universal.dmg) |
| **Antigravity 插件** | [ZIP](https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.5.0/antigravity-light-qwen-cloud-v0.5.0-Windows-x64.zip) | [ZIP](https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.5.0/antigravity-light-qwen-cloud-v0.5.0-macOS-universal.zip) |
| **DeepSeek Harness 侧栏** | [ZIP](https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.5.0/dsh-light-qwen-cloud-v0.5.0-Windows-x64.zip) | [ZIP](https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.5.0/dsh-light-qwen-cloud-v0.5.0-macOS-universal.zip) |

下载后请核对 [SHA256SUMS.txt](https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.5.0/SHA256SUMS.txt)。旧版本见 [Releases](https://github.com/FelixJiashengFu/light-qwen-cloud/releases)。

**Windows** 完整解压 ZIP，运行 `Light QwenCloud.exe`。**Mac** 打开 DMG，将 `Light QwenCloud.app` 拖入「应用程序」。**Antigravity 插件** 解压后按 [Antigravity 安装指南](docs/antigravity.md) 校验并安装到 `~/.gemini/config/plugins/light-qwen-cloud`。桌面版与 Antigravity 原生插件均无需安装 Qwen Code、Node.js、Electron 或 Harness。

Mac 程序、助手和 MCP 服务使用 ad-hoc 签名，未经 Apple 公证。Windows 文件没有发布者签名。遇到安全提示时，请先核对来源和校验值，参阅 [Apple 说明](https://support.apple.com/zh-cn/guide/mac-help/mh40616/mac)。

升级时先保留草稿，退出要替换的程序。桌面版替换应用，插件在原位置替换整个目录。原有设置和会话继续保留。

## 用一段代码比较两种方案

| 1 · 引用几行文件 | 2 · 控制带入的历史 |
| --- | --- |
| <img src="docs/images/file.png" alt="拖入文件并选择起止行，在输入框中继续编辑" width="490"> | <img src="docs/images/context.png" alt="近四轮的问答和正文大小预览" width="490"> |
| 在桌面版拖入项目内文本或按 ⌘ P 快速查找，选好起止行加入草稿。发送前仍可编辑。 | 点「上下文」，选全部、近 12 轮、近 8 轮、近 4 轮或仅本条，并显示估算 token。按对话保存，不删除旧消息。 |
| **3 · 找回原问题** | **4 · 从这里开分支** |
| <img src="docs/images/find.png" alt="在长会话中定位关键词" width="490"> | <img src="docs/images/branch.png" alt="选择旧问题后确认分支起点" width="490"> |
| 按 ⌘ F 或 Ctrl + F 搜索消息和代码，点击结果跳转。代码块支持语法高亮、折行和复制。 | 点旧问题的「编辑」再改写，或从任意回复继续。原对话保留，新分支单独计量，清空 YOLO 和共享权限。 |

**多步撤销**　内置工具替换文本或新建文件后，从桌面顶部、Antigravity 或侧栏查看反向差异，核对后从最近一步开始恢复（最多保留 16 步）。文件变化时停止，切换对话或退出后清空。命令产生的改动不在此范围。

**长对话与性能**　桌面按页绘制长记录，跨页搜索仍覆盖完整对话。侧栏和 MCP App 空闲时只交换状态回执，历史切换复用未更改的会话摘要。[本机对照测试与复现步骤](docs/performance.md)

## 第一次使用

1. 在 [QwenCloud 新加坡区 API Keys](https://home.qwencloud.com/api-keys?region=ap-southeast-1) 的 **Token Plan** 区域复制完整的个人专属密钥。客户端兼容 `sk-sp-` 与 `sk-spd-` 两种前缀，请勿自行改写。只把它粘贴到密码框。可直接粘贴或带上引号、Bearer 前缀。点击 **使用密钥** 做本地格式检查，首次发送任务时才验证服务端权限。[粘贴问题排查](docs/user-guide.md#key-input)
2. 选择可信项目文件夹。只想提问时可切到 **仅对话**。选择 **了解项目** 只会填入草稿，按 Enter 发送，Shift + Enter 换行。
3. 默认使用 Auto 和 **逐项确认**。每次操作前都能核对路径、差异或命令，决定允许一次还是拒绝。想调整思考深度，先点 Auto 改选具体模型。

| Mac 首次连接 | 逐项确认文件修改 |
| --- | --- |
| <img src="docs/images/mac-welcome.png" width="490" alt="Mac 密钥输入和保存到系统钥匙串选项"> | <img src="docs/images/approval.png" width="490" alt="审批卡展示修改前后的代码"> |

> [!IMPORTANT]
> 独立开发的社区客户端，仅连接新加坡个人 Token Plan 专属地址，无按量付费回退。模型推理采用全球部署，发送的内容可能跨境处理。仅供订阅者本人在编程工具内交互使用。[官方使用范围](https://docs.qwencloud.com/token-plan/token-plan-permissions-and-usage)

## 推理强度和 YOLO

<details>
<summary>搜索模型、收藏与切换档位</summary>

按 ⌘ K 或 Ctrl + K，在桌面搜索模型名称，点星标收藏。侧栏可在模型菜单旁点星标。

<img src="docs/images/models.png" width="740" alt="模型选择器按收藏和系列分组，显示每个模型已保存的强度">

</details>

**推理强度** 在输入框下方。每个模型分别记住选择。例如 Qwen4 Max 可选低、高、超高，Qwen3.8 Flash 可选低、中、超高。GLM 和 DeepSeek 根据具体版本显示档位。Qwen3.7 按思考 token 预算分档，Auto 交给平台决定。[查看全部 17 个选项的对应关系](docs/user-guide.md#effort)

**YOLO** 在项目权限菜单里。先选择项目，点 **逐项确认 → YOLO**，核对路径后选择 **仅本次对话开启 YOLO**。发送任务后，工具自动读写文件和运行命令，遇到需要你回答的问题仍会暂停。新建或切换对话、更换项目或重启后恢复逐项确认。

| 按模型选择推理档位 | 开启 YOLO 前核对项目 |
| --- | --- |
| <img src="docs/images/effort.png" width="490" alt="Qwen4 Max 的推理强度菜单，已选择超高"> | <img src="docs/images/yolo.png" width="490" alt="YOLO 确认框显示作用范围及命令风险"> |

> [!WARNING]
> 命令以你的系统权限执行，可以访问项目外的文件和网络，工具结果会发给模型。YOLO 跳过逐项确认。请只在可信项目中使用，先备份重要改动。停止任务不会撤销已完成的操作。

## 会话、用量与本地存储

- **会话**　按项目搜索、置顶、改名、接续、引用、复制代码或导出 Markdown。桌面版支持预览并导入 Qwen Code 本机记录，仅保留所选分支的可见问答。原始日志保持不变。
- **用量**　分别显示本次会话总量和上轮的模型、推理档位、耗时、请求数、工具记录及输入输出 tokens。可设置请求次数、输出长度和会话暂停阈值。实际 Credits 以[个人套餐用量页](https://home.qwencloud.com/analytics/token-plan/individual?region=ap-southeast-1)为准。
- **隐私**　默认仅本次运行使用密钥。桌面版可选 macOS 系统钥匙串或 Windows 当前用户 DPAPI。会话正文和操作摘要以明文保存在本机。导出前请检查私密内容。

## 在 Antigravity 中使用

原生 Rust **Antigravity 插件 + MCP App** 支持 Windows 和 macOS，包含 `light-qwen-mcp` 程序与离线内嵌单文件界面（无外部网络脚本、无浏览器持久存储）。支持在 Antigravity 侧栏（`aux_pane`，隐藏底部悬浮输入框）和全屏页（`global`）中管理对话、文件预览/引用、Git 差异、历史会话、用量与高级设置，并通过 6 个受控工具（`qwen_open`、`qwen_draft`、`qwen_status`、`qwen_models`、`qwen_read`、`qwen_interrupt`）与宿主协作。[查看安装与安全说明](docs/antigravity.md)

## 在 DeepSeek Harness 中使用

将上表对应的插件 ZIP 解压到固定目录。在 Harness **插件 → 添加插件** 选择包含 `package.json` 和 `cordis.patch.yml` 的 `dsh-light-qwen-cloud` 目录，启用后点输入框旁的 **Qwen**。

| 逐项确认 | 仅本次对话 YOLO | 主聊天工具 |
| --- | --- | --- |
| <img src="docs/images/panel-mac.png" width="275" alt="Harness 侧栏中的模型、权限和推理强度选择"> | <img src="docs/images/panel-yolo.png" width="275" alt="侧栏红色 YOLO 标记和自动执行提示"> | `qwen_open` 打开面板<br><br>`qwen_draft` 把任务放到草稿，等本人发送<br><br>`qwen_status` 查看状态<br><br>`qwen_read` 在主动开启共享后读取最近正文<br><br>`qwen_interrupt` 停止当前回合 |

插件按本机单人使用设计。v0.3.0 在 macOS 的 Harness 0.4.0-rc.1 Web 版验证了侧栏交互，保留原有桌面连接修复。桌面和侧栏各自保存记录与设置，同一订阅共享 Credits。主聊天不能代你开启 YOLO、发送任务或批准操作。[插件安装与操作](harness/package/README.md)

## 从源码构建

使用 Rust 1.101。macOS 需要 Xcode 命令行工具，Windows 原生构建需要 MSVC 和 Windows SDK。桌面、请求、工具执行、记录存储、宿主和侧栏逻辑均使用 Rust。侧栏运行时的 JavaScript 绑定由 wasm-bindgen 生成。

```sh
cargo test --locked
cargo build --locked --release --bins
cargo run --locked --release --bin light-qwen-cloud -- --smoke-test
```

在 Mac 上生成包含两种架构的 DMG 不需要安装插件工具链。

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --desktop
```

[构建插件与完整发行包](harness/pack/README.md) · [测试范围与限制](docs/protocol.md) · [报告问题](https://github.com/FelixJiashengFu/light-qwen-cloud/issues) · [MIT 许可](LICENSE)

界面截图来自实际应用，任务、项目和回复使用演示数据。[早期 Windows 浅色界面](docs/images/desktop.png) · [早期 Windows 深色界面](docs/images/desktop-dark.png)。本项目从 [light-muse-code](https://github.com/FelixJiashengFu/light-muse-code) 的桌面与侧栏工作方式出发，针对 QwenCloud 个人套餐独立实现。
