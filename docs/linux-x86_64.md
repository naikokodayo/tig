# Linux x86_64 验收

本轮从 `c3b7d31d02677dee76ab27f374721c6cb0c3bbcb` 开始，沿用 [Linux/POSIX 验收](linux-posix.md) 的冻结 C 提交、原脚本和 PTY 夹具。宿主为 Apple Silicon MacBookPro18,3。Docker Desktop 28.0.1 的服务端报告 aarch64 和 LinuxKit 6.10.14，`--platform linux/amd64` 容器报告 x86_64、`dpkg` 报告 amd64，`/proc/cpuinfo` 报告 VirtualApple。本轮是 amd64 用户态仿真，原生 x86_64 runner 尚待验收。

## 容器和只读预检

官方镜像为 `debian:bookworm`，镜像摘要为 `sha256:1d04200c2ece1d4d75a2a6f8e11ebce7d86a2ae28b34bb2c9cbb3ee9f4953e75`。只在本轮容器设置 `systempaths=unconfined`，以支持 Bubblewrap 挂载自己的 procfs。Git 工作区以只读方式挂载，所有测试写入独立夹具。

```sh
docker pull --platform linux/amd64 debian:bookworm
docker volume create tig-x64-target
docker run -d --init --platform linux/amd64 --name tig-linux-x64 \
  --security-opt systempaths=unconfined -v "$PWD:/src:ro" -v "$case_dir:/case" \
  -v tig-x64-target:/build -w /src debian:bookworm sleep infinity
docker exec tig-linux-x64 sh -c 'apt-get update && DEBIAN_FRONTEND=noninteractive \
  apt-get install -y --no-install-recommends bubblewrap strace python3 curl \
  ca-certificates build-essential libncurses-dev git locales procps file'
docker exec tig-linux-x64 localedef -i en_US -f UTF-8 en_US.UTF-8
```

Bubblewrap 0.8.0 成功建立命名空间，并以 `EROFS` 拒绝对隔离夹具的只读根挂载写入。加入 Tig 的 x86_64 seccomp 策略后，Bubblewrap 在执行子命令前退出 1，报告 `prctl(PR_SET_SECCOMP)` 返回 `EINVAL`。独立探针使用一条合法的 `RET ALLOW` 指令，在 amd64 容器复现 `prctl` 与 `seccomp(2)` 都返回 `EINVAL`，而同一 Docker 内核的 arm64 容器中两项都成功。该对照将阻塞定位到本机的 amd64 执行环境，生产查询继续要求完整隔离。 [沙箱探针原始输出](evidence/linux-x86_64/sandbox.txt) · [最小 seccomp 探针](evidence/linux-x86_64/seccomp-min.py)

同一探针的 `close_range(3, UINT_MAX, CLOSE_RANGE_CLOEXEC)` 在 amd64 仿真返回 `ENOSYS`，在 arm64 控制组成功。生产 `tig status` 因此更早退出 1 并输出依赖诊断。隔离夹具已经配置 clean filter，前后整个 Git 与工作树数据归档的 SHA-256 相同，过滤器标记文件不存在，Git shim 仅记录配置和发现仓库的命令。此项证明启动失败时关闭读取，过滤器在可用的 x86_64 沙箱中的执行仍待原生 runner 验证。 [失败关闭复跑脚本](evidence/linux-x86_64/sandbox-fail.sh)

## 构建与复跑

使用官方 x86_64 GNU 的 Rustup 安装器，在容器执行 `/case/rustup-init -y --profile minimal --default-toolchain 1.97.0 --no-modify-path`。从 arm64 工作容器复制 Cargo 的 registry 缓存。首次离线构建缺少 amd64 依赖 `core_detect 1.0.0`，改用允许下载的锁定构建。以下命令在容器内运行。

```sh
export PATH="/root/.cargo/bin:$PATH" CARGO_PROFILE_DEV_DEBUG=0
cd /src
CARGO_TARGET_DIR=/build cargo +1.97.0 build --locked -j 6
CARGO_TARGET_DIR=/build cargo +1.97.0 build --locked --offline -j 6
CARGO_TARGET_DIR=/build cargo +1.97.0 test --locked --offline -j 4
CARGO_TARGET_DIR=/build cargo +1.97.0 test --locked --offline --bin tig-pick
CARGO_TARGET_DIR=/driver cargo +1.97.0 build --locked --offline \
  --manifest-path tools/p01/Cargo.toml --bin tig-pty-baseline -j 2
CARGO_TARGET_DIR=/driver cargo +1.97.0 test --locked --offline \
  --manifest-path tools/p01/Cargo.toml --bin tig-pty-baseline
rustc +1.97.0 --edition 2021 tools/compat/k02.rs -o /tmp/k02
cd /tmp/frozen
/tmp/k02 /tmp/x64-c-only
/tmp/k02 /tmp/x64-k02 /build/debug/tig /build/debug/test-graph
```

