# R03 · tree、blame 与 grep

受验代码提交为 `9d7dac83b4c388f4326cf96f854be2d96c476ffb`，起点为统一基线 `70c0f6d60ec66e520a6ec0ab6ffb4e6f34ba35f4`。固定 C 上游为 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。本轮在 Apple M1 Pro、macOS 26.6（25G5057c）与 Apple Git 2.50.1 上运行。 [迁移基线](README.md) · [R02 接口与验收](r02-pager.md)

- `t` 从当前提交打开树，启动于子目录时从该目录进入。Enter 展开目录或打开 blob，`,` 返回父目录。递归树读取 Git 的 NUL 分帧，按首次出现的相关提交补全作者与日期。Gitlink 显示子模块对象，子模块内启动从子模块自己的 Git 根解析目录。
- `tig grep` 和 `g` 使用同一 grep 数据源。Enter 从工作树或显式修订打开对应文件和命中行，子窗格的 next、previous 移动父列表并更新文件。路径通过 Git 和内部跳转保留原字节。
- `tig blame` 或 `b` 打开归属，`,` 根据父路径和零上下文补丁映射行号，`<` 返回此前的归属视图。在 diff hunk 中按 `b` 使用对应补丁侧查询行的原始提交、文件与行号。删除行用父侧并可追溯重命名。树、归属与检索通过既有 NSH 窗格、宿主键表和 Git 进程回收路径工作。

