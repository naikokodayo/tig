# P01 · macOS PTY 对照基线

在 Apple Silicon 上从迁移工作树根目录执行。需要 macOS Command Line Tools、Git、Cargo 和 Rust 1.81 或更新版本。首次运行需要访问 GitHub 和 crates.io。可在 `PATH` 上选择构建工具。C 的 Makefile 会在检测到 Homebrew 安装时使用其中的 ncurses、readline 和 PCRE2。

```sh
PATH=/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin \
    cargo run --release --locked --manifest-path tools/p01/Cargo.toml --bin p01-run -- \
    /tmp/tig-p01-arm64-30 30
```

目录必须是新目录。可用 `0` 只采集首次样本，或在轮数之后传入已构建的新原型二进制绝对路径，用同一驱动添加第三组。第三组使用相同的参数、配置、动作与锚点，原型构建方式需另行记录。运行目录保留 C、旧 Rust、驱动的构建与实测输入。子进程使用独立 HOME、固定 locale、终端型号和 tigrc，并禁用用户和系统 Git 配置。夹具生成只写实验目录。

当前入口由 `p01-run` 负责构建、夹具、采集编排和统计，采集仍调用 `tig-pty-baseline`。可用同一入口从现有样本重算统计，不执行采集。

```sh
cargo run --release --locked --manifest-path tools/p01/Cargo.toml --bin p01-run -- \
    --summary /tmp/tig-p01-arm64-30/samples.tsv
```

旧 Shell/AWK 入口保留在冻结提交 `e5e64fbef1a27ca1c4078e3dc4bca8312e37c0af`。在该提交的工作树根目录执行 `/bin/sh tools/p01/run.sh NEW-RUN-DIR 30` 可复跑旧流程。下方历史实测的采集提交为 `0821282f8c94d792535655735049b6cccc5460ac`，归档统计取自 `44e7af184d8bef5678f6ee64409a421256a0239a`。

## Rust 编排迁移验证

- 对证据包的 496 条原始样本，分别用冻结的 `LC_ALL=C awk -f tools/p01/summary.awk samples.tsv` 和新入口的 `--summary samples.tsv` 重算，双方输出与归档 `summary.tsv` 逐字节一致。
- 在 Apple Silicon 上用新入口执行 `NEW-RUN-DIR 0`，采集 16 条首次样本。夹具 HEAD、父关系、归档和 raw 输入哈希与冻结证据一致，`shasum -a 256 -c samples.sha256` 校验通过 151 项。
- 首次试跑的 16 条应用退出码、信号和 termios 状态与冻结证据一致，其中 15 条的驱动退出码也一致。旧 Rust 小仓库首屏有一次未出现，驱动返回 1。以相同二进制和夹具直接复跑 PTY 驱动时首屏和动作锚点均出现，驱动返回 0。
- 用旧入口和新入口对比缺少参数、参数过多、已有输出目录、非法轮数、缺失原型和原型不可执行的退出码，7 个输入一致。

## 采集口径

- C 固定 `d0e095978f15f90f273cb3dc7c496d65d290afe6`，以 `make V=1 CC=/usr/bin/clang` 构建。旧 Rust 固定 `4508bc0f8ea07ba7c6a38277774589f17bb90c87`，执行 `cargo build --release --locked --bin tig`。每轮按场景运行 C、旧 Rust、可选原型。
- 夹具含单提交仓库、双父合并仓库和 256 提交历史。大夹具在末次提交加入 4,096 行。编排程序固定作者、时间、分支、文件内容及提交顺序。保存 HEAD、提交父关系序列和归档哈希。
- Rust 驱动分配 24×100 PTY，并为被测进程配置控制终端。管道场景经独立 pipe 传入普通文本、`--pretty=raw` 的 Git 日志或 `--stdin` 的修订名。标准输出与直接写入 `/dev/tty` 的屏幕数据共用 PTY，标准错误单独保存。
- `first_us` 由单调时钟从启动 PTY 监督进程计到 VT100 解码后首次出现目标文本。监督进程在被测进程退出后保持控制终端存活，以便对比 termios。首屏计时包含共同的监督进程启动和屏幕解码成本。
- `response_us` 从发出按键或 resize 到动作锚点首次出现。小仓库以 Enter 打开 diff 分栏。历史和长 diff 等待完整行数后以 `Z` 跳转末行，resize 用例将 24 行增到 40 行并等待之前不可见的提交。动作锚点在触发前必须不可见。
- 每个等待阶段使用两秒超时。完成测量后发送 `Q`，记录应用退出码或信号、进程组超时、termios、光标可见状态和 PTY 输出量。通过要求退出码为 0、所有该场景锚点出现、termios 恢复且光标可见。
- 第 0 轮是每个场景的首次观测，系统缓存未清空，构建和生成夹具可能已加热缓存。`summary.tsv` 仅对后续轮次中通过的样本计算 nearest-rank p50/p95。失败样本的锚点和计时仍保存在 `samples.tsv`。

