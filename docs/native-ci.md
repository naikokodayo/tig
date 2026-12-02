# 原生构建和归档验收

基线为 `ebe6ac3866dfb4b0bfb5552e650e2038a792ebfd`。新增的 [Native package acceptance](../.github/workflows/native.yml) 可用 `workflow_dispatch` 手动选择平台组，也可由同一仓库的工作流通过 `workflow_call` 调用。默认组为 `macos-arm64`。既有 [macOS arm64 CI](../.github/workflows/macos.yml) 的 push、pull_request 和完整 K02 验收使用原流程。发布前仍须通过 K02。

截至 2026-12-02，GitHub 标准 hosted runner 标签与 Rust 1.97.0 的工具链对应如下。六个目标对应的完整 Rust 主机包均从 Rust 官方分发地址收到 HTTP 200，远端工具链安装和编译由相应作业实际验证。[GitHub runner 标签](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) · [Rust 1.97.0 发布说明](https://blog.rust-lang.org/2026/07/09/Rust-1.97.0/) · [Rust 1.97.0 分发清单](https://static.rust-lang.org/dist/channel-rust-1.97.0.toml)

- `macos-arm64` 使用 `macos-26`，目标 `aarch64-apple-darwin`。
- `macos-intel` 使用 `macos-15-intel` 和 `macos-26-intel`，均为 `x86_64-apple-darwin`。
- `linux` 使用 `ubuntu-24.04` 和 `ubuntu-24.04-arm`，分别为 `x86_64-unknown-linux-gnu`、`aarch64-unknown-linux-gnu`。
- `windows` 使用 `windows-2025` 和 `windows-11-arm`，分别为 `x86_64-pc-windows-msvc`、`aarch64-pc-windows-msvc`。
- `all` 选择所有组。任一目标失败时该目标的作业失败，其余作业继续收集证据。

每个作业核对 runner、Python 进程和 Rust 主机架构，按明确的目标执行 `cargo fetch --locked`、`cargo test --locked --offline --release`，然后用同一工具链安装和卸载 `tig` 与 `tig-pick`。安装及解包后检查双产品的 Mach-O、ELF 或 PE 架构。POSIX 冒烟在新建的隔离仓库中启动解包后的二进制，等待真实 PTY 渲染提交标题，向 `tig` 发送 `q`，向 `tig-pick` 发送 Enter，检查退出状态和独立 stdout 中的提交 ID。归档含双产品、许可证、默认配置及手册源文件。

通过全部检查的目标会上传 `tig-<版本>-<目标>.tar.gz`（Windows 为 `.zip`）及相邻的 `.sha256`，可供后续发布流程取用。GitHub 外层 artifact 名含 runner 标签，两个 Intel 镜像的候选归档可分别下载。独立的证据 artifact 收集 Rust 主机、提交 SHA、PTY 输出和选择结果。采用这些候选前仍需完成相应平台验收。本工作流只上传 Actions artifact。

## 平台实现接入

基线的 `src/main.rs` 仅允许 Apple Silicon macOS。Intel、Linux 和 Windows 组现在用于接入平台提交后的原生验收，基线编译失败时作业会失败且无候选归档。Linux 复用 POSIX PTY 驱动。Windows 在平台实现中提供 `tools/compat/native-conpty.ps1`，使用真实 ConPTY。入口依序传入解包后的 `tig.exe`、`tig-pick.exe`、隔离仓库目录和证据目录。驱动应在后者保存 `tig.pty`、`tig-pick.pty` 及独立的 `tig-pick.stdout`，通过 ConPTY 等待提交标题并发送退出键或 Enter，校验子进程状态。缺少驱动、超时或验证失败时均无候选归档。

## 本地复跑

在 Apple Silicon 主机上从仓库根目录运行，使用 Python 3.11 或更新版本。分配独立的 Cargo target 目录，避免与其他工作区的构建共用编译输出。

```sh
native_work="$(mktemp -d /tmp/tig-native.XXXXXX)"
RUNNER_TEMP="$native_work" CARGO_TARGET_DIR="$native_work/target" \
  RUNNER_ARCH=ARM64 TIG_TARGET=aarch64-apple-darwin \
  python3 .github/workflows/native-package.py
(cd "$native_work/tig-native-dist" && shasum -a 256 -c *.sha256)
```

在 Apple Silicon macOS 26.6（25G5057c）、Apple Git 2.50.1 和 Rust 1.97.0 上，本机运行新入口，`tig` 与 `tig-pick` 各通过 37 项 release 测试。两者安装及解包后的 Mach-O 均为 arm64，真实 PTY 退出及选中提交校验通过，随后成功卸载双产品。`shasum -a 256 -c` 验证了候选归档。日志、PTY 证据和归档保留在 `/tmp/tig-native-ci.8CeYQH/final`。`actionlint 1.7.12` 通过，矩阵选择的五个有效输入和无效输入负控均符合预期。

在 Apple Silicon 的 macOS 26.6（25G5057c）上，`/usr/bin/arch -x86_64 /usr/bin/uname -m` 返回 `x86_64`，同方式查询 `sysctl.proc_translated` 返回 `1`。Rust 1.97.0 以 Darwin 26.5 SDK 生成的独立探针经 `lipo -archs` 确认为 x86_64 Mach-O，并在 Rosetta 下实际运行。原生验收入口也在 Rosetta 下实际执行了负控，架构模拟会被拒绝。

在同机用独立 target 目录执行以下命令。锁定依赖完成 x86_64 编译，`tig` 和 `tig-pick` 均在基线的 `tig requires Apple Silicon macOS` 编译门失败，Cargo 退出 101。Intel 候选仍需在上述两种 Intel runner 上实测。

```sh
rustup target add --toolchain 1.97.0 x86_64-apple-darwin
intel_target="$(mktemp -d /tmp/tig-native-intel.XXXXXX)"
RUSTC="$(rustup which --toolchain 1.97.0 rustc)" \
  SDKROOT="$(xcrun --sdk macosx --show-sdk-path)" CARGO_TARGET_DIR="$intel_target" \
  "$(rustup which --toolchain 1.97.0 cargo)" build --locked --release \
    --target x86_64-apple-darwin --bin tig --bin tig-pick
```

GitHub runner 上的验收均待执行。完整 K02 的执行记录见现有 [macOS 发布说明](macos-release.md)。
