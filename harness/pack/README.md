# 构建桌面版与插件

打包器先编译所需程序，再组装、检查并写出 ZIP 或 DMG，不会用到 `target` 里遗留的旧程序。设置了 `CARGO_TARGET_DIR` 时同样有效。全部产物写入 `dist/`。

需要 Rust 1.101。`rust-toolchain.toml` 固定了版本、组件和 WebAssembly 目标，首次在仓库内运行 Cargo 时由 rustup 安装。

## 版本号

桌面版、MCP 服务、Harness 插件和打包器使用同一个版本，以根目录 `Cargo.toml` 为准。

```sh
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --check-version
```

此命令比对各 `Cargo.toml`、锁文件、`package.json`、`plugin.json`、MCP App 源码与已构建的 `app.html`，逐条列出不一致的位置。每次打包前也会先做这项检查。两份快速入门的首行使用 `{{VERSION}}`，打包时填入版本号。

改版本时按以下顺序操作。

1. 修改四个 `Cargo.toml`、`.antigravity-plugin/plugin.json`、`harness/package/package.json`、`antigravity/app/package.json`，以及 `bridge.ts` 和 `build.mjs` 里的版本。
2. 在根目录和 `harness/` 的三个子项目中分别运行 `cargo update -w --offline`。
3. 在 `antigravity/app` 运行 `npm install --package-lock-only`、`npm ci` 和 `npm run build`。
4. 运行 `--check-version`。

## 打包参数

在项目根目录运行 `cargo run --locked --manifest-path harness/pack/Cargo.toml -- <参数>`。

| 参数 | 产物 |
| --- | --- |
| `--desktop` | Windows x64 生成桌面 ZIP，macOS 生成通用 DMG。打包前会在屏幕外打开一次真实窗口。 |
| `--antigravity` | Antigravity 插件 ZIP 与可安装目录 `dist/light-qwen-cloud-antigravity/`。macOS 为通用二进制。 |
| `--archive-only` | Harness 插件 ZIP，在临时目录组装，适合同时调试已安装的插件。 |
| `--macos` | 仅在 macOS 使用，生成通用桌面 DMG 与通用 Harness 插件 ZIP。不会替换已安装的插件目录。 |
| 无参数 | Harness 插件 ZIP 与可安装目录 `dist/dsh-light-qwen-cloud`。替换文件前请关闭正在使用此目录的 Harness。 |
| `--debug-helper` | 调试版 Harness 插件 ZIP 和可安装目录。 |
| `--host-only`、`--client-only` | 仅更新可安装目录中的宿主绑定或侧栏模块。 |
| `--check-version` | 只检查版本，不打包。 |

`--antigravity` 和 `--desktop` 可以一起使用。这两项不需要 Wasm。Harness 插件需要版本一致的 wasm-bindgen CLI，可用 `WASM_BINDGEN` 指定可执行文件的绝对路径。

```sh
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

宿主使用 wasm-bindgen 的 Node.js 目标，侧栏使用 no-modules 目标。Harness 的模块装载器接受单个浏览器脚本，打包器将 WebAssembly 字节和同步初始化调用放入生成的绑定文件。不要手工编辑生成文件。

## 打包时的检查

所有检查都在临时目录中离线进行，不读取密钥，也不发送模型请求。

- **Antigravity 插件**　按包内的 `mcp_config.json` 替换 `${PLUGIN_ROOT}` 与 `${PLUGIN_DATA}` 后启动服务，与宿主的启动方式一致。随后核对工具列表、界面资源、面板令牌、草稿、共享限制、权限模式、YOLO 复位、过期窗口拒绝和正常退出。Antigravity 只在 `args`、`cwd` 和 `env` 中展开这两个变量，所以 Windows 使用 `antigravity/mcp_config.windows.json`，以插件目录为工作目录，由 `cmd.exe` 启动 `bin\light-qwen-mcp.exe`。macOS 和 Linux 使用根目录的 `mcp_config.json` 与 `antigravity/launch.sh`，源码目录也能直接使用。
- **Harness 插件**　运行原生助手，检查项目绑定、草稿、正文共享限制、推理强度、YOLO 退出、过期窗口拒绝和正常退出。
- **Windows 程序**　读取每个 EXE 的导入表。出现 `VCRUNTIME*`、`MSVCP*`、`api-ms-win-crt-*`、`libgcc` 或 `libunwind` 时停止打包。`.cargo/config.toml` 将 C 运行库静态链接进程序，环境变量 `RUSTFLAGS` 会覆盖此设置，打包时请勿使用。
- **归档**　只收录明确列出的文件，回读 ZIP 并逐个核对内容后才写成正式文件名。

没有显卡驱动的 Windows 机器只提供 OpenGL 1.1，窗口检查会因此失败。可将 `LIGHT_QWEN_TEST_GL` 设为存放 Mesa `opengl32.dll` 及配套 DLL 的文件夹，打包器会用它重做这一项检查。这些 DLL 只复制到临时目录，不会进入安装包。

## Mac 通用发行包

在 macOS 13 或更高版本上安装 Xcode 命令行工具。

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --macos
cargo run --locked --manifest-path harness/pack/Cargo.toml -- --antigravity
```

构建器设置 `MACOSX_DEPLOYMENT_TARGET=13.0`，分别编译两个原生目标，用 `lipo` 合并并检查架构。它以项目图标生成 ICNS，为应用及助手做 ad-hoc 签名，核对签名、启动窗口、生成和校验 DMG。此流程不需要 Apple 账号，不会执行 Developer ID 签名或公证。

## 自动构建与发布

`.github/workflows/ci.yml` 在推送和拉取请求时检查版本、格式、Clippy、测试和 MCP App 构建结果，并在 Windows 上用浏览器运行 `npm run test:app`。

`.github/workflows/release.yml` 在推送 `v*` 标签或手动运行时，先执行同样的检查，再构建 Windows 与 macOS 的全部安装包并写出 `SHA256SUMS.txt`。标签须与版本号一致。标签触发时会创建**草稿**发布，由维护者核对后手动公开。手动运行只保留构建产物，可用来预演。

## 本机测试

```sh
cargo test --locked --manifest-path harness/host/Cargo.toml
cargo test --locked --manifest-path harness/client/Cargo.toml
cargo test --locked --manifest-path harness/pack/Cargo.toml
cargo clippy --locked --manifest-path harness/host/Cargo.toml --target wasm32-unknown-unknown -- -D warnings
cargo clippy --locked --manifest-path harness/client/Cargo.toml --target wasm32-unknown-unknown -- -D warnings
```

执行过 `cargo build --locked --bin qwen-panel` 后，可在打包测试末尾附加 `-- --include-ignored`，同时测试助手的标准输入输出协议。真实环境验证请使用独立的 `DSH_HOME`，关闭外部模型凭证，按[插件说明](../package/README.md)安装后，用本地所有者页面核对开关、项目与模型。更完整的验证方法见[性能测试](../../docs/performance.md)与 [Antigravity 说明](../../docs/antigravity.md)。