## 验收

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.97.0 rustdoc)"
cargo197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo197" test --locked --offline --release --target aarch64-apple-darwin
"$cargo197" build --locked --offline --release --target aarch64-apple-darwin
unset RUSTC RUSTDOC
cargo test --locked --offline --release --manifest-path tools/p01/Cargo.toml
cargo build --locked --offline --release --manifest-path tools/p01/Cargo.toml
```

生产单测 17/17，PTY 驱动单测 3/3。两端 arm64 二进制各通过六个 R03 真实 PTY 场景。目录用例进入带前导连字符和空格的目录，返回父目录后进入另一目录并读取文件内容。子模块用例从两层子目录返回子模块根。两类检索分别打开显式修订的第 43/69 行和工作树中的第 1/1 行。归属用例将选中行从 36 映射到父版本的 40，补丁删除行跳到上游夹具中的原始归属 `34d6868`。每项核对退出码、termios、光标恢复和回收。R02 的十二个 PTY 回归用例两端也全部通过。 [逐项 PTY 结果](evidence/r03-arm64/pty.tsv)

PTY 驱动接受 `tig-pty-baseline <tig> <repo> <新证据目录> <场景>`。场景名见结果文件。使用冻结脚本生成的独立 `work-dir`，其中 `r03-tree`、`r03-grep-worktree` 来自 `tree/file-name-test`，`r03-grep-ref` 来自 `grep/refspec-test`，`r03-blame-parent`、`r03-hunk` 分别来自 `blame/navigation-parent-test`、`blame/initial-diff-test`，`r03-submodule` 使用 `tree/submodule-editor-test/work-dir/bench/common/src`。使用隔离 HOME、`TERM=xterm-256color`、`LC_ALL=en_US.UTF-8`、五秒锚点超时、24×100 和以下 tigrc。

```text
set vertical-split = horizontal
set line-graphics = ascii
set focus-child = yes
```

C 产物 SHA-256 为 `46f25fa9c9b04055675258889c5e200aa76c5720fbbe812b31286e33413d3968`，Rust 为 `6c454810c3a4124144973a75391fc2867c3dd9ee0d49a1d03d1b798a217bf8b8`。本机证据目录为 `/tmp/tig-r03.HGqM5J`。其中 `paired-baseline`、`paired-accepted` 保留 PTY 字节、屏幕、argv、termios 与回收记录，`r02-accepted` 保留回归证据。Git 写操作仅用于冻结测试和隔离夹具。

## 原始脚本差分

在冻结上游源码树运行原始断言。C 使用固定上游构建。Rust 各组在独立目录，设置 `SYSTEM_TIG=1` 且将受验产物所在目录置于 PATH 开头。两侧保留 K02 退出记录钩子和默认超时。 [K02 驱动](k02-replay.md)

```sh
export K02_TEST_SHELL=1 TEST_OPTS=verbose
/usr/bin/script -q /dev/null /usr/bin/make -k V=1 CC=/usr/bin/clang \
  TEST_SHELL="$runner" test/tree/*-test test/grep/*-test test/blame/*-test \
  test/blob/wrap-lines-test
```

C 最终 18/18、61/61 条断言。首次合跑中的 `tree/chdir-test` 与 `tree/submodule-editor-test` 超时，在新的隔离目录单项复跑分别通过 8/8、6/6。Rust 通过 4/18 项和 39/61 条断言。通过项为树的目录切换、递归树、grep 指定初始行以及 blame 修订范围。 [原始脚本逐项结果](evidence/r03-arm64/original.tsv)

其余 22 条差异包括树列的配置切换与特殊路径显示，grep 在连续查询、空结果和初始分栏的屏幕，blame 递进后的滚动位置、历史路径列、diff 分栏和 stash 回放，以及树到 blob 的折行画面。树、子模块、工作树和 grep 的外部编辑器断言归 W02。R03 的 PTY 功能结果可用于集成，冻结屏幕差分仍留在 K02 追踪。原始日志和对比屏幕留在本机证据目录的 `frozen`、`c-retry-*` 与 `accepted/original-rust`。

## 合入生产状态、帮助、终端与引用

从 R03 的 `268908e865c4616b0adeed83d1a2280b0a4e4578` 合并含 R05、R06 和 K01 的 `bd1e9bf4a9971fa4ad1fe110c04978845b576c9f`，整合提交为 `99df5049566c5ebe94b4b0a1a962389ff7747490`。再合并协调者核准的引用基线 `6505fbc7735d019b9bede6d906e87db1788a9873`。最终受验生产头为 `fd67a460ec420cdf1ea6396d21d70f81df121a81`。两次合并分别保留状态、帮助和引用的请求入口，以及 R03 的目录、文件、归属和 PTY 入口。终端显示仍通过 K01 字素与终端调色板实现。

W02 可从 `Browser::file_selection()` 获取只读 `FileSelection`。其 `path` 是仓库根相对的原字节 `&OsStr`，`line` 是可选的零基行号，`revision` 是可选的对象名。diff hunk 保留补丁侧，归属行返回原始文件和源行。选中状态条目保留新路径，只有可对应当前文件的 stage 行才附行号。`Browser::repository_context()` 提供原始调用 cwd 和 Git 上下文，调用 `discover()` 获取 worktree 和 git-dir。跨刷新时应复制选择值。

同一份 `Cargo.lock` 与 `6505fbc7` 逐字节一致，SHA-256 为 `b79054dc840d7a1633b69ba76a03ffcea4c351c2a9e8b2fe8ba1d5e0b610f723`。应用和 PTY 驱动均以 Rust 1.97.0 锁定离线 release 构建，应用 23 项单测、驱动 3 项单测通过。候选为 arm64，SHA-256 为 `52bdae5b0416a9f38c529b6affb933aa6b0a2713e4d6f29bf316f9cbfc42b489`。

该单一候选通过 R03 的 6 项、R02 的 12 项、R04 的 9 项、R05 的 3 项真实 PTY，以及 `r04-cross`。R05 和交叉场景的仓库快照逐字节一致。K01 的 C 和 Rust 各 4 项 PTY 通过。另一场 24×100 PTY 中验证了树与实时帮助返回、帮助直达状态、状态经帮助进入树后返回，以及预览进入帮助后返回。四组屏幕和前后 termios 分别逐字节一致。原始证据位于本机 `/tmp/tig-r03-integrate.GJZdpF`，其中 `paired-integrated` 和 `final` 保存命令、屏幕、终端字节、构建和原始回放日志。

冻结原脚本保留原断言。C 沿用 18/18 项、61/61 条断言结果，整合后的 Rust 通过 5/18 项、44/61 条断言。grep 的 `:g` 进入同一检索提示，连续查询和无结果画面补齐，`grep/default-test` 的 9 条断言全部通过。K01 合入后 `blame/stash-test` 的 diff 初始屏幕也通过。剩余差异包括树排序列与特殊路径显示、grep refspec 的子窗格位置、blame 父提交和溯源后的视口与列、归属的 stash 回放、树到 blob 的折行，以及 W02 的外部编辑器。 [整合后逐项结果](evidence/r03-arm64/integrated-original.tsv)
