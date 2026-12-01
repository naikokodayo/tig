# K02 · 发布验收

发布验收固定上游 C 为 `d0e095978f15f90f273cb3dc7c496d65d290afe6`，从该 Git 对象归档取出原件。运行器校验固定的上游 `test` 树 ID 和 tar SHA-256，在执行前用同一受校验归档独立解包并核对派生夹具的测试树。活跃工作树与 Cargo 源包不需要旧 `test/`，原件可从固定提交恢复。冻结 C 须通过 156 个脚本、591 条断言。若 `diff-highlight-color-test` 在双方实际通过唯一的冻结屏幕断言，计数须为 157 个脚本、592 条断言；若缺少 diff-highlight，双方须按同一条冻结理由跳过。ASan 回归仍需按原先决条件跳过。任一未到达、不同跳过理由、额外失败或缺少证据都会使发布验收失败。

## 复跑和导出

在仓库根目录执行。首次需要 Apple Silicon macOS、Command Line Tools、Homebrew 的 ncurses、readline 和 PCRE2，以及 Rust 1.97.0 的锁定依赖缓存。路径使用短 ASCII 名称。候选填写完整生产提交 SHA，须包含集成基点 `27c78f45d74a8dda5e4b3cdac03e02d06898fc5f`。从该提交归档并锁定离线构建 Tig、test-graph 与已审阅的搜索 PTY 驱动。运行期间使用同一组二进制，SHA-256 随归档和证据一起导出。

```sh
rustc197=$(rustup which --toolchain 1.97.0 rustc)
work=$(mktemp -d /tmp/tig-k02-release.XXXXXX)
"$rustc197" --edition 2021 tools/compat/k02-release.rs -o "$work/k02-release"
"$work/k02-release" FULL-PRODUCTION-SHA "$work/full"
```

完整验收通过后生成 `release-passed`。加 `--smoke` 只跑四个定向脚本和相应补充验证，生成相同的逐项诊断，但不能生成发布通过标记。冻结测试、测试预期、脚本的原退出值和运行器的严格配对判定继续使用 [原 K02 的实现](../tools/compat/k02.rs)。

发布运行器对双方的 macOS `script` 保持空 stdin 管道打开至退出，避免 `script` 将管道 EOF 变成 Ctrl-D 输入。此前直接运行 `k02` 的入口、TSV 格式及历史结果保留。干净 PTY 下的严格判定仍可单独运行并直接取得原配对退出值，参数为已经构建的 Tig 和 test-graph。

```sh
"$work/k02-release" --strict-clean-pty "$work/raw" /absolute/path/to/tig /absolute/path/to/test-graph
```

发布验收保留 `strict-exit`、`strict.log`、`pair/results.tsv` 和两侧原 make 日志、夹具及逐脚本 `.k02-exit`。单独的 `release.tsv` 逐项列出原通过、原环境跳过、经补测解释的原跳过或内部查询差异、以及拒绝原因。发布判定不会覆盖严格配对结果。

## 补充证据

- `main/search-preload-test` 必须由原脚本以精确的 Readline 编译条件跳过。已冻结的 C 入口必须实际通过两条预加载断言。使用 [搜索历史驱动](k02-search-history.md) 将同轮双方在真实 PTY 上复跑，保存屏幕、stderr、原期望差分和 termios 结果。C 和 Rust 分别替换为 `/usr/bin/true` 的负控都必须因缺少屏幕而失败。
- `main/filter-args-test` 必须保留两条原 trace 失败，并通过原屏幕。C 与 Rust 的屏幕还须逐字节一致，包含最后一行的选中提交。真实 Git argv 要求两个排除项、`--all`、显式分隔符及原路径，另在隔离仓库为同一提交加入 ETX notes，保存 C 式输出与 Rust 的八个 NUL 分隔字段在变更前后的输出。
- `status/file-filter-test` 必须保留原退出 1 和四条未到达的 trace 断言，屏幕和 stderr 通过且与 C 逐字节一致。捕获实际 Git argv 及过滤查询的环境，并证明写打开索引被沙箱拒绝。查询须包含一次过滤的只读 porcelain v2、原路径和既定的辅助读取，任何额外查询或 `update-index` 均失败。两项 trace 都会再以同一候选和冻结脚本复跑。Git 探针记录 NUL 分隔的真实 argv 后执行系统 Git，原始报告、实际屏幕及 stderr 与无探针的结果核对。

新的查询、原脚本中断位置、屏幕、退出值或环境跳过变化均需要更新证据并重新审阅。现有 GitHub Actions 继续调用历史严格入口，CI 切换由集成协调者决定。 [C01 行为证据](c01-compat.md) · [K02 原始复跑](k02-replay.md)

## Apple Silicon 定向实测

在 macOS 26.6（25G5057c）、Apple Git 2.50.1 上，从 `27c78f45d74a8dda5e4b3cdac03e02d06898fc5f` 的生产归档用 Rust 1.97.0 锁定离线构建 arm64 的 Tig 和 test-graph，然后调用发布入口的定向复跑阶段，使用冻结 C 新构建和同一份候选。候选 Tig SHA-256 为 `763a09d71e82f97c6d21385103e10d9b8012174dca9849cd210e382be9ea83c4`。证据在 `/tmp/tig-k02-release.Tw4SxW/bound-smoke/`，构建使用 `cargo build --release --locked --offline --target aarch64-apple-darwin --bin tig --bin test-graph`，输出见同级 `fast-build/build.log`，输入哈希可在证据目录运行 `shasum -a 256 -c inputs.sha256` 校验。

