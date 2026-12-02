# 原生构建和归档验收

基线为 `ebe6ac3866dfb4b0bfb5552e650e2038a792ebfd`。新增的 [Native package acceptance](../.github/workflows/native.yml) 可用 `workflow_dispatch` 手动选择平台组，也可由同一仓库的工作流通过 `workflow_call` 调用。默认组为 `macos-arm64`。推送到 `ci/tig-cross-platform-validation` 或其 `/` 下的分支时运行全矩阵。既有 [macOS arm64 CI](../.github/workflows/macos.yml) 的 push、pull_request 和完整 K02 验收使用原流程。发布前仍须通过 K02。

截至 2026-12-02，GitHub 标准 hosted runner 标签与 Rust 1.97.0 的工具链对应如下。六个目标对应的完整 Rust 主机包均从 Rust 官方分发地址收到 HTTP 200，远端工具链安装和编译由相应作业实际验证。[GitHub runner 标签](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) · [Rust 1.97.0 发布说明](https://blog.rust-lang.org/2026/07/09/Rust-1.97.0/) · [Rust 1.97.0 分发清单](https://static.rust-lang.org/dist/channel-rust-1.97.0.toml)

- `macos-arm64` 使用 `macos-26`，目标 `aarch64-apple-darwin`。
- `macos-intel` 使用 `macos-15-intel` 和 `macos-26-intel`，均为 `x86_64-apple-darwin`。
- `linux` 使用 `ubuntu-24.04` 和 `ubuntu-24.04-arm`，分别为 `x86_64-unknown-linux-gnu`、`aarch64-unknown-linux-gnu`。
- `windows` 使用 `windows-2025` 和 `windows-11-arm`，分别为 `x86_64-pc-windows-msvc`、`aarch64-pc-windows-msvc`。
- `all` 选择所有组。任一目标失败时该目标的作业失败，其余作业继续收集证据。

每个作业核对 runner、系统和 Rust 主机架构，按明确的目标执行 `cargo fetch --locked`、`cargo test --locked --offline --release`，然后用同一工具链安装和卸载 `tig` 与 `tig-pick`。安装及解包后检查双产品的 Mach-O、ELF 或 PE 架构。POSIX 作业复用 Rust 的 `tig-pty-baseline`，在隔离仓库中用真实 PTY 验证历史、Enter 打开的 diff、status、键盘退出和终端恢复。选择器独立校验退出状态及 stdout 中的一行完整提交 ID。归档含双产品、许可证、默认配置及手册源文件。

通过全部检查的目标会上传 `tig-<版本>-<目标>.tar.gz`（Windows 为 `.zip`）及相邻的 `.sha256`，可供后续发布流程取用。GitHub 外层 artifact 名含 runner 标签，两个 Intel 镜像的候选归档可分别下载。独立的证据 artifact 收集 Rust 主机、提交 SHA、PTY 输出和选择结果。采用这些候选前仍需完成相应平台验收。本工作流只上传 Actions artifact。

## 平台实现接入

双父合并 `58e8b6a03d8df052efcd96dbd249c04ab204d7a4` 保留 macOS arm64、Intel 以及 little-endian Linux arm64、x86_64 的编译门。Linux 复用同一 Rust PTY 驱动。Ubuntu 作业安装 `bubblewrap` 和提供 tinfo 链接文件的 `libncurses-dev`，先以普通 runner 用户验证实际 namespace 和只读隔离。预检失败会阻止验收与归档上传。系统级 AppArmor 和 userns 设置不需要调整。[Ubuntu Bubblewrap](https://packages.ubuntu.com/noble/admin/bubblewrap) · [Ubuntu ncurses 开发包](https://packages.ubuntu.com/noble/libncurses-dev)

Windows 用 `Get-Command git.exe` 解析实际 Git 路径，核验 PE 架构并以绝对路径设置 `TIG_NATIVE_GIT`。首次执行两产品单测及 Rust 的 `windows_conpty` 集成测试，然后安装、归档、解包和核验。第二轮只串行复跑 `windows_conpty`，复用同一 Cargo target 目录并传入指向解包目录的 `TIG_NATIVE_BINDIR`。测试创建独立夹具并验证输出、退出和会话恢复。原生 Git、VC 工具链或 Windows SDK 不可用时，作业失败，候选归档不上传。两轮日志分别保存。ConPTY 的画面交给 VT100 解析器重建，支持光标定位和宽字符。

Intel 两个原生 runner 在打包与 PTY 验收后执行完整 K02。入口读取实际 `brew --prefix`，检查 C 和 Rust 产物均为 x86_64，并核对 K02 的生产 SHA 与发布标记。两侧使用同一冻结 C 归档，Rust 从当次检出的生产 SHA 归档重新构建。严格 PTY 配对在整个子进程生命周期保持输入打开。arm64 原工作流继续使用其原有完整 K02。

初轮候选 [46797827616](https://github.com/naikokodayo/tig/actions/runs/46797827616) 的两个 Windows 和两个 Ubuntu 作业均停在编译前。

- Windows x64 枚举出 `ucrt64/bin/git.exe` 和 `cmd/git.exe`，ARM64 枚举出 `clangarm64/bin/git.exe` 和 `cmd/git.exe`，均位于 `C:\Program Files\Git`。入口逐行转换带空格的路径、核验 PE 并执行 `git --version`，选用首个可运行的同架构候选。所有候选失败时阻止测试和归档。
- Ubuntu 24.04 两种架构均报告 `loopback: Failed RTM_NEWADDR: Operation not permitted`。Ubuntu 的默认 userns 规则允许创建 namespace，但会限制其中的 capability。预检只在这一错误且 AppArmor 的 userns 限制为 1 时，从 Noble 的 `apparmor-profiles` 包提取并加载发行版随附的 `bwrap-userns-restrict`。该 profile 绑定 `/usr/bin/bwrap`，允许它完成 namespace 配置，再限制子进程的 capability。加载后用普通 runner 用户重跑同一隔离预检，全局安全设置保持原值。重跑失败会终止作业。[Ubuntu 24.04 userns 规则](https://documentation.ubuntu.com/release-notes/24.04/#unprivileged-user-namespace-restrictions) · [Noble profile 软件包](https://packages.ubuntu.com/noble/apparmor-profiles)

本机用两种架构的 CRLF 候选清单、模拟版本调用及 PE 正负控验证 Windows 选择器；用成功、恢复、仍失败及非预期错误四种预检结果验证 Linux 分支。发行版 profile 已在 Noble 容器通过 parser 检查。后续原生矩阵已覆盖这两项修复。

同轮的 `macos-15-intel` 和 `macos-26-intel` 均通过构建、两产品各 38 项单测、安装和 PTY 验收，随后完整 K02 的离线驱动构建找不到 `vt100`。当时 P01 的下载发生在临时烟测 HOME 内，随夹具一起清理。现在按所选目标在正常 runner Cargo 缓存中预取两份锁图，并在切换 HOME 前离线构建 P01。独立空缓存测试复现了仅预取主锁图时的失败，补齐 P01 后，模拟 K02 的隔离 Cargo home 仅链接缓存即可离线构建 x86_64 驱动并解析主锁图。证据见 `/tmp/tig-intel-cache.AT8txy`。同轮 arm64 原生打包通过。后续两个原生 Intel runner 均通过完整 K02。

## 原生矩阵验收

[原生矩阵 46939881625](https://github.com/naikokodayo/tig/actions/runs/46939881625) 的七个 runner 均通过。
两种 Windows 架构在构建与解包后各通过六个 ConPTY 场景，覆盖 Ctrl+C 的退出码、
管道补丁、选择器 stdout、索引锁冲突及拒绝替换时的字节保全、单文件暂存和
取消暂存、外部编辑器及终端模式恢复。两个 Intel 作业均通过完整 K02。
Apple Silicon 的完整 K02 有[独立作业](https://github.com/naikokodayo/tig/actions/runs/46939881029)。

发布归档取自最终提交对应的通过作业。两台 Intel runner 均通过时，
发布 macOS 15 Intel 的归档。发布的 `SHA256SUMS` 覆盖六个目标。

## 本地复跑

在 Apple Silicon 主机上从仓库根目录运行。分配独立的 Cargo target 目录，避免与其他工作区的构建共用编译输出。

```sh
native_work="$(mktemp -d /tmp/tig-native.XXXXXX)"
RUNNER_TEMP="$native_work" CARGO_TARGET_DIR="$native_work/target" \
  RUNNER_ARCH=ARM64 TIG_TARGET=aarch64-apple-darwin \
  bash .github/workflows/native-package.sh
(cd "$native_work/tig-native-dist" && shasum -a 256 -c *.sha256)
```

本机 arm64 复跑通过双产品各 37 项 release 测试、历史及 diff、status、选择器、终端恢复、卸载及归档 SHA-256 校验。日志、PTY 证据和归档见 `/tmp/tig-native-sh.N3Kw5H`。`actionlint 1.7.12`、Bash 语法检查及 Rust 格式检查通过。

双父合并的原生 arm64 完整 K02 也通过，`release-passed` 逐字节对应合并 SHA。归档和分类证据见 `/tmp/tig-merge-intel.5dMyfH/arm-full`。同一版本的无 Python 打包复跑见 `/tmp/tig-merge-intel.5dMyfH/arm-package-final`。

## Intel 二进制的 Rosetta 实测

在 Apple Silicon 的 macOS 26.6（25G5057c）、Darwin SDK 26.5 及 Apple Git 2.50.1 上构建。Rust 1.97.0 的 x86_64 release 测试中 `tig` 和 `tig-pick` 各通过 37 项，P01 驱动通过 5 项。`lipo -archs` 确认产品与驱动均为 x86_64 Mach-O。`arch -x86_64` 运行驱动后，真实 PTY 通过历史、diff、status、退出和恢复断言，`tig-pick` 的独立 stdout 与 Git 的 OID 逐字节一致。还验证了双产品独立安装、实验归档解包后的架构和执行、以及卸载。原选择器对照驱动通过 17 项原 C 和 21 项 Rust 检查，C 二进制为同机 arm64 冻结参考。证据见 `/tmp/tig-intel-check.3LqxP9`。

```sh
rustup target add --toolchain 1.97.0 x86_64-apple-darwin
intel_target="$(mktemp -d /tmp/tig-native-intel.XXXXXX)"
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export SDKROOT="$(xcrun --sdk macosx --show-sdk-path)" CARGO_TARGET_DIR="$intel_target"
cargo_197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo_197" fetch --locked --target x86_64-apple-darwin
"$cargo_197" test --locked --offline --release --target x86_64-apple-darwin
"$cargo_197" build --locked --offline --release --target x86_64-apple-darwin --bins
intel_bin="$intel_target/x86_64-apple-darwin/release"
/usr/bin/arch -x86_64 "$intel_bin/tig" --version
"$RUSTC" --edition 2021 tools/compat/k02.rs -o "$intel_target/k02"
"$intel_target/k02" "$intel_target/original-suite" "$intel_bin/tig" "$intel_bin/test-graph"
```

原始 `k02.rs` 双侧各记录 158 个冻结脚本，运行器退出 1。arm64 C 参考通过 591 条断言，Rosetta 候选通过 581 条。候选在 `filter-args` 和 `show-changes` 共失败 5 条断言，`search-preload` 跳过，`status/file-filter` 的脚本退出 1。另有 `show-changes` 超时记录，归因仍需在相同测试模式及原生 Intel runner 上复核。逐脚本结果见 `/tmp/tig-intel-check.3LqxP9/original-suite/results.tsv`。

双父合并后以同一 x86_64 二进制单独复跑 `show-changes`。关闭输入时通过 6 项，10 秒超时并缺最后三张屏幕。保留输入的首轮通过 8 项，超时发生在冲突屏幕之后、最后的 refs 屏幕之前。保持同一原始 10 秒阈值重跑通过全部 9 项，完整严格配对也通过全部 9 项。30 秒加 trace 的单独诊断同样通过，确认最后阶段完成了 refs 查询、历史和 status 重载。现有证据定位到 Rosetta 样本的时间敏感性，原断言与工作流的超时均保留。样本见 `/tmp/tig-merge-intel.5dMyfH/show-*`。

合并后的正式输入模式使用 `k02-release --strict-clean-pty RUN_DIR TIG TEST_GRAPH`。arm64 C 参考和 Rosetta 候选各运行 158 个冻结脚本，通过断言分别为 591 和 583。原始配对退出 1，三个既有差分分别是 `filter-args` 的两条 Git trace、`status/file-filter` 的四条未到达 trace，以及 `search-preload` 的 Readline 跳过。用同一 K02 分类器与 x86_64 Rust PTY 驱动复核，前两项通过 Git argv 与屏幕补证，Readline 项通过正向 PTY 和两项负控，最终分类为 153 项原断言通过、2 项原版同样跳过、2 项 trace 补证及 1 项 PTY 补证。诊断分类器的出口为 0，证据位于 `/tmp/tig-merge-intel.5dMyfH/{strict/results.tsv,proofs/release.tsv}`。

`/usr/bin/arch -x86_64 /usr/sbin/sysctl -n sysctl.proc_translated` 在该主机返回 `1`，原生打包入口会拒绝这种运行方式。原生 Intel 验收结果见上节。完整 arm64 K02 的执行记录见现有 [macOS 发布说明](macos-release.md)。
