# R01 · 主历史、拓扑图与 log

行为基准为 Tig C `d0e095978f15f90f273cb3dc7c496d65d290afe6`。Rust 延续 C02 的 NSH 终端宿主和 C01 有界读取。主历史用 Git 的完整 OID、重写父节点、边界标记、作者和主题构造流式行，不等待 Git 退出。日期排序、拓扑排序和逆序交由 Git 执行。默认图采用拓扑排序，`--reverse` 和 `--follow` 按 C 行为禁用图。过滤参数及 `--` 后的路径保持字节及原相对次序。

V1 和 V2 共用 Rust 图数据结构，分别更新各版本的列拓扑并输出对应的 UTF-8 或 ASCII 图形。设置 `main-view = date author commit-title:yes,graph=v1` 可选择 V1，将其改为 `graph=v2` 可选择 V2。设置 `line-graphics = ascii` 切换字符集。历史及 log 读取 `mailmap`、`commit-order` 和对应的视图选项，刷新会重新读取当前配置。[上游主历史](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/src/main.c) · [图实现](../src/graph.rs) · [Rust 读取](../src/terminal/history.rs)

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
- 两侧运行未修改的 `test/graph` 及 `test/graph/regression` 原框架脚本，将固定 C 或 Rust 的二进制放在独立 `PATH` 首位并通过 `/usr/bin/script -q /dev/null /bin/sh <test>` 提供控制终端。每侧 23 条 stdout 断言通过，原框架跳过 ASan 专属的 `gh-490-heap-buffer-overflow-test`。捕获相同 23 份 stdin，按原工具契约分别以 UTF-8 和 `--ascii` 比较 V2 输出，并在临时 C/Rust 工具中仅把初始化版本换成 V1 做相同比较，92 组逐字节一致。[原 C 工具](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/test/tools/test-graph.c) · [Rust 工具](../src/bin/test-graph.rs)
- 固定 C 在 `commit-order-edge-case`、`graph-argument`、`mailmap` 和 `filter-args` 原脚本上通过 11 条断言。Rust 生产入口的真实 PTY 语义检查对照这些夹具，覆盖同一合并历史的默认拓扑、日期与逆序、V1/V2、引用排除、`--no-merges`、路径过滤、`--follow`、映射及原始作者、选择后打开或更新 diff，以及 log 行与提交的对应关系。原主历史屏幕断言还要求 C 栏布局、标题、日期及引用装饰，保留给 K02。
- 用有提交的原夹具运行 `tig HEAD -- does-not-exist`，确认底层 Git 成功且输出为空。C 和 Rust 都在真实 PTY 自动退出 1，打印 `tig: No revisions match the given arguments.`，退出前后的 termios 完全一致。Git shim 另测延迟后的成功结果、首批前取消、当前视图刷新为空及 Git 非零诊断。
- 用 C02 的原 PTY 驱动复跑分栏、刷新、详情切换、取消及信号恢复。十万提交以 P04 同一 C 基线、夹具及 `large-history` 动作串行配对三组，C 和 Rust 的尾跳、退出及 termios 恢复都通过。实验与并行 Rust 构建重叠，首屏 C 为 1.78–3.69 秒，Rust 为 2.26–2.89 秒。这组诊断无法确认 P04 的冻结耗时预算；正式发布前需在空闲机器重跑。

## C03 合入后的主历史列补验

从 `5bbefa17844a8c382544bf863b8e2e3bc51251d3` 补齐默认主历史列。Git 在现有有界流中提供日期和引用，显示采用提交者时间及原时区偏移，`use-author=yes` 切换到作者时间。作者列随已载入的显示宽度对齐，分栏导出按终端单元格截断。当前分支、远程分支、标签和分离的 HEAD 分别使用 C 的默认定界符。搜索可命中默认列中的日期、作者及引用，所选提交仍用完整 OID 联动，NSH 以光标样式标记选中行。

- macOS arm64 上按上节命令构建，通过 13 条 Rust 单测。固定 C 与 Rust 在独立 `PATH` 中以原脚本复跑 `script/comment-test` 和 `main/search-test`。双方均通过全部 9 条原断言，生成的 9 份屏幕文件逐字节相同。
- Rust 图工具再次通过原有 23 条图断言。ASan 专属用例由原框架跳过。
- 原 PTY 驱动的 `small` 和 `large-history` 均通过，后者显示首条并完整尾跳至第 100,000 条。另用 Git shim 写出首条后延迟关闭管道，验证首行在 Git 仍运行时已绘制，退出时回收进程。该轮只用于功能 smoke，发布性能门仍按 P04 的正式口径复跑。

## 统一基线的管道与引用补验

从 `ee3b7ca13b898e154e33f5bcba3b92afd41fed90` 复跑。主历史保留 `--no-walk` 与 `--stdin` 的 Git 参数语义，关闭该组合的拓扑图。主历史和 reflog 通过完整 OID 接入 R04 的同一只读引用快照与排序。显式设置的 `TIG_LS_REMOTE` 沿用 R04 的 argv 解析和沙箱。替换提交使用原 OID 和替换装饰，`main-view-id=yes` 显示短 ID。引用元数据独立于历史流，提交流继续按批次进入 NSH。

