# 构建 Harness 插件

在项目根目录运行。构建使用 Rust 2024 和 Cargo 的 `trim-paths` 功能，在 Rust 1.101 上验证。安装 WebAssembly 目标与匹配版本的 wasm-bindgen CLI。已有匹配版本时可省略安装。

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo build --locked --release --bin qwen-panel
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --archive-only
```

最后一步构建 Rust 宿主和侧栏，生成适用于当前系统的 ZIP，文件名为 `dist/dsh-light-qwen-cloud-v<版本>-<系统>-<架构>.zip`。构建器在临时目录运行原生助手，检查项目绑定、草稿、正文共享限制、过期窗口拒绝和正常退出。随后回读归档，逐个核对文件内容。此测试不发模型请求。

| 参数 | 产物 |
| --- | --- |
| 无参数 | 正式 ZIP 与 `dist/dsh-light-qwen-cloud` 可安装目录。替换文件前请关闭正在使用此目录的 Harness。 |
| `--archive-only` | 正式 ZIP，使用临时目录组装，适合同时调试已安装的插件。 |
| `--debug-helper` | 调试 ZIP 和可安装目录，要求先在根目录执行 `cargo build --locked --bin qwen-panel`。 |
| `--host-only` | 仅更新可安装目录中的宿主绑定与对应 Wasm。 |
| `--client-only` | 仅更新可安装目录中的侧栏模块。 |

宿主使用 wasm-bindgen 的 Node.js 目标，侧栏使用 no-modules 目标。Harness 的模块装载器接受单个浏览器脚本，打包器将 WebAssembly 字节和同步初始化调用放入生成的绑定文件。不要手工编辑生成文件。需要指定 CLI 位置时，将 `WASM_BINDGEN` 设为可执行文件绝对路径。

## 本机测试

```sh
cargo test --locked --manifest-path harness/host/Cargo.toml
cargo test --locked --manifest-path harness/client/Cargo.toml
cargo test --locked --manifest-path harness/pack/Cargo.toml
cargo clippy --locked --manifest-path harness/host/Cargo.toml --target wasm32-unknown-unknown -- -D warnings
```

已构建调试助手时，可在最后一项打包测试末尾附加 `-- --include-ignored`，同时测试助手的标准输入输出协议。真实环境验证请使用独立的 `DSH_HOME`，关闭外部模型凭证，按 [插件说明](../package/README.md) 安装后，用本地所有者页面核对开关、项目与模型。
