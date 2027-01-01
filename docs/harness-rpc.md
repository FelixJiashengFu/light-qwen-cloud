# Harness 本地消息协议

宿主在用户电脑上与原生 qwen-panel 子进程通过标准输入输出交换单行 JSON。客户端只向同源 `/plugins/dsh-light-qwen-cloud/rpc` 发送 JSON POST。宿主分配 id。在子进程响应中按 id 配对。通信不使用额外监听端口。

## 连接方式

所有请求都通过 Harness 的 `auth: required` 路由，由宿主提供有效的 owner 身份。插件继续验证本机回环连接、POST、JSON 类型及 128 KiB 限制。客户端标记仅区分传输方式，不能代替身份验证。

- Web 使用 `x-light-qwen: 1`，要求浏览器 Origin 和 Host 对应同一回环地址与监听端口。
- 自 v0.2.1 起，[Harness 桌面版](https://github.com/deepseek-ai/deepseek-harness/blob/master/apps/desktop/README.md) 的 `dsh-app://app` 渲染窗口使用 `x-light-qwen: desktop-v1`。Electron 在转发前校验页面来源，再移除浏览器的 Origin 和 Sec-Fetch-Site。插件仅在有父进程 IPC 连接的 Electron 宿主内接受该转发形式，要求 Host 与本机监听地址和端口完全一致。普通 Web 宿主不接受缺少 Origin 的请求。

## 侧栏动作

除了 `state`、`workspace`、`browse_dirs` 和宿主专用 `tool` 以外，每次写操作都要附上快照的 `conversationId` 和 `sessionId`，分别使用 `expectedConversationId` 和 `expectedSessionId` 字段。未绑定时后者为空字符串。会话已切换时拒绝操作，避免多个窗口之间误发。

| action | 其他字段 | 用途 |
|---|---|---|
| state | 可选 `ifVersion` | 返回快照。版本匹配时只返回 `{"ok":true,"unchanged":true}`。 |
| scope | `scope` | 按对话选择 `All`、`Recent12`、`Recent8`、`Recent4` 或 `Current`。 |
| favorite | `model` | 切换具体模型的星标。 |
| fork | `index`、`expectedVersion` | 用快照消息的原始非负索引创建分支。源消息必须是有效问答，版本必须匹配。 |
| pin | `conversationId` | 置顶或取消置顶当前项目内的记录。 |
| rename | `conversationId`、`title` | 修改当前项目内的名称，1 到 80 个字符。 |
| undo_edit | `editId`、`confirmed: true` | 空闲时确认按 LIFO 顺序撤销当前对话最近一次内置单次或批量文本替换（最多保留 16 步）。要求允许写入，且目标仍与替换后的文件一致。 |
| workspace | sessionId 字符串 | 宿主解析为 path 字符串和 sessionId 传给子进程。每次需要跟随当前项目时调用，重复传同一项目不会清空会话。 |
| key | value 字符串，`save` 可选布尔值 | `save` 仅在宿主支持持久化存储时允许（如 `light-qwen-mcp` 隔离钥匙串），桌面/DSH 默认仅内存。空字符串清除。 |
| configure | model、mode、thinking、share、`maxRounds`、`maxOutput`、`tokenStop`、`commandTimeoutSecs`、`loadProjectInstructions`、`customInstructions`、`creditUsed`、`creditLimit`（均可选）。不能用 configure 开启 YOLO | 配置个人套餐与高级参数。`mode` 新增 `AutoRead`（读自动 · 写确认）。 |
| detach_project | 无 | 解除当前项目绑定，切回无项目仅对话状态。 |
| delete | `conversationId` | 删除当前项目内的指定本机记录。 |
| export_markdown | 可选 `conversationId` | 导出脱敏 Markdown 文本与建议文件名。 |
| import_list / import_run | 无 / `index` | 发现并导入当前项目的 Qwen Code 本机会话副本。 |
| browse_files / file_preview / file_excerpt | `query`,`limit` / `path`,`first`,`last` / `path`,`first`,`last`,`draft` | 安全浏览项目文件、行预览与生成引用草稿。 |
| git_status | 可选 `path`、`staged` | 查询 Git 分支与差异文本。 |
| browse_dirs | 可选 `path` | 安全浏览本机目录（无须绑定项目）。 |
| save_draft | `text` | 在内存中按会话缓存编辑草稿（拒收疑似密钥与超长文本）。 |
| template_save / template_delete | `id`(可选),`name`,`text` / `id` | 管理快捷提示模板。 |
| new | 无 | 当前项目新建会话。 |
| resume | conversationId 字符串 | 选择当前项目的本机记录。 |
| enable_yolo | confirmed 必须为 true | 先核对项目并确认风险。要求非空的绑定会话，授权仅限当前对话。 |
| send | `text`、`expectedMode`、`expectedScope`、`expectedVersion` | 新客户端提交时携带可见的权限、历史范围和版本。任一不符即拒绝，禁止自动重发。旧客户端可省略范围和版本，YOLO 必须携带权限。 |
| interrupt | 无 | 停止。 |
| decide | approvalId 字符串、allow 布尔值、answer 字符串 | 允许一次、回复提问或拒绝。 |
| clear_draft | draftId 字符串 | 用户已接收或放弃来自工具的草稿。 |

`version` 是助手实例和当前修订号组成的不透明字符串。助手先处理工作线程事件，再检查版本。切换工作区、收到回复或审批、修改配置以及重启都会使旧版本失效。没有变化的回执不包含快照，客户端继续使用上一次快照。

`messages` 最多保留最近 250 条原始消息，正文和详情的 UTF-8 字节合计不超过 450,000，截断时另加提示。单条正文显示至多 65,536 个字符，详情为 4,000。每条实际消息的 `index` 始终指向完整记录。`context` 在完整记录上统计，`start` 为历史起点，`included` 与 `available` 按可见问答条数计算，`bytes` 不含未发送的草稿。`history` 最多包含 200 条摘要。

分支动作成功时，顶层的 `editorText` 仅在这一条响应中交给编辑器，新快照的 `branchOf` 指向来源对话。搜索、引用和分支均不发起模型调用。`undo` 是反向差异卡，完整文件副本只留在当前助手的内存中。`turnReport` 是上一轮的本机用量说明，旧记录中可为空。主聊天工具无权调用上述侧栏写动作。

v0.4.0 快照新增字段：`projects`、`canPersistKey`、`thinkingByModel`、`savedDraft`、`undoCount`、`commandTimeoutSecs`、`maxRounds`、`maxOutput`、`tokenStop`、`loadProjectInstructions`、`customInstructions`、`creditUsed`、`creditLimit`、`creditUpdated`、`templates`、`projectInstructions`、`git`、`lastPrompt`、`usage.cached`、`context.estTokens` 及每条消息的 `reasoning`。

v0.5.0 新增：快照字段 `maxOutputLimit`（单次输出上限的最大值）、`plans`（套餐名称与每月 Credits），消息字段 `reply`（回合中对提问的回答）。动作 `acknowledge_usage` 确认缺少用量的请求，`browse_dirs` 可带 `typed: true`，路径不存在时返回错误，结果另有 `selectable` 和 `more`，Windows 盘符的上一级是 `::drives`。`git_status` 另有 `diffError`。

Antigravity MCP App 通过 `_meta.ui.visibility = ["app"]` 专用工具 `qwen_panel_rpc` 复用同一套协议，详见 [docs/antigravity.md](antigravity.md)。

成功响应示例（省略宿主配对用的数字 id）。`revision` 递增，轮询时忽略过期响应。空字符串指无内容。模型列表由助手进程提供。mode 可选 Chat、Read、Review。只有单独调用 enable_yolo 后才会出现 Yolo。thinking 使用快照 thinkingOptions 中当前模型允许的 value。候选有 Default、On、Off、Low、Medium、High、XHigh 和 Max。thinkingHint 解释当前模型的限制，切换模型会恢复上次选择。问题 approval.question 为 true 时需用户填非空 answer。普通决定 answer 可省略。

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
