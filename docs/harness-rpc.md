# Harness 本地消息协议

宿主在用户电脑上与原生 qwen-panel 子进程通过标准输入输出交换单行 JSON。客户端只向同源 `/plugins/dsh-light-qwen-cloud/rpc` 发送 JSON POST。宿主分配数字 id，在子进程响应中按 id 配对。提示模板自己的 id 在管道中改用 `templateId` 传递，由助手还原。单行请求不超过 160 KiB。通信不使用额外监听端口。

同一份本机记录只允许一个助手使用。另一个助手占用时，请求返回可显示的错误，助手每秒至多重新尝试一次，对方退出后自动恢复。

## 连接方式

所有请求都通过 Harness 的 `auth: required` 路由，由宿主提供有效的 owner 身份。插件继续验证本机回环连接、POST、JSON 类型及 128 KiB 限制。客户端标记仅区分传输方式，不能代替身份验证。

- Web 使用 `x-light-qwen: 1`，要求浏览器 Origin 和 Host 对应同一回环地址与监听端口。
- 自 v0.2.1 起，[Harness 桌面版](https://github.com/deepseek-ai/deepseek-harness/blob/master/apps/desktop/README.md) 的 `dsh-app://app` 渲染窗口使用 `x-light-qwen: desktop-v1`。Electron 在转发前校验页面来源，再移除浏览器的 Origin 和 Sec-Fetch-Site。插件仅在有父进程 IPC 连接的 Electron 宿主内接受该转发形式，要求 Host 与本机监听地址和端口完全一致。普通 Web 宿主不接受缺少 Origin 的请求。

## 侧栏动作

除了 `state`、`workspace` 和宿主专用 `tool` 以外，每个动作（包括只读查询）都要附上快照的 `conversationId` 和 `sessionId`，分别使用 `expectedConversationId` 和 `expectedSessionId` 字段。未绑定时后者为空字符串。会话已切换时拒绝操作，避免多个窗口之间误发。

宿主逐个动作核对字段名、类型和长度，多余字段、缺少必填字段或类型不符一律返回 400。未注明的字符串不超过 512 字节，行号从 1 开始，整数不超过 2^53 − 1。与设置有关的取值范围由助手检查，并返回可显示的说明。

| action | 其他字段 | 用途 |
|---|---|---|
| state | 可选 `ifVersion` | 返回快照。版本匹配时只返回 `{"ok":true,"unchanged":true}`。 |
| scope | `scope` | 按对话选择 `All`、`Recent12`、`Recent8`、`Recent4` 或 `Current`。 |
| favorite | `model` | 切换具体模型的星标。 |
| fork | `index`、`expectedVersion` | 用快照消息的原始非负索引创建分支。源消息必须是有效问答，版本必须匹配。 |
| retry | `expectedMode`、`expectedScope`、`expectedVersion`（均必填） | 重发上一条问题。守卫字段与 send 相同，任一不符即拒绝。上一轮没有产生内容时不会重复记录问题。 |
| pin | `conversationId` | 置顶或取消置顶当前项目内的记录。 |
| rename | `conversationId`、`title` | 修改当前项目内的名称，1 到 80 个字符。 |
| undo_edit | `editId`、`confirmed: true` | 空闲时确认按 LIFO 顺序撤销当前对话最近一次内置修改，包括替换文本和新建文件（最多保留 16 步）。要求允许写入，且文件在修改后没有变化。 |
| workspace | sessionId 字符串 | 宿主解析为 path 字符串和 sessionId 传给子进程。每次需要跟随当前项目时调用，重复传同一项目不会清空会话。 |
| key | value 字符串，不超过 4096 字节，`save` 可选布尔值 | 默认只用于本次进程。`save: true` 时宿主先向助手查询状态，仅当快照的 `canPersistKey` 为 true 才转发，否则返回 409。空字符串清除当前密钥和已保存的密钥。任何响应都不含密钥。 |
| configure | model、mode、thinking、share、`maxRounds`、`maxOutput`、`tokenStop`、`commandTimeoutSecs`、`autoRetry`、`loadProjectInstructions`、`customInstructions`、`creditUsed`、`creditLimit`（至少一项）。不能用 configure 开启 YOLO | 配置个人套餐与高级参数。数值为非负整数，`customInstructions` 不超过 8 KiB，`creditUsed` 为 null 时清除记录。`autoRetry` 只在服务拒绝开始处理时重发，最多 3 次。 |
| detach_project | 无 | 解除当前项目绑定，开始无项目的新对话，权限改为仅对话。 |
| delete | `conversationId` | 删除当前项目内的指定本机记录。侧栏先请用户确认。 |
| export_markdown | 可选 `conversationId` | 导出脱敏 Markdown 文本与建议文件名。 |
| import_list / import_run | 无 / `index` | 列出当前项目的 Qwen Code 本机会话，再按最近一次列表中的序号导入副本。 |
| browse_files | 可选 `query`（256 字节内）、`limit`（1 到 500） | 按文件名或通配符列出项目内的文本文件，返回 `files`。 |
| file_preview | `path`，可选 `first`、`last` | 预览一段原文，至多 500 行，返回 `path`、`totalLines`、`first`、`last`、`content`。 |
| file_excerpt | `path`，可选 `first`、`last`、`draft` | 生成带文件名和行号的引用文本，返回 `text`。不会发送任务。 |
| git_status | 可选 `path`、`staged` | 返回 `git` 摘要与 `diff` 文本，无法生成差异时返回 `diffError`。不在仓库中或 Git 查询失败时 `git` 为 null。 |
| save_draft | `text`（64 KiB 内） | 按会话在助手内存中保存未发送的草稿，只返回 `{"ok":true}`，不改变版本。空文本清除，含密钥时不保存。新对话尚无消息时，草稿按项目保存，留给同一项目的下一个新对话。发送成功后自动清除，助手退出后失效。 |
| template_save / template_delete | `name`、`text`（8 KiB 内）、可选 `id` / `id` | 新增、修改或删除提示模板。 |
| new | 无 | 当前项目新建会话。 |
| resume | conversationId 字符串 | 选择当前项目的本机记录。 |
| enable_yolo | confirmed 必须为 true | 先核对项目并确认风险。要求非空的绑定会话，授权仅限当前对话。 |
| send | `text`、`expectedMode`、`expectedScope`、`expectedVersion` | 新客户端提交时携带可见的权限、历史范围和版本。任一不符即拒绝，禁止自动重发。只有 Git 摘要更新时，原来的版本仍然有效。旧客户端可省略范围和版本，YOLO 必须携带权限。 |
| interrupt | 无 | 停止。 |
| acknowledge_usage | 无 | 用户已核对缺少用量的请求。会话设有阈值时，确认后才能继续。 |
| decide | approvalId 字符串、allow 布尔值、可选 answer（8 KiB 内） | 允许一次、回复提问或拒绝。拒绝时 answer 作为原因告知模型。 |
| clear_draft | draftId 字符串 | 用户已接收或放弃来自工具的草稿。 |

`path` 只接受项目内的相对路径。宿主拒绝绝对路径、盘符、`..` 和控制字符，助手再次核对，并拒绝链接和受保护的文件。浏览本机目录的 `browse_dirs` 只供 Antigravity MCP App 使用（可带 `typed: true`，路径不存在时返回错误；Windows 盘符的上一级是 `::drives`），Harness 宿主拒绝此动作，项目目录始终由宿主提供。

`browse_files`、`file_preview`、`file_excerpt`、`git_status`、`export_markdown` 和 `import_list` 只返回各自的数据，不含快照，也不改变版本。侧栏让这些查询与状态轮询并行，只显示最近一次查询的结果。

`version` 是助手实例和当前修订号组成的不透明字符串。助手先处理工作线程事件，再检查版本。切换工作区、收到回复或审批、修改配置以及重启都会使旧版本失效。没有变化的回执不包含快照，客户端继续使用上一次快照。

`messages` 最多保留最近 250 条原始消息，正文和详情的 UTF-8 字节合计不超过 450,000，截断时另加提示。单条正文显示至多 65,536 个字符，详情为 4,000。每条实际消息的 `index` 始终指向完整记录。`context` 在完整记录上统计，`start` 为历史起点，`included` 与 `available` 按可见问答条数计算，`bytes` 不含未发送的草稿。`history` 最多包含 200 条摘要。

分支动作成功时，顶层的 `editorText` 仅在这一条响应中交给编辑器，新快照的 `branchOf` 指向来源对话。搜索、引用和分支均不发起模型调用。`undo` 是反向差异卡，完整文件副本只留在当前助手的内存中。`turnReport` 是上一轮的本机用量说明，旧记录中可为空。主聊天工具无权调用上述侧栏写动作。

v0.4.0 快照新增字段：`projects`、`canPersistKey`、`thinkingByModel`、`savedDraft`、`undoCount`、`commandTimeoutSecs`、`maxRounds`、`maxOutput`、`tokenStop`、`loadProjectInstructions`、`customInstructions`、`creditUsed`、`creditLimit`、`creditUpdated`、`templates`、`projectInstructions`、`git`、`lastPrompt`、`usage.cached`、`context.estTokens` 及每条消息的 `reasoning`。

Antigravity MCP App 通过 `_meta.ui.visibility = ["app"]` 专用工具 `qwen_panel_rpc` 复用同一套协议，详见 [docs/antigravity.md](antigravity.md)。

v0.5.0 快照新增 `autoRetry`、`maxOutputLimit`（单次输出上限的最大值）、`plans`（套餐名称与每月 Credits），消息新增 `reply`（回合中对提问的回答）。Harness 侧栏开始使用上述字段和对应动作。`savedDraft` 是当前会话保存的草稿，仅在侧栏首次打开该会话时填入输入框。`git` 来自后台查询，尚未查到或项目不在仓库中时为 null。`lastPrompt` 为最近一条问题，至多 4,000 个字符，可供 retry 前核对。

宿主只把固定名单内的环境变量交给助手，其中包括 `HTTPS_PROXY`、`HTTP_PROXY`、`ALL_PROXY`、`NO_PROXY` 及其小写形式，以及导入 Qwen Code 会话时使用的 `QWEN_HOME`。助手运行的命令使用单独的名单，不会得到代理设置和密钥。

成功响应示例（省略宿主配对用的数字 id）。`revision` 递增，轮询时忽略过期响应。空字符串指无内容。模型列表由助手进程提供。mode 可选 Chat、Read、AutoRead、Review。只有单独调用 enable_yolo 后才会出现 Yolo。thinking 使用快照 thinkingOptions 中当前模型允许的 value。候选有 Default、On、Off、Low、Medium、High、XHigh 和 Max。thinkingHint 解释当前模型的限制，切换模型会恢复上次选择。问题 approval.question 为 true 时需用户填非空 answer。普通决定 answer 可省略。

```json
{
 "ok":true,
 "snapshot":{
    "version":"instance-4","revision":4, "project":"D:\\demo","sessionId":"host-abc",
    "configured":true,"source":"环境变量",
    "models":["auto","qwen4-max"],"model":"auto","mode":"Review","thinking":"Default","share":false,
    "thinkingOptions":[{"value":"Default","label":"跟随模型","description":"使用服务端默认设置"}],
    "thinkingHint":"Auto 由平台路由。请先选择具体模型，再调节推理强度。",
    "busy":false,"status":"就绪",
    "conversationId":"uuid","title":"新对话",
    "scope":"All","context":{"start":0,"available":2,"included":2,"bytes":12},
    "branchOf":null,"undo":null,"turnReport":null,"favorites":[],
    "messages":[{"index":0,"role":"user","text":"你好","at":1798000000000},{"index":1,"role":"assistant","text":"你好","at":1798000000000}],
    "usage":{"input":0,"output":0,"requests":0,"unreported":0},
    "history":[{"id":"uuid","title":"会话标题","updated":1798000000000,"pinned":false,"model":"auto","messages":2,"total":0,"snippet":"摘要"}],
    "draft":"","draftId":"","openSeq":0,"approval":null
 }
}
```
角色为 user、assistant、notice、tool，tool 可以有 detail 字符串。工作中最后一条 assistant 由宿主逐步更新。`project` 和 `sessionId` 均可为空字符串。主聊天的 qwen_open 和 qwen_draft 成功时 openSeq 递增，输入区开关可在后台低频轮询以打开面板。`approval` 非空示例如下。

```json
{"id":"uuid","tool":"run_command","label":"运行 PowerShell","preview":"完整命令","question":false,"can_run":true}
```

失败响应 `{"ok":false,"error":"可直接显示的错误"}`。主聊天工具专用 action 为 tool，参数为 name、sessionId 和 text。工具名为 qwen_open、qwen_status、qwen_draft、qwen_read、qwen_interrupt，只有 qwen_draft 需要 text。返回 `{"ok":true,"text":"..."}`。侧栏网页不得调用 tool，主聊天不能调用侧栏动作。
