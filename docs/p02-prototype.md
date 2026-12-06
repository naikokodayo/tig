# P02 · Apple Silicon 上的 NSH 终端原型

原型基于 P01 提交 `e5e64fbef1a27ca1c4078e3dc4bca8312e37c0af`。独立 Cargo 项目位于 [tools/p02](../tools/p02/Cargo.toml)。Ratatui 宿主持有终端、按键和分栏状态。每个可见窗格由独立的 NSH `AppView` 在 Ratatui frame 内渲染，以官方 `Root::of` 挂载 Rust `#[component]`。宿主只把可见行发送给组件，用唤醒回调和帧截止时间驱动刷新。Git 查询为只读。 [NSH Rust](https://nsh.dev/docs/rust/) · [AppView 嵌入](https://nsh.dev/docs/tui/#embedding-in-a-terminal-app)

Darwin 上 `poll` 和 `kqueue` 无法监听 `/dev/tty` 别名。宿主通过 libproc 找到实际的控制终端设备。管道读完后，Crossterm 从该设备读取按键，Ratatui 也直接向该设备绘制，因而管道和 stdout 重定向都不会改变键盘路由。

## 构建、调用与复跑

从迁移工作树根目录执行。需要 Apple Silicon macOS、Command Line Tools、Git、rustup 和 crates.io 访问。

```sh
rustup toolchain install 1.97.0 --profile minimal
cargo run --locked --release --manifest-path tools/p01/Cargo.toml --bin p01-run -- \
  --p02-check /tmp/tig-p02-arm64
```

执行目录必须新建。Rust 检查入口用 rustup 的标准 Cargo、Rust 1.97.0 和锁定图构建 release，打印原型绝对路径。Git 夹具使用独立 HOME、固定的 locale 与 `TERM`，并禁用用户及系统 Git 配置。检查入口复用 P01 夹具和 PTY 驱动，保存源码、产物和样本的 SHA-256，以及环境、构建、依赖特性、stdout/stderr、PTY 原始字节、解码画面和 termios。

冻结提交 `7fb6e9b5` 的工作树仍可用 `/bin/sh tools/p02/check.sh NEW-RUN-DIR` 执行历史流程。

Rust 入口在独立工作树复跑通过 15/15 项。各场景的退出码、信号、终端恢复、光标和驱动状态与冻结结果一致。夹具证据逐字节一致，依赖包和特性树只在原型根包的工作树路径上有差异。重建原型的 SHA-256 为 `5b66d322f7dc47c58f268c176e3985f8a913821e5bf16c96157c718a0d854b69`。P03 入口烟测使用冻结的原型二进制。

在较大的本地仓库中可从真实终端直接调用同一个二进制。若以后需要保留产物，请把运行目录放在持久位置。

```sh
bin=/tmp/tig-p02-arm64/build/aarch64-apple-darwin/release/tig-nsh-prototype
cd /path/to/repo
"$bin"
"$bin" show HEAD
printf '%s\n' HEAD | "$bin" --stdin
git log --pretty=raw -1 | "$bin" --pretty=raw
git --no-optional-locks status --short | "$bin"
```

Enter 从历史打开当前提交的 diff。Tab 在分栏间切换焦点，`*` 标出活动栏。方向键和 `j` / `k` 滚动，Page Up / Page Down 翻页，Home / End 或 `g` / `Z` 跳到首末。历史内移动后，已打开的 diff 联动更新。Esc 收起分栏，`q`、`Q` 或 Ctrl+C 退出。Ctrl+Z 恢复终端后暂停，前台继续时重建终端画面。

[P03 采用决定](p03-decision.md)记录如何用同一 PTY 驱动采集三方性能、资源和恢复样本。

## 实测

2026-12-02 在 Apple M1 Pro、macOS 26.6（25G5057c）和 Apple Git 2.50.1 上完成。Rust 1.97.0 的 `--locked --release --target aarch64-apple-darwin` 构建通过。目标锁图中六个 NSH crate 均为 0.7.2，Ratatui 共用唯一的 `ratatui-core 0.1.2`，无 QuickJS、NSH JS 或 TUI 的 `dev`、`websocket`、`updater`、`net`、`svg` 特性。产物为 arm64 Mach-O。构建声明的部署目标是 macOS 11.0，实机仅测试了 26.6。

- P02 通过 15/15 个真实 PTY 场景。P01 的八个场景覆盖历史、合并、长 diff、resize 和三种 stdin。新增七项覆盖焦点、联动及关闭重开分栏，stdout 重定向时的 pager 滚动，SIGTERM，暂停后由前台 shell 读取输入并继续，启动失败、运行中的 Git 错误，以及无控制终端。所有场景均记录 termios 恢复、可见光标、退出 alternate screen 和进程组回收。 [验收结果](evidence/p02-arm64/checks.tsv)
- 用同一驱动和 P01 原夹具各复跑一轮，固定 C 通过 8/8，原型通过 8/8，旧 Rust 通过 5/8。旧 Rust 的普通、raw 和 rev 管道再次报输入初始化错误，退出码为 1 且未恢复 termios。P02 功能检查每阶段允许 5 秒，复跑保留 P01 的 2 秒。原型冷启动有可见波动，最终功能检查的首次小仓库首屏为 779 ms，复跑为 30 ms。这些单次观测留给 P03 检验。 [复跑结果](evidence/p02-arm64/compare.tsv)
- P01 夹具的 HEAD、父关系和归档哈希逐项一致。原型 SHA-256 为 `4a4f8ca5e32563fe6a64e568bb11f80809fb46614f4c579e54b6e8d1d45cfa33`。证据包包含锁图、构建和 PTY 记录，以及单轮对照复跑脚本。 [证据包](evidence/p02-arm64/run.tar.xz) · [SHA-256](evidence/p02-arm64/SHA256SUMS)

## 局限

Git 结果和管道会在内存中读全，diff 查询同步执行。超大仓库、持续流式输入、长时间 Git 查询中的取消和资源预算留待后续验证。显示层对非 UTF-8 与控制字符使用替代文本，原始字节、完整 Tig 参数、tigrc、提交图、语法高亮及原始测试的行为等价由后续任务验收。

暂停检查使用真实控制终端与前台 shell 客户端。强制终止、终端设备被撤销、最低 macOS/Git、Intel 及实际终端模拟器矩阵仍待覆盖。三方 30 轮配对性能结果见 [P03 采用决定](p03-decision.md)。
