# W02 · 分支切换、编辑器与用户命令

W02 从协调者核准的集成提交 `3aeefeb04edcc487c461ad91a00c93cf25da0971` 开始。行为基准是上游 `d0e095978f15f90f273cb3dc7c496d65d290afe6` 的 C 实现、`tigrc` 和冻结测试。 [前置集成验收](r03-tree-blame-grep.md) · [上游编辑器及前台行为](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/src/display.c) · [上游用户命令](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/src/prompt.c)

- refs 和 reflog 的默认 `C` 从选中引用解析分支，确认后调用 Git。默认动作使用 `git checkout <branch> --`，工作区覆盖检查、索引锁与失败退出交给 Git。自定义命令按其配置执行。
- `e` 和 `:edit` 使用所选文件与工作树根目录。编辑器按 `TIG_EDITOR`、`GIT_EDITOR`、`core.editor`、`VISUAL`、`EDITOR`、`vi` 的顺序选择。路径和行号通过独立的 argv 传给已配置的编辑器命令，以连字符或加号开头的路径加 `./` 以防被当作选项。历史树和 blob 使用写入后自动删除的临时文件，diff 使用工作树侧的路径和行号。
- 真实前台子进程与 Tig 使用同一终端进程组。Tig 交还之前保存的 termios，退出后重新核对前台组并恢复模式。子进程的退出状态可见，交接期间终端发出的 Ctrl-C 由子进程处理。用户命令保留确认、静默、回显、快速返回及执行后退出标记。

## Apple Silicon 验收

Apple Silicon macOS 26.6（25G5057c），Apple Git 2.50.1，Rust 1.97.0。锁定离线 release 构建产生 Mach-O arm64，应用 24 项、PTY 驱动 3 项单测通过。锁图 SHA-256 为 `b79054dc840d7a1633b69ba76a03ffcea4c351c2a9e8b2fe8ba1d5e0b610f723`，受验候选 SHA-256 为 `c5c3a686653aef8290dae9549113838b7366ec8d849772b1dce1315a078ec5a5`。

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
cargo197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo197" test --locked --offline --release --target aarch64-apple-darwin
"$cargo197" build --locked --offline --release --target aarch64-apple-darwin
"$cargo197" test --manifest-path tools/p01/Cargo.toml --locked --offline --release
"$cargo197" build --manifest-path tools/p01/Cargo.toml --locked --offline --release
tools/p01/target/release/tig-pty-baseline --w02 \
  target/aarch64-apple-darwin/release/tig /tmp/tig-w02-new
