# Light QwenCloud 侧栏

这里的 Rust 代码编译到 WebAssembly。Harness 自带的 React 仅负责在输入区和右侧标签页创建挂载点。图标与插件清单共用 [icon.svg](../package/icon.svg)，面板的布局、事件、草稿和数据更新由本目录维护。

- [binding.rs](src/binding.rs) 注册 `conversation.input.left` 和 `sidebar.right.pane.tab`，卸载时释放面板和主题样式。
- [runtime.rs](src/runtime.rs) 仅访问同源的 Harness [本机消息接口](../../docs/harness-rpc.md)。浏览器只与插件宿主通信，不直接请求模型。
- [view.rs](src/view.rs) 处理用户操作。草稿按主聊天、项目和会话隔离，停顿片刻后交给助手在内存中保存，关闭侧栏不会丢失。含密钥的文字不会保存。加入主聊天提供的草稿不会发送任务。
- [model.rs](src/model.rs) 绑定写入动作的会话编号。打开其他窗口后，旧窗口仍在显示的按钮不能直接操作已经切换的会话。
- [template.rs](src/template.rs) 对会话与工具文本做转义，支持代码块和复制操作。远程内容不会作为 HTML 运行。
- [workspace.rs](src/view/workspace.rs) 负责侧栏内搜索、跳转、引用、分支与上下文摘要。分支操作使用助手提供的原始索引和版本号，避免从截断的显示列表推断位置。
- [project.rs](src/view/project.rs) 显示项目文件和 Git 改动，[library.rs](src/view/library.rs) 管理会话导出、导入、删除和提示模板，[settings.rs](src/view/settings.rs) 处理需要点按钮保存的设置。用户改过的字段不会被轮询覆盖。
- [keep.rs](src/view/keep.rs) 在重绘后恢复焦点、展开状态、代码折行和滚动位置。焦点不会从一张审批卡转到下一张，避免连续按键误批准。
- 文件预览、Git 差异等查询与轮询并行，不阻塞操作，只采用最近一次的结果。
- 客户端在状态轮询时带上上一次的版本。没有变化时省略完整快照，不重绘消息区。输入框失焦可能同步触发另一个事件，事件处理器允许嵌套调用。

## 从仓库根目录构建

准备 Rust 稳定版、`wasm32-unknown-unknown` 目标和 `wasm-bindgen-cli 0.2.130`。运行下列命令可单独验证客户端。

```sh
cargo test --manifest-path harness/client/Cargo.toml --locked
cargo clippy --manifest-path harness/client/Cargo.toml --locked --target wasm32-unknown-unknown -- -D warnings
cargo run --manifest-path harness/pack/Cargo.toml --locked -- --client-only
```

[打包器](../pack/src/main.rs) 把 Wasm 和自动生成的加载绑定写入 `dist/dsh-light-qwen-cloud/lib/client.js`。生成物供 Harness 加载，单独构建客户端不会更新插件压缩包。