- 冻结 C 四项通过 19 条原断言。Rust 原普通搜索通过 8 条，预加载按冻结 Readline 条件跳过。补充的真实 PTY 在两侧各通过预加载 2 条和普通搜索 8 条，两次替换为 `true` 的负控分别退出 1。从最终归档构建的驱动另行复跑，两侧仍各通过 2 条预加载和 8 条普通搜索断言，见同级 `final-smoke/driver-build.log` 与 `final-archive-driver-pty.log`。
- `filter-args` 两侧选中第 1/25 条，屏幕逐字节一致，Rust 原脚本退出 0 并留下两条 trace 失败。C 式 Git 输出加 notes 后的 ETX 从 25 个增至 26 个，Rust 对应的 25 条含八个字段分隔符的记录逐字节一致，共保留 200 个 NUL。
- `file-filter` 的原屏幕与 stderr 通过，Rust 原脚本仍退出 1、原 make 退出 2。实际 argv 的过滤参数保留，过滤查询的索引写打开被拒绝。独立发布表记录四条原 trace 断言未到达。
- 发布运行器单测 4/4 通过，覆盖第 15/25 条选中状态、候选缺失、新增断言差异、跳过理由变化、实际 trace 篡改和产物绑定失效。旧入口曾在隔离 checkout 改写脚本并验证拒绝。当前入口改用真实冻结归档派生的临时夹具做篡改负控。

本轮为定向诊断，沿用 [已记录的冻结全量 C 基线](k02-replay.md)，未重跑第四轮全量配对，因此未生成发布通过标记。

## 无测试源克隆复验

在合入 `dc66b0c8218ea77c0b9c4860a4105ae87aa28166` 后，从无 `test/` 的干净克隆使用 Rust 1.97.0 编译严格与发布两个验证入口。候选在该生产 SHA 的归档上以 `--locked --offline --release` 构建，复用本机依赖编译缓存。由同一克隆调用发布入口的定向复跑阶段。实际生成的 Cargo 源包保留 Rust 入口，归档清单无旧 `test/` 或 C/Shell 原件。

冻结 C 四个定向脚本通过 19 条原断言。Rust 的 Readline 原跳过、真实 PTY 两侧各 2 条预加载与 8 条普通搜索、两侧缺屏负控，以及 `filter-args` 的两条原 trace 失败和 `file-filter` 的原退出 1 与四条未到达断言均有原始记录。附加的 `no-matching-commmits-test` 两侧各通过两条原断言。Tig 以 1 退出，stderr 逐字匹配，未生成屏幕，原断言脚本退出 0。发布运行器单测通过 5/5，改写归档派生夹具和篡改 tar 均被拒绝。

证据根目录为 `/tmp/tig-k02-objects.TIjghV/`。构建、单测、包清单分别见 `cache-build.log`、`gate-tests.log` 与 `package-tar.txt`，补测和原始执行见 `cached/` 中的 `release.tsv`、`inputs.sha256`、`pair/*/test/tmp/` 和两份 `*-invalid-revision.log`。重复的冷构建在依赖编译阶段停止。完整发布矩阵留待 R02 集成。

## 颜色用例的两种环境

GitHub run 46735347624 attempt 2 在 arm64 上的原始附件位于 `/tmp/tig-ci-attempt2.BGF5Wd/tmp/tig-ci.x9T910/release`。严格 TSV 记录双方颜色用例各通过一条断言、退出 0，两份 make 日志独立确认断言计数。下载附件未包含逐脚本断言标记，离线核对从冻结源核实唯一断言的名称，并沿用附件已经通过的补测分类。在与原 TSV 和日志核对后，重分类表包含 158 项，零拒绝。唯一变化是颜色用例由拒绝改为原通过。

在缺少 diff-highlight 的原 arm64 证据中，两侧原退出均为 0 且没有原断言执行。下面从仓库提取原跳过理由并运行同一分类器的成对标记测试。测试也覆盖双方原通过、单方跳过、错误理由、失败、错误断言身份以及意外计数。

```sh
tar -xOf tools/compat/evidence-arm64/raw-results.tar.gz \
  c/test/tmp/diff/diff-highlight-color-test/.test-skipped \
  candidate/test/tmp/diff/diff-highlight-color-test/.test-skipped
rustup run 1.97.0 rustc --edition 2021 --test tools/compat/k02-release.rs \
  -o /tmp/tig-k02-color-tests
/tmp/tig-k02-color-tests --exact release::release_tests::color_requires_exact_paired_original_outcomes
python3 /tmp/tig-k02-color.cqCXA2/replay.py \
  /tmp/tig-ci-attempt2.BGF5Wd/tmp/tig-ci.x9T910/release \
  > /tmp/tig-k02-color.cqCXA2/release.reclassified.tsv
```

该重分类复核原下载证据，未重新执行 GitHub 工作流或生成发布通过标记。
