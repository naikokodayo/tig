# R04 引用、reflog 与 stash 读取

R04 从本地集成提交 `70c0f6d60ec66e520a6ec0ab6ffb4e6f34ba35f4` 开始，复用 [R02 的 diff 详情接口](r02-pager.md) 和 C03 的键盘、脚本请求路由。行为基准为上游 `d0e095978f15f90f273cb3dc7c496d65d290afe6` 的 `src/refdb.c`、`src/refs.c`、`src/reflog.c`、`src/stash.c`、手册和原始断言。验证环境为 macOS 26.6（25G5057c）、Apple Silicon、Rust 1.97.0、Apple Git 2.50.1。

- `tig refs` 支持默认、`--tags`、`--branches`、`--remotes` 和 `--all`。引用名保留 Git 字节，显示层转换为 Unicode。引用列表区分当前工作树 HEAD、远端、带注释标签及 replace 后的引用。标签解析到目标对象，replace 详情保留原 OID 并由 Git 读取替换对象。
- `tig reflog [ref]` 与 `tig stash` 显示记录和选择器，支持初始行号。按 `d` 打开该项 diff，stash 的 Enter 也打开补丁。refs 和 reflog 的 Enter 打开选中提交的历史。补丁以选中时的 OID 发起，后续 stash 序号变化不会改变该次请求的对象。
- `R` 和 `F5` 重新读取。refs 刷新按完整引用名恢复选中项。显式外部命令执行成功后，也按 `refresh-mode` 设置重新读取。只读请求只启动 Git 查询。引用读取用 Git 自带的 `show-ref`，reflog/stash 接受 `-数字`、`--max-count=N`、`--skip=N`，关联补丁使用内置参数和 `diff-context`，以免将任意日志或 diff 参数中的文件输出选项带入浏览路径。

## 复跑

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.97.0 rustdoc)"
cargo197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo197" test --locked --release --target aarch64-apple-darwin
"$cargo197" build --locked --release --target aarch64-apple-darwin
"$cargo197" build --locked --release --manifest-path tools/p01/Cargo.toml
TIG_PTY_TIMEOUT_MS=5000 tools/p01/target/release/tig-pty-baseline --r04 "$binary" "$new_evidence_dir"
```

`--r04` 分别以冻结 C 和 arm64 Rust 产物运行。Rust 驱动创建临时仓库和附加工作树，准备 packed refs、非 UTF-8 引用名、注释标签、replace、两条 stash 及未暂存和未跟踪文件。每个场景核对退出、termios、光标、alternate screen 和 PTY 进程回收。筛选场景额外检查非目标类型未显示。刷新场景由夹具驱动先创建分支，再保存快照并按 `R`。两边的 9 个 PTY 场景均通过，浏览前后递归比对的 56 个文件逐字节一致，刷新时纳入新增引用和 reflog 共 58 个文件。快照包含 refs、packed-refs、HEAD、reflog、主与附加工作树索引及用户文件。Rust 的 Git Trace2 记录仅有 `config` 查询、`log`、`reflog`、`rev-parse`、`show`、`show-ref`、`stash list/show` 和 `symbolic-ref -q`。 [逐项 PTY 结果](evidence/r04-arm64/pty.tsv)

原始断言保留。将冻结源码放到独立目录，设置 `K02_TEST_SHELL=1`，执行原始目标。Rust 通过 `SYSTEM_TIG=1` 和 PATH 中的候选产物接入。

```sh
/usr/bin/script -q /dev/null /usr/bin/make -k V=1 CC=/usr/bin/clang \
  TEST_SHELL="$runner" test/refs/*-test test/reflog/*-test test/stash/*-test
```

C 通过 11 个脚本、24 条断言，其中 `branch-var` 首跑等待夹具文件超时，在新隔离目录重跑通过。Rust 通过 16 个锁定单测和 7 个原始脚本，原始脚本有 19 条通过、5 条失败。 [逐项结果](evidence/r04-arm64/original.tsv)

- `refs/branch-checkout` 的 detached HEAD 屏幕选择位置不同。Rust 在刷新后保留相同的引用键。
- `refs/filter` 依赖 C 的 `TIG_LS_REMOTE` 外部命令。Rust 内置读取仍会显示被该命令剔除的引用，对应主屏与引用屏均不同。
- `refs/replace` 的引用屏通过，关联历史屏仍有 ID 列及 replace、远端引用装饰差异。
- `reflog/default` 的父屏记录与装饰通过，子历史屏的 tag 和分支装饰次序仍不同。

这些屏幕差异仍需 K02 集成。checkout 和 stash 写请求由后续任务覆盖。列表快照目前同步读取，未测大规模引用库或部分克隆的响应时间。

冻结 C 二进制 SHA-256 为 `46f25fa9c9b04055675258889c5e200aa76c5720fbbe812b31286e33413d3968`。最终 Rust 二进制 SHA-256 为 `0081baccc21745b8fbc42e99a444e71a3e640c2af55dab51cb9b9f655e8300c2`。本机原始脚本日志、Git Trace2、PTY 字节流和屏幕保存在 `/tmp/tig-r04.M1XV9X` 的 `c`、`c-retry`、`rust-delivery`、`c-pty-final`、`rust-pty-delivery`。

## 合入统一生产基线

合入 `d7e7ec47c5315dffb6a0e2bad851fa1a1d785d30`，保留 R05 的 Selection 和只读沙箱、R06 的实时帮助和既有 P01 场景。refs、reflog、stash 和关联 diff、历史复用只读沙箱。仅当环境变量 `TIG_LS_REMOTE` 明确设为非空命令时，引用快照才按原始字节解析并传递该命令的 argv，在同一只读沙箱中执行。显式刷新仍按完整引用名恢复选中项，外部命令后的自动刷新保留行位置，匹配 C 的 detached HEAD 行为。

macOS arm64 的合并版通过 19 个锁定单测、8 个 PTY 驱动单测和 C03 smoke。冻结 C 和新 Rust 再次分别通过 R04 的九个真实 PTY 场景，全部仓库快照逐字节一致。R05 三个状态夹具的索引、引用和工作树快照一致。新增交叉场景 `r04-cross` 以 R05 的 `--r05-fixture` 为输入。它从 refs 打开 help，验证实时绑定，切到 status 并打开已暂存的补丁，再确认帮助关闭后恢复补丁，最后进入 reflog。前后 R05 快照一致。

最终候选 SHA-256 为 `466f9f6145bb219136c223ee8f07e83660c65327fd0834000ea71c4a3a4ed194`。本机复跑原始记录见 `/tmp/tig-r04-merge.6BsiWy`。R04 的 11 项冻结脚本通过 8 项和 21 条原断言，R06 的 3 项帮助脚本和 5 条原断言全部通过。detached HEAD 屏幕与 `TIG_LS_REMOTE` 的 refs 屏幕现已通过。K02 剩余三条皆为历史屏，分别涉及主视图的外部引用过滤与原始引用装饰、replace 引用和 ID 列装饰、reflog 子历史的分支与标签装饰顺序。
