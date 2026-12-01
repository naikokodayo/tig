# W02 · 分支切换、编辑器与用户命令

W02 从协调者核准的集成提交 `3aeefeb04edcc487c461ad91a00c93cf25da0971` 开始。行为基准是上游 `d0e095978f15f90f273cb3dc7c496d65d290afe6` 的 C 实现、`tigrc` 和冻结测试。 [前置集成验收](r03-tree-blame-grep.md) · [上游编辑器及前台行为](../src/display.c) · [上游用户命令](../src/prompt.c)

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
