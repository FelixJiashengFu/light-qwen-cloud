# 构建桌面版与 Harness 插件

桌面应用和插件可独立发版。桌面包版本来自根项目的 Cargo 元数据，插件包版本来自 `harness/package/package.json`，须与打包器版本一致。v0.2.1 只更新了插件。v0.2.2 同步更新原生应用、助手与插件，确保两种套餐前缀使用相同的本地处理规则。

v0.4.0 的桌面、Antigravity MCP App、Wasm 和助手统一使用 `0.4.0`。打包 `--antigravity` 时会自动构建并签名 `light-qwen-mcp`（macOS 通用 `arm64` + `x86_64`），并在临时目录运行离线 JSON-RPC 烟雾测试（覆盖 `initialize`、`tools/list`、`resources/read`、`qwen_open`/`models`/`status`/`draft`/`read`、`AutoRead`、`Recent8`、收藏、YOLO 复位与过期窗口拒绝）。更完整的验证方法见[性能测试](../../docs/performance.md)与 [Antigravity 说明](../../docs/antigravity.md)。

## 单架构插件

在项目根目录运行。构建使用 Rust 2024 和 Cargo 的 `trim-paths` 功能，在 Rust 1.101 上验证。安装 WebAssembly 目标与匹配版本的 wasm-bindgen CLI。已有匹配版本时可省略安装。

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo build --locked --release --bin qwen-panel
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --archive-only
```

最后一步构建 Rust 宿主和侧栏，生成适用于当前系统的 ZIP，文件名为 `dist/dsh-light-qwen-cloud-v<版本>-<系统>-<架构>.zip`。构建器在临时目录运行原生助手，检查项目绑定、草稿、正文共享限制、推理强度、YOLO 退出、过期窗口拒绝和正常退出。随后回读归档，逐个核对文件内容。此测试不发模型请求。

| 参数 | 产物 |
| --- | --- |
| `--antigravity` | 构建并打包 Antigravity 原生插件 + MCP App（`dist/light-qwen-cloud-antigravity/` 与 `dist/antigravity-light-qwen-cloud-v<版本>-<系统>-<架构>.zip`），不需要 Wasm 或 `wasm-bindgen`。macOS 上自动构建通用 `arm64` + `x86_64` 二进制并执行离线 MCP 协议检查。 |
| `--desktop` | macOS 自动构建并打包通用 DMG。Windows x64 先在项目根运行 `cargo build --locked --release --bins`，再打包桌面 ZIP。 |
| `--macos` | 仅在 macOS 使用，生成通用桌面 DMG 与通用插件 ZIP。不会替换已安装的插件目录。 |
| 无参数 | 正式 ZIP 与 `dist/dsh-light-qwen-cloud` 可安装目录。替换文件前请关闭正在使用此目录的 Harness。 |
| `--archive-only` | 正式 ZIP，使用临时目录组装，适合同时调试已安装的插件。 |
| `--debug-helper` | 调试 ZIP 和可安装目录，要求先在根目录执行 `cargo build --locked --bin qwen-panel`。 |
| `--host-only` | 仅更新可安装目录中的宿主绑定与对应 Wasm。 |
| `--client-only` | 仅更新可安装目录中的侧栏模块。 |

宿主使用 wasm-bindgen 的 Node.js 目标，侧栏使用 no-modules 目标。Harness 的模块装载器接受单个浏览器脚本，打包器将 WebAssembly 字节和同步初始化调用放入生成的绑定文件。不要手工编辑生成文件。需要指定 CLI 位置时，将 `WASM_BINDGEN` 设为可执行文件绝对路径。

## Mac 通用发行包

在 macOS 13 或更高版本上安装 Xcode 命令行工具与 Rust 1.101。仅构建桌面版时，只需要前两个 Rust 原生目标，不需要 Wasm 和 wasm-bindgen，将最后一步的 `--macos` 换为 `--desktop` 即可。

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --macos
```

构建器设置 `MACOSX_DEPLOYMENT_TARGET=13.0`，分别编译两个原生目标，用 `lipo` 合并并检查架构。它以项目图标生成 ICNS，为应用及助手做 ad-hoc 签名，核对签名、启动窗口、生成和校验 DMG。插件打包时还检查助手协议和 ZIP 可执行权限。此流程不需要 Apple 账号，不会执行 Developer ID 签名或公证。

## 本机测试

```sh
cargo test --locked --manifest-path harness/host/Cargo.toml
cargo test --locked --manifest-path harness/client/Cargo.toml
cargo test --locked --manifest-path harness/pack/Cargo.toml
cargo clippy --locked --manifest-path harness/host/Cargo.toml --target wasm32-unknown-unknown -- -D warnings
```

已构建调试助手时，可在最后一项打包测试末尾附加 `-- --include-ignored`，同时测试助手的标准输入输出协议。真实环境验证请使用独立的 `DSH_HOME`，关闭外部模型凭证，按 [插件说明](../package/README.md) 安装后，用本地所有者页面核对开关、项目与模型。
