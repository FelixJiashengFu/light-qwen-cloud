# v0.3.0 本地性能对照

在同一台 Apple M2 上，以 macOS 27.3.1、Rust 1.101 的 arm64 Release 构建交替运行 v0.2.2 与 v0.3.0 三组。各项取三组中位数的中位数，输入均为本地生成的演示记录。测试不使用套餐密钥，不访问真实会话，不发出云端请求。

| 本地操作 | v0.2.2 | v0.3.0 | 测量范围 |
| --- | ---: | ---: | --- |
| 打开 600 条消息后的首帧 | 20.377 ms | 1.959 ms | egui 布局和绘制指令生成 |
| 两个项目之间切换 | 15.394 ms | 3.779 ms | 已预热的原生助手请求与响应，200 条会话记录 |
| 无变化时轮询 | 1.190 ms | 0.006 ms | 本地进程的标准输入输出往返 |
| 无变化时单次回执大小 | 408,646 字节 | 37 字节 | 相同的 250 条消息，含请求编号和换行 |

首帧耗时在这一组长会话中降低约 90%，已预热的工作区切换耗时降低约 75%。帧测试不含应用启动、窗口创建或 GPU 显示。助手计时不含浏览器、HTTP 和 Wasm 渲染。空闲回执大小与请求编号及会话长度有关，流式回复、审批或状态变动仍需完整快照。这些数据不能用于推断云端模型的速度、上下文限制或计费变化。

## 改动与取舍

- 桌面初次显示最近 48 条消息。向上翻页和跨页搜索都能回到早期内容。已测量过的可视区域外消息复用高度，宽度或文本变化时重新布局。
- 每次切换仍枚举记录文件。进程内缓存的是未变化的标题、摘要和元数据，更新或删除后清除缓存。打开、修改或删除会话时重新从磁盘获取记录并核对项目。首次扫描仍需读取文件。
- 助手先处理工作线程事件，再比较客户端上次收到的版本。静默轮询不再序列化完整记录，客户端收到简短回执后保留当前界面。新助手进程使用不同的版本标识。
- 消息的显示页数和发送上下文彼此独立。缩小发送范围由用户决定。

## 样本与复现

| 指标 | v0.2.2 三次中位数，毫秒 | v0.3.0 三次中位数，毫秒 |
| --- | --- | --- |
| 桌面首帧 | 20.605 / 20.377 / 19.981 | 2.017 / 1.914 / 1.959 |
| 项目切换 | 15.394 / 15.038 / 15.774 | 3.779 / 3.783 / 3.720 |
| 空闲轮询 | 1.190 / 1.189 / 1.195 | 0.006 / 0.006 / 0.005 |

### 桌面

[手动基准](../src/desktop/tests.rs)创建 7 个不同的本地会话，每个包含 600 条交替的提问和回答，附 Rust 代码块和多段文字。计时从赋值后开始，到尺寸为 1140 × 788 的第一帧处理完成为止。此检查默认跳过，不给普通测试设置耗时门槛。

在 v0.3.0 根目录运行下列命令。第一段创建临时的 v0.2.2 源码副本，仅附加同一段计时用例，不改变旧版的渲染器。第二段逐次测量两个版本。

```sh
base="$(mktemp -d)"
git archive v0.2.2 | tar -x -C "$base"
sed -n '/^\/\/\/ Manual measurement,/,/^}/p' src/desktop/tests.rs >> "$base/src/desktop/tests.rs"
export MACOSX_DEPLOYMENT_TARGET=13.0
unset QWENCLOUD_TOKEN_PLAN_API_KEY
for run in 1 2 3
do
  for manifest in "$base/Cargo.toml" Cargo.toml
  do
    cargo test --locked --manifest-path "$manifest" --target-dir "$PWD/target" \
      --release --target aarch64-apple-darwin --bin light-qwen-cloud \
      first_paint_benchmark -- --ignored --nocapture
  done
done
```

### Harness 原生助手

[bench_panel.py](../tools/bench_panel.py) 使用 Python 标准库、临时 HOME、两个项目和 200 个合成会话。每个项目 100 个会话，其中一个长会话有 250 条消息，其余各 36 条。先访问两个项目进行预热，然后交替切换 25 次。打开长会话后，跳过前两次轮询，再计量 30 次。输出包括各次运行的 p50、p95 和回执大小中位数。

将两个版本的 macOS 插件 ZIP 分别解压到 `before` 和 `after` 目录，核对发布页的校验值后执行。此脚本仅使用 macOS 数据目录布局。

```sh
for run in 1 2 3
do
  python3 tools/bench_panel.py before/dsh-light-qwen-cloud/lib/qwen-panel
  python3 tools/bench_panel.py after/dsh-light-qwen-cloud/lib/qwen-panel
done
```

[返回使用指南](user-guide.md) · [验证范围](protocol.md)
