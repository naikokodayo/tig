# P04 · 流式历史优化后复跑

采集标识为 `tig-p04-retest.OzcYmG`，源码提交为 `b6729b9ed1e22861ae3cd24102d80686806180f5`，包含已验收的 P04 实现 `e1d0fd2f10e77344a626549649f2b2aeba8a5226`。P03 冻结证据先通过 SHA-256 校验。C 与旧 Rust 沿用 P03 原二进制。 [P03 冻结结果](p03-decision.md)

**37 项数值预算在两套基准下均通过。大历史分栏的独立配对补测支持采用 NSH，C01/C02 由协调者确认后解除。** 正式口径保留一条因取消而缺少 Git Trace2 退出事件的暖样本，正式门仍记为 `incomplete`。

## 环境与判定口径

- Apple M1 Pro（MacBookPro18,3，16 GiB，10 核）、macOS 26.6（25G5057c）及 Apple Git 2.50.1。本轮使用电池供电，冻结 P03 使用交流电源。系统缓存未清空，第 0 轮仅为各场景在当次实验的首次观测。
- 原型用 rustup 的标准 Cargo 1.97.0 重建。使用 `--locked --release --target aarch64-apple-darwin`，通过 P02 的 NSH 0.7.2 锁图、Ratatui 及发布特性检查。新 arm64 Mach-O 的 SHA-256 为 `a48ad56eca9fef1ea539cd27b6b9593e91b1076feb5546e00641f59bc55d8961`。正式采集的 PTY 驱动使用冻结 P03 同版 Homebrew Cargo 和 Rust 1.81.0。
- 保留 P03 驱动、三方轮换顺序、动作与资源探针。256 和 100,000 提交的 HEAD、父关系和归档哈希均与冻结 P03 相同。每个场景及实现独立保留 1 次首次观测和 30 次暖观测。采集键为 `(run_id, round, scenario, implementation)`。
- 首屏预算为 `max(C × 1.25, C + 50 ms)`，动作及恢复预算为 `min(50 ms, C + 16 ms)`，生命周期峰值 RSS 预算为 `max(C × 2, C + 32 MiB)`。每项同时用冻结 P03 的 C 值和本次配对 C 值计算。延迟取暖样本 nearest-rank p95，峰值 RSS 取暖样本最大值。空闲、分阶段 RSS 与 Git 时间按 P03 口径记录。

## 功能验收

新产物通过原 15 项真实 PTY，覆盖普通、raw、rev 管道、stdout 重定向后滚动、分栏焦点和联动、历史末行、resize、SIGTERM、前后台恢复、两类 Git 错误及无控制终端。历史解析单测和 7 项活动 Git 回归通过。活动 Git 回归用延迟的真实 Git 历史重放，验证首批前取消、首批后报错、管道关闭后回收进程，以及数据仍在到达时翻页和跳至第 256 行。

两种规模的历史场景各有 31/31 条证据显示完整的提交数，并用 `Z` 到达真实首个提交。两种分栏各有 31/31 条到达长 diff 最后一行。四个场景的 124 条 Trace2 均显示同一条不带数量上限的 `git --no-pager log --no-color --format=%H %s`。大历史的 31 条样本都在 Git 退出前呈现首屏。

## 正式结果

12 个场景共采集 1,116 个唯一键。C 与新 NSH 均通过 372/372，旧 Rust 通过 217/372。三种管道中旧 Rust 均为 31/31 失败，首屏后报 `Failed to initialize input reader`，退出码为 1，termios 一致。两种规模分栏各有 31/31 个旧 Rust 样本失败，Tab、Z 将历史栏移到最早提交，diff 保持 0%。五组均复现冻结 P03 的缺口。

- **100,000 提交历史**。新 NSH 首屏暖 p50/p95 为 33.11/45.30 ms，冻结 NSH p95 为 721.58 ms。冻结预算 693.81 ms，本轮配对 C 预算 655.43 ms。历史尾部跳转 p95 为 1.12 ms，两套预算均为 16.28 ms，生命周期峰值 RSS 为 59.03 MiB。
- **100,000 提交分栏**。新 NSH 首屏暖 p50/p95 为 32.38/35.99 ms，冻结 NSH p95 为 750.41 ms。冻结预算 612.94 ms，本轮配对 C 预算 664.30 ms。打开分栏和切焦至 diff 末行的 p95 分别为 24.51 和 1.94 ms。冻结预算分别为 40.38 和 16.33 ms，配对预算分别为 39.52 和 16.49 ms。生命周期峰值 RSS 为 58.92 MiB。
- **管道退出恢复**。普通、raw、rev 的新 NSH 暖 p95 分别为 20.07、17.02、15.13 ms，均通过两套预算。

