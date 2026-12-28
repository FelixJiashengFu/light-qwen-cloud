# Light QwenCloud · DeepSeek Harness 插件

适用于新加坡区域的 [QwenCloud Individual Token Plan](https://docs.qwencloud.com/token-plan/personal/token-plan-personal-overview)。仅供订阅者本人在编程工具中交互使用。此社区插件独立于桌面应用，可单独安装。

## 0.3.0 更新

- **对话内搜索**　焦点在侧栏内时，按 ⌘ F 或 Ctrl + F 查找当前侧栏可见的问答和代码。再加 Shift 打开会话记录，按项目置顶、改名或继续。代码块可以切换折行，复制时保留原文。
- **编辑与分支**　选一条问题或回复旁的分支图标。选择问题可在新分支中改写，选择回复则从该回复继续。原记录保持不变，新分支清空 YOLO、正文共享和用量。创建分支时不会发送消息。
- **上下文**　选择全部、近 12 轮、近 4 轮或仅本条。选项按对话保存。预览列出携带条数和正文大小，较早内容可能不在侧栏的显示范围内。旧工具结果和推理内容不参与下轮对话。
- **模型和用量**　星标收藏常用模型。打开设置可查看上一轮的推理档位、耗时、用量和工具记录数。
- **撤销最近一次文本替换**　在当前对话空闲时核对反向差异并确认。只支持内置替换。切换对话或退出后清空，目标已变化时取消。命令和新建文件无法通过它恢复。
- **多窗口同步**　另一窗口更改模型、权限、历史范围或对话后，先核对更新再发送。状态没有变化时，助手只返回简短回执。

升级前请保存未发送的草稿，退出 Harness 后完整替换插件目录。不要混用不同版本的助手、宿主与侧栏文件。原有会话仍可打开。

## 0.2.2 更新

修复部分专属密钥粘贴后被本地误判的问题。客户端兼容 `sk-sp-` 与 `sk-spd-` 两种前缀，不改写密钥。服务端决定密钥是否有效。可以直接粘贴密钥，或粘贴一条带引号、Bearer 标记或常见环境变量名称的配置。不会把完整密钥回显到错误提示里。提示有掩码时，请使用创建密钥时保留的完整副本。请勿把密钥粘贴到聊天框。格式通过后，首次主动发送任务才会验证服务端权限。

## 0.2.1 更新

修复 Harness 桌面窗口显示「仅限本机的 Harness 所有者页面调用」的问题。插件和桌面应用独立更新，已有 Light QwenCloud 0.2.0 桌面应用可继续使用。替换插件前请先退出 Harness，保留原来安装目录的路径，完整替换插件文件再启动。无需删除历史和配置。

## 首次使用

1. 从 [Releases](https://github.com/FelixJiashengFu/light-qwen-cloud/releases) 下载名称以 `dsh-light-qwen-cloud` 开头的 ZIP。Mac 选 `macOS-universal`（macOS 13+，Apple Silicon 和 Intel 通用），Windows 选 `Windows-x64`。完整解压到固定位置，保留目录里的 `lib` 文件夹和所有文件。
2. 在本机 DeepSeek Harness 0.4.x 的「插件 → 添加插件」选择包含 `package.json` 和 `cordis.patch.yml` 的 `dsh-light-qwen-cloud` 目录，确认启用。如果 Harness 提示重启，请重新打开。
3. 选择可信项目，点输入框旁的 Qwen 按钮，核对侧栏显示的项目目录。
4. 在 [API Keys](https://home.qwencloud.com/api-keys?region=ap-southeast-1) 的 Token Plan 栏取得个人专属密钥。在侧栏的密钥输入框填写。勿把密钥发到聊天里。也可以在启动 Harness 前通过环境变量 `QWENCLOUD_TOKEN_PLAN_API_KEY` 提供。
5. 选择模型和操作模式。先试试「只读分析」，输入「帮我了解项目结构」，核对每个待确认操作。运行命令使用当前用户权限，可访问项目外的文件和网络。

使用 Web 版命令行时，也可以在解压后的 `dsh-light-qwen-cloud` 目录中运行以下 PowerShell 命令。完成后重新打开 Web 版。

```powershell
dsh plugin --profile web add (Get-Location).Path
```

在 Mac 终端进入解压后的 `dsh-light-qwen-cloud` 文件夹，使用 Web 版时可运行以下命令。桌面版 Harness 请用上面的插件管理界面。

```sh
dsh plugin --profile web add "$PWD"
```

侧栏输入的密钥只用于本次插件进程。插件停用、重启或助手进程退出后需重新输入。选择「仅对话」可关闭项目工具。用量按本机会话统计 token，Credits 以 [官方用量页](https://home.qwencloud.com/analytics/token-plan/individual?region=ap-southeast-1) 为准。套餐接口固定为 `https://token-plan.maas.qwencloudapi.com/compatible-mode/v1`，不切换到按量付费地址。

## 推理强度和 YOLO

先在输入框下拉菜单选择具体模型，再在下方 **推理强度** 或 **连接与设置** 中选择档位。切回模型会恢复它上次的选择。Auto 由平台决定，Qwen3.7 使用思考预算，其余自选模型提供各自支持的有效强度。GLM-5.3 和 5.4 不能关闭思考。

**逐项确认** 是默认权限。选择 **YOLO** 后，先核对侧栏显示的项目，再按 **仅本次对话开启 YOLO**。此后你发送的任务可自动读写文件和执行命令，命令可能访问项目以外的文件和网络，输出会发给模型。工具提问仍等你回答。停止不会撤销已完成的操作。切换到其他权限即可退出，新建或切换对话、更换项目或重启助手也会退出。请只在可信项目使用。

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

宿主与侧栏以 Rust 编译成 WebAssembly。Harness 加载的 JavaScript 是构建生成的绑定与初始化代码。原生 `qwen-panel` 与宿主之间只用标准输入输出通信，无需另开端口。请只在本机、以所有者身份使用。插件会拒绝远程访问。Windows 原生文件未做发布者签名。Mac 助手仅有 ad-hoc 签名，未经 Apple 公证。请先核对发布页的 SHA-256。若 macOS 阻止助手启动，请阅读 [Apple 的安全提示](https://support.apple.com/zh-cn/guide/mac-help/mh40616/mac)，先确认来源和文件完整性。
