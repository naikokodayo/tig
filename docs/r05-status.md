# R05 · status 与 stage 只读预览

基线为协调者核准的 `70c0f6d60ec66e520a6ec0ab6ffb4e6f34ba35f4`，C 对照固定为 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。本机为 Apple Silicon macOS，Rust 1.97.0 与 NSH 0.7.2。 [R02 的复用接口](r02-pager.md)

从 `tig status [--] [pathspec...]`、`s` 或 `:view-status` 打开状态。状态采用上游的三个区段，合并冲突显示为未暂存区段的 `U`。同一文件的已暂存与未暂存变化各占一行。Enter 打开分栏，`c` 或 `:view-stage` 最大化预览。已暂存和未暂存区段标题也可选，单文件预览和区段预览共享补丁统计跳转。未跟踪文件显示文件内容，折叠的未跟踪目录显示诊断。支持刷新、过滤和未跟踪显示选项。

状态由 Git porcelain v2 的 NUL 记录构成，文件名转换只用于显示和标题，Git 路径选择仍用原字节。重命名预览传入原名和新名。单文件 pathspec 使用 `:(top,literal)`，输入过滤保留 Git pathspec 语义。W01 可以复用 `Browser::selected_change` 及其组别、状态码、路径与原路径。

Git 状态与补丁命令设置 `GIT_OPTIONAL_LOCKS=0`，关闭 fsmonitor 和按需取对象，并在 macOS sandbox-exec 下禁止文件写入。预览关闭 external diff 和 textconv。未跟踪文件以只读、非阻塞、末端禁止跟随符号链接的方式打开，只接受普通文件。Git 差分和状态子进程沿用 C01 的异步读取和回收。脚本显式调用的导出或外部命令仍遵循 C03。

## 复跑

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.97.0 rustdoc)"
cargo197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo197" test --locked --release --target aarch64-apple-darwin
"$cargo197" build --locked --release --target aarch64-apple-darwin

"$cargo197" build --manifest-path tools/p01/Cargo.toml --locked --release
driver="$PWD/tools/p01/target/release/tig-pty-baseline"
candidate="$PWD/target/aarch64-apple-darwin/release/tig"
run="$(mktemp -d /tmp/tig-r05.XXXXXXXX)"
mkdir "$run/home"
export HOME="$run/home" GIT_CONFIG_NOSYSTEM=1 TERM=xterm-256color
export TIGRC_SYSTEM= TIGRC_USER= TIG_PTY_TIMEOUT_MS=4000
for scenario in r05 r05-filter r05-bytes; do
  fixture=--r05-fixture
  if [ "$scenario" = r05-bytes ]; then fixture=--r05-byte-fixture; fi
  "$driver" "$fixture" "$run/$scenario-repo"
  "$driver" --r05-snapshot "$run/$scenario-repo" "$run/$scenario.before"
  "$driver" "$candidate" "$run/$scenario-repo" "$run/$scenario" "$scenario"
  "$driver" --r05-snapshot "$run/$scenario-repo" "$run/$scenario.after"
  cmp "$run/$scenario.before" "$run/$scenario.after"
  shasum -a 256 "$run/$scenario.before" "$run/$scenario.after"
