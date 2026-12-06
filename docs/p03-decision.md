# P03 · NSH 采用决定

**暂停采用 NSH，核心迁移 C01、C02 保持暂停。** 10 万提交测试完成。NSH 在大历史与大历史分栏场景的暖样本首屏 p95 超过原定预算。

2026-12-02 在 P01/P02 使用的同一台 Apple M1 Pro 上采样。机器有 16 GiB 内存和 10 核 CPU，使用 macOS 26.6（25G5057c）及 Apple Git 2.50.1。C 与旧 Rust 使用 P01 的原产物，新 NSH 使用通过 P02 的原产物。三个 arm64 release 二进制的 SHA-256 随实验环境保存，构建选项和锁图见前两阶段的记录。 [P01](p01-baseline.md) · [P02](p02-prototype.md)

## 结果

正式采集 1,116 条记录，覆盖 12 个场景、三种实现及每组 1 次首次观测和 30 次暖观测。C 与 NSH 各通过 372/372。三种实现都在 100,000 提交仓库到达了历史末行和全屏长 diff 末尾。C 与 NSH 的两种规模分栏均通过打开、切焦、diff 末行和退出检查。使用同一 NSH 产物和扩展后的共享驱动复跑 P02 的 15 项功能检查，全部通过。该次复跑禁用资源探针。该产物与 P02 Rust 1.97 锁图构建和无 JS 发布特性检查的 SHA-256 一致。 [P02 复跑](evidence/p03-arm64/functional.tsv)

以下数值为暖样本。延迟以 ms 表示，峰值 RSS 以 MiB 表示。

- **10 万提交历史**。C、旧 Rust、NSH 首屏 p50/p95 分别为 477.1/555.0、1,980.4/2,306.5、607.0/721.6。NSH 首屏预算为 693.8，超出 27.8。三个实现跳至历史末行的 p95 分别为 0.28、1.27、2.13，峰值 RSS 分别为 87.0、280.0、58.7 MiB。
- **10 万提交分栏**。C 与 NSH 的首屏 p50/p95 为 465.9/490.4 与 588.3/750.4。NSH 预算为 612.9，超出 137.5。打开分栏的 p95 为 24.38 与 26.11，切焦后跳至 diff 尾部的 p95 为 0.33 与 2.60。两项动作均在原预算内。
- **10 万提交全屏 diff**。C、旧 Rust、NSH 首屏 p50/p95 分别为 139.7/159.8、277.1/321.7、35.9/42.6。到 diff 尾部的 p95 分别为 0.24、0.32、1.87。其余可比较场景的首屏、可见响应和生命周期峰值 RSS 均通过预算。
- **管道恢复**。普通、raw、rev 对应的恢复 p95 在 C 为 24.33、18.80、23.21，在 NSH 为 17.22、22.87、23.17。旧 Rust 这三组均失败 31/31，先绘制首屏，随后报 `Failed to initialize input reader` 并以 1 退出。本轮留存的 93 条记录中 termios 均与启动前一致，P01/P02 则记录过差异。旧 Rust 两种规模的分栏组也各失败 31/31，打开 diff 后依次按 Tab、Z，历史栏移到最早提交，diff 保持原位置。两类失败的原始锚点、恢复状态和耗时均保留，成功场景的分位数排除这些样本。旧 Rust 整体通过 217/372。
- **空闲与 Git 成本**。NSH 的 360 个暖空闲窗口均为 0 PTY 字节，各场景空闲 CPU p95 均为 0 ppm，单窗最高 768 ppm（单核 0.0768%）。同机 CPU 校准用 Mach timebase 125/3，折算为 89.216 ms，与 `getrusage` 的 89.224 ms 相差约 8 μs。10 万历史的 Git 总耗时 p95 为 C 968.9、旧 Rust 1,589.6、NSH 681.3 ms。C 在 Git 仍在输出时呈现首屏，NSH 等到整个历史读入后才开始渲染。NSH 大历史分栏场景的 Git 总耗时 p95 为 711.0 ms，两项超限都发生在首屏阶段。Trace2 记录可定位 Git 等待与解析、首帧之间的进一步调查范围，现有数据无法单独量化解析与渲染的成本。
- **首次观测**。第 0 轮 10 万历史首屏为 C 453.4、旧 Rust 1,931.7、NSH 575.3 ms。小仓库首屏为 520.1、652.2、594.8 ms。首次值单列，系统缓存未清空。