- 固定 C 与锁定的 Rust 1.97 arm64 产物在独立 `PATH` 中分别运行原 `main/stdin-test`、`refs/filter-test`、`refs/replace-test`、`reflog/default-test`、`script/comment-test` 和 `main/search-test`。仅为夹具进程设置 `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=init.defaultBranch GIT_CONFIG_VALUE_0=master`，使初始分支匹配原断言。每侧 15/15 原断言通过，其中 comment/search 的 9 份屏幕逐字节相同，其余 6 份中有 5 份仅空白不同。冻结 C 与 Rust 图工具各通过 23/23 原图断言，ASan 专属脚本仍由原框架跳过。
- Rust 单测 23/23。原 PTY 驱动的小仓库和十万提交 smoke 通过，后者完整尾跳至 100,000 条。延迟 Git shim 确认首条在历史管道关闭前已绘制，退出后进程回收。此轮只覆盖上述差分和 smoke，正式发布门另行验证。

## C03 列配置与 log 补验

基于 `a2313325c5817227f179768e1a90b7326a5046a6`。主历史读取 C03 的列优先级，应用日期、作者、提交者与行号设置。管道 raw 历史保留够用的原始标识和时间字段，切换日期列时可重排已读取记录。引用格式、隐藏规则和选择同步到主历史打开的详情。log 默认使用 Git medium 格式，仍接受显式 pretty 选项。引用行按完整 OID 插入，分栏后统计宽度随 log 窗格更新。

- 锁定的 Rust 1.97 macOS arm64 产物与固定 C 原样运行 11 个脚本。两侧各通过 36 条断言，覆盖 `main/date`、`main/default`、`tigrc/view-column`、`log/{pretty-format,start-on-line,diff-stat,submodule}`、`main/{pretty-raw,stdin,search}` 和 `script/comment`。comment/search 的 9 份屏幕逐字节一致。原脚本通过独立 `PATH` 和保持主端开启的 PTY 运行，避免测试驱动把 EOF 当作终端按键。
- Rust 单测 28/28，C 和 Rust 图工具各通过 23/23 原图断言。ASan 专属脚本由原框架跳过。小仓库、首批前后 Git 进程检查以及十万提交完整尾跳 smoke 通过。正式发布验收未运行。

## K01 合入后的宽度和主历史差分

基线为 `513cd4f7c58a30dff00b5fe4f32b9164697ea1c5`，C 与断言固定在 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。用 `git archive <C 提交> test` 在隔离目录恢复脚本，分别将已构建的 C 和锁定 arm64 Rust 产物放到 `PATH` 首位，使用保持主端开启的 PTY，夹具初始分支为 master。原始日志、两侧屏幕和 PTY 烟测保存在 `/tmp/tig-r01-width.sozPTrAJ`。Rust 产物 SHA-256 为 `2c45aa507ad63cc7f0714357f01e5c430cdada93616667bc6993498526765b17`。

主历史采用 K01 的列顺序、宽度与单元格裁剪。ID、行号、日期、作者和标题按配置绘制，行号保持 C 的 3 到 9 列限制。窄窗按可用列宽裁剪作者，使用配置的截断符。冻结 `tigrc/width` 从 46/54 提升至 54/54，8 个主历史屏幕与 C 逐字节一致。冻结 `tigrc/truncation` 的 14 条均通过，脚本本身覆盖 grep。补测将主历史作者列设为 11、截断符设为下划线，导出与 C 逐字节一致。

- 主历史的 `commit-order-edge-case` 2/2、`escape-control-characters` 1/1、`graph-argument` 4/4、`no-merges` 1/1、`submodule` 2/2、`vertical-lines` 3/3。修复了显式列省略、精简 raw 管道、从 pager 打开历史、首父拓扑及窄分栏字体单元。
- `boundary` 与 `merge` 各 0/1，差异剩合成未暂存行，`--merge` 的 Git 边界记录现已匹配 C。 `all-arg` 4/5，引用随外部删除后的自动刷新仍有差异。 `branch-var` 2/3，外部命令仍取仓库当前分支。 `mailmap` 1/2，diff 缺 `git describe` 附注。 `no-matching-commmits` 1/2，Rust 保留未知修订的 Git 诊断。 `filter-args` 生成的屏幕与 C 按原空白比较规则一致，脚本因缺少 `TIG_TRACE` 文件在其断言前终止。
- 此前 36 条原断言仍全通过，comment/search 的 9 份屏幕逐字节一致。Rust 29 条单测通过，C/Rust 各 23 条图断言通过，ASan 专属脚本由原框架跳过。小仓库、Git 完成前绘制首条及十万提交完整尾跳 smoke 通过。正式性能与发布门未在此轮运行。

