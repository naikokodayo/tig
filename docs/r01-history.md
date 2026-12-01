# R01 · 主历史、拓扑图与 log

行为基准为 Tig C `d0e095978f15f90f273cb3dc7c496d65d290afe6`。Rust 延续 C02 的 NSH 终端宿主和 C01 有界读取。主历史用 Git 的完整 OID、重写父节点、边界标记、作者和主题构造流式行，不等待 Git 退出。日期排序、拓扑排序和逆序交由 Git 执行。默认图采用拓扑排序，`--reverse` 和 `--follow` 按 C 行为禁用图。过滤参数及 `--` 后的路径保持字节及原相对次序。

V1 和 V2 共用 Rust 图数据结构，分别更新各版本的列拓扑并输出对应的 UTF-8 或 ASCII 图形。设置 `main-view = date author commit-title:yes,graph=v1` 可选择 V1，将其改为 `graph=v2` 可选择 V2。设置 `line-graphics = ascii` 切换字符集。历史及 log 读取 `mailmap`、`commit-order` 和对应的视图选项，刷新会重新读取当前配置。[上游主历史](../src/main.c) · [图实现](../src/graph.rs) · [Rust 读取](../src/terminal/history.rs)

`tig log` 保留 Git 的逐行文本输出，可从提交正文行打开该提交的 diff。主历史与 log 之间可用 `m`、`l` 切换。详情通过完整 OID 联动，主历史刷新仍按 OID 恢复选择。首次历史读取成功但实际零条时退出 1 并报告原 C 文本，Git 错误保留原诊断，取消和空刷新仍留在会话。

## macOS arm64 验证

使用 Apple Git 2.50.1、Rust 1.97.0 及锁定依赖。

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.97.0 rustdoc)"
cargo197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo197" test --locked --offline --release --target aarch64-apple-darwin
"$cargo197" build --locked --offline --release --target aarch64-apple-darwin --bins
```

- Rust 单测 12/12。新增覆盖配置中的 V1、逆序停图、原样传送 `--` 后的路径和 log 的提交识别。原分批、断行及选中项单测改用真实的新记录格式，仍覆盖跨批次 UTF-8、CRLF 和未终止行。
- 两侧运行未修改的 `test/graph` 及 `test/graph/regression` 原框架脚本，将固定 C 或 Rust 的二进制放在独立 `PATH` 首位并通过 `/usr/bin/script -q /dev/null /bin/sh <test>` 提供控制终端。每侧 23 条 stdout 断言通过，原框架跳过 ASan 专属的 `gh-490-heap-buffer-overflow-test`。捕获相同 23 份 stdin，按原工具契约分别以 UTF-8 和 `--ascii` 比较 V2 输出，并在临时 C/Rust 工具中仅把初始化版本换成 V1 做相同比较，92 组逐字节一致。[原 C 工具](../test/tools/test-graph.c) · [Rust 工具](../src/bin/test-graph.rs)
- 固定 C 在 `commit-order-edge-case`、`graph-argument`、`mailmap` 和 `filter-args` 原脚本上通过 11 条断言。Rust 生产入口的真实 PTY 语义检查对照这些夹具，覆盖同一合并历史的默认拓扑、日期与逆序、V1/V2、引用排除、`--no-merges`、路径过滤、`--follow`、映射及原始作者、选择后打开或更新 diff，以及 log 行与提交的对应关系。原主历史屏幕断言还要求 C 栏布局、标题、日期及引用装饰，保留给 K02。
- 用有提交的原夹具运行 `tig HEAD -- does-not-exist`，确认底层 Git 成功且输出为空。C 和 Rust 都在真实 PTY 自动退出 1，打印 `tig: No revisions match the given arguments.`，退出前后的 termios 完全一致。Git shim 另测延迟后的成功结果、首批前取消、当前视图刷新为空及 Git 非零诊断。
- 用 C02 的原 PTY 驱动复跑分栏、刷新、详情切换、取消及信号恢复。十万提交以 P04 同一 C 基线、夹具及 `large-history` 动作串行配对三组，C 和 Rust 的尾跳、退出及 termios 恢复都通过。实验与并行 Rust 构建重叠，首屏 C 为 1.78–3.69 秒，Rust 为 2.26–2.89 秒。这组诊断无法确认 P04 的冻结耗时预算；正式发布前需在空闲机器重跑。
