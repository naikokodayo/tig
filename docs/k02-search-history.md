# K02 · 搜索历史

Rust 工作起点为 `49a7a9627f36296c58b2bff0c270071cfb67f373`，冻结 C 为 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。本轮 C 使用第二轮 K02 已构建的二进制，冻结归档的 SHA-256 为 `640a70234cfece7443e1d538c439fd3da544b9ea736c157867c8aef90c3e194f`，与本地 `git archive` 相同。

Rust 从启动时的提示历史取得搜索词。首个 `find-next` 或 `find-prev` 使用当前配置编译搜索词。交互式提示将非空输入写入历史，空搜索继续当前搜索。设置 `history-size = 0` 的会话启动时关闭持久化。数据优先使用 `$XDG_DATA_HOME/tig/history` 或默认的 `$HOME/.local/share/tig/history`，所选路径无法打开时回退到 `$HOME/.tig_history`。历史采用普通逐行格式，按 C 的容量、索引和去重规则保存。仓库根目录不参与历史文件的默认选址。对于配置容量为 1 且已存在两行的文件，冻结 C 会因 Readline 历史基址前移而无法预载。Rust 保留同样的 `No previous search`，后续显式搜索和写回仍可用。

## K02 接入

冻结 `test/tools/libtest.sh` 用 `tig --version | grep readline` 实现探测，并将先决条件明确说明为 “a tig compiled with readline”。冻结 C 的 `src/tig.c` 仅在 `HAVE_READLINE` 构建中输出 `readline version` 和库版本。Rust 安装契约用 `tig --version` 校验 Cargo 安装的可执行文件，现有输出为 `tig version 0.1.0`。保留 Rust 版本输出和冻结先决检查。K02 原矩阵继续记录 C 通过而 Rust 跳过。补充验证单列，同样使用冻结脚本生成的步骤与两份期望，按原 `git diff --no-index -w` 语义比较 `main.screen` 和 `stderr`。驱动只替换保存文件的位置并对同一夹具提供 PTY，原始矩阵及既有证据保留。 [安装契约](../INSTALL.adoc) · [K02 判定](k02-replay.md)

## 本机复跑

使用 Rust 1.97.0，主机 `aarch64-apple-darwin`。用 `rustup which --toolchain 1.97.0` 取得 Cargo 与 rustc 路径，设定 `RUSTC` 后运行 `cargo build --release --offline --locked` 和 `cargo test --release --offline --locked`。两份冻结归档各使用独立的 PATH 与 HOME，通过以下命令运行原脚本。

```sh
K02_TEST_SHELL=1 TEST_OPTS=verbose /usr/bin/script -q /dev/null \
  /usr/bin/make -k V=1 SYSTEM_TIG=1 TEST_SHELL="$run/k02" \
  test/main/search-preload-test test/main/search-test
```

Rust 侧另传 `-o test/tools/test-graph`，本轮只复跑搜索。补充 PTY 验证还覆盖交互式空历史反馈、显式搜索、空词复用、退出写回及重启、相邻仓库复用同一 HOME、HOME 数据目录优先、XDG 配置开关、写回大小以及退出后的 `stty -g`。所有写入位于新建的临时夹具。

本机为 macOS 26.6（25G5057c）、Apple Git 2.50.1。锁定离线 release 构建成功，Rust 单测通过 32/32。冻结 C 的预加载通过 2/2，Rust 由原先决条件跳过。冻结普通搜索在 C、Rust 基线和本次候选均通过 8/8。独立 PTY 补充重放的 `main.screen` 和 stderr 在 C 与 Rust 之间逐字节相同，并满足冻结的两条期望。双方的交互验证和超容量验证均通过，退出后终端属性与启动前一致。

日志、夹具、二进制和复跑驱动保存在 `/tmp/tig-search-history.p2rVkk`。原脚本结果见 `{c,rust,baseline}-frozen-clean.log`，交互验证见 `pty-{c,rust}.log`，容量边界见 `pty-c-overlimit-verified.log` 和 `pty-rust-overlimit.log`。初次将 `script` 的 stdin 接到 `/dev/null` 时，macOS 向 PTY 送出 Ctrl-D，两个 Rust 版本均先向下滚动 7 行，导致前 3 条普通搜索断言失败。初次日志和差异另存，洁净复跑由 `replay.py` 在子进程结束前保持输入管道打开。C 与 Rust 二进制的 SHA-256 分别为 `5c66c67f8db7fdd59d17132b6ecc22e770ac98674872ae1f295902fc1890aa20` 与 `c99ae4c13e1d8853c5cbcbdd6e23bea422656b637cc472198b1d7f119784670a`。

