# Linux/POSIX 运行时验收

移植的 Rust 基线为 `ebe6ac3866dfb4b0bfb5552e650e2038a792ebfd`。C 对照从本地 Git 对象 `d0e095978f15f90f273cb3dc7c496d65d290afe6` 归档，测试树为 `ad43550d792f22dc2ecd3d5725b01ebb2b024fae`，tar 的 SHA-256 为 `640a70234cfece7443e1d538c439fd3da544b9ea736c157867c8aef90c3e194f`。K02 验证归档与测试树，分别执行两份冻结脚本，并记录每个脚本自己的退出值、通过与失败断言数以及严格配对结论。

## 运行时

Linux 的会话宿主打开 `/dev/tty`，沿用前台进程组检查、原始键盘模式、信号唤醒和编辑器前台交接。macOS 继续用 libproc 取得实际控制终端设备。NSH 仍在同一终端宿主内渲染，Linux GNU 链接 `libtinfo`，Linux musl 链接 `libncursesw`，macOS 链接系统 ncurses。Git argv 与路径继续通过 Unix 的原字节类型传递。Git 报告跨挂载点找不到仓库时，发现逻辑同样返回仓库缺失。

读取进程使用 `waitid(WNOWAIT)` 观察退出，保留进程组编号直至清理同组的残留进程，然后 wait 回收直接子进程。PTY 验收比较前后 termios、备用屏与光标状态，另外检查切换历史和 diff、刷新、取消以及 SIGTERM 时的子进程组。

