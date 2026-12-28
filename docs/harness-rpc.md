# Harness 本地消息协议

宿主在用户电脑上与原生 qwen-panel 子进程通过标准输入输出交换单行 JSON。客户端只向同源 `/plugins/dsh-light-qwen-cloud/rpc` 发送 JSON POST。宿主分配 id。在子进程响应中按 id 配对。通信不使用额外监听端口。

## 连接方式

所有请求都通过 Harness 的 `auth: required` 路由，由宿主提供有效的 owner 身份。插件继续验证本机回环连接、POST、JSON 类型及 128 KiB 限制。客户端标记仅区分传输方式，不能代替身份验证。

- Web 使用 `x-light-qwen: 1`，要求浏览器 Origin 和 Host 对应同一回环地址与监听端口。
- 自 v0.2.1 起，[Harness 桌面版](https://github.com/deepseek-ai/deepseek-harness/blob/master/apps/desktop/README.md) 的 `dsh-app://app` 渲染窗口使用 `x-light-qwen: desktop-v1`。Electron 在转发前校验页面来源，再移除浏览器的 Origin 和 Sec-Fetch-Site。插件仅在有父进程 IPC 连接的 Electron 宿主内接受该转发形式，要求 Host 与本机监听地址和端口完全一致。普通 Web 宿主不接受缺少 Origin 的请求。

## 侧栏动作

除了 state、workspace 和宿主专用 tool 以外，每次写操作都要附上快照的 conversationId 和 sessionId，分别使用 expectedConversationId 和 expectedSessionId 字段。未绑定时后者为空字符串。会话已切换时拒绝操作，避免多个窗口之间误发。

| action | 其他字段 | 用途 |
|---|---|---|
| state | 无 | 取当前快照。面板可见时轮询。 |
| workspace | sessionId 字符串 | 宿主解析为 path 字符串和 sessionId 传给子进程。每次需要跟随当前项目时调用，重复传同一项目不会清空会话。 |
| key | value 字符串，规范化后至多 4096 字节 | 只在当前进程使用。空字符串清除。前端与原生助手使用相同的本地校验。 |
| configure | model 字符串或 mode 字符串或 thinking 字符串或 share 布尔值，都是可选字段。不能用 configure 开启 YOLO | 配置个人套餐。share 表示允许绑定会话的主聊天读取当前对话正文，默认关闭。 |
| new | 无 | 当前项目新建会话。 |
| resume | conversationId 字符串 | 选择当前项目的本机记录。 |
| enable_yolo | confirmed 必须为 true | 先核对项目并确认风险。要求非空的绑定会话，授权仅限当前对话。 |
| send | text、expectedMode 字符串 | 用户在面板主动发送时携带当前显示的权限模式。YOLO 不能省略 expectedMode，权限不符时拒绝。 |
| interrupt | 无 | 停止。 |
| decide | approvalId 字符串、allow 布尔值、answer 字符串 | 允许一次、回复提问或拒绝。 |
| clear_draft | draftId 字符串 | 用户已接收或放弃来自工具的草稿。 |

成功响应示例（省略宿主配对用的数字 id）。`revision` 递增，轮询时忽略过期响应。空字符串指无内容。模型列表由助手进程提供。mode 可选 Chat、Read、Review。只有单独调用 enable_yolo 后才会出现 Yolo。thinking 使用快照 thinkingOptions 中当前模型允许的 value。候选有 Default、On、Off、Low、Medium、High、XHigh 和 Max。thinkingHint 解释当前模型的限制，切换模型会恢复上次选择。问题 approval.question 为 true 时需用户填非空 answer。普通决定 answer 可省略。

```json
{
 "ok":true,
 "snapshot":{
    "revision":4, "project":"D:\\demo","sessionId":"host-abc",
    "configured":true,"source":"环境变量",
    "models":["auto","qwen4-max"],"model":"auto","mode":"Review","thinking":"Default","share":false,
    "thinkingOptions":[{"value":"Default","label":"跟随模型","description":"使用服务端默认设置"}],
    "thinkingHint":"Auto 由平台路由。请先选择具体模型，再调节推理强度。",
    "busy":false,"status":"就绪",
    "conversationId":"uuid","title":"新对话",
    "messages":[{"role":"user","text":"你好","at":1798000000000},{"role":"assistant","text":"你好","at":1798000000000}],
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
