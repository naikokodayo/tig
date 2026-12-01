# K01 · 字符、颜色与终端兼容

生产基线为 `115c728d7667d8e5d5585ae7d06a3a79631d309b`，对照 C 源码为 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。在 Apple Silicon macOS 26.6（25G5057c）上使用 Rust 1.97.0 和锁定的 NSH 0.7.2。C 产物 SHA-256 为 `46f25fa9c9b04055675258889c5e200aa76c5720fbbe812b31286e33413d3968`，Rust 验收产物为 `0a55d799b9d685d43f02aa1937e24939a09a7315342cb7c5058981e04bce6694`。

Rust 的折行、屏幕导出裁剪和分栏留白按 NSH 使用的字素簇宽度计算。折行保留完整字素簇，续行标记有余量时才显示。tab 以显示单元对齐，正文中的控制字符转换为空格。终端宿主从 macOS terminfo 获取色数，传给 NSH，按该色数限制 Tig 主题色对。命名色使用 Tig 对应的 ANSI 0–7 号色。超出调色板的色对回退到终端默认色，非空 `NO_COLOR` 禁用颜色。Git 补丁路径仍通过字节解码产生 `OsString`，显示转换只用于文本。

## 配对 PTY

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export CARGO_TARGET_DIR=/tmp/tig-k01-target
rustup run 1.97.0 cargo test --locked
rustup run 1.97.0 cargo build --locked
CARGO_TARGET_DIR=/tmp/tig-k01-driver rustup run 1.97.0 cargo build --locked \
  --manifest-path tools/p01/Cargo.toml
/tmp/tig-k01-driver/debug/tig-pty-baseline --k01 \
  /tmp/tig-k02-arm64-evidence/c/src/tig /tmp/tig-k01-target/debug/tig \
  /tmp/tig-k01-pty-new
