# Light QwenCloud · DeepSeek Harness 插件

适用于新加坡区域的 [QwenCloud Individual Token Plan](https://docs.qwencloud.com/token-plan/personal/token-plan-personal-overview)。仅供订阅者本人在编程工具中交互使用。此社区插件独立于桌面应用，可单独安装。

## 首次使用

1. 下载与你的操作系统和 CPU 架构相符的 ZIP，完整解压到固定位置。保留目录里的 `lib` 文件夹和所有文件。
2. 在本机 DeepSeek Harness 0.4.x 的「插件 → 添加插件」选择包含 `package.json` 和 `cordis.patch.yml` 的 `dsh-light-qwen-cloud` 目录，确认启用。如果 Harness 提示重启，请重新打开。
3. 选择可信项目，点输入框旁的 Qwen 按钮，核对侧栏显示的项目目录。
4. 在 [API Keys](https://home.qwencloud.com/api-keys?region=ap-southeast-1) 的 Token Plan 栏取得 `sk-sp-` 开头的个人专属密钥。在侧栏的密钥输入框填写。勿把密钥发到聊天里。也可以在启动 Harness 前通过环境变量 `QWENCLOUD_TOKEN_PLAN_API_KEY` 提供。
5. 选择模型和操作模式。先试试「只读分析」，输入「帮我了解项目结构」，核对每个待确认操作。运行命令使用当前用户权限，可访问项目外的文件和网络。

使用 Web 版命令行时，也可以在解压后的 `dsh-light-qwen-cloud` 目录中运行以下 PowerShell 命令。完成后重新打开 Web 版。

```powershell
dsh plugin --profile web add (Get-Location).Path
```

侧栏输入的密钥只用于本次插件进程。插件停用、重启或助手进程退出后需重新输入。选择「仅对话」可关闭项目工具。用量按本机会话统计 token，Credits 以 [官方用量页](https://home.qwencloud.com/analytics/token-plan/individual?region=ap-southeast-1) 为准。套餐接口固定为 `https://token-plan.maas.qwencloudapi.com/compatible-mode/v1`，不切换到按量付费地址。

## 主聊天与侧栏

| 工具 | 作用 |
| --- | --- |
| `qwen_open` | 请求打开面板 |
| `qwen_status` | 查看绑定会话的状态 |
| `qwen_draft` | 仅填写草稿。由你在侧栏检查、发送 |
| `qwen_read` | 开启正文共享后，允许绑定的主聊天读取最近的问答 |
| `qwen_interrupt` | 请求停止绑定会话的当前任务 |

主聊天不能代你发送套餐任务、修改密钥或批准操作。正文共享默认关闭，切换项目、绑定会话或记录后需重新确认。开启后，读取到的正文可能交给主聊天的模型服务。历史正文以明文保存在本机，插件和桌面版分别保存。

同一宿主的多个窗口共用当前侧栏。若其他窗口已经切换项目或对话，原窗口的过期操作会被拒绝。请先核对页面上的项目、对话标题和草稿，再决定是否发送。

## 运行环境

宿主与侧栏以 Rust 编译成 WebAssembly。Harness 加载的 JavaScript 是构建生成的绑定与初始化代码。原生 `qwen-panel` 与宿主之间只用标准输入输出通信，无需另开端口。请只在本机、以所有者身份使用。插件会拒绝远程访问。Windows 原生文件未做发布者签名。