done
```

快照按路径字节确定顺序，包含工作树和 `.git` 下的文件内容、权限和修改时间。C 对照在独立夹具运行 `r05`、`r05-filter`，其状态入口允许刷新索引。macOS 文件系统拒绝在工作树创建无效 UTF-8 文件名，`r05-bytes` 在隔离索引中注入该路径，验证 Git 原字节选择。

原始差分以冻结源码的两个独立副本执行。C 使用本机原始产物，Rust 通过 `SYSTEM_TIG=1` 和 PATH 指向固定候选。在 macOS `script` 控制终端中运行 K02 退出钩子，保留原脚本、原断言及默认超时。

```sh
/usr/bin/script -q /dev/null /usr/bin/make -k V=1 CC=/usr/bin/clang \
  TEST_SHELL="$runner" test/status/*-test test/stage/*-test \
  test/tigrc/save-option-test test/tigrc/xdg-config-home-test \
  test/prompt/exec-test test/diff/line-number-test
```

## arm64 验收结果

锁定 release 构建成功，17 条 Rust 单测通过。Git clean filter 测试确认子进程确实尝试创建 `.git/write-probe`，系统拒绝写入，补丁仍返回且索引内容一致。Rust 候选 SHA-256 为 `2b4a686b8cbab38b3d6e411247bd68ccd58d84c83141b6ecde0dee57959dcd2a`，固定 C 为 `46f25fa9c9b04055675258889c5e200aa76c5720fbbe812b31286e33413d3968`。

C 通过 2/2、Rust 通过 3/3 真实 PTY 用例。共同场景覆盖区段与单文件预览、重命名、冲突、未跟踪文件、路径过滤及切换过滤和未跟踪显示。Rust 另覆盖不可编码路径。五次运行均以 0 退出，termios 恢复且 PTY 会话进程回收。C 两份快照变化，Rust 三份快照逐字节一致。每份快照的前后 SHA-256 如下。

- `r05`：`243d233a8d021b043cbebf0741319efffbeeef5c7907c6b65ff5ac189dfcd967`
- `r05-filter`：`e0f6d8dd01b0445eaa22cedff1068c811b7600dcef3de7a9c70214ec013c4f48`
- `r05-bytes`：`462bc5f737c70a8067ebc31f629bd5b031376f14b8116d4999a12b46ff675267`

PTY 启动命令、截图、终端字节、termios 和快照保存在 `/tmp/tig-r05-final.KxmAceoj`。

原始 21 项脚本在 C 全部通过，共 120 条通过断言。Rust 通过 11 项，记录 86 条通过断言和 19 条失败断言，另外 15 条 C 断言未记录。C 的 `file-filter` 首次因夹具启动超时，独立复跑通过。候选的过滤屏幕和 stderr 断言通过，后续要求 C 指定 Git 命令及 `TIG_TRACE` 文件的部分未到达。候选沿用 porcelain 状态数据源。 [逐项结果](evidence/r05-arm64/results.tsv)

`save-option`、`xdg-config-home` 和 `prompt/exec` 分别通过 2、8、4 条原断言。普通管道和 C03 PTY 驱动也通过回归。状态刷新和 `+42` 初始选择分别通过 11、1 条冻结断言。阶段 `gh-410` 的修改前状态和补丁预览，以及 `split-chunk`、`update-part` 的初始补丁均通过原屏幕断言。

剩余差异集中在 W01 的暂存、分块和部分应用请求，W02 的 editor 请求，以及主视图的未提交变化行及其向 stage 的导航。以 `tig status` 启动后切换到主视图的原脚本路径仍有缺口，`stage/default` 提前结束。合并补丁复用 R02 现有的组合 diff 解析，逐侧 hunk 来源尚未扩展。此轮限定 macOS arm64，未测量发布性能门。

原始回放日志与夹具保留在 `/tmp/tig-r05.u5nzr8Rr/c` 和 `/tmp/tig-r05-final.KxmAceoj/rust`。

## 与生产帮助视图合并

在 R05 提交 `1bb7e1e689be488a1323d65d7c2beaa73d07daf2` 上合并生产冻结提交 `115c728d7667d8e5d5585ae7d06a3a79631d309b`。状态和 stage 标题沿用 NSH 的行输出。帮助返回恢复原有面板、焦点和缩放状态，从帮助请求 status 或 stage 时先恢复其下方的视图，再执行 C03 请求。

`Browser::selected_change() -> Option<&Selection>` 是 W01 可复用的只读接口。调用者以 `Selection.group` 获取区段，以 `Selection.change == None` 识别可选的整个区段。`Change.code` 保留 Git 状态码，`path` 和 `old_path` 是仓库根目录相对的原字节 `OsString`。持有跨刷新的选择时应先克隆，并在实际写入前重新验证。

`read_only_command` 依赖绝对路径 `/usr/bin/sandbox-exec`。缺失或系统无法启动它时，初始 `tig status` 返回非零和启动错误，交互中的状态或 stage 打开及刷新显示错误。如果沙箱启动后拒绝执行，status 会报告子进程失败并恢复终端，stage 显示子进程诊断。所有路径均保持禁止写入的策略。发布验收须在最低支持的 macOS 实机验证该系统依赖和策略，覆盖正常读取与拒绝写入。此轮实测了沙箱运行和 clean filter 写入拒绝，未移除系统二进制。

Rust 1.97.0 在 `aarch64-apple-darwin` 锁定离线 release 构建成功，18/18 单测通过。合并候选 SHA-256 为 `67de4a0325d47bc934849d63348e5cbfd87899b60eab8abcb48b60ff45a4fb91`。三项 R05 真实 PTY 均通过，前后快照逐字节一致，终端恢复和进程回收通过。

冻结回放覆盖七项 status 夹具、三项 help 夹具及 `prompt/exec`、`save-option`、`xdg-config-home`。12/13 项通过，共 54 条通过断言。唯一脚本差异仍是 `status/file-filter` 缺少 C 专用追踪文件，屏幕和 stderr 两条断言通过。另用两个 PTY 交叉验证 help 实时绑定与搜索、help 到 status/stage 的导航、返回原 stage 与 main、以及 R02 diff 往返。返回屏幕和 termios 均逐字节一致。复跑日志和快照保存在 `/tmp/tig-r05-integrated.E8wyEN8j`。
