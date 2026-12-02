# Windows 后端接入与验收

本文保留 `72cc40c0` 阶段的接线与证据。仓库读取及原生 CI 的最新入口见 [Windows 本地仓库读取策略](repository-policy.md)。

Windows 分支从探针提交 `1aac851c` 继续。平台实现位于 `src/platform/windows`，两个 Cargo 二进制继续共用 CLI、Browser、NSH 渲染和 Git 请求接口。Windows 控制台模式、代码页、光标与备用屏由宿主管理。控制台输入和唤醒事件用 `WaitForMultipleObjects` 调度，pager 保留原始 stdin，管道根据 Win32 可用字节及 EOF 读取。

## 能力与边界

- CLI 继续接收 `args_os` 和原生路径。Windows 编辑器配置走宽命令行拆分，实际参数走 `Command`，程序解析为绝对 exe 或绝对 PATH 项下的 exe。需要 shell 的配置须显式指定 shell exe。前台启动接管独立 CONIN$/CONOUT$，返回后重置模式并重绘。Git 源文件及历史 blob 编辑仍受下面的 Git 启动拦截。
- Windows 的 `ReadProcess` 以挂起状态创建，加入私有的 kill-on-close Job 后才恢复。读取 worker 分别收集 stdout/stderr，取消后关闭 Job 并等待主子进程。任一步无法建立 Job 时终止尚未运行的子进程。嵌套 Job、关闭窗口、编辑器 Ctrl-C 路由和清理仍需原生运行。
- Windows Git 请求目前在启动前返回 `Unsupported`。包括仓库发现、历史、状态、引用、仓库内编辑和 Git 写动作。构造出的封锁命令带有 Win32 不能执行的 NUL 程序名，命令执行层先返回明确诊断。Git 配置加载与自动 filter 同样禁用。已确认的用户自定义外部命令继续有独立路径。只有能在 Windows 上证明 Git、过滤器和 helper 进程树均无法写入仓库和仓库外 canary 的启动器，才能解开系统生成的 Git 命令。Job 负责生命期，不能提供文件写入隔离。
- Windows 只对可表示成 Unicode 的 Git 路径做原生映射。不可映射值携带 NUL，以阻止同名替代选中或写入。历史记录字节的独立显示和不可访问标注、Git for Windows 实际路径转换、UNC、扩展路径及重解析点边界仍要验收。暂存写事务需要另证 NTFS 锁与原子替换语义。
- 外部 pager 暂以独立 stderr 收集。Unix 用 dup2 将 stderr 合入 stdout 的顺序还没有 Windows 等价实现。尚未验证自定义日期格式和 UCRT 格式差异。

## 交叉编译复跑

在临时目录准备 Rust 1.97.0 的 `x86_64-pc-windows-gnullvm`、`aarch64-pc-windows-gnullvm` 标准库及官方 LLVM-MinGW 20260616 UCRT macOS Universal 工具链。把两者的 bin 放到当前工具进程 PATH。以下用 bash，各目标独立设置工具目录和 Cargo 输出目录。 [Rust gnullvm 目标](https://doc.rust-lang.org/rustc/platform-support/windows-gnullvm.html) · [LLVM-MinGW 发行](https://github.com/mstorsjo/llvm-mingw/releases/tag/20260616)

```bash
for arch in x86_64 aarch64; do
    target="$arch-pc-windows-gnullvm"
    export "CC_${target//-/_}=$arch-w64-mingw32-clang"
    export "AR_${target//-/_}=llvm-ar"
    cargo build --locked --target "$target" --bin tig --bin tig-pick \
        --config "target.$target.linker='$arch-w64-mingw32-clang'"
    cargo test --locked --target "$target" --no-run --bin tig --bin tig-pick --test windows_conpty \
        --config "target.$target.linker='$arch-w64-mingw32-clang'"
done
```

构建及 PE 检测的输出记录在 [交叉构建日志](gnullvm-build.log)。Windows 发布 CI 仍应在原生 x64 与 ARM64 runner 上使用 MSVC。交叉结果只覆盖代码编译及目标 PE 链接。两个 gnullvm 架构的 PE 显式导入 LLVM-MinGW 的 `libunwind.dll`，要在相应架构的 Windows 机器上运行这些产物，需要匹配架构的运行库。

## 原生 CI 入口

各架构 Visual Studio Developer PowerShell 加载相应的 MSVC 工具和 Windows SDK 后，令 `$target` 为 `x86_64-pc-windows-msvc` 或 `aarch64-pc-windows-msvc`。

```powershell
cargo +1.97.0 build --locked --release --target $target --bin tig --bin tig-pick
cargo +1.97.0 test --locked --target $target --bin tig --bin tig-pick --test windows_conpty
```

Rust ConPTY 测试使用独立标准句柄喂入 Unicode pager 文本，待屏幕观察到文本后通过伪控制台键盘分别发出退出键和 Ctrl-C，核对退出状态。另有进程树 Job 回收、Git 封锁、编辑器参数解析和 tig-pick 版本输出契约测试。需要在原生运行中扩充失败诊断、Ctrl-Break、窗口关闭、退出恢复以及前台编辑器夹具，并以隔离仓库跟踪 helper 在失败关闭路径中的文件副作用。