采用门按计划原值计算。首屏取 `max(C × 1.25, C + 50 ms)`，动作取 `min(50 ms, C + 16 ms)`，峰值 RSS 取 `max(C × 2, C + 32 MiB)`。两项首屏超限和旧 Rust 的五组缺口都已记录。下一次评估应在相同预算和相同输入下验证 NSH 能否在历史仍在加载时绘制可用首屏。跳转末行覆盖一次跨历史动作，持续逐页滚动、物理终端模拟器差异和真正的冷系统缓存仍未测量。

[完整分位数](evidence/p03-arm64/summary.tsv) · [逐项采用门](evidence/p03-arm64/gate.tsv) · [原始样本与复跑证据](evidence/p03-arm64/run.tar.xz) · [SHA-256](evidence/p03-arm64/SHA256SUMS)

## 复跑

先按 P01 和 P02 的命令构建三方固定版本。用绝对路径指定三个二进制，在 Apple Silicon 上运行以下命令。运行目录必须为新目录，并应有足够空间保存 Git 夹具、锁定构建和轨迹。

```sh
run=/tmp/tig-p03-arm64
cargo build --locked --release --manifest-path tools/p01/Cargo.toml --target-dir /tmp/tig-validation-build
runner=/tmp/tig-validation-build/release/p01-run
"$runner" --p03-run "$run" \
  /tmp/tig-p01-arm64-30/c/src/tig \
  /tmp/tig-p01-arm64-30/rust/target/release/tig \
  /tmp/tig-p02-arm64/build/aarch64-apple-darwin/release/tig-nsh-prototype
rustc -D warnings -O tools/p03/summary.rs -o "$run/summary"
"$run/summary" --timebase > "$run/mach-timebase.tsv"
"$run/summary" "$run" > "$run/summary.tsv"
"$runner" --p03-gate "$run/summary.tsv" > "$run/gate.tsv"
```

历史采集和统计入口保留在冻结提交 `7fb6e9b5`。在该提交的工作树可运行 `/bin/sh tools/p03/run.sh`、`rustc -D warnings -O tools/p03/summary.rs` 和 `LC_ALL=C awk -f tools/p03/gate.awk`。

