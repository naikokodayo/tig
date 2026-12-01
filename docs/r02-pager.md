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