## 大历史分栏的空闲与 Trace2

- **窗口仍在加载**。新 NSH 在大历史分栏原 30 个暖测量窗口均有 PTY 输出，p95 为 567 字节和单核 CPU 61.73%。其余 330 个暖测量窗口的 PTY 输出和 CPU 均为 0。原驱动在分栏切焦并到达 diff 尾部后等待 150 ms，再采样约 250 ms。流式首屏允许此时尚在读取历史，画面中的行数仍在增长。独立诊断沿用同一产物、夹具和动作，额外等到画面显示 100,000 行再打开原窗口。3/3 测量均为 0 PTY 字节、0 CPU 原始计数，并有完整 Trace2。诊断数据单独归档。
- **第 20 轮 Trace2 缺失**。键 `20/large-split/nsh` 有两个 Git start，仅 `git show` 有 exit。发送退出键前的画面显示历史已载入 95,616 行，分栏已到 diff 尾部，Tig 正常退出并回收进程。源码在退出时取消未回收的历史 Git 进程组，证据符合采样后提前结束加载。该样本保留为功能通过及 Git 耗时缺失，因此 `large-split/git_total_us` 只有 29 个暖样本，原门记为 `incomplete`。
- **独立三方补测 `tig-p04-trace2-supplement.BoV7Gs`**。用相同二进制、夹具、驱动和资源探针串行执行一次大历史分栏，顺序与正式第 20 轮一致，为 NSH、C、旧 Rust。三方 Trace2 的 start/exit 分别为 2/1、6/6、22/22。NSH 与 C 的功能断言通过，旧 Rust 复现分栏焦点缺口。NSH 退出前历史载入 83,313 行，diff 已到末行，程序以 0 退出且 termios 恢复。立即检查确认历史 Git 的 PID 和进程组都已消失。Trace2 缺失再次出现在合法取消路径，加载完成后的三次诊断均记录 Git 自然退出。补测独立保存，正式 Git 耗时覆盖率仍为 29/30，采用门维持 `incomplete`。 [补测原始证据](evidence/p04-arm64/trace2-supplement.tar.gz)

## 加载完成后的正式口径补测

在同一台 M1 Pro 上用电池供电串行执行 `tig-p04-idle-paired.PXNa3Z`。只测 100,000 提交分栏，交替安排 C、NSH 顺序，各保留 1 次首次观测和 30 次暖观测，共 62 个唯一键。两实现沿用正式产物，候选 SHA-256 仍为 `a48ad56eca9fef1ea539cd27b6b9593e91b1076feb5546e00641f59bc55d8961`。旧 Rust 的分栏焦点差异保留在原结果及三方补测。

首屏、Enter 打开分栏和 Tab、Z 到达 diff 末行沿用原锚点。动作结束后，补测驱动按 Trace2 会话确认历史 `git log` 以 0 自然退出，并等其 PID 已回收。NSH 额外确认历史窗格显示 100,000 行。C 历史分栏标题没有总行数，正常更新路径在读到 EOF 后回收 Git。随后仍按原驱动等待 150 ms，采样约 250 ms。

- C 和 NSH 各 31/31 通过动作、恢复与回收。Trace2 在 C 的每条样本均为 6/6，在 NSH 均为 2/2。两者各 30 个暖空闲窗口的 PTY 字节和 CPU 计数全部为零。
- NSH 暖首屏 p95 为 37.25 ms，冻结和本组配对预算分别为 612.94、635.73 ms。打开分栏和切焦至 diff 末行的 p95 分别为 27.35、2.65 ms，生命周期峰值 RSS 为 58.78 MiB，三项均通过两套原预算。
- 正式采集的 Git 耗时覆盖率保持 29/30，退出取消的记录继续保留。独立配对补测的 Git 耗时覆盖率为 30/30，验证了完整加载后的空闲与恢复，支持采用 NSH。 [配对补测原始证据](evidence/p04-arm64/idle-paired.tar.gz)

## 复跑与证据