- 串行运行。同一场景的三方顺序按轮次循环为 C、旧 Rust、NSH，旧 Rust、NSH、C，NSH、C、旧 Rust。每场景每实现先保留第 0 轮，再计入 30 轮暖样本。OS 缓存未清空，构建、复制、夹具校验和早先场景都可能加热缓存。第 0 轮只能解释为当次实验中该场景的首次观测。
- 使用 P01 Rust PTY 驱动，24×100、`TERM=xterm-256color`、`LC_ALL=en_US.UTF-8`、UTC、隔离 HOME 和 Git 配置。resize 增至 40×100。固定 tigrc 关闭自动刷新和工作区状态检查，配置 `Z` 跳末行，打开分栏时焦点保留在主栏。NSH 在原型中实现同样的焦点与末行动作。每个等待阶段限时 5 秒。此超时用于区分等待失败，采用门的预算保持原值。
- 256 提交仓库保留原夹具、原锚点和长 diff 对照。100,000 提交夹具包含 100 个双父合并，末次提交新增 4,096 行长 diff。HEAD 为 `ccd66125f4ab62ca27320d1422ad0ed6754dc1b7`，长 diff blob 为 `7f5ec78739162932bd0be1ed1a2f65ad932e4a3e`。Rust 生成器和 Git 校验确认提交数、合并数、对象和工作树状态，`fixtures.txt` 保留父关系和归档哈希。 [夹具生成说明](../tools/p03/README.md)
- 首屏从启动 PTY 监督进程计到第一个可见锚点。历史跳转等完整提交数出现后发送 `Z`，用最早提交的主题判定到达。全屏 diff 同样等完整行数后跳末尾并验证最后一条长 diff 新增行。分栏记录 Enter 到出现 diff，再等待 150 ms 让视图加载后依次发送 Tab、Z，以另一栏出现 diff 尾行为动作完成证据。这一项统计两键的合计响应，分栏打开和切换分别判定。管道输入 EOF 后由 PTY 发送退出键，计时至退出状态和终端属性可读，检查退出、termios、光标、alternate screen 和进程组回收。
- 驱动用 Darwin `wait4` 记录被测进程及已回收后代中最高的单进程峰值 RSS，以 `proc_pidinfo` 记录首屏前、动作至稳定和空闲窗口内的 RSS 采样峰值。完成动作后等待 150 ms，随后在约 250 ms 空闲窗口内记录被测进程 CPU 和 PTY 字节。CPU 以单核利用率 ppm 表示。分阶段 RSS 和空闲 CPU 来自被测进程本身。CPU 原值为 Mach 时钟计数，按同机保存的 timebase 换算为纳秒。Git Trace2 记录每次 Git 调用的命令、会话 ID 和进程内耗时，摘要累加退出事件的耗时。这个和可能包含并行子进程的重叠区间，也省略 exec 之前的启动成本。 [XNU 资源采样实现](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/kern/bsd_kern.c#L1015-L1063) · [XNU 峰值 RSS 汇总](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_resource.c#L1749-L1762)
- `samples.tsv` 保留各阶段延迟、TTY 字节、恢复及结果，`resources.tsv` 补充资源、Git 计时、焦点动作、退出恢复计时及 Trace2 起止计数。原始 PTY 字节、解码画面、Git Trace2、进程诊断和资源原值按样本保留。无对应阶段或无有效测量的字段留空。p50/p95 用 nearest-rank，只汇总通过全部场景断言的样本，独立保留失败率。

### Rust 编排等价性验证

在独立工作树的 Apple Silicon macOS 上重算冻结的 1,116 条样本。`resources.tsv` 和 `summary.tsv` 逐字节一致。按行排序后，验收门的 133 条结果逐字节一致。仍只有 NSH 大历史与大历史分栏的首屏超预算。Rust 按精确阈值判定，保留 AWK 的显示精度。采集摘要拒绝重复的轮次、场景、实现键，驱动退出非零的样本仍计入失败数。资源样本缺测会使对应验收项为 `incomplete`。

使用冻结的三个二进制运行 `TIG_P03_ROUNDS=1 "$runner" --p03-run ...`。第 0 和第 1 轮的 72 个键及顺序与冻结记录一致，C、旧 Rust、NSH 分别通过 24、14、24 项。旧 Rust 的两种分栏和三种管道场景复现失败。三方二进制、tigrc、四个仓库的 HEAD、父列表与归档哈希及 `raw.in` 与冻结记录一致。该短跑用于验证采集入口。正式 30 轮的采用门仍使用冻结归档。

在上面编译的 `runner` 可用时，从工作树根目录复核冻结归档。

```sh
evidence=docs/evidence/p03-arm64
scratch=$(mktemp -d)
(cd "$evidence" && shasum -a 256 -c SHA256SUMS)
tar -xf "$evidence/run.tar.xz" -C "$scratch"
mv "$scratch/resources.tsv" "$scratch/resources-frozen.tsv"
rustc -D warnings -O tools/p03/summary.rs -o "$scratch/summary"
"$scratch/summary" "$scratch" > "$scratch/summary.tsv"
cmp "$scratch/resources-frozen.tsv" "$scratch/resources.tsv"
cmp "$evidence/summary.tsv" "$scratch/summary.tsv"
"$runner" --p03-gate "$scratch/summary.tsv" > "$scratch/gate.tsv"
LC_ALL=C sort "$evidence/gate.tsv" > "$scratch/gate-frozen.sorted"
LC_ALL=C sort "$scratch/gate.tsv" > "$scratch/gate.sorted"
cmp "$scratch/gate-frozen.sorted" "$scratch/gate.sorted"
```
