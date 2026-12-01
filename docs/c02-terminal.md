# C02 生产终端宿主

实现基于上游 C 行为基准 `d0e095978f15f90f273cb3dc7c496d65d290afe6`、已在 Apple Silicon 同机补测通过的 NSH 原型，以及 C01 接口提交 `6f0cbf340cdc0e4c73947ca8fc05eb77188a4a76`。上游 `src/display.c` 的分栏阈值与 `done_display` 恢复顺序用于 C02 验收。原型与原有 PTY 断言保留。 [P04 采用复跑](p04-retest.md) · [上游显示实现](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/src/display.c)

- 生产 `tig` 直接挂载 Rust AppView。会话守卫打开实际控制终端，检查前台组，独立处理 stdin/键盘与输出，退出时恢复备用屏、光标和原 termios。暂停时先交还终端，前台继续时重新读取当前尺寸和终端属性。与 C 一致，交还终端时 `TCSAFLUSH` 丢弃 Tig 会话待输入。
- `Enter` 打开选中提交的详情并聚焦子栏，`Tab` 切焦，`O` 放大当前栏并可再次按下恢复，`q` 从详情返回，`Q` 退出。按上游默认阈值在左右与上下布局间随尺寸切换。
- `R` 或 `F5` 刷新当前栏，历史刷新用完整 OID 恢复选中项。选中另一提交时仅更新详情。`z` 停止加载，切换详情时旧请求也会取消。C01 提供保留原字节的命令参数和批次，宿主按请求 ID 丢弃过期事件。NSH 仅接收可见行，首屏随已到达的批次绘制。

## Apple Silicon 验收

macOS 26.6（25G5057c）、Apple Git 2.50.1、Rust 1.97.0。构建得到 arm64 Mach-O，锁定 NSH 0.7.2 和单份 Ratatui Core 0.1.2。发布 feature tree 未启用 NSH 的 JS、dev、websocket、net、updater、svg 或 QuickJS。

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.97.0 rustdoc)"
cargo197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo197" test --locked --release --target aarch64-apple-darwin
"$cargo197" build --locked --release --target aarch64-apple-darwin
"$cargo197" tree --locked --target aarch64-apple-darwin -e features
"$cargo197" build --manifest-path tools/p01/Cargo.toml --locked --release --target aarch64-apple-darwin
export TERM=xterm-256color TIG_PTY_TIMEOUT_MS=5000
driver=tools/p01/target/aarch64-apple-darwin/release/tig-pty-baseline
tig=target/aarch64-apple-darwin/release/tig
for scenario in c02-session c02-cancel c02-signal; do
  "$driver" "$tig" "$fixture/large" "$evidence/$scenario" "$scenario" || exit 1
done
"$driver" "$tig" "$fixture/small" "$evidence/small" small
```

`fixture` 指向 [P02 验收夹具](p02-prototype.md) 的隔离副本，`evidence` 指向已存在的结果父目录，各场景由驱动创建独立新目录。C02 场景创建指回 Rust 驱动的 `git` 链接，只有使用该调用名及配套环境才进入测试 shim，Git 参数按原 `OsString` 传递。shim 识别 `--no-pager` 和生产只读调用的全局 `-c core.fsmonitor=false`，对 `show-ref --head --dereference` 直接执行真实 Git，让同步探测沿用调用方的只读沙箱和进程组。回收日志继续记录精确序列中的 `log`、`show` 及后代 PID 与 PGID。取消和异常用例挂起活动详情并检查组与后代 PID 都已消失。普通 `small` 使用原基准路径。

- 锁定测试 9/9。生产入口通过 3 个 C02 PTY 场景、14 个原 P02 PTY 场景、2 个大历史和大 diff 场景。重复 10 次的分栏场景全部通过，同一个场景验证两种布局、最大化恢复、选中提交、分别刷新历史和详情，以及严格 termios、光标和备用屏恢复。
- C02 的详情替换和 `z` 取消在会话退出前已回收旧组与后代。活动详情上的 SIGTERM 验证信号退出、终端恢复和后代回收。P04 的 7 个活动 Git 回归原样通过，包括首批前退出或信号、首批后错误及加载途中翻页。
- 十万提交的单次 `large-history` 首个已知提交锚点为 34.5 ms，历史末行可见并正常退出。正式性能预算沿用 P04 配对证据。
- 保留的原型 `focus` 用例首按 Tab 预期焦点由主栏移至详情，依赖原型固定的焦点策略。生产遵循上游默认 `focus-child=yes`，新 PTY 用例覆盖从详情切回主栏。配置化焦点策略与配对基准中的 `focus-child=no` 由 C03 接入。
- Rust shim 跟进使用原 C02 生产二进制，单独复跑 `c02-session`、`c02-cancel`、`c02-signal` 和普通 `small`，四项均通过原有严格恢复断言。普通场景未创建 shim 或进程日志，直接调用缺少 fixture 环境的 `git` 链接被拒绝。原 C02 证据保留，上述历史次数包含原 Shell shim 的运行。
- 集成提交 `a2313325c5817227f179768e1a90b7326a5046a6` 上的 refs 预探测由调整后的 shim 转发。Rust 1.97.0 锁定 arm64 构建后，三个 C02 场景和普通 `small` 均通过，生产 `c02-signal` 正常退出 1。以短路径调用同一 Rust 驱动的 `--w02` 也通过，覆盖编辑器恢复后的暂存和拒绝覆盖暂存内容的分支切换。短路径让确认行末尾的断言文本在固定宽度 PTY 中可见。冻结的 P02/P04 信号断言保留。

当前以主历史、详情与管道入口验证终端宿主。完整视图、配置、自动仓库刷新和外部编辑器交接由相应后续任务集成。

### 默认历史状态探测复验

在 `c22d643a1043914fd0ff0a297095df3d4b69fc70` 上，使用隔离 HOME、`TIGRC_USER=/dev/null`、空的 `TIGRC_SYSTEM` 和禁用的全局 Git 配置，保留 Tig 内置默认的 `show-changes`。生产二进制以 Rust 1.97、PTY 驱动以 Rust 1.81 锁定离线构建。旧驱动拒绝了生产用 `GIT_PAGER=cat` 启动的无前缀查询。新驱动按实测 argv 转发配置读取、仓库发现、HEAD 和上游引用查询，以及带只读保护的 porcelain v2 状态查询。

状态查询必须禁用可选锁和延迟抓取，并通过生产编号环境或 `-c core.fsmonitor=false` 禁用 fsmonitor。以非空 `GIT_CONFIG_PARAMETERS` 触发生产的 `-c` 回退并另跑一次 `c02-signal`。写入配置、刷新索引、写入符号引用和缺少保护的状态请求均被拒绝。缺失上游时，真实 Git 的 stderr 和退出 128 原样返回。三个默认 C02 场景、普通 `small`、W01 和 W02 交叉会话沿用原断言，证据在 `/tmp/tig-c02-default.XTMzF4/verified`。
