# 原生 Windows 迁移调查

基线 `ebe6ac3866dfb4b0bfb5552e650e2038a792ebfd`。固定 C 基线 `d0e095978f15f90f273cb3dc7c496d65d290afe6` 的安装说明列出 Git for Windows 附带的 Tig 和 Cygwin 构建。迁移验收环境是 Windows Terminal 或 conhost 中的 PowerShell、原生 `git.exe` 和同架构 MSVC 二进制。Cygwin、Git Bash 和 WSL 的运行只可用于辅助差分。 [上游安装说明](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/INSTALL.adoc#installation-on-windows)

## 实测状态

[构建日志](cross-build.log)来自 Apple Silicon macOS。Orca 可见主机仅为本机，无获授权的 Windows runner。没有在 Windows 执行探针。

- Rust 1.97.0 发布了 `x86_64-pc-windows-msvc` 和 `aarch64-pc-windows-msvc` 的 `rust-std`。锁定根图可为两者解析。关键 NSH 依赖同为 0.7.2，Ratatui 为 0.30.2，共用 0.1.2 core。Ratatui 的后端依赖启用 Crossterm 0.29.0 的默认特性，实际含 `events` 和 `windows`。 `use-dev-tty` 的关联依赖受 Unix 门控。 [Rust MSVC 目标](https://doc.rust-lang.org/rustc/platform-support/windows-msvc.html)
- 活动图包含 `nsh-base`、`nsh-engine` 和 `nsh-updater`，其中 `nsh-base` 启用了 `highlight` 等传递特性。两图均未解析到 NSH JS 或 GPUI crate。Windows 依赖含 `windows-sys`、`windows-targets`、`winapi` 和对应架构的 MSVC import library crate。用目标过滤后的 `cargo tree` 判定活动依赖，根 lock 也收录其他平台和可选依赖。
- 平台探针 `--no-default-features` 通过两个目标的 `cargo check`，Rust 生成两种架构的 COFF 对象。默认 MSVC 链接器缺失，本机 `lld-link` 可以启动，随后缺少 Windows SDK 的导入库。根 crate 和 NSH 探针默认特性检查都在 `onig_sys`、`zstd-sys` 的目标 C 编译处遇到缺失头文件，尚未完成 Windows NSH 检查。根 crate 的平台边界同时存在下列源码阻塞点。
- 同一 NSH 渲染探针在 macOS 执行通过。内存后端验证了 CJK 字形及右侧 ASCII 字符的列位置，实际 Windows 控制台的字形和列宽仍待实测。

## 最小原型

`src/windows.rs` 通过自身子进程断言宽字符 argv、空参数、引号、尾反斜杠、Unicode 环境及 cwd，另在进程内验证非配对 UTF-16 码元的 `OsString` 往返。通过 Win32 读取控制台模式及代码页。此探针不改模式、不安装控制处理器、不运行 Git，也不写仓库。启用默认特性时，`src/renderer.rs` 通过真实 NSH `AppView` 和 Ratatui `TestBackend` 检查 ASCII 与 CJK 单元格。

原型为独立 Cargo 工程。锁文件基于根 `Cargo.lock` 作离线最小更新，NSH 与渲染依赖版本保持固定。

同一交叉构建若有合法可用的 MSVC CRT/SDK，可用目标 C 编译器与 `lld-link` 重试。检查目标 C 依赖、Rust 类型和 PE machine、导入表分别回答编译与链接问题。控制台行为、进程回收、宽参数的实际接收方、ACL 隔离和运行时 DLL 可用性需要 Windows 执行证据。

## 平台集成接口

1. **会话、输入和渲染**。从 `terminal.rs` 提取控制终端发现、`Screen` 生命周期、事件/唤醒/尺寸和显示恢复的接口。Windows 获取 `CONIN$`/`CONOUT$` 与独立管道 stdin，区分控制台、重定向、无控制台，保留 stdout 的宿主契约。保存并恢复输入/输出 mode、光标及备用屏，在 Win32 事件与 VT 之间选择一致的输入路径，检测 VT 开启失败。若走 `WriteConsoleW`，重定向须另用字节输出。ConPTY 是伪控制台宿主边界，通道数据为 UTF-8，在 Windows Terminal 内的 Tig 通常是控制台客户端。NSH 继续接收宿主提供的 frame、focus 和 wake。前台编辑器接管期间暂停 Tig 输入并恢复会话，返回后重读尺寸和重绘。 [ConPTY](https://learn.microsoft.com/en-us/windows/console/pseudoconsoles) · [控制台 modes](https://learn.microsoft.com/en-us/windows/console/getconsolemode) · [控制台输出](https://learn.microsoft.com/en-us/windows/console/writeconsole)
2. **退出和子进程**。为 `git/read.rs` 保持 `ReadProcess` 的批次、取消、stderr 和退出状态接口，Windows 后端替换 `setsid`/`killpg`、`UnixStream` 和 `poll`。使用可取消的管道读与受控等待，同时排空 stdout/stderr 和 producer stderr。后台 producer/filter 在恢复执行前加入带 `KILL_ON_JOB_CLOSE` 的 Job，使用原子归属或挂起创建并在入 Job 失败时清理，测试 runner 嵌套 Job 与孙进程。raw console 中 Ctrl-C 可作为键输入，processed input 可生成控制事件。将 handler 通知交回宿主事件循环，确保清理只有一个所有者。`CTRL_C_EVENT` 无法定向到某一进程组，避免广播给 PowerShell 或把后台回收与前台编辑器共用。强制结束、关闭窗口和恢复失败各自记录。 [Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) · [控制事件](https://learn.microsoft.com/en-us/windows/console/generateconsolectrlevent) · [控制处理器](https://learn.microsoft.com/en-us/windows/console/setconsolectrlhandler)
3. **原生参数和路径**。保持 `Context` 构造参数、cwd、环境、Git 输出分帧的隔离。Win32 边界传递 `OsStr`/宽码元，CLI 参数用 `args_os`，程序路径确定到可信的原生 `git.exe`，避免当前目录搜索及 `.cmd` 包装器的特殊转义。Git 的 NUL 分帧、补丁和 blob 继续是字节，只有已验证可映射为 Windows 名称的 Git 路径才转换为原生路径。测试历史树中不合法或不可表示的路径，字节保留用于解析/显示，无法安全定位的操作返回错误。覆盖 Unicode、Unicode 组合形式、路径大小写、驱动器相对/绝对路径、UNC、扩展长度路径、前导短横线、引号、Git 路径分隔符和环境键大小写。审计 `cli.rs`、`config.rs`、`git.rs`、`terminal/browser/{paths,status,references,requests}.rs` 的 Unix 字节桥接，避免用 `to_string_lossy` 或 `as_encoded_bytes()` 构造文件操作参数。 [Rust Windows OsStr](https://doc.rust-lang.org/std/os/windows/ffi/index.html) · [进程参数](https://doc.rust-lang.org/std/process/struct.Command.html)
4. **前台编辑器与临时文件**。保持 `prepare_editor` 和 `External` 的参数、优先级、退出状态及历史 blob 清理契约。单独定义直接 exe 和显式 shell 命令的解析与转义，验证 Git for Windows 的配置约定及 PowerShell 下的路径参数。审计编辑器的 `mkstemps`、暂存恢复的 `mkdtemp`、trace 的 `flock` 和路径文件的 Unix 权限。使用安全的独占创建及失败清理，尊重 NTFS sharing violation 和索引锁。写入的确认、目标校验、过期失败和隔离夹具继续沿用共享语义。
5. **只读副作用门**。`Context::read_only_command` 和 `sandboxed_command` 当前通过 `sandbox-exec` 对子进程树拒绝文件写入，Git 配置仍可能调用 filter/helper。`GIT_OPTIONAL_LOCKS=0`、禁 fsmonitor、`GIT_NO_LAZY_FETCH=1` 是附加限制。Windows 的 Job 管生命周期，普通 restricted token 也不能保证拒绝当前用户已有权限的所有路径。候选隔离必须验证实际 token/ACL/capability、helper 继承隔离、仓库外访问和拒绝写入语义。有隔离结果的启动接口应可返回错误。隔离没有可证实现时，让只读请求在启动前失败，覆盖内置视图、ref helper、producer/filter、路径查询及绕过现有入口的读路径。禁止回退到普通 `Command`。保留 `status_read_blocks_writes_from_git_filters` 断言，增加隔离测试的 worktree、index、refs、Git 配置、仓库外 canary 与子进程退出证据。

Crossterm 0.29.0 的 Windows raw-mode 关闭函数把三个输入位设为开，宿主仍须保存原始位掩码，以恢复用户启动时的模式。该锁图未启用 `event-stream`，Windows 的 Crossterm 内部 wait 只监听控制台输入句柄。将 NSH wake 和取消事件并入可控的宿主 wait，避免借用 Darwin 的 level-triggered 逻辑。 [Crossterm 模式实现](https://docs.rs/crate/crossterm/0.29.0/source/src/terminal/sys/windows.rs) · [Crossterm Windows 事件等待](https://docs.rs/crate/crossterm/0.29.0/source/src/event/sys/windows/poll.rs)

## Windows runner 验收

在两种架构的实际 Windows 进程下分别执行。PowerShell 控制台作会话验收，另用原生 ConPTY harness 作可重复的按键及关闭测试。用与目标架构一致的 Visual Studio Developer PowerShell、C/C++ toolset、Windows SDK（含 UCRT）及必要的汇编工具。ARM64 的通过条件包含 ARM64 PE 与 ARM64 进程，不能以 x64 仿真代测。记录系统、终端、PowerShell、Rust、`git.exe` 版本和程序机器类型。

```powershell
# 在 x64 runner 用 x86_64-pc-windows-msvc，在 ARM64 runner 用 aarch64-pc-windows-msvc。
$target = 'aarch64-pc-windows-msvc'
$manifest = 'tools/windows-native-probe/Cargo.toml'
$build = 'target/windows-native-probe'
rustc +1.97.0 -Vv
cargo +1.97.0 tree --locked --target $target -e features -i crossterm@0.29.0
cargo +1.97.0 run --locked --manifest-path $manifest --target $target --target-dir $build --no-default-features
cargo +1.97.0 run --locked --manifest-path $manifest --target $target --target-dir $build
cargo +1.97.0 build --locked --release --manifest-path $manifest --target $target --target-dir $build
$git = (Get-Command git.exe -CommandType Application).Source
$git
& $git --version --build-options
```

- 从带空格与 Unicode 的临时 cwd 启动探针，重跑普通启动和重定向标准句柄。记录控制台缺失时 `CONIN$`/`CONOUT$` 获取失败的诊断。控制台窗口状态、键盘路由、宽字符实际显示及代码页兼容性在会话后端接入后进行。
- 通过 ConPTY 脚本覆盖 PTY resize、同时到达的 key/wake、管道 pager、原生 Unicode 输入、Ctrl-C/Ctrl-Break、键盘退出、错误/panic、关闭和取消。用模式/光标/备用屏前后快照和 producer/filter/孙进程等待结果验证恢复；从真正的 Windows Terminal 和传统控制台验证渲染列宽、IME 和按键。运行会阻塞等待按键的原生前台编辑器及失败编辑器，核对退出状态、模式与输入归属。
- 接入后在一次性 NTFS 仓库跑 Git 差分，覆盖 Unicode/长路径、默认及异常 Git 配置、`--`、stdin、stdout/stderr、退出状态、worktree、bare repo、路径引用及对象原始字节。用 Git for Windows 的 C Tig 固定版本输出或同一上游断言作参考，并记录终端或构建来源。
- 使用临时仓库和仓库外临时 canary 验证只读隔离，快照仓库/index/refs/配置，覆盖 filter 启动、正常 read、取消、配置 helper，以及隔离失败先于 Git 启动。写操作只在隔离夹具跑，核对确认、冲突、过期、锁争用及失败时原始内容。
- 平台门通过后再检查根 `cargo build --locked --release --target $target` 与 PE 类型、导入 DLL 和目标机器的 VC runtime 依赖，验证发布目录含许可证/归属和对应源码。当前原型不产生发布包。
