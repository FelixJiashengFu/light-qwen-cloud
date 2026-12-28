<p align="center">
  <img src="harness/package/icon.svg" width="74" alt="Light QwenCloud">
</p>

<h1 align="center">Light QwenCloud</h1>

<p align="center">
  用 QwenCloud 个人 Token Plan 阅读和修改本地项目。<br>
  Rust 原生桌面应用，另有 DeepSeek Harness 侧栏插件。
</p>

<p align="center">
  <a href="https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.1.0/Light-QwenCloud-v0.1.0-Windows-x64.zip">下载 Windows 桌面版</a> ·
  <a href="https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.1.0/dsh-light-qwen-cloud-v0.1.0-Windows-x64.zip">下载 Harness 插件</a> ·
  <a href="docs/user-guide.md">使用指南</a> ·
  <a href="docs/protocol.md">开发与验证</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-dark.png">
    <img src="docs/images/desktop.png" width="1024" alt="Light QwenCloud 在本地示例项目里核对单位换算，展示代码与工具记录">
  </picture>
</p>

**v0.1.0 · Windows x64**　独立桌面版解压后双击 `Light QwenCloud.exe`。无需安装 Qwen Code、Node.js、Electron、Rust 或 Harness。截图来自真实界面，项目和对话是本机演示数据。

## 第一次使用

1. 进入 [QwenCloud 新加坡区 API Keys](https://home.qwencloud.com/api-keys?region=ap-southeast-1)，在 **Token Plan** 区域复制个人套餐专属密钥，开头为 `sk-sp-`。把它粘贴到应用的密码框。密钥不会通过聊天发送。
2. 点击 **使用密钥**，选择可信任的项目文件夹。默认使用 Auto 和「逐项确认」。只想问问题时，选 **仅对话**。
3. 点 **了解项目** 填入草稿。确认内容后按 Enter 发送，Shift + Enter 换行。应用只在你提交任务时联系模型。你可在每次读取、编辑或运行命令前查看操作并决定是否允许。

| 接入个人套餐 | 核对写入内容 |
| --- | --- |
| <img src="docs/images/welcome.png" width="490" alt="密钥输入和加密保存选项"> | <img src="docs/images/approval.png" width="490" alt="审批卡展示修改前后的代码"> |

> [!IMPORTANT]
> 这是独立开发的社区客户端。已固定使用新加坡个人 Token Plan 专属地址，不能填写按量付费密钥。模型推理采用全球部署，可能跨境处理发送的内容。仅供订阅者在编程工具内交互使用。[官方使用范围](https://docs.qwencloud.com/token-plan/token-plan-permissions-and-usage)

## 工作方式

- **模型**　Auto、Qwen4 Max、Qwen3.8 Flash 等 17 个个人版文本选项。自选模型可以请求开启或关闭思考，具体能力以服务端为准。[官方支持列表](https://docs.qwencloud.com/token-plan/personal/token-plan-personal-overview)
- **项目权限**　仅对话、只读分析、逐项确认。每次决定只对当前操作有效。允许命令后，它会以本机用户权限运行，可以访问项目以外的文件和网络。
- **会话**　按项目搜索、置顶、改名、接续、引用、复制代码或导出 Markdown。桌面版可以预览并导入 Qwen Code 本机记录。导入创建新的独立会话，仅保留当前分支的可见问答正文，原始日志保持不变。
- **用量**　本机按会话显示服务端报告的输入和输出 tokens。可设置请求次数、输出长度和会话暂停阈值。官方 Credits 按模型、思考和工具动态扣减，应用不估算余额。桌面版可手动记录快照，也能直接打开[个人套餐用量页](https://home.qwencloud.com/analytics/token-plan/individual?region=ap-southeast-1)。
- **本地存储**　桌面版可用 Windows 当前用户的 DPAPI 加密保存密钥。默认仅在本次运行中使用。会话正文与操作摘要以明文保存在本机。不要在不可信项目中批准命令。

## 在 DeepSeek Harness 中使用

下载上方插件 ZIP，解压到固定目录。在 Harness **插件 → 添加插件** 选择包含 `package.json` 和 `cordis.patch.yml` 的目录，启用后点击输入框旁的 **Qwen**。

| 侧栏 | 主聊天工具 |
| --- | --- |
| <img src="docs/images/panel.png" width="308" alt="Harness 侧栏中的快捷任务和草稿"> | `qwen_open` 打开面板<br><br>`qwen_draft` 把任务放到草稿，等本人发送<br><br>`qwen_status` 查看状态<br><br>`qwen_read` 在主动开启共享后读取最近正文<br><br>`qwen_interrupt` 停止当前回合 |

插件按本机单人使用设计，适配 Harness 0.4.x，在 0.4.0-rc.1 验证。桌面版与插件各自保存会话和配置。两端若使用同一订阅，消耗的是同一个套餐的 Credits。[插件安装与操作](harness/package/README.md)

## 下载校验与构建

Windows 包未做发布者签名。请从 [GitHub Release](https://github.com/FelixJiashengFu/light-qwen-cloud/releases/tag/v0.1.0) 下载并核对 [SHA-256](https://github.com/FelixJiashengFu/light-qwen-cloud/releases/download/v0.1.0/SHA256SUMS.txt)。

桌面、模型请求、工具执行、会话存储、插件宿主、侧栏逻辑和打包器均使用 Rust。Harness 运行时需要由 wasm-bindgen 生成的 JavaScript 绑定。使用 Rust 1.101 与 Windows MSVC 工具链构建。

```sh
cargo test --locked
cargo build --locked --release --bins
cargo run --locked --release --bin light-qwen-cloud -- --smoke-test
```

[构建插件](harness/pack/README.md) · [测试方法与边界](docs/protocol.md) · [报告问题](https://github.com/FelixJiashengFu/light-qwen-cloud/issues) · [MIT 许可](LICENSE)

本项目从 [light-muse-code](https://github.com/FelixJiashengFu/light-muse-code) 的桌面与侧栏工作方式出发，针对 QwenCloud 的个人套餐独立实现。
