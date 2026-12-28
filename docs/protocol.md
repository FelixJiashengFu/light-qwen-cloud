# 实现与验证

## 接入与记账

应用固定使用 [QwenCloud 新加坡个人 Token Plan](https://docs.qwencloud.com/token-plan/personal/token-plan-personal-overview)。个人版文本模型清单核对于 2026-12-28 UTC。套餐购买、续费、查账与密钥管理在官方控制台进行。

| 项目 | 处理方式 |
| --- | --- |
| 传输 | HTTPS，POST `https://token-plan.maas.qwencloudapi.com/compatible-mode/v1/chat/completions` |
| 认证 | 专属密钥仅用于请求头。拒绝普通按量密钥，不跟随重定向 |
| 输出 | 解析 SSE 增量，按 index 合并工具参数，收到完整结束标记后才提出操作 |
| 模型 | 8 个 Qwen 选项（含 Auto）、3 个 GLM、6 个 DeepSeek。Auto 省略 tool_choice、thinking_budget 和思考开关 |
| 用量 | 读取 prompt_tokens 与 completion_tokens。计量缺失时标记未知，启用阈值后暂停下一次请求 |
| 错误 | 区分密钥、模型权限、额度、限流和超时。失败任务不自动重发 |

- [密钥类型](https://docs.qwencloud.com/api-reference/preparation/api-key)、[服务地址](https://docs.qwencloud.com/developer-guides/getting-started/regions)、[个人套餐使用范围](https://docs.qwencloud.com/token-plan/token-plan-permissions-and-usage)
- [Chat Completions](https://docs.qwencloud.com/api-reference/chat/openai-chat)、[思考模式与工具调用](https://docs.qwencloud.com/developer-guides/text-generation/thinking)、[错误参考](https://docs.qwencloud.com/token-plan/token-plan-faq)
- [Credits 和重置时间](https://docs.qwencloud.com/token-plan/token-plan-usage-quota)。本地记录为手动快照，不能作为实时账单。

## 模块与数据流

- [桌面入口](../src/main.rs) 使用 [eframe](https://docs.rs/eframe/0.38.0/eframe/trait.App.html) 和 egui。Windows 上使用系统字体。Markdown 排版、首屏图形和审批卡均在本机绘制。
- [Controller](../src/controller.rs) 维护当前工作区、会话、用量和审批。[Agent](../src/agent.rs) 只运行本人提交的一轮任务。工具结果与推理仅用于本轮必要的上下文。重开会话从可见问答正文接续，必要时重新读取文件。
- [传输](../src/cloud.rs) 使用 [reqwest](https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html)。正式构建锁定专属域名，回环地址只存在于单元测试构建中并要求使用固定合成凭证。
- [项目工具](../src/actions.rs) 依次等待指定操作 ID 的决定。文件工具限定项目相对路径。精确替换前核对原文，内容不同即取消。命令以所选项目为工作目录，以当前用户的权限运行，最长 120 秒。
- [密钥管理](../src/access.rs) 默认仅使用内存，Windows 可选 [DPAPI 用户加密](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)。应用快照、记录和导出不含密钥设置。正文会尝试遮盖常见密钥样式，无法识别全部敏感信息。
- [记录](../src/storage.rs) 使用本地 UUID 文件与原子更新。存盘移除工具正文，导出排除工具与通知。会话按规范化项目路径筛选，记录以明文保存。
- [Qwen Code 导入器](../src/import.rs) 处理 [0.32.0](https://github.com/QwenLM/qwen-code/releases/tag/v0.32.0) 和 [1.0.0-preview.2](https://github.com/QwenLM/qwen-code/releases/tag/v1.0.0-preview.2) 两种日志布局。选择时重新核对工作目录和文件内容。工具、思考和已离开的分支不导入。原 CLI 会话保持独立。
- [插件](../harness/package/README.md) 的宿主和界面逻辑编译为 Rust/Wasm。[wasm-bindgen](https://wasm-bindgen.github.io/wasm-bindgen/reference/cli.html) 生成加载绑定。原生助手通过标准输入输出接收[受限本机消息](harness-rpc.md)，不另开端口。与桌面版共用 Rust 源码，两个本地数据目录相互独立。

## 从源码构建

Windows 需要 MSVC C++ 构建工具和 Windows SDK。使用 Rust 1.101.0 x86_64-pc-windows-msvc 验证，正式包开启 [trim-paths](https://doc.rust-lang.org/cargo/reference/profiles.html#trim-paths)。源码不包含生成的插件绑定、二进制和构建目录。

```powershell
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release --bins
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --desktop
```

桌面打包器启动已构建的 EXE 进行窗口检查。它只打包明确列出的文件，并回读 ZIP 与源文件逐一比对。[构建 Harness 插件](../harness/pack/README.md) 需要安装对应版本的 wasm-bindgen CLI。

## v0.1.0 验证范围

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

本版发布 Windows x64 未签名二进制。没有用真实订阅调用云端模型，未在 Linux 或 macOS 上验证。各账号的模型可用性、推理行为和实际用量请以官方控制台为准。