## 主历史状态行与宽度合并复验

以 `572c79e5afc795d4f48953fbc21df8063738d9c4` 和 `49a7a9627f36296c58b2bff0c270071cfb67f373` 为双父。历史列继续按配置和窗格宽度绘制，合成状态行单独贡献日期、作者和提交者宽度。合并保留状态请求、定时刷新、W02 请求路由和 Rust 内置配置数据。

- Rust 1.97 arm64 离线锁定 release 构建通过，30 条生产单测通过。真实 PTY 中，两侧冻结 `tigrc/width` 54/54、`tigrc/truncation` 14/14。8 份主历史宽度屏幕逐字节相同。七项状态脚本两侧均通过 33/33。此前 36 条断言和 5 条引用回归均通过，comment/search 九份屏幕与固定 C 逐字节相同，原图断言 23/23。
- 剩余六项重测为 `main/all-arg` 5/5、`main/branch-var` 2/3、`main/boundary` 1/1、`main/mailmap` 1/2、`main/merge` 1/1、`main/no-matching-commmits` 1/2。固定 C 全部通过。合成未暂存行和 Git 边界同时匹配。剩余差异是外部命令的选中分支、diff 的 describe 附注和未知修订的 stderr。
- 真实 PTY 验证首条在 Git 退出前绘制、十万提交完整尾跳、定时刷新、进程回收及终端恢复。原始记录位于 `/tmp/tig-r01-unified.7ERdX5Oj`。arm64 `tig` SHA-256 为 `6d446eef46e97b8892e2228f78425132f3714574f6408fbe8b42e3beacde9392`。ASan 专属图脚本由原框架跳过，本轮为功能复验。

## 主历史导航和动态分栏复跑

在 Apple Silicon、macOS 26.6（25G5057c）和 Apple Git 2.50.1 上，以 `35d726ff73a84c812a4c42f405ecc295f1feaddc` 为 Rust 改动前基线，以 `d0e095978f15f90f273cb3dc7c496d65d290afe6` 为 C 行为基准。原测试树为 `ad43550d792f22dc2ecd3d5725b01ebb2b024fae`。两侧使用相同的冻结脚本、独立 HOME 和隔离 Git 夹具，经 macOS `script` 调用上游 `make -k SYSTEM_TIG=1 -o test/tools/test-graph`。设定 Git 初始分支为 `master`，使现场 Git 保持合并测试夹具预期的初始分支。

- `main/goto` 从 1/8 到 8/8。覆盖合成未暂存行、ref 跳转、第一父提交、返回及目标不在可见历史时保留当前行。
- `main/jump-ends` 从 5/8 到 8/8。验证首行、末行居中后的空白行和标题、两个超界行号。
- `main/merge-navigation` 从 2/3 到 3/3。比较双向合并搜索和 wrap 配置切换后，外部命令收到的五个提交值。
- `main/start-on-line` 从 0/1 到 1/1。验证 `+42` 的启动选中项、视口和标题。
- `main/view-split` 从 0/4 到 4/4，`regressions/github-434` 从 1/3 到 3/3。覆盖父子窗格切换、宽度与高度相对调整、详情跟随，以及仅向现有 refs 行补充版本描述。
- `main/branch-var` 从 2/3 到 3/3。四次外部执行分别收到当前提交的本地分支名。`main/merge` 两侧均为 1/1。
- `main/filter-args` 单独在不注入 EOF 按键的 PTY 复跑。C、改动前 Rust 和交付 Rust 的屏幕逐字节相同，均选第 1/25 条。Rust 的 trace 项仍返回失败，接点在独立的 Git argv 兼容工作。
- 另用 PTY 比较 `+3 --merge` 的合成行、短和完整 OID、超界行号及缺失 ref。五次屏幕逐字节相同，合成行传给外部命令的 `%(commit)` 均为 40 个零。

使用标准 Rust 1.97.0，构建和单测命令均带 `--offline --locked --release --target aarch64-apple-darwin`，通过 32 条单测。生产二进制通过 W02 的七个 PTY 场景。使用 P04 固定配置和干净的 100,000 提交夹具，同一驱动通过 `large-history` 和 `large-split`，分别到达历史末行和详情补丁末行，并核对终端恢复。

C02 的三个 PTY 场景使用 `set show-changes = no` 隔离焦点、取消、进程组回收和信号恢复，均通过。原 C02 shim 在默认开启合成本地行时拒绝仓库发现的只读 `rev-parse`，改动前二进制也可复现。覆盖默认配置的最小后续接点是为 C02 shim 转发仓库发现与 status 查询，同时继续只对 `log`、`show` 及其后代做进程组断言。

原始证据位于 `/tmp/tig-navigation.alG1GU`。其中 `replay.sh`、`frozen.log`、`fixed.log`、`deliver.log` 保存原脚本命令与差分，`extra/` 保存增补 PTY 断言，`pty-results.tsv` 和对应场景目录保存终端验收结果。