`file` 确认 Tig、tig-pick、test-graph、PTY 驱动、K02 和冻结 C Tig 均为 x86-64 ELF。PTY 场景沿用 [arm64 命令](linux-posix.md#实测与命令)，候选和驱动分别位于 `/build/debug` 和 `/driver/debug`，`TIG_PTY_TIMEOUT_MS=10000`，C 选取器位于从冻结归档构建的 `/tmp/c-bin-src`。 [ELF 原始输出](evidence/linux-x86_64/elf.txt)

## 结果

Tig 和 tig-pick 的两套单测分别为 35 通过、4 失败，四项均依赖受保护的 Git 子进程。PTY 驱动的 5 项单测通过。直接打开 diff、pipe pager、raw 输入以及无 TTY 诊断通过了原有真实 PTY 断言。 [单测结果](evidence/linux-x86_64/unit.txt) · [PTY 退出值](evidence/linux-x86_64/pty.tsv)

history、Git stdin、C02 及 suspend 场景未能到达预期历史界面。R05 三组启动失败后的仓库快照仍逐字节相同。W01 与 W02 都未完成。选择器的 17 组冻结 C 对照完成，候选在第一项选择因受保护读取启动错误而没有输出 OID，原驱动按断言中止。 [PTY 详细诊断](evidence/linux-x86_64/pty-notes.txt)

冻结 C 独立和配对运行均退出 0，155 项通过、3 项跳过、589 条断言通过，与 arm64 Debian 对照计数一致。候选运行全部 158 个冻结脚本，49 通过、3 跳过、106 失败，原 make 退出 2，K02 严格退出 1。候选日志中出现受保护读取的 `ENOSYS` 和随后的缺屏，严格结果保留原输出，原生 x86_64 仍需重新配对。 [冻结配对 TSV](evidence/linux-x86_64/frozen.tsv)

完整原始日志保留在本机 `/tmp/tig-linux-x64.P8SKW2`，冻结源树和逐脚本产物保留在容器 `tig-linux-x64:/tmp/x64-k02`。

## 原生 Ubuntu x86_64 验收契约

官方 `ubuntu:24.04` amd64 容器的 `apt-get -s install --no-install-recommends` 成功解析下列依赖。下载包验证 `bubblewrap 0.9.0-1ubuntu0.3` 提供 `/usr/bin/bwrap`，`libncurses-dev 6.4+20240113-1ubuntu2.2` 提供 `/usr/lib/x86_64-linux-gnu/libtinfo.so`。

在 `ubuntu-24.04` 的 x64 runner 上记录 `uname -m`、`rustc -Vv`、Git 版本与 Bubblewrap 版本。依赖为 `build-essential libncurses-dev git bubblewrap locales procps util-linux perl file python3`，并生成 `en_US.UTF-8`。最先用普通作业用户验证 Bubblewrap 加载实际策略，同时验证受保护读取成功、写入和套接字创建被拒绝。Ubuntu 24.04 的 AppArmor 用户命名空间限制需要在 runner 上实测。若分发版没有可用的 Bubblewrap 配置，将预检失败记录为 runner 阻塞，查询仍应失败关闭。 [Ubuntu 24.04 文档](https://documentation.ubuntu.com/release-notes/24.04/) · [托管 runner 参考](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)

预检之后执行 Rust 1.97.0 上的 `cargo test --locked`、`cargo build --locked --release`、原有 PTY 驱动和真实冻结 K02。必验恶意 clean filter 快照单测（确认过滤器执行）、R05 三组快照、W01 和 W02、C02 进程组、17 组 tig-pick 配对及四组候选样本。报告保留冻结源 SHA、脚本退出与原断言计数，已知差分沿用现有分类。

## FreeBSD

本机 `prlctl list -a` 只列出一个无效的 Windows 11 VM。本机 PATH 没有 QEMU、Lima 或 vfkit，也没有可用的 FreeBSD 测试系统。FreeBSD 提供原生 aarch64 和 amd64 安装及 VM 镜像。可在后续可用的 FreeBSD VM 中验证 POSIX 终端，并以只读 nullfs 挂载的专用 jail 为启动器候选。Capsicum 方案需要独立确认受限的路径解析、动态加载、Git 子进程与过滤器行为。 [FreeBSD 发行镜像](https://www.freebsd.org/where/) · [cap_enter(2)](https://man.freebsd.org/cgi/man.cgi?query=cap_enter&sektion=2)