```

- 两侧各运行 4 个真实 PTY 会话，覆盖 24 列、8 列、8 色、256 色和 `NO_COLOR`。退出码均为 0，termios 均恢复，监督进程均回收。窄窗用连续的 `j` 到末行，Rust 以 196 号色标记选中行，终端光标保持隐藏。
- 两侧在 256 色终端显示配置的 196 号色，`NO_COLOR=1` 时前景均为终端默认色。在 8 色终端给出 196 时，C 实测前景为 0，Rust 使用终端默认色。
- `界é🚑` 同时覆盖宽字、组合字与单个 emoji。后接 tab 时，C 的字节展开产生 6 个空格，Rust 的显示单元展开产生 3 个空格。两侧发送完整的 `👩‍💻` UTF-8 序列。驱动的 vt100 0.15 解码器会按组成字符估算 ZWJ 宽度，Rust 的该行以原始 PTY 字节验证。
- 普通管道中的 ESC 与 BEL 在两侧都渲染为空格，后续行仍可见。C 另用合成外部高亮器给既有大补丁的首个新增行注入 SGR 7/27，实测消耗这些标记并输出配置的粗体。Rust 该行保持普通正文，外部高亮器接入仍有差异。
- 复用 R02 原字节路径夹具，复制到独立目录。对树中 `62 79 74 65 ff 00` 的路径输入引用该对象的补丁，Rust 从第 18 行用 `f` 打开 blob，在真实 PTY 显示 `[blob*] line 3 of 5` 与第三行 `r02-byte-anchor`。进程退出 0 且恢复 termios。夹具与动作参见 [R02](r02-pager.md)。

## 冻结脚本

分别在独立冻结 C 源树内通过 `/usr/bin/script -q /dev/null /usr/bin/make -k V=1 CC=/usr/bin/clang` 运行。沿用 [K02 驱动与日志约定](k02-replay.md)，加上 `K02_TEST_SHELL=1`、`TEST_OPTS=verbose` 和 `TEST_SHELL=/tmp/tig-r02.E31eP8/k02`。Rust 侧加 `SYSTEM_TIG=1`，并通过隔离 PATH 提供上面的 Rust 二进制。

- `test/main/emoji-test`、`test/tigrc/tab-size-test`、`test/diff/wrap-lines-test` 两侧分别通过 6、8、1 条原断言。
- `test/diff/diff-highlight-test` 的 C 侧 6 条通过。Rust 通过 3 条 stderr 断言，3 条屏幕断言仍失败，分别涉及外部程序替换正文、自定义过滤器输出和错误配置后的屏幕。两侧根据原脚本规则跳过 `test/diff/diff-highlight-color-test`，环境缺少 Git contrib 的外部高亮器。
- 合计 C 通过 21 条断言。Rust 通过 18 条，失败 3 条。冻结脚本和原断言均保留。K02 的全量配对验收仍待集成复跑。

应用单测 18 条、驱动单测 8 条及 C03 PTY 冒烟复验均通过。配对 PTY 与 C03 证据位于 `/tmp/tig-k01-final.cUvUAU`。冻结脚本日志位于 `/tmp/tig-k01-replay.5NLOZI/c` 和 `/tmp/tig-k01-final-replay.Z8s8S4`。原字节路径和合成高亮实验分别位于 `/tmp/tig-k01-path.8yYvQi/final-interactive` 与 `/tmp/tig-k01-highlight.ab6roj`。

## C03 合入后的复验

以 `a2313325c5817227f179768e1a90b7326a5046a6` 为生产基线。更新后的 Rust 产物 SHA-256 为 `64b5ece309daa79635ece43618d43111207d01f88986b15f231e3a01e26b16db`。普通行按字节偏移展开 tab。含 tab 的 blob 和 pager 先按字素簇与显示单元划分折行，再按每个显示片段的字节偏移展开并裁剪，复现 C 屏幕的右边界。原始行数据仍可用于导航。

tree、grep 和 refs 读取 C03 的列顺序、显示状态、`width` 和 `maxwidth`。文件名在进入下一列前按显示单元裁剪并使用 `truncation-delimiter`。tree 的 ID 列取最近修改条目的提交，与用于打开对象的 ID 各自保留。

- `test/tigrc/width-test` 的 C 侧通过 54 条。Rust 通过 46 条，其中 tree、grep 和 refs 的 38 条全部通过。8 条失败均为主历史屏幕，留给 R01。
- `test/tigrc/truncation-test`、`test/tigrc/tab-size-test` 和 `test/blob/wrap-lines-test` 两侧分别通过 14、8 和 1 条。Cyrillic blob 的第四行在 tab 处显示 7 个空格，第四、五行的边界与冻结屏幕一致。
- Rust 通过 tree 的 `chdir`、`default`、`file-name`、`recurse`，refs 的 `branch-checkout`、`branch-tag`、`branch-var`、`default`、`refresh`、`replace`、`start-on-line`、`worktree`，以及 grep 的 `default`、`refspec`、`start-on-line`。上述 15 个脚本共通过 52 条冻结断言。
- Rust 单测 29 条、C03 冒烟和 K01 的 8 个配对真实 PTY 会话通过。24 列 PTY 的 `界é🚑` 行现在与 C 一样在 tab 处扩展 6 个空格。窄窗末行选择、色深和 termios 恢复通过。

沿用上文构建和冻结脚本命令。证据目录为 `/tmp/tig-k01-follow.um1XtT`，其中 `c` 与 `delivery` 保存冻结脚本结果，`delivery-pty` 保存屏幕与原始 PTY 字节。原脚本和断言未修改。

## R01 生产合并复验

合并父提交依次为 `dd7f4dcf726b007a7233cb0e10835a10be775785` 和 `e427535aa06a81b6a25ec5792332197a8b46ac54`。保留 R01 的 raw 历史重排、主历史分列与请求处理，以及 K01 的视口列宽和按字节 tab。复核了自动合入的引用装饰、关联历史和导出接点。

- macOS 26.6 arm64 用 Rust 1.97.0 离线执行 `cargo test --locked --offline --release --target aarch64-apple-darwin` 和同参数的 `cargo build`。29 条单测和 8 个配对 K01 PTY 会话通过。
- 冻结 Cyrillic blob 的五行正文与 C 逐字节相同。tree、grep 和 refs 的 38 条 width 断言全过，另有 8 条主历史 stderr 断言通过。剩余 8 条主历史屏幕断言归 R01。独立的 `refs/default` 两条通过。
- R01 的 11 个冻结脚本在两侧各通过 36 条断言，comment/search 的九份屏幕逐字节一致。图工具两侧各通过 23 条断言，ASan 专属脚本按原规则跳过。

复验目录为 `/tmp/tig-k01-r01-merge.MiWLm3`，保存两侧 TSV、冻结测试树、运行命令、构建日志及配对 PTY。Rust 发布产物 `tig` SHA-256 为 `95a1a7bb52afc52b3491f9b8286096c7994ecfa08954b8e961fb2774a93619f0`，`test-graph` 为 `50c99993a64e902fcbb3d56b90ca8f599062818c6d5b29f44475078c782f3239`。

## W02 屏幕布局复验

在 `87e7174c6f411d3cd8a7dacc78e3a5e4fd0bb009` 的发布产物上复现 W02 六脚本的 24 条屏幕失败。竖分栏现在从共用视口中预留一列，Git diff 统计宽度、实时绘制、导出正文和标题均使用剩余窗格宽度。行号栏的 diff/stage 默认分隔符为 `|`，显式 UTF-8 模式使用 `│`。导出保留上游对全空行的一格填充。

- 六个编辑器脚本从 Rust 34/58 恢复到 58/58。24 份原失败屏幕和六份 `editor.log` 均与冻结 C 逐字节一致。附加的 diff 折行、blob 折行和 tab-size 原断言也通过。
- `test/diff/line-number-test` 在 C 通过，Rust 仍显示 `echo 6`，C 显示 `echo 1`。固定 C 从主历史的暂存变更项打开 stage，当前 Rust 仍从提交行打开普通 diff。该选择由主历史变更项工作负责。
- Rust 1.97.0 在 macOS arm64 使用 `--locked --offline --release --target aarch64-apple-darwin` 构建及测试，29 条单测通过。8 个配对 K01 PTY 和 C03 冒烟通过。
- W01 和 W02 真实 PTY 全套通过，含 W01/W02 交叉场景。W02 驱动的长路径首次复跑让确认提示在 100 列处截断，随后用同一驱动的短路径副本完成复验，结果保存在 `w02-short-pty`。

证据目录 `/tmp/tig-k01-layout.KmIOA2` 保存 C、基线 Rust、修复后 Rust 的原测试树、屏幕、编辑器日志、PTY 和 `results.tsv`。冻结复跑沿用 W02 的 `replay.sh`，未修改原断言。基线及修复后的 Rust 发布产物 SHA-256 分别为 `9f94f62003df27ea7b2a025e21729239f55b4925840c53737c9ef82f58156d6e` 和 `35aad39145af1d77c69c98bec02a7bd573ac5d42daef7a1425c50111dcd03e66`。

## R01 与 W02 分栏合并复验

双父依次为 `e7e0eee82ee6a23e5f48ab801eb108b66c94b72d` 和 `01f137be2aafd41eecd0ceb93244010058268342`。主历史继续使用独立的窗格宽度。竖分栏在共享布局中预留一列，绘制和导出使用同一可用宽度。历史分栏的文本导出保持原 ACS 行号表示，实时绘制保持 K01 的分隔符语义。

- Rust 1.97 锁定离线 arm64 release 的 30 条生产单测通过。冻结 `width` 54/54、`truncation` 14/14、`main/vertical-lines` 3/3、`main/merge` 1/1。此前 36 条断言仍全过，8 份宽度和 9 份 comment/search 屏幕与固定 C 逐字节一致。
- W02 六项分别通过 `diff/editor` 15/15、`diff/submodule-editor` 16/16、`diff/submodule-editor-diffstat` 3/3、`diff/worktree-editor` 16/16、`status/submodule-editor` 4/4、`status/worktree-editor` 4/4。原 24 份差异屏幕全部与 C 逐字节相同。
- C02 会话、W01、固定短路径 W02 驱动及其 W01/W02 交叉 PTY 通过。十万提交在已收到 71 行时绘出首屏，完整尾跳。独立延迟 Git 验证首条在 Git 退出前显示，退出时进程回收。证据位于 `/tmp/tig-r01-k01.OfCrins7`，W02 短路径记录位于 `/tmp/tkw.8Ilj8h/out`。产物 SHA-256 为 `57016521d7a3b306c9e67110c075ea91b5be70b243c9017142be2bccd0a1c2a2`。本轮只做功能复验。
