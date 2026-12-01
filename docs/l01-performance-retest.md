# L01 · 生产候选性能复跑

在 Apple Silicon macOS 上用最终 arm64 产物和固定 C、旧 Rust 对照串行采集。记录产物来源、SHA-256、工具链、系统和供电状态，保留两次采集各自的证据目录。以下命令从项目根目录执行，构建 runner 时使用冻结采集的 Homebrew Rust 1.81.0；生产候选沿用发布构建。 [P03 冻结方法](p03-decision.md) · [P04 补测方法](p04-retest.md)

```bash
set -e
scratch=$(mktemp -d /tmp/tig-l01.XXXXXX)
fixed=/tmp/tig-p04-retest.OzcYmG/performance
candidate=/absolute/path/to/release/tig

cargo build --locked --release --manifest-path tools/p01/Cargo.toml \
  --target-dir "$scratch/build"
runner="$scratch/build/release/p01-run"
unset TIG_P03_ROUNDS

full="$scratch/full"
"$runner" --p03-run "$full" "$fixed/c" "$fixed/legacy" "$candidate"
rustc -D warnings -O tools/p03/summary.rs -o "$scratch/summary"
"$scratch/summary" --timebase > "$full/mach-timebase.tsv"
"$scratch/summary" "$full" > "$full/summary.tsv"
"$runner" --p03-gate "$full/summary.tsv" > "$full/gate.tsv"
"$runner" --l01-original "$full" > "$full/original-large-split.tsv"

paired="$scratch/paired"
"$runner" --l01-idle "$paired" "$fixed" "$fixed/c" "$candidate"
"$runner" --l01-idle-check "$paired"

for name in full paired; do
  tar -czf "$scratch/$name.tar.gz" -C "$scratch" "$name"
  shasum -a 256 "$scratch/$name.tar.gz"
done
```

全量入口保留 12 场景、三方轮换、动作和资源统计。全量的 `gate.tsv` 使用本轮 C。独立配对入口同时计算冻结 C 和配对 C 对**本次**候选的四项预算，输出 `budgets.tsv`。可从现有固定 P04 性能目录复用 `large100k` 和 `tigrc`，入口会核对配置、固定 HEAD、100,000 个提交和干净工作树。入口只读访问固定夹具，将原始屏幕、PTY、Trace2、资源快照和哈希留在新证据目录。

配对入口在回车打开分栏、Tab 和 Z 到达 diff 末行之后，等待同一 Trace2 会话的历史 `git log` 以 0 自然退出以及其 PID 从系统进程表消失。候选还需显示主历史 100,000 行。C 的分栏标题会截断，C 在历史管道 EOF 后回收 Git，因此用自然退出与回收证明加载完成。随后沿用原 150 ms 等待和约 250 ms 采样，记录原始 CPU ticks 和 PTY 字节，以本机 Mach timebase 换算 CPU。每方 1 次首次观测和 30 次暖观测，顺序逐轮交替。

校验逐样本检查动作、历史完成、匹配的 Trace2 会话、终端恢复和回收。两方都必须留下完整的空闲计数，NSH 每条空闲样本的 PTY 字节必须为零，并单列双方暖样本的零 CPU 与零 PTY 计数。配对的四项预算沿用 P04 的首屏、打开分栏、切焦到 diff 末行及峰值 RSS 口径。延迟取暖样本 nearest-rank p95，峰值 RSS 取暖样本最大值。仅作小样本验证时，可对两条配对命令设置 `TIG_P03_ROUNDS=2`，正式预算标记为 `incomplete`。离线校验从采集文件重算 `resources.tsv`、`summary.tsv`、`checks.tsv` 和 `budgets.tsv`，应在解包后的证据目录或副本执行。

`original-large-split.tsv` 单独列出原测中的历史取消迹象、其他原测覆盖不足以及旧 Rust 的分栏焦点差异。原始采集只有退出前画面、Trace2 及终端会话回收证据时，分类为 `consistent-with-history-cancellation`。P04 第 20 轮的取消归因沿用已有独立补测的 PID 和进程组证据。已测到仍在加载的原空闲窗口另标 `while-loading`，缺失计数或短于 250 ms 的窗口标 `incomplete`。需要结合全量 `gate.tsv` 判断原测覆盖率，尤其是原期暖样本少于 30 时。配对样本保留自己的键、Trace2 和预算判断，原测的缺失值及门结论原样保留。

## 入口小样本验证

以工作基线 `9c6e11a8e047e9c78c6738a2ffe3ec2ff939b0bc` 的本地 arm64 候选和固定 C 执行 `TIG_P03_ROUNDS=2`。证据位于 `/tmp/tig-l01-idle.j2A7jP/paired`。六条真实 PTY 样本均通过动作、自然退出、回收与终端恢复校验。双方各两个暖空闲窗口的 CPU ticks 和 PTY 字节均为零。四项数值落在两套预算内，正式预算仍显示 `incomplete`。

Rust 离线校验通过冻结 P04 的 62 条配对样本，重算的 `summary.tsv` 和 `resources.tsv` 逐字节一致。对小样本证据副本分别删除 Trace2、删除历史 exit、把回收证据置为 false、把窗口缩至 249999999 ns、清空 CPU 计数、删除暖样本，六种均被拒绝。单测另以实际存活的 PID 验证即使有退出记录，仍须等 PID 回收。原测诊断保留 P04 的一条取消迹象和旧 Rust 的 31 条焦点差异。