Linux 的受保护查询、引用命令和预览过滤器需要 `/usr/bin/bwrap`（实测 0.8.0）和支持 `close_range(CLOSE_RANGE_CLOEXEC)` 的 Linux 5.11+。启动器要求用户命名空间等隔离生效，递归只读绑定根文件系统，并提供隔离的 PID、网络、`/dev`、`/proc` 和终端会话。Git 可以正常读写隔离设备 `/dev/null`。启动时留下受控的标准输入输出并关闭其它继承描述符，seccomp 禁止新建套接字和 `io_uring`，覆盖文件系统里的 Unix 套接字。依赖套接字或需要写临时文件的自定义预览程序会收到拒绝。启动器或内核策略不可用时，查询报错退出。显式暂存、丢弃和编辑仍走原先的宿主命令，使用原确认、失败和刷新逻辑。 [Bubblewrap 设计](https://github.com/containers/bubblewrap) · [Linux seccomp](https://docs.kernel.org/userspace-api/seccomp_filter.html) · [close_range(2)](https://man7.org/linux/man-pages/man2/close_range.2.html)

平台适配限于 crate 内部的命令构造、日志解包和 PTY/libc 分支，调用者继续使用原接口。Linux 构建接受 little-endian arm64 和 x86_64。FreeBSD 可以复用 POSIX PTY、termios、进程组以及原字节 Git 层。其只读启动器需要单独设计，例如使用只读挂载的 jail，或在 Capsicum 模式配合预开的目录描述符和受控的名字解析。进入 Capsicum 后不能任意打开全局路径，因此还需验证动态 Git 和过滤器的路径解析。FreeBSD 尚未构建或执行。 [FreeBSD cap_enter(2)](https://man.freebsd.org/cgi/man.cgi?query=cap_enter&sektion=2)

## 实测与命令

Apple Silicon Docker Desktop LinuxKit 6.10.14，Debian 12 arm64，glibc 2.36、Git 2.39.5、Rust 1.97.0、Bubblewrap 0.8.0。工作容器从本机已有的 `tig-rust-linux-verify:1.81` 镜像派生，容器内执行 `rustup toolchain install 1.97.0 --profile minimal` 和 `apt-get install -y --no-install-recommends bubblewrap procps`。Docker 默认屏蔽部分 procfs 路径，受保护查询在该配置下明确拒绝启动。验收工作容器使用 `--init --security-opt systempaths=unconfined` 并保留其它默认设置，使 Bubblewrap 可以挂载自己的 procfs。源码以只读方式挂载到 `/src`，记录写到 `/case`，构建使用 Docker 卷 `/build`。

```sh
cd /src
CARGO_TARGET_DIR=/build cargo +1.97.0 build --locked --offline --release -j 3
CARGO_TARGET_DIR=/build cargo +1.97.0 test --locked --offline --release -j 3
CARGO_TARGET_DIR=/driver cargo +1.97.0 build --manifest-path tools/p01/Cargo.toml \
  --locked --release --bin tig-pty-baseline
rustup run 1.97.0 rustc --edition 2021 tools/compat/k02.rs -o /case/k02-checked
cd /case/frozen
/case/k02-checked /tmp/linux-k02 /build/release/tig /build/release/test-graph
```

`/case/frozen` 是独立 Git 对象库。宿主以 `git -c pack.threads=2 pack-objects --stdout --revs` 从 stdin 读取上面的冻结 C 提交，将 pack 导入 `git init -q /case/frozen` 后以 `git -C /case/frozen index-pack --stdin` 接收。单独运行 C 的命令为 `/case/k02 /case/frozen-c-only`。选择器对照从同一个归档在 `/case/c-bin-src` 内运行 `make -j3 V=1`。

```sh
export HOME=/case/home TIGRC_SYSTEM= TIGRC_USER= LANG=en_US.UTF-8
export TERM=xterm-256color GIT_CONFIG_NOSYSTEM=1 TIG_PTY_TIMEOUT_MS=5000
p=/driver/release/tig-pty-baseline
tig=/build/release/tig
out=/case/linux-pty
mkdir "$out"
for scenario in small history diff pipe raw rev c02-session c02-cancel c02-signal suspend no-tty; do
  repo=/case/large
  case "$scenario" in small|pipe|raw|rev|no-tty) repo=/case/small;; esac
  "$p" "$tig" "$repo" "$out/$scenario" "$scenario"
done
for scenario in r05 r05-filter r05-bytes; do
  repo="$out/$scenario-repo"
  fixture=r05-fixture
  if [ "$scenario" = r05-bytes ]; then fixture=r05-byte-fixture; fi
  "$p" "--$fixture" "$repo"
  "$p" --r05-snapshot "$repo" "$out/$scenario.before"
  "$p" "$tig" "$repo" "$out/$scenario" "$scenario"
  "$p" --r05-snapshot "$repo" "$out/$scenario.after"
  cmp "$out/$scenario.before" "$out/$scenario.after"
done
"$p" --w01 "$tig" "$out/w01"
"$p" --w02 "$tig" "$out/w02"
c=/case/c-bin-src
"$p" --tig-pick "$c/contrib/tig-pick" "$c/src" /build/release/tig-pick \
  /src/contrib/tig-pick /case/linux-pick-final
```

`small`、`large` 和 `raw.in` 取自本机 P01 固定夹具。构造方法见 [P01 夹具生成器](../tools/p01/src/bin/p01-run.rs)。Linux 的测试搜索、读写和编辑都在隔离仓库中进行。常规的 R05、按路径过滤和原字节文件名三个场景均比较前后快照。另一个 Linux 单测运行实际 Git clean filter，尝试创建、覆盖、追加、截断、变更权限或时间、硬链接、符号链接、移动和删除文件，并比较含整个工作树及 `.git` 的路径、内容、权限与修改时间快照。该单测同时断言过滤器已被执行，预览仍返回正常 diff。以 Docker seccomp 测试配置把 `close_range` 设为 `ENOSYS` 时，`tig status` 返回 1，Git shim 的启动记录仍只有发现仓库的查询。 [PTY 结果](evidence/linux-arm64/directed.tsv) · [旧内核负控](evidence/linux-arm64/legacy-kernel.txt) · [选择器原始输出](evidence/linux-arm64/pick.log)

musl 使用 Debian 容器的 `musl-tools`（musl 1.2.3）和 Alpine 3.21.3 的 `ncurses-static`（6.5_p20241006-r3）。从 Alpine 容器复制 `/usr/lib/libncursesw.a` 到 `/case/musl-libs` 后运行：

```sh
rustup target add --toolchain 1.97.0 aarch64-unknown-linux-musl
CARGO_TARGET_DIR=/musl CC_aarch64_unknown_linux_musl=musl-gcc \
  CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=musl-gcc \
  CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-L native=/case/musl-libs" \
  cargo +1.97.0 build --locked --offline --target aarch64-unknown-linux-musl -j 2
```

该静态 ARM64 musl 二进制在同一 Linux 内核通过 `--version`、历史切换到 diff 和 R05 status PTY 样本。冻结配对与完整单测运行在 ARM64 GNU 上。x86_64 的跟进见 [amd64 仿真验收](linux-x86_64.md)。Apple Silicon macOS 上用 Rust 1.97.0 执行 `cargo test --locked --offline --release --target aarch64-apple-darwin` 并复跑 PTY 样本。 [单测汇总](evidence/linux-arm64/unit.txt)

## 冻结 C 差分

C 的原始 make 退出 0，155 项通过、3 项跳过，共 589 条通过断言。Rust 的原始 make 退出 2，153 项通过、3 项配对跳过、2 项保留原差分，K02 严格退出 1。两个差分的原断言和脚本退出形态与 macOS 发布验收记录一致。 [原始严格配对 TSV](evidence/linux-arm64/frozen.tsv) · [macOS 发布验收](k02-release.md)

- `test/main/filter-args-test` 的显示断言通过，两条 C 式 Git trace 断言失败，脚本退出 0。
- `test/status/file-filter-test` 的显示和 stderr 两条断言通过。沙箱下的只读查询保留，四条 C 式 trace 断言未到达，脚本退出 1。

原始构建、两侧 make 日志、逐脚本产物及 PTY 证据保留在本机 `/tmp/tig-linux-posix.rQTSuQ` 和容器 `tig-linux-port-prove:/tmp/linux-k02`。