```

驱动创建独立仓库、链接 worktree 和子模块。六个真实 PTY 会话通过，覆盖 refs 拒绝和接受确认、同时存在暂存和未暂存修改时 Git 拒绝覆盖、reflog 选择旧分支、grep 与 diff 编辑定位、历史树临时文件清理、带引号及换行等字符的文件名、链接 worktree 与子模块 cwd。驱动核对 NUL 分隔 argv、快照中的 HEAD、索引及工作树内容、编辑器行号开关、用户命令的空参数、非零退出、SIGTERM 与真实 Ctrl-C，以及退出前后的 termios。子进程核对 tty 前台进程组，并故意修改 termios，以验证父进程恢复用户终端。既有 R04 九个 PTY 和 K01 的 C/Rust 各四个 PTY 通过。

## 冻结测试差分

同一份原始脚本在用 `git archive d0e095978f15f90f273cb3dc7c496d65d290afe6` 解出的两棵源码树中运行。每侧提供独立 HOME，并将对应二进制作为 `tig` 放在 PATH 前面。在每棵源码树的根目录用 macOS PTY 执行 `/usr/bin/script -q /tmp/w02-side.pty make -k SYSTEM_TIG=1 -o test/tools/test-graph`，末尾追加 [逐项记录](evidence/w02-arm64/original.tsv) 第一列列出的测试路径。脚本、夹具和原始断言保持原样。

C 通过 12 项、85 条断言。Rust 通过其中 6 项、58 条断言，27 条断言失败。失败包括 24 条 diff、stage 或状态屏幕断言，以及三条聚合 `editor.log` 断言。三份日志在 `:scroll-line-down` 后分别记录 `+51` 和 C 的 `+52`，以及原脚本 `:view-diff` 冲突分支进入提交 diff 后记录 `+1`，而 C 进入合并冲突的 stage 视图并记录 `+2`、`+5`。差异涉及滚动选择、冲突视图入口和屏幕布局，当前发布门仍需修复并以原断言复验。工作树、子模块和 diffstat 的 cwd 断言均通过。

本机原始证据在 `/tmp/tig-w02-replay.Y9zgVROD`。其中 `c`、`rust-w02` 为冻结测试树，`pty-w02` 保存逐场命令、终端字节、参数和历史文件，`test-final.log`、`build-final.log`、`driver-test.log`、`k01-w02` 及 `r04-w02` 保存构建和回归结果。

## 合入生产候选

在 W02 `015939ef39e79de976f30a7e2adc718bf43b7445` 上合入生产提交 `bb2d8b2b77e0750ad88423f9ffac02802c8eadc1`。W01 的独占索引锁、原始补丁和过期校验沿用生产实现。reflog 保留生产侧的引用装饰，通过独立的原字节字段解析 checkout 分支。R02 的刷新锚点与 W02 的编辑定位共用 hunk 元数据，R03 文件选择保持原接口。

Rust 1.97.0 锁定离线 arm64 release 构建通过，共 24 项应用和 3 项驱动单测通过。与同机生产基线构建相比，锁图及两条既有编译警告一致。集成二进制 SHA-256 为 `0544e1cc809dd53fbe5d25fa22d5d7bc7d7334db185c35c7d93e903fd4698524`。

在新建夹具运行 `tig-pty-baseline --w01 BIN NEW-DIR` 和 `tig-pty-baseline --w02 BIN NEW-DIR`。W01 验证已有索引锁、选择过期和原始补丁过期均被拒绝。W02 驱动另外运行一个交叉会话，在 status 中打开编辑器并核对原路径 argv，恢复后暂存同一文件，再通过 refs 发起切换并验证 Git 拒绝覆盖已暂存变化。最终检查 HEAD、索引、工作树字节和 termios。原有六个 W02 和九个 R04 PTY 同轮复验。

三份原始 diff 编辑器脚本重放后，`editor.log` 断言仍在相同位置出现差异。首处由原脚本的滚动请求改变 C 的选中行，另一处因 C 的冲突入口进入 stage，集成候选进入提交 diff。保留两处共享导航差异供 K02 修复。原始证据在 `/tmp/tig-w02-merge.HmfRlODA`，其中 `w01`、`w02-integrated`、`r04` 保存 PTY 与索引证据，`frozen` 保存三份冻结脚本的完整输出。

## K02 第二轮编辑器差分

从 `e427535aa06a81b6a25ec5792332197a8b46ac54` 开始，在新建夹具重放第二轮 K02 的六个编辑器差分，再配对运行两个 tree 和一个 grep 编辑器脚本。C 仍来自冻结的 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。原始断言保留。六个差分脚本中，基线 Rust 通过 31/58 条，修复后通过 34/58 条。tree 和 grep 另外通过 14/14 条。九份原始 `editor.log` 与 C 逐字节相同，包含普通路径、子模块和临时 linked worktree 的编辑器记录。 [逐项计数](evidence/w02-arm64/editor-k02-counts.tsv)

diff 的单行滚动同步移动视口和选中行，编辑器在冻结用例中收到 C 的 `+52`。从主视图第一行请求未合并的变更时打开真实 status/stage 预览，编辑器因此收到冲突工作树的 `+2` 和 `+5`。选中 diffstat 时显示 Enter 跳往文件补丁的提示。W01 的索引锁、原补丁校验和过期判断沿用生产实现。

剩余 24 条断言均是屏幕导出。21 条 diff 编辑器场景涉及行号分隔符，其中 15 条还含标题填充差异。单独的 diffstat 场景另有空行填充差异，两个 status 场景的分栏标题裁掉了末尾的百分号。诊断比较只用于定位差异，复跑仍使用原断言。 [逐条屏幕归属](evidence/w02-arm64/editor-k02-screens.tsv)

Rust 1.97.0 锁定离线 arm64 release 构建通过，28 项应用和 8 项工具单测通过。二进制 SHA-256 为 `188447f8bc434f5b228ae664b34a86486f1b40920d2e365ea1c74cce08339609`。六个 W02 PTY、W01/W02 交叉会话、W01 索引锁及两种过期校验均通过。交叉驱动等待编辑后状态重读完成才提交暂存请求。

本机证据在 `/tmp/tig-editor-k02.ZVnDjAbQ`。其中 `c`、`baseline`、`final` 保存冻结配对结果，`replay.sh` 记录固定源码归档和原 Makefile 命令，`w02-final`、`w01-final` 保存隔离 PTY、索引、路径和工作树证据。复跑方法与前文的离线构建及 PTY 驱动一致。

## K02 第三轮空命令 pager

从 `3f9be12d9cad9c20acc34c33cc79b6c5d563b309` 修复 `:!%(cmdlineargs)` 和 `:!%(fileargs)`。变量为空且占据程序位时，复用现有 pager，直接显示 0%。后续 argv 不会被提升为程序。非空命令在启动目录中按原字节 argv 执行，stderr 与 stdout 共用 pager 管道。C 同样会为不存在的命令显示空 pager，已启动命令的非零状态也不会关闭 pager。

用冻结 C `d0e095978f15f90f273cb3dc7c496d65d290afe6` 与本轮 Rust 在两棵新归档源码树内运行原 Makefile。两侧的 `regressions/github-1136-test` 均记录 8 条 `[OK]`、0 条 `[FAIL]` 并以 0 退出，包含两种空 pager 和原有的两组 `:echo` 检查。第三轮 Rust 原记录为 5 条通过、4 条失败，其中一次意外退出额外生成失败记录。配对的 `tigrc/empty-quoted-args-test`、`prompt/exec-test` 各为 2/2、4/4。`main/branch-var-test` 仍为 C 3/3、Rust 2/3。该项缺的是主视图选中提交对应的分支，当前展开仍回退到仓库 HEAD 分支。

Rust 1.97.0 的 arm64 锁定离线构建通过，Tig 与 picker 各 33 项单测通过。候选 Tig SHA-256 为 `d6c44854bf9bdbe424cfcda2c9d42135a7954bc8f80864e38776dde5d3c3f115`。W02 六个场景和 W01/W02 交叉 PTY、W01 三类写入安全，以及 picker 的 17 个 C/Rust 配对和 4 个 Rust 专项场景通过。

真实输出在 `/tmp/tig-empty-pager.ftEf9dI7`。两棵冻结源码树的 `test/tmp/` 保存原断言，`c.log` 和 `candidate.log` 保存 Makefile 输出。另用同一临时仓库和两个真实二进制运行 `probe.sh`，六份屏幕逐字节相同，分别覆盖启动子目录、命令缺失、空列表参数的边界、非零退出的 stderr、空程序位后跟其他参数，以及含引号、空格和 Unicode 的文件参数。`w01`、`w02` 和 `pick` 保存真实 PTY 及前后状态。