## 证据格式

- `environment.txt`、`*-build.log`、`binaries.txt`、`fixtures.*`、`tigrc` 保存环境、确切构建命令、链接库及 SHA-256。
- `samples.tsv` 和 `summary.tsv` 保存原始指标和统计。空白计时表示目标没有出现或动作未执行。原始记录还包含驱动自身退出码。
- `samples/` 每次运行保存命令参数、pipe 字节、标准错误、原始 PTY 字节、解码屏幕以及 termios 前后值。用 `shasum -a 256 -c samples.sha256` 校验样本。二进制保留在运行目录中。

## Apple Silicon 实测

2026-12-01 在 Apple M1 Pro、macOS 26.6（25G5057c）上通过旧 Shell 入口采集 30 个暖轮次。使用 Apple Git 2.50.1、Apple Clang 21.0.0、Rust 1.81.0。C 使用 `-O2` 并链接 Homebrew ncursesw。

- 8 个场景，每场景每种实现各采 1 次首次观测和 30 次后续观测，共 496 条记录。C 通过 248/248，旧 Rust 通过 155/248。两端所有首屏锚点都出现，四个动作场景均记录到动作锚点。
- 旧 Rust 的普通管道、raw 和 rev 各失败 31/31 次。程序出现首屏后报 `Failed to initialize input reader`，退出码为 1，且 termios 与启动前不同。macOS 自带的 `script` 启动独立控制终端后也复现了三个退出和 termios 差异，命令与输出见证据包内的 `independent-pipe.sh` 和 `independent-*.log`。C 对应三组均正常退出并恢复 termios。
- 旧 Rust 的 resize 在正式采样中通过 31/31 次。正式采样前的试跑曾有一次未出现 resize 锚点，尚未定位原因。
- 小仓库的首屏 p95 为 C 81.4 ms、旧 Rust 211.2 ms。Enter 打开 diff 分栏的 p95 为 C 18.3 ms、旧 Rust 197.9 ms。这是单机基线，系统缓存和并行负载没有单独控制。 [暖样本统计](evidence/p01-arm64/summary.csv)
- 样本清单的 4,712 个 SHA-256、构建产物哈希和全部 p50/p95 已校验。证据包内的 `environment.txt` 记录采集提交，`summary-checkout.txt` 记录排除失败样本后重新统计所用的提交。 [证据包](evidence/p01-arm64/run.tar.gz) · [证据文件校验](evidence/p01-arm64/SHA256SUMS)

在同一次运行的 C 副本中执行上游原始测试，通过 156 项测试的 591 条断言。缺少 `diff-highlight` 和需要 AddressSanitizer 的测试各跳过一项。证据包内保留 `c-test.log` 和 `c-test.exit`。

```sh
cd /tmp/tig-p01-arm64-30/c
/usr/bin/env -i PATH=/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin \
    HOME=/tmp/tig-p01-arm64-30/home GIT_CONFIG_NOSYSTEM=1 TERM=xterm-256color \
    /usr/bin/script -q /dev/null /usr/bin/make test V=1 CC=/usr/bin/clang \
    </dev/null >/tmp/tig-p01-arm64-30/c-test.log 2>&1
```

P01 覆盖退出、屏幕、基本恢复和计时。三方同机性能、资源数据和分栏焦点试验见 [P03 采用决定](p03-decision.md)，异常路径的终端恢复见 [P02 终端原型](p02-prototype.md)。
