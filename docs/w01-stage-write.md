# W01 · status 与 stage 写入

Rust/NSH 从生产基线 `d7e7ec47c5315dffb6a0e2bad851fa1a1d785d30` 实现。行为对照使用冻结上游 C `d0e095978f15f90f273cb3dc7c496d65d290afe6` 的 `status.c`、`stage.c` 和原测试。写入验收只在新建隔离仓库执行。

status 支持文件和区段暂存或取消暂存。stage 支持完整 hunk、连续变更段和单行。重命名的整文件操作传递涉及的原字节路径，重命名和二进制补丁可从文件行操作。丢弃工作区变更需确认，取消确认保留当前内容。未合并文件和重命名的丢弃需要由 Git 显式解决。折叠的未跟踪目录需先展开。自定义 diff 输出若无法与 Git 的标准补丁逐字节核对，整文件操作仍可从 status 发起。

写请求先独占 Git 索引的 `index.lock`，再比对状态记录、文件版本和所选预览的原始补丁。Git 在私有索引中执行更新，成功后以原子重命名提交索引。复制保留索引 mtime，供 Git 识别 racy-clean 条目。丢弃使用索引副本作为输入，工作区写入成功后释放锁。失败后重读状态。状态和预览读路径继续经 macOS 禁写沙箱。与 Git 遵守同一索引锁的写入串行，外部编辑器仍可在最后一次校验之后直接修改工作区文件。

## 复跑

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo +1.97.0 test --locked --offline --release --target aarch64-apple-darwin
cargo +1.97.0 build --locked --offline --release --target aarch64-apple-darwin
cargo +1.97.0 build --manifest-path tools/p01/Cargo.toml --locked --offline --release
run="$(mktemp -d /private/tmp/tig-w01.XXXXXXXX)"
TERM=xterm-256color TIG_PTY_TIMEOUT_MS=4000 \
  tools/p01/target/release/tig-pty-baseline --w01 \
  "$PWD/target/aarch64-apple-darwin/release/tig" "$run/write"
```

`--w01` 只接收二进制和一个全新的证据目录，并在其中生成 Git 仓库和 HOME。每步的 `.index` 保存 `git ls-files --stage -z`，`.hashes` 保存工作区文件的原始 blob 哈希。测试保持同一冲突文件的 stage 1、2、3，并用含 glob 元字符的路径验证 literal 选择。PTY 驱动另检查退出状态、进程回收和 termios 恢复。

原测试按 [K02 接入方法](k02-replay.md) 分别在两份冻结归档中复跑。C 和 Rust 二进制各通过独立的 PATH 目录暴露为 `tig`，测试 HOME 独立，完整保留原断言。

```sh
SYSTEM_TIG=1 TEST_OPTS=verbose /usr/bin/script -q /dev/null \
  /usr/bin/make -k V=1 CC=/usr/bin/clang test/status/*-test test/stage/*-test
```

## macOS arm64 验收

Apple M1 Pro、macOS 26.6（25G5057c）、Apple Git 2.50.1、Rust 1.97.0。锁定离线 release 构建通过，18 条单测通过。C 二进制 SHA-256 为 `46f25fa9c9b04055675258889c5e200aa76c5720fbbe812b31286e33413d3968`，Rust 为 `eff6d6dcec72a9718d5c1a4d9c4409ec7e4edbda6dd511ffe229ac0beee518db`。

W01 的真实 PTY 通过整文件暂存和取消暂存、部分 hunk 暂存、完整 hunk 暂存和丢弃、单行反向应用及取消丢弃。夹具覆盖二进制、仅 mode 变化、重命名和无末尾换行文本。既有索引锁及两类过期资料均被拒绝，索引 stages 和工作区哈希保持一致。进程以 0 退出，termios 恢复，PTY 会话回收。证据位于 `/private/tmp/tig-w01.QOLX6SBw/fixture-17/pty`。另复跑三个 R05 只读 PTY，其索引和工作区前后快照逐字节一致。

17 项冻结脚本中 C 通过 105 条原断言，Rust 通过 78 条、失败 12 条、未到达 15 条。`stage/gh-410-test`、`stage/split-chunk-test` 和 `stage/update-part-test` 的 10 条原断言均通过。其余差异仍涉及 C 专用 Git 追踪、文件名分栏显示、editor、以及主视图未提交变化和 stage 导航，保留给 K02。配对日志为 `/private/tmp/tig-w01.QOLX6SBw/pair-c.log` 和 `/private/tmp/tig-w01.QOLX6SBw/pair-rust-exact.log`。

## 与生产候选合并

在 W01 `3a3402029639b0144dd60c5a9b2097af6fae72c9` 合入生产 `d3d96c4c048bda23c976b1a117c6d11fa4b6afae`。保留 R02 的 diff 刷新锚点，按路径原字节和新侧行定位。W01 stage 刷新从状态入口重读原始补丁，清除拆分缓存，写入继续按状态版本和原补丁校验。R03 的 NUL 路径批次和 W01 的原始补丁批次各自走原入口。P01 保留 R03、R04、R05、W01 场景和各自的 Git 环境，外部命令退出后的状态和引用刷新继续共用原入口。

同机 arm64 锁定离线构建通过，生产单测 23/23，PTY 驱动单测 3/3。统一候选 SHA-256 为 `afca12f55a11911843f20ab22beb52e32cbeb25b903dbdfa85f0e232fc1d6316`。两组独立 `--w01`、三组 R05 只读、R04 的九组及 `r04-cross`、C03 smoke 均通过。R05 与交叉场景的前后快照逐字节一致。

另在新建的单文件仓库中分别创建 linked worktree 和 split-index。把 `file.txt` 工作区内容改为与暂存版本不同，用 `TIG_SCRIPT` 依次运行 `:5`、`:status-update`、`:quit`，核对 index blob 等于工作区内容，再用 `:3`、`:status-update`、`:quit` 取消暂存。两个夹具的 index stage 记录恢复到初始值，工作区 blob 哈希一致。linked worktree 的主索引 SHA-256 一致，split-index 在写入后仍返回 shared index 路径。原始记录保存在工作区的 `target/w01-merge`。

## 第三轮 K02 后续

快进至 `35d726ff73a84c812a4c42f405ecc295f1feaddc` 后，在两份冻结 C 归档中配对复现。基线 Rust 的 `stage/default-test` 通过 12/14，`status/file-name-test` 通过 2/5。空文件标题的 `0%` 已在此基线通过。其余三个屏幕缺失是因为从空预览暂存后提前关闭了 stage，下一条关闭请求结束了会话。

stage 的统计跳转按窗格高度居中，整个区段更新后从原区段行恢复父状态选择。空未跟踪预览拒绝暂存，仍可在 status 直接暂存空文件。分栏中暂存非空未跟踪文件后，预览接续未跟踪列表中的下一项。索引锁、原字节路径、状态版本、补丁校验和只读沙箱沿用原实现。

Rust 1.97.0 锁定离线 arm64 构建通过，31 条单测通过。冻结的五项 stage 原脚本与 `status/file-name-test` 两端各通过 31 条原断言。六组 C/Rust 的 index stages、目标树 ID 和工作区文件 SHA-256 分别一致。真实 W01、W02 和 W01/W02 交叉 PTY 通过。W02 长驱动路径复跑时截断了确认提示，使用同一驱动的短路径副本重跑通过。Rust 二进制 SHA-256 为 `9ab9806dbcbd08fc30fbd1c27018f4f6f3ef0716ab2b6b2b9d442bc25c08d01d`。构建、配对和快照保存于 `target/w01-follow`，PTY 路径记录在其中的 `pty-path`。
