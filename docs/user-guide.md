# Light QwenCloud 使用指南

## 先选入口

从 [v0.2.2 发布页](https://github.com/FelixJiashengFu/light-qwen-cloud/releases/tag/v0.2.2) 下载独立应用或 Harness 插件，核对同一发布页的 `SHA256SUMS.txt`。

- **Mac** 使用 `Light-QwenCloud-v0.2.2-macOS-universal.dmg`，适用于 macOS 13 及以上系统。Apple Silicon 和 Intel 使用同一个包。打开镜像，把 `Light QwenCloud.app` 拖到「应用程序」，从那里启动。
- **Windows x64** 完整解压 `Light-QwenCloud-v0.2.2-Windows-x64.zip`，双击 `Light QwenCloud.exe`。
- **DeepSeek Harness** 使用文件名以 `dsh-light-qwen-cloud-v0.2.2` 开头、与系统匹配的插件 ZIP。[安装侧栏插件](../harness/package/README.md) 后可单独使用。

Mac 可在下载目录执行 `shasum -a 256 Light-QwenCloud-v0.2.2-macOS-universal.dmg`，Windows 可在 PowerShell 执行 `Get-FileHash .\Light-QwenCloud-v0.2.2-Windows-x64.zip`。Mac 版只有本地 ad-hoc 签名，未经 Apple 公证。系统提示无法验证开发者时，请先检查下载来源与校验值，阅读 [Apple 关于未知开发者的说明](https://support.apple.com/zh-cn/guide/mac-help/mh40616/mac)。不确定来源时请勿运行。

## 使用个人 Pro 套餐

进入[新加坡区的 API Keys](https://home.qwencloud.com/api-keys?region=ap-southeast-1)，选择 **Token Plan** 下的 Individual 专属密钥。在应用的密钥栏粘贴。点击 **使用密钥** 只做本地格式检查，发送第一条任务时才会验证服务端权限。登录控制台本身不会把密钥交给应用。

初次使用可保留默认的临时密钥。Mac 桌面版可以勾选「保存到系统钥匙串」，系统可能要求确认访问。Windows 桌面版勾选「在本机加密保存」使用当前用户的 DPAPI。插件不会读取桌面版保存的密钥。要替换或清除，打开右上角设置。两端都可从进程环境变量 `QWENCLOUD_TOKEN_PLAN_API_KEY` 读取。清除临时密钥不会改动系统环境变量。

| macOS | Windows |
| --- | --- |
| ![Mac 首次使用](images/mac-welcome.png) | ![Windows 首次使用](images/welcome.png) |

<a id="key-input"></a>
### 粘贴密钥时遇到提示

客户端兼容 `sk-sp-` 和 `sk-spd-` 两种前缀，不要删掉或手动补入任何字符。官方文档列出 `sk-sp-`，`sk-spd-` 是本客户端新增的输入兼容。是否可用由套餐服务端验证。若密钥曾发到聊天或公开位置，请按[官方泄露处理说明](https://docs.qwencloud.com/developer-guides/administration/api-keys)重置该密钥，使用新值更新已配置的客户端。重置后旧值会立即失效。

v0.2.2 起，桌面和侧栏都支持纯密钥、引号包裹、Bearer、Authorization 请求头，以及单条常见的 API Key 环境变量赋值。客户端会清除复制时夹带的零宽字符，保留密钥大小写和受支持的符号。只粘贴一个值，不要粘贴整份配置。

| 提示 | 处理方法 |
| --- | --- |
| 格式已识别 | 点击「使用密钥」。这只说明本地格式通过，首次发送任务后才知道权限是否有效 |
| 有掩码或省略号 | 控制台隐藏过的文本不能用于请求。请使用创建时保存的完整副本 |
| 含多条内容、内部空白或异常字符 | 清空输入框后，重新粘贴完整的一条，避免复制说明文字或多行配置 |
| 未识别前缀或工作区密钥 | 请按[官方密钥类型](https://docs.qwencloud.com/api-reference/preparation/api-key)确认复制的是新加坡 Token Plan 栏的专属密钥。不要手工补前缀 |
| HTTP 401/403 | 已到达服务端，请分别核对密钥是否有效、所选模型是否有权限 |

<a id="effort"></a>
## 按模型调节推理强度

在输入框下方点 **Auto** 选择具体模型，再点 **推理强度**。桌面和侧栏也能在设置中调整。选择即时保存，下一条任务生效。每个模型都有自己的记录，桌面和侧栏独立保存。服务端可能因套餐和模型版本限制部分选项。

| 个人版模型 | 可选强度 | 关闭思考 |
| --- | --- | --- |
| `auto` | 平台路由，不发送思考参数 | 由平台决定 |
| `qwen4-max`、`qwen4-35b-a3b` | 低 / 高 / 超高 | 可以 |
| `qwen3.8-max`、`qwen3.8-flash`、`qwen3.6-flash` | 低 / 中 / 超高 | 可以 |
| `qwen3.7-max`、`qwen3.7-plus` | 低 / 中 / 高 / 最高，使用下方预算 | 可以 |
| `glm-5.4`、`glm-5.3` | 低 / 高 / 最高 | 不可以 |
| `glm-5.2`、`deepseek-v4-pro` | 高 / 最高 | 可以 |
| `deepseek-v4-pro-0813`、`deepseek-v4-flash-0731`、`deepseek-v4.1-flash`、`deepseek-v4.1-flash-1017`、`deepseek-v4.1-flash-1214` | 低 / 高 / 最高 | 可以 |

「跟随模型」省略思考参数。「开启思考」显式开启，但把强度交给模型。选定具体档位时，应用使用 `low`、`medium`、`high`、`xhigh` 或 `max` 中的对应值。服务端视为同一强度的别名合并为一档。

**Qwen3.7** 使用客户端预设的 `thinking_budget`。低、中、高、最高分别限制为 4,096、16,384、65,536 和 262,144 个思考 tokens。预算与单次输出上限分开设置，不表示实际消耗，也不保证模型会用完。这些预设不与 `reasoning_effort` 同时发送。

[个人套餐模型清单](https://docs.qwencloud.com/token-plan/personal/token-plan-personal-overview) · [Chat Completions 参数](https://docs.qwencloud.com/api-reference/chat/openai-chat) · [思考模式](https://docs.qwencloud.com/developer-guides/text-generation/thinking)

![Qwen4 Max 推理强度](images/effort.png)

## 编辑项目

点击 **选择文件夹** 并检查左侧显示的项目路径。举例来说，可以从这条任务开始。

> 请读项目说明和测试目录，列出启动入口、运行测试的方法，以及最值得补充的一条测试。先不要改代码。

| 权限 | 可用操作 |
| --- | --- |
| 仅对话 | 只发送问题和会话正文，没有项目工具 |
| 只读分析 | 逐次确认目录列表、文本搜索、按行读取和提问 |
| 逐项确认 | 另可确认新建文件、精确替换和执行命令 |
| YOLO | 在当前对话自动读写文件、搜索和执行命令，模型提问仍需本人回答 |

### 仅本次对话开启 YOLO

先选择一个可信的项目文件夹，再点输入框旁的 **逐项确认 → YOLO**，检查项目路径和风险，点击 **仅本次对话开启 YOLO**。侧栏使用同样的入口，先跟随当前 Harness 项目。打开开关本身不会发送任务。只有你主动发送任务，模型才会运行。

开启后会显示 **YOLO · 自动执行**，工具记录带有 YOLO 标记。执行命令可以访问项目之外的文件和网络。文件工具仍会过滤敏感路径并检查写入条件，命令不受这些限制。建议先提交或备份重要改动。点停止可中止本轮后续操作，已经产生的更改不会回滚。

随时可在空闲时切换回「逐项确认」。新建或切换对话、导入记录、更换项目或重启后，YOLO 自动关闭。切换模型或主题不会中断同一对话的授权。主聊天工具不具备开启 YOLO 的权限。

![YOLO 项目确认](images/yolo.png)

### 逐项确认

工具操作卡会给出路径、文本差异或命令。请检查内容后点 **仅允许这次**，或点 **拒绝**。你批准的操作结果会发给模型。收起确认卡后，可从输入框下方重新打开。**停止本轮** 可中断等待和后续操作，之前已经写入的内容不会自动回滚。

![审批](images/approval.png)

文件工具限定在所选项目内，过滤常见敏感路径，支持 1 MiB 以内的 UTF-8 文本。新建文件需要已有父目录，替换要求原文唯一匹配。若审批期间目标内容发生变化，客户端放弃替换。**命令使用本机用户权限**，可访问项目以外的文件、程序和网络，不受文件工具的路径限制。确认前请核对完整命令。

## 记录和导入

左侧列出当前项目的记录，可按标题、模型或最近正文摘要筛选。点击记录继续原对话。点击标题旁的菜单可置顶、改名、导出或删除。项目菜单中的 **无项目对话** 可以重新查看没有绑定文件夹的记录。

**导入 Qwen Code** 先选择与原会话相同的项目，点击左侧导入按钮，核对来源、时间、ID 和问题摘要，再点 **导入并继续**。本地导入不会发送请求。在新副本里发出下一条消息时，历史问答才会作为上下文发送。导入不会继续原 CLI 的进程、工具状态、审批或分支写入。CLI 日志改变后需要重新预览。

会话正文和操作摘要保存在本地。工具详情只在当前会话打开时显示，重新打开后不再保留。Markdown 导出只包括问答正文与基本统计，不覆盖已经存在的文件。导出和分享前请检查文字中的私密信息。

## 用量

点击左下角的 **Token Plan**。输入和输出 token 只统计本端当前会话。官方以 Credits 结算，不同比例会随模型与功能变化。[查看官网实际消耗和重置时间](https://home.qwencloud.com/analytics/token-plan/individual?region=ap-southeast-1)。

![用量](images/usage.png)

桌面端预填个人 Pro 标准月额度 200,000 Credits，实际额度可按控制台改写。手动填入已用值并保存可记录本次快照。没有记录时不展示推算的余额。手动清空只改变本机显示，不影响官方账单。

- **每轮最多请求** 默认为 12。模型需要工具时，一轮交互可能包含多次请求。
- **单次输出上限** 默认为 8,192 tokens。服务端还有各自的上下文与输出限制。
- **每个会话暂停阈值** 默认关闭。启用后用会话已报告的输入与输出之和判断。达到阈值或有请求缺少用量时，会暂停后续请求。正在进行的请求可能超过阈值。这项设置不能强制限制服务端 Credits。

## 常见情况

| 现象 | 建议 |
| --- | --- |
| HTTP 401 | 检查密钥属于新加坡个人 Token Plan、没有重置或过期 |
| HTTP 403 或模型不可用 | 检查订阅和模型权限，尝试 Auto |
| 429 提示额度耗尽 | 请到官方用量页核对额度和重置时间 |
| 429 提示请求频繁 | 减少并发，稍后再试 |
| 网络中断 | 核对已经完成的操作，按需继续。客户端不会自动重发 |
| Harness 桌面端提示仅限本机所有者 | 退出 Harness，更新到 v0.2.2 的完整插件目录，再重新启动。仍需使用本人已登录的本机窗口。无需修改全局网络或安全设置 |
| 另一窗口已切换会话 | 回到目标 Harness 主聊天，重新跟随项目并核对路径 |
| 未检测到 CLI 会话 | 确认选择的是原始项目目录，日志未移动或删除，且包含可见问答 |
| 系统阻止运行 | 核对发布页、文件哈希与本机应用控制要求。Mac 版未经公证，Windows 版没有发布者签名 |

## 快捷键与本地文件

| Mac | Windows | 功能 |
| --- | --- | --- |
| ⌘ N | Ctrl + N | 新对话 |
| ⌘ O | Ctrl + O | 选择项目 |
| ⌘ B | Ctrl + B | 显示或隐藏侧栏 |
| ⌘ , | Ctrl + , | 打开设置 |
| Enter / Shift + Enter | Enter / Shift + Enter | 发送 / 换行 |
| Esc | Esc | 关闭弹窗 |

桌面设置中的「打开应用数据目录」可以定位数据。Mac 默认目录为 `~/Library/Application Support/com.JiashengFu.LightQwenCloud/desktop`，Windows 默认目录为 `%LOCALAPPDATA%\JiashengFu\LightQwenCloud\data\desktop`，Harness 为同级的 `harness`。删除记录请使用会话菜单。卸载程序时若要保留历史，请先导出或备份。
