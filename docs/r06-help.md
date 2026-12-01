# R06 · 帮助视图

行为基准为 Tig C `d0e095978f15f90f273cb3dc7c496d65d290afe6`，Rust 从集成冻结点 `5bbefa17844a8c382544bf863b8e2e3bc51251d3` 开始。帮助从键盘分发使用的同一个 `Config` 读取当前绑定。默认和自定义键合并到对应请求，内部命令、选项切换和外部命令分组显示。运行时 `:bind` 立即重建帮助。快捷键、搜索、按节折叠和返回都经生产 Browser 请求分发，内容由 NSH 渲染。

## macOS arm64 验证

同机使用 macOS 26.6、Apple Git 2.50.1 和 Rust 1.97.0。锁定依赖的 release 产物为 arm64 Mach-O，使用 NSH 0.7.2。Rust 单测 13/13，新回归覆盖组合键、别名、解绑、实时更新、折叠、导航和返回。

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.97.0 rustdoc)"
cargo197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo197" build --locked --offline --release --bins
"$cargo197" test --locked --offline --release
```

分别在固定 C 源码的两份副本中执行下列命令，`PATH` 首位分别指定基准 C `tig` 和 Rust `tig`。两个版本均通过原 `test/help` 的五条断言，五份实际导出用 `cmp` 对比也逐字节一致。另用同一 Rust 二进制复跑原配置、脚本和解绑的六个夹具，25 条断言通过。

```sh
GIT_CONFIG_NOSYSTEM=1 TEST_OPTS=verbose /usr/bin/script -q /dev/null \
  /usr/bin/make -k SYSTEM_TIG=1 -o test/tools/test-graph \
  test/help/default-test test/help/all-keybindings-test test/help/user-command-test
```

在 100×30 的真实 PTY 中，从隔离的一提交仓库按 `h`、`jjk` 后导出，帮助标题显示选中第 2 行。用提示符实时解绑 `<Hash>`、绑定 `xy !?@printf example` 并搜索，导出显示 `xy @?printf example`。按 `q` 返回，导出含原先选中的提交。最后按 `Q` 正常退出，前后的 `stty -g` 字符串一致。外部命令只验证帮助文案。发布级性能和全量差分仍由后续验收覆盖。

## 合入生产基线

合入含历史列和 R02 的 `83f6662f68d60b1198fb09926a2a2bd782f20a9a` 后，使用同一 Rust 工具链对 `aarch64-apple-darwin` 重新锁定构建并运行 16 条单测，全部通过。沿用上节配对命令，并追加 `test/script/comment-test test/main/search-test`。双方通过 14 条原断言，三个 help 夹具及两个历史夹具的 14 份实际屏幕逐字节一致。

在隔离的两提交仓库内通过脚本和真实键盘分别打开 diff、搜索补丁行、打开 help 并关闭，返回的 diff 屏幕与打开帮助前逐字节一致。从 help 直接请求 diff 也显示相同补丁行。两轮均在真实 PTY 完成，退出前后终端属性一致。原 Rust PTY 驱动的 `c02-signal` 通过，SIGTERM 退出状态为 1，终端恢复和进程回收通过。证据保存在本机 `/tmp/tig-r06-merge.wHfsiB`。