本轮覆盖搜索行为，完整 K02、checkout/编辑器、图和大仓库性能门仍由集成轮复验。

## Rust 补充验证入口

以下命令从仓库根目录在真实 macOS 终端的脚本中执行。冻结 C 的构建依赖见 K02 文档。原测试在独立 HOME 下生成固定的 `steps`、期望、原断言记录和仓库夹具。保持终端 stdin 打开，避免 `script` 把 EOF 转为 Ctrl-D。 [K02 构建和夹具](k02-replay.md)

```sh
set -e
run=$(mktemp -d /tmp/tig-search-replay.XXXXXX)
cargo197=$(rustup which --toolchain 1.97.0 cargo)
export RUSTC=$(rustup which --toolchain 1.97.0 rustc)
"$cargo197" build --release --locked --offline --target-dir "$run/product"
"$cargo197" build --manifest-path tools/p01/Cargo.toml --release --locked --offline \
  --target-dir "$run/driver"

mkdir "$run/frozen" "$run/frozen-home"
git archive d0e095978f15f90f273cb3dc7c496d65d290afe6 | tar -xf - -C "$run/frozen"
"$RUSTC" --edition 2021 tools/compat/k02.rs -o "$run/k02"
(
  cd "$run/frozen" || exit
  HOME="$run/frozen-home" GIT_CONFIG_NOSYSTEM=1 K02_TEST_SHELL=1 TEST_OPTS=verbose \
    /usr/bin/make -k V=1 CC=/usr/bin/clang TEST_SHELL="$run/k02" \
    test/main/search-preload-test test/main/search-test
)

driver="$run/driver/release/tig-pty-baseline"
c_tig="$run/frozen/src/tig"
fixtures="$run/frozen/test/tmp/main"
"$driver" --search-history "$c_tig" "$run/product/release/tig" "$fixtures" "$run/positive"

if "$driver" --search-history "$c_tig" /usr/bin/true "$fixtures" "$run/negative" \
  >"$run/negative.log" 2>&1; then
  echo 'Expected the missing screen to fail' >&2
  exit 1
fi
grep -F 'missing screen or expectation main.screen' "$run/negative.log"
```

入口要求冻结 C 的退出记录为零且原 2 条和 8 条断言全部到达并通过。运行时仅将固定步骤中的屏幕保存路径指向新目录，每个二进制使用独立的仓库副本与 HOME。驱动检查子进程退出、stdout、stderr、PTY 转录、termios 恢复和写回的 `.tig_history`，并依原规则比较预加载及普通搜索的全部屏幕。所有实际文件和屏幕差分保存在输出目录。反例中的 `true` 自行退出成功，驱动仍因缺少 `main.screen` 以非零退出。该入口给出补充 PTY 证据，K02 原脚本的 Readline 跳过单独保留。

本机在产品提交 `9ce9533e86e35c4f61ed0f1ff559eadd8f13a1b6` 上以 Rust 1.97.0 arm64 完成产品和驱动的锁定离线 release 构建，P01 单测通过 9/9。新解包的冻结 C 原脚本通过 2/2 和 8/8，使用同一候选二进制运行原框架得到预加载按 Readline 条件跳过、普通搜索通过 8/8。补充入口的 C 和 Rust 均通过 2/2 和 8/8，四个 PTY 会话均恢复 termios，预加载屏幕和 stderr 逐字节相同。初次探查使用 5 秒上限时出现一次候选超时，最终入口采用原脚本的 10 秒上限，使用新夹具成功复跑。

实际日志和文件位于 `/tmp/tig-search-driver.unVGAc`，包括 `original-c.log`、`original-rust.log`、`positive.log`、`negative-fresh.log` 和 `positive/` 下的两侧文件。候选 SHA-256 为 `59c523516427ef3cbffb8fe63056c270f752b91497df83e6e2f8b46f227dc805`。
