# 架构与行为契约

## 终端宿主与全 Rust root

独立 `tig` 负责 CLI、TTY、Git 子进程、会话状态、焦点和 Ratatui 的事件循环与布局。全 Rust `#[component]` root 使用 `nsh-core`，按需注册 `nsh_base::registry()` 与项目组件，构造 `AppOptions` 和 `AppView`，用 `load(Root::of::<App>())` 挂载。在宿主的 `terminal.draw` 内调用 `render(frame, area)`，向活动视图转发未消费的 `Input`（鼠标使用绝对 Cell 坐标），通过 `set_focused` 更新焦点。将 `set_wake_callback` 转为宿主唤醒事件，与 `next_frame_deadline()` 一同调度重绘。宿主先处理 Tig 全局键和分栏键，再由活动提示或视图处理输入，防止 NSH 默认快捷键改变 Tig 行为。长列表只供给可见窗口及有限预载，保留逻辑选中项和滚动锚点。[NSH Rust](https://nsh.dev/docs/rust/) · [NSH TUI](https://nsh.dev/docs/tui/)

`nsh run --target tui` 使用 `nsh.json` 指定的 Rust root 和带调试能力的开发宿主，`nsh test --target tui` 可用内存终端辅助查 Cell。发布与基准都使用项目自己的 Cargo CLI 二进制，`cargo build --locked --release --target aarch64-apple-darwin`，直接挂载同一 Rust root。发布产物包含 CLI 与手册，无 dev host、TSX、QuickJS、JS bundle、热更新服务或桌面包。[NSH Rust](https://nsh.dev/docs/rust/) · [NSH TUI](https://nsh.dev/docs/tui/)

从 crates.io 的 0.7.2 发布清单核对 `nsh-core`、`nsh-base`、`nsh-engine`、`nsh-platform-tui` 和 `nsh-cli`，均声明 Rust **1.97** 和 Apache-2.0。原型把直接 NSH 依赖固定为 `=0.7.2`，提交 Cargo.lock 并核对传递 NSH 组件版本；Ratatui 选择共享 `ratatui-core` 类型的版本，TUI 清单要求 core `^0.1.2`。对 TUI、base 及直接依赖的 engine 设置 `default-features = false`，仅启用原型证明需要的特性。TUI 默认会开 `js/websocket/updater/net/svg`，`dev` 会重新启用 JS，发布图均应关闭。用 `cargo tree --locked --target aarch64-apple-darwin -e features` 检查特性合并和无 JS 链路，再用 `cargo +1.97.0 build --locked --release --target aarch64-apple-darwin` 验证整个锁定图。1.97 是已核对的上游声明下限，项目实际 MSRV 待此构建通过。当前机器 PATH 检出 Rust 1.81，另有 1.99 工具链，计划阶段没有用 1.97 构建。[TUI 清单](https://docs.rs/crate/nsh-platform-tui/0.7.2/source/Cargo.toml) · [核心清单](https://docs.rs/crate/nsh-core/0.7.2/source/Cargo.toml) · [base 清单](https://docs.rs/crate/nsh-base/0.7.2/source/Cargo.toml) · [引擎清单](https://docs.rs/crate/nsh-engine/0.7.2/source/Cargo.toml) · [CLI 清单](https://docs.rs/crate/nsh-cli/0.7.2/source/Cargo.toml)

## 行为与数据边界

- **CLI 与 pager**。按 `parse_options`、`open_pager_mode` 和手册复刻 `-C`、`+N`、子命令、帮助、版本、Git 参数转发与 `--`。非 TTY stdin 进入 pager，普通管道可在仓库外读取。区分普通 stdin、`--pretty=raw` 解析、`--stdin` 转发给 Git，以及 `show` 消费 stdin。键盘与绘制使用控制终端，保留 stdout 给调用方；无控制终端时以 C 可观察结果验证退出与诊断。
- **终端恢复**。进入前保存 termios、前台进程组与显示状态，由会话守卫恢复 raw mode、备用屏、光标及输入模式。正常退出、错误、panic、可处理信号及外部编辑器前后均须恢复；暂停/继续交还终端并按新尺寸重绘。信号处理唤醒主循环；测试覆盖恢复、子进程回收和无残留输入捕获。SIGKILL 无法清理。
- **Git 与字节**。UI 发出语义请求，Git 层按 argv（Unix `OsStr`/字节）和显式 cwd/env 启动子进程，分别处理 stdout/stderr/退出码。以 NUL 分帧处理支持的机器格式，路径、patch、OID 与显示文本分离。仅显示层做编码、宽字和控制字符转义；永远用原字节定位文件。保留 rev 与 pathspec 歧义、Git 别名、前导短横线、worktree、submodule、bare repo 和无匹配结果语义。不会从屏幕文本反推参数。
- **写入与外部命令**。内置读写路径以显式 argv 执行。自定义命令和编辑器按上游语法与用户授权执行，变量替换保留参数边界，分别验证前台、后台、确认和静默等语义。渲染、刷新及外部数据不得触发用户写入命令。保留 C 在读取状态时可能进行的 Git index 元数据刷新，测试区分元数据与暂存内容。
- **写入保护**。操作前校验 repo/worktree、目标 OID 或原路径字节、当前文件和索引状态；过期选择、锁冲突、未支持补丁或非零退出都应失败并刷新实际状态。同仓库写入串行，不覆盖外部 Git 的 index 锁。批量操作保留 C 的选择边界，差分记录可能的部分成功；不盲目重试或回滚外部变更。放弃改动需确认，保留 C 对已暂存、未跟踪和多文件的拒绝边界。以临时仓库比较操作前后 index、worktree、refs 和退出状态。
- **许可证**。上游 `src/tig.c` 文件头声明 GPL-2.0-or-later，[COPYING](../COPYING)提供 GPL v2 文本。NSH 0.7.2 为 Apache-2.0。发行门逐项查核 GPLv3 兼容路径、移入文件是否有 GPLv2-only 或其他不兼容限制，以及依赖、测试夹具和 utf8proc 的许可证。确认许可证选择、版权及 NOTICE、对应源码与构建说明后才允许分发。