按 P02 重建脚本得到新产物，再按 P03 原命令以固定 C、旧 Rust 和该新产物串行执行。正式轮复用了原 `summary.rs`、`gate.awk` 及同机 Mach timebase 125/3。证据包内有采集命令、原始 PTY 和 Trace2、源码树及产物 SHA-256、双预算复算脚本和独立诊断的驱动补丁。

[功能结果](evidence/p04-arm64/functional.tsv) · [完整分位数](evidence/p04-arm64/summary.tsv) · [冻结与配对预算](evidence/p04-arm64/gate-budgets.tsv) · [唯一键](evidence/p04-arm64/sample-keys.tsv) · [原始证据](evidence/p04-arm64/run.tar.gz) · [SHA-256](evidence/p04-arm64/SHA256SUMS)

## 普通主历史首屏诊断

基线为 `deea82e6718dc64517f72d4a03f5db50f6c033ba`。同机两轮正式数据各有 1,116 样本，首轮 `split` p95 为 146,011 µs，预算 145,582 µs。第二轮 `split` 降到 133,398 µs 并通过，`resize` 为 147,045 µs，预算 145,467 µs。先前通过的 `7ac87551` 两项 p95 为 146,068 和 139,104 µs。三轮 C 配对预算各随原轮结果计算。原始记录分别在 `/tmp/tig-final-accept.K96f7m/performance/{full,repeat/full}` 和 `/tmp/tig-release-perf.OzMAxK/full`。

两项动作从同一个 256 提交夹具的主历史启动。基线两轮的 Git Trace2 从配置查询退出到历史 Git 启动的中位间隔为 81.9–83.2 ms。临时阶段计时在同一 PTY 下各测五次，显示 Git 历史查询前同步读取引用、HEAD 和上游，每次命令耗时约 20.5–28.4 ms。首个绘制调用耗时 0.16–0.35 ms。首轮失败的 `split` 样本中，配置退出到历史启动的间隔升至 108.5 ms。第二轮失败的 `resize` 样本该间隔为 84.7 ms，该样本的额外耗时主要在此区间之外。

已有引用快照不含 `refs/remotes/` 时，无需查询上游来为远端引用排序。发布构建省去这一轮同步 Git，并在显式 `TIG_TRACE` 下保留原实际诊断调用。原 PTY 驱动以 `p01-history-0256` 判定可见的首屏，沿用原分栏与缩放动作、5 秒超时和资源探针。诊断使用 Rust 1.97.0 的 `cargo build --locked --offline --release --bin tig --bin tig-pick`。复跑命令为 `python3 /tmp/tig-firstframe.y4fOSP/short.py <新目录名> 7 baseline candidate`，脚本从正式运行的环境记录复用相同配置、夹具和驱动，交替安排产物顺序。诊断候选 Tig 的 SHA-256 为 `da6de5b633e46977c205bf93d29afc6258f359c0a9cdf3c0fd122022c190f234`。

- 首组每项每版本 9 次，`split` 中位数从 127.62 ms 降至 106.15 ms，`resize` 从 124.78 ms 降至 97.70 ms。候选首次 `split` 的 1,254.89 ms 照录。
- 暖复跑每项每版本 7 次，`split` 中位数从 125.15 ms 降至 95.69 ms，最大值从 126.72 ms 降至 102.97 ms。`resize` 中位数从 119.60 ms 降至 99.03 ms，最大值从 125.56 ms 降至 105.26 ms。两项配置退出到历史 Git 启动的中位间隔均缩短约 20 ms，动作和 termios 断言全部通过。
- `/tmp/tig-firstframe.y4fOSP/check.py` 验证了配置的远端上游仍优先显示、无远端时实际 Git trace 与基线逐字节一致、十万提交历史和分栏、合成行刷新以及终端恢复和 Git 回收。原 picker 17 项配对及 4 项候选专项全部通过。冻结普通 `+42` 脚本在父子版本各三次通过并显示同一提交。冻结 `filter-args-test` 的屏幕和两份 trace 与基线逐字节一致，保留原两条 C trace 断言的差异。两份 Rust 二进制各通过 37 项单测。

原始 PTY 文件、临时阶段日志、短测脚本及功能复跑记录均在 `/tmp/tig-firstframe.y4fOSP`。有远端引用或显式追踪的运行仍承担这次查询。正式 31 轮性能及全量 K02 由发布验收在重新锁定的产物上执行。
