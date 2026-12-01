# R02 · pager、diff 与 blob

Apple Silicon macOS，Rust 1.97，构建目标 `aarch64-apple-darwin`。Rust 起点为 `dc3a7b895931488417da6cdb6cc5fcf4d28926c0`，C 固定基准为 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。准备工作和 NSH 采用门沿用 C01/C02 及 P04 的本机证据。 [固定基线](README.md) · [P04 实测](p04-retest.md) · [C02 验收](c02-terminal.md)

普通管道从单独的输入描述符读取文本。raw 管道读取提交记录，仓库外与空 raw 记录以 1 退出。rev 管道由 Git 解释。详情读取 Git patch 与统计，统计行按 Enter 跳到文件段。补丁块中的 `f` 按增删侧和源行号打开 blob，Git 文件名转义还原为原字节。按 `q` 可从 blob 返回详情。普通 pager、diff 和 blob 支持 `#` 切换行号、`W` 切换折行，折行后可逐显示行移动。详情与 blob 的内部入口分别接收 OID 和原字节路径。

## 验收

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.97.0 rustdoc)"
cargo197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo197" test --locked --release --target aarch64-apple-darwin
"$cargo197" build --locked --release --target aarch64-apple-darwin
```

锁定测试 11/11。对冻结 C 和固定的 Rust 产物使用 [P01 PTY 驱动](../tools/p01/src/main.rs)，固定 `TERM=xterm-256color`、24×100 字符、五秒锚点超时并核对控制终端恢复和进程回收。每侧 12/12，包括仓库内外普通管道、raw、rev、仓库外 raw 诊断及退出码、高页数 pager、长 diff 末行、修订范围、统计跳转、blob 内容与第 3 行选中、折行和行号切换。另用 Git 树中的 `byte\377` 路径验证 Rust blob 读取和第 3 行字节对应的显示。Git 写入仅用于临时夹具。

关键动作在两侧共享输入与期望内容。C 的临时 tigrc 为 `Z` 绑定 `move-last-line`，通过 `wrap-lines=yes` 验证折行。Rust 用 `W` 触发折行。C 在补丁 stdin 中插入一行 refs，统计和 blob 两组的 `+行号` 因此分别用 C 的 +8/+19 和 Rust 的 +7/+18 指向相同文本。补测目录 `/tmp/tig-r02.E31eP8` 保留 `driver-src`、`fixture`、`final`。每个场景有启动命令、stdin、PTY 字节、屏幕、termios 和回收结果。固定 Rust 与 C 产物 SHA-256 分别为 `7031665c3b80548bfee7333d185742390e510a1b07d80945f04bb2e63b481086` 和 `46f25fa9c9b04055675258889c5e200aa76c5720fbbe812b31286e33413d3968`。

## 原始脚本差分

在独立的冻结上游源码树以 `K02_TEST_SHELL=1` 使用原始脚本和 K02 的退出记录钩子，执行以下目标。Rust 使用 `SYSTEM_TIG=1` 及独立 PATH 中的固定产物。为限制等待未接入的脚本输入导致的阻塞，Rust 复跑设 `TEST_OPTS='verbose timeout=2'`，四个独立 PTY 与源码目录分摊目标。C 采用原默认超时。

```sh
/usr/bin/script -q /dev/null /usr/bin/make -k V=1 CC=/usr/bin/clang \
  TEST_SHELL="$runner" test/diff/*-test test/blob/*-test test/main/stdin-test
```

C 为 18 项通过、94 条通过断言。Rust 为 18 项失败，记录 24 条通过及 108 条失败标记。两侧因相同的外部 diff-highlight 条件各跳过 1 项。原始断言保持原样。本次生产候选缺少 C03 的脚本路由与屏幕导出，原脚本常在等待输入和查找导出文件时失败，详细记录在临时目录的 `original-final` 和 `original-c.log`。 [逐项结果](evidence/r02-arm64/results.tsv) · [K02 接入条件](k02-replay.md)

后续集成需要将折行配置和 mailmap 开关接到 C03，由 R03 提供 hunk 行的 blame 来源追踪。当前 blob 使用补丁所指的提交侧和行号。组合 diff 的统计跳转可识别文件段，按块追踪当前解析双侧 unified diff。K01 负责完整的终端宽度与颜色兼容，K02 负责原始断言回放。

## 合入统一基线

先在合入提交 `45335658c49a3b9fba5cfdfa935062c32cd1ab5b` 合并 `5bbefa17844a8c382544bf863b8e2e3bc51251d3`，再在 `89ada30ffcd2d8d1e1905b881ec348ca4a9dc1bc` 合并 `9c6e11a8e047e9c78c6738a2ffe3ec2ff939b0bc`，保留已验收的历史列和 Rust 测试驱动。最终受验代码为 `83f6662f68d60b1198fb09926a2a2bd782f20a9a`，arm64 产物 SHA-256 为 `7c9606106e3e771620a25e325cba33d3c43514f917382de4c2bcf2ca9dd7585d`。

- 按键和脚本通过 C03 的同一请求分发。Enter 处理统计跳转，`view-diff` 打开独立详情，`view-blob` 保留补丁侧与行号。独立详情的 `next` 移动当前行，仍有父视图的分栏详情沿父提交移动。主题按折行后的可见行映射，行号读取各视图的列配置，折行读取 `wrap-lines`。既有 `#` 绑定走配置切换，PTY 夹具自己为 `W` 绑定 `:toggle wrap-lines`。
- `save-display` 复用历史列、折行和行号布局，`save-view` 输出 diff 统计单元，`save-options` 沿用 C03。Git diff 配置统一应用于初次显示、关联提交和刷新，补丁刷新按文件与源行重定位。C02 的终端恢复和 SIGTERM 路径保持原样。

### 后续视图接口

- R03 用 `Browser::open_blob(oid, Some(path), line)` 打开提交中的文件，也可传 blob OID 和 `None`。路径为 `OsStr`，行号从零开始。补丁的 `Patch::origin(row)` 提供对应提交侧、原字节路径和行号，blame 可据此解析祖先后调用同一个入口。
- R04 用 `Browser::open_diff_at(oid, focus)` 打开已解析提交，关联详情按配置选择焦点。
- R05 维持独立的 staged、unstaged Git 数据源，可对所读补丁复用 `Patch::read`、`jump` 和 `file_at`。有可解析对象时使用同一个 blob 入口。工作树或暂存区中的实时内容应由 R05 的视图数据源负责。

### 最终复验

使用上文锁定命令构建并通过 15 个 Rust 单测。C 与 Rust 各通过 12 个真实 PTY 用例，另通过 Rust 的 Git 树原字节路径、C02 SIGTERM 退出 1 和 Git 进程组回收，以及 C03 的 11 个 PTY 会话。原始 19 项使用独立冻结源码树、默认超时和原始断言，候选以 `SYSTEM_TIG=1` 接入。复跑脚本、命令、C 与 Rust 的屏幕和 PTY 数据保留在 `/tmp/tig-r02-merged.xaGqA0` 的 `delivery-replay` 和 `pty-delivery`。

C 通过 18 项和 94 条断言。Rust 通过 6 项，共 44 条通过断言，12 项仍失败，共 50 条失败断言。两侧以相同原因跳过 diff-highlight 颜色测试。Rust 通过的是提交标题折行、diff 统计视图数据、diff stdin、最大化导航、分栏转独立详情导航和 diff 折行。 [合入后逐项结果](evidence/r02-arm64/merged-results.tsv)

原始屏幕差异集中在以下路径。

- `diff-context` 和 `diff-wdiff-context` 各通过两个初始屏幕。范围变更后的八张屏幕仍有偏移。普通 diff 从 U3 改为 U4 时，Rust 首行多前移一行，从 Author 开始。U10 的 Rust 标题为 92%，C 为 89%。word diff 的行重定位还需要解析 Git 的分词块。
- `start-on-line` 选中同一条第 42 行，Rust 仍从前一文件的统计区起画，C 从选中行附近起画。 `diff-stat-split` 的历史列已对齐，剩余差异包括右侧统计的文件列宽与标题裁剪。
- `diff-highlight` 的三条 stderr 断言通过。外部高亮后的屏幕仍不同。普通、子模块及附加工作树的 editor 用例缺失 `editor.log`，另有路径前缀、补丁视口和选择位置差异。子模块统计编辑操作亦有同类缺口。
- `blob/wrap-lines` 的脚本依赖 R03 的树文件选择，当前无法到达 blob。 `diff/line-number` 依赖 R05 的暂存变化详情，Rust 输出普通提交行号 6，C 输出暂存文件行号 1。
- `main/stdin` 的日期、作者、引用和顺序已对齐，Rust 仍为 `--no-walk --stdin` 的五条独立提交显示 `o` 图标。C 在该模式省略图标。

验证结果支持在复用上述接口的基础上并行开展 R03、R04 和 R05。剩余冻结断言保留为后续视图、编辑器与 K02 的工作项。

## 纯 diff 复验

统一基线为 `bd1e9bf4a9971fa4ad1fe110c04978845b576c9f`，受验代码为 `14efb0c71275a7c013f3718b9e1efa25af5edcf6`。arm64 候选 SHA-256 为 `c112ac3a854de79ebe6a604a3e415e074c49f455996f969ff5c60bee9dd97cc9`。

修改 diff-context 后，视口保持选中行距窗口顶部的距离。恢复过程按补丁块的新侧行号寻找首个对应显示行，适用普通及 plain word diff。启动时的 `+行号` 和绝对行跳转在目标超出视口时居中。Git 统计使用启动或重载时的视图宽度，竖分栏中扣除分隔符。标题裁剪沿用 K01 的字素单元格宽度，百分比沿用视口末行。

- `diff-context` 和 `diff-wdiff-context` 各通过 10 条原断言，`start-on-line` 和 `diff-stat-split` 各通过 1 条。四个冻结脚本两侧均通过，共 22 条原断言匹配。
- 同一产物通过锁定构建和 20 个 Rust 单测。两侧共享的真实 PTY 各通过 12 项，另通过 K01 配对、C02 SIGTERM、C03 和原字节 blob 回归。复跑沿用上文冻结目标和默认超时，19 项的原始断言未改。
- 完整子集结果为 C 18 通过、1 跳过，共 94 条通过断言。Rust 10 通过、8 失败、1 跳过，共 62 条通过与 32 条失败断言。跳过项为缺少外部 `diff-highlight` 的颜色测试。其余八项涉及外部高亮、四组 editor 路径和交接、树到 blob 导航、main 到暂存补丁的行号联动、以及 `--no-walk --stdin` 图标。外部高亮输出仍未接入候选，保留已有的控制字符清理策略。 [逐项配对记录](evidence/r02-arm64/pure-diff-results.tsv)

控制终端与原脚本日志保存在 `/tmp/tig-r02-pure.TwWZ2W` 的 `pty1`、`run1`、`k01` 和专项目录中。本轮验证功能与恢复。

## 外部 diff-highlight

受验代码 `20dc37622c8d7cb590b8f5d3e443fa95df79cbd5` 基于 `d3d96c4c048bda23c976b1a117c6d11fa4b6afae`。候选 SHA-256 为 `74eac5fb97aa0c5325f460c6025084da3131c799cf7bf413d383c792d7626090`。

- `true`、`yes` 和 `1` 选择默认程序，先查 PATH，再查 Git contrib 路径。自定义值按配置中的原字节 argv 启动。未配置、显式关闭或 word diff 沿用直接读取。找不到过滤器时保留空 diff 与交互诊断。
- 过滤器在独立会话中运行，没有控制终端。Git stdout 通过管道直接送至过滤器，原 Git 参数和进程组保持独立。后台读取继续分批呈现输出，取消会终止并回收两组。stage 沿用原始输入与补丁依据，refs 派生过滤器继承只读沙箱。
- 支持的 SGR 在读取层转换为样式，由终端宿主应用颜色能力规则。OSC、其他 CSI 和字符串控制序列被丢弃。真实 PTY 夹具验证过滤器无法打开 `/dev/tty`，允许的红色前景和索引背景可见，OSC 标题及设备状态查询均未到达终端。

Apple Silicon 锁定构建和 25 条 Rust 单测通过。冻结 C 与 Rust 均通过高亮的 3 条屏幕与 3 条 stderr 原断言，也各通过此前四项 diff 的 22 条原断言及 12 项普通 PTY。两侧按同一原因跳过依赖实际 Git contrib 插件的颜色用例。本机证据在 `/tmp/tig-r02-highlight.8LTR06` 的 `final`、`normal-pty` 与 `control-color-pty`。

补跑旧 C02 取消驱动时，候选与精确基线均在进入 diff 前被仅允许 log/show 的 Git shim 拒绝。此次双进程取消与回收由新 Rust 单测验证。相关拒绝记录见同目录的 `c02-cancel` 和 `baseline-c02-cancel`。

## 最近标签描述

代码 `1373599eaf4a2a9df1e14126b66010d9e7ed4a12` 基于 `f07127fd93b8d02edad47e55aec132554ee83116`。受验 arm64 产物 SHA-256 为 `7d69d2c0fb90d49d9a544953b21e00c7f641cecdedded18b84714be452373c0e`。

从既有引用快照取得直接标签信息，主视图启动没有新增 Git 命令。diff 首次输出照常流式到达，随后以窗格自己的只读 Git 请求运行 `describe --tags --long`，请求可取消。已有直接标签的关联提交跳过查询。查询失败或没有可达标签时不追加描述。原 C 在关联详情中描述所选 OID，在独立 `show` 中以 HEAD 为描述目标。原始补丁、stage 和外部高亮路径保持独立。

冻结 C 和 Rust 的临时仓库探针覆盖按引用类型与名称排序、`reference-format` 隐藏引用、主视图引用列关闭、直接标签和无可达标签。Git 跟踪确认单独打开 main 和打开直接标记的关联提交均未执行 describe。独立 `show --no-decorate` 的既有边界仍在，Git 省略直接引用后 Rust 只能追加最近标签，C 仍显示由自身引用快照生成的直接引用。

离线锁定 arm64 构建和 34 条 Rust 单测通过。冻结脚本使用保留原断言且不向 PTY 注入输入的驱动，日志保存在 `/tmp/tig-r02-describe.Z44gRF/accepted`。试跑曾由系统 `script` 的输入 EOF 触发翻页，复验改用 R01 的现有无输入 PTY 包装。C02 的旧 shim 拒绝集成基线新增的仓库探测。临时驱动只转发这些 Git 探测，原按键、回收和终端恢复断言通过。

普通 PTY 的仓库外 raw 用例在精确基线和候选中均超时，属于该基线已移除的预检语义。本轮保留此差异，未改 main 启动或选择路径。

最终冻结配对覆盖 20 个脚本。两侧各通过 19 个脚本和 102 条断言，均因缺少真实 contrib 插件跳过一个高亮颜色脚本。其中 `main/mailmap-test` 为 2/2，W02 六个脚本为 58/58。R02 普通 PTY 为 C 12/12 和 Rust 11/12，唯一例外是上述仓库外 raw。K01 配对和临时驱动下的 C02 进程取消均通过。

## 生产导航合并与仓库外 raw

合并父提交为 `c62b74a3264836c443a47cc4bc9dbaa482f7c5a5` 与 `dc66b0c8218ea77c0b9c4860a4105ae87aa28166`。关联详情沿用生产导航选择、引用顺序和可见性，已有引用行才查询补充描述。describe 保持窗格自己的只读异步请求，可取消。仓库外 raw 在启动显示前完成仓库检查。

同一真实 PTY 夹具在输入 279 字节后关闭管道，不发送退出键。第二父提交和合并后的修复前候选均连续两次超时，超时快照中终端设置仍有差异。最终候选与冻结 C 各两次自然退出 1，stdout 和终端输出为空，stderr 逐字节等于 `tig: No revisions match the given arguments.\n`，终端设置恢复，进程组已回收。原仓库外普通 pager 和仓库内 raw/rev 的断言均通过。

Rust 1.97.0 arm64 离线锁定测试通过，两个二进制测试目标各 36 条。离线锁定 release 产物 SHA-256 为 `0544b44a15b7049568bef6559bbefb1894ac1228684b0023564103f6a58ba525`。冻结 C 与 Rust 的 28 个脚本各通过 133 条原断言，包含 mailmap 2/2、近期导航 31/31 和 W02 六脚本 58/58。两侧保留缺少 Git contrib 插件的高亮颜色跳过。真实原 PTY 两侧各 12/12。最新版默认 shim 的 C02 取消测试通过，回收一个 log、两个 show 和两个后代。双方 100k 仓库打开分栏详情的动作 smoke 通过，仅验证动作。实测记录位于 `/tmp/tig-r02-merge-raw.RaBGFO`。

独立 `show --no-decorate main` 临时仓库真配对中，C 显示 `Refs: [main], [aaa], [zzz], v1-1-g88860fb`，Rust 显示 `Refs: v1-1-g88860fb`。独立视图仍按原样传递 Git 参数，补齐直接引用需要独立引用快照。

### 独立 show 的直接引用快照

在生产基线 `8545e5dedb88060d819dc8666904d02ea4e6378a` 上闭合上述差异。传给 Git 的 show argv 保持原样。有效的 `--no-decorate` 和 `--decorate=no` 仍由 Git 处理。补丁输出结束后，独立 diff 用窗格已有的可取消读取任务获取沙箱内的引用快照，复用 refs 和历史视图的分类、顺序及可见性，再按实际输出的提交插入引用行。该附加查询与主视图首屏无关。

同源新夹具的八次真实 C/Rust PTY 导出逐字节一致，覆盖原例、选项别名、两个提交的两种顺序、显式 tag、HEAD 自身的 exact tag、`show-id=no` 和 `reference-format=hide:branch`。C 为每个提交显示直接引用，并将基于 HEAD 的 describe 追加到首个提交的引用行。HEAD 正好被标记时，C 仍追加裸标签名，首行可同时出现 `<v2>, v2`。隐藏分支后，若首提交的直接引用全部隐藏，C 和 Rust 都省略该行。`show-id=no` 不改变独立补丁的 commit 标题或引用行。

补齐范围是显式禁用 Git 装饰、且 Git 输出可识别 commit 标题的独立 show。任意自定义 Git pretty 格式、其他 Git 装饰选项和 stdin 补丁不在此修复范围。

Rust 1.97.0 arm64 离线锁定构建通过，`tig` 与 `tig-pick` 各通过 37 条单测。冻结 refs、reflog、stash、mailmap 和 W02 重点用例共 18 个脚本、84 条原断言通过。R04 九个真实 PTY 场景和仓库写入快照均通过，C02 取消及 C/Rust 的 P03 十万提交分栏详情 smoke 通过。后者按详情动作验收。原始日志与屏幕在 `/tmp/tig-diff-refs.j4Oo6j`，候选二进制 SHA-256 为 `4cd3e31d77df806253efaa0492f11841062cd65ad1d3a5577c007f252c40b1d9`。
