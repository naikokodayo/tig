# Windows 本地仓库读取策略

本文记录 `33b5b69` 读取阶段。后续的单文件索引操作和 Linux 合并见 [Windows 索引写入与 Linux 合并](ntfs-index.md)。

基于 `72cc40c0` 的 Windows 工作区继续实现。Windows 的共享 Git 请求经本进程的内部启动入口转发给受信任的 Git for Windows `git.exe`。默认从 PATH 的绝对目录选取，可用 `TIG_NATIVE_GIT` 指定绝对 exe 路径。仅支持固定本地 NTFS 盘上的普通工作树。裸仓库、链接工作树、重解析的仓库入口、备用对象目录、promisor packs 和未知仓库配置均返回诊断。内置状态、历史、提交 diff、引用和 blob 读取使用同一策略。pager 仍消费独立的 stdin。Windows 上的历史、diff、status 和 pick 尚待原生验收。

## 安全边界

1. 使用 Win32 检查盘类型与文件系统，对当前目录祖先及 `.git` 拒绝重解析点，并持有禁止共享删除的句柄。配置文件必须是普通文件，独占写入与重命名在读取期间受 Win32 共享模式约束。将已验证的 `.git` 和工作树路径显式传给 Git。此策略以可信的 Git 安装、NTFS 上的普通仓库布局和不存在主动并发篡改其元数据为前提，仍需在目标 Windows 版本验证路径重解析、文件替换和共享模式边界。 [Win32 文件共享模式](https://learn.microsoft.com/en-us/windows/win32/fileio/creating-and-opening-files)
2. 单独读取本地配置的 NUL 记录并禁用 include，只接受有限的配置项。拒绝 filter、diff driver、fsmonitor、配置包含、对象目录重定向和仓库格式扩展。Git 子进程清除继承环境，仅保留运行所需系统变量及固定设置。用户和系统 Git 配置不参与自动读取。可执行的 Tig 绑定从用户 Tig 配置加载，Windows 编辑器选择来自调用方环境或默认 Notepad，仓库自己的 `core.editor` 不参与执行。 [Git 配置作用域](https://git-scm.com/docs/git-config)
3. 请求只接受审核过的内置命令和选项。禁止外部 diff、textconv、签名验证格式、递归子模块、输出到文件和写入命令。暂不转发 Git 的 revision stdin 协议，因为它另有选项入口，普通管道 pager 不受这一限制。拒绝不支持的路径参数和设备路径。正常编辑仅对当前仓库下、无重解析点的普通文件交接终端，历史 blob 仍从 Git 读到临时文件。NTFS 暂存事务和其他内置 Git 修改在入口明示禁用。用户自己配置并主动触发的外部命令仍遵循已有前台/确认逻辑。 [Git 命令和选项](https://git-scm.com/docs/git) · [Git 格式中的签名字段](https://git-scm.com/docs/pretty-formats) · [Git revision stdin 解析](https://github.com/git/git/blob/v2.50.1/revision.c#L2758-L2800)
4. Windows Job 负责取消和回收进程树，Git 读取策略靠缩小允许的功能阻止启动配置 helper。Microsoft 的普通受限 token 会同时检查启用 SIDs 与限制 SIDs，使用受限版本可绕开 `CreateProcessAsUser` 的 assign-primary-token 权限要求。其 `WRITE_RESTRICTED` 只约束写访问检查，不能单独证明任意 helper 无副作用。AppContainer 还要求资源 DACL 对包或能力 SID 放行，普通用户的 Git 安装与私有工作树无法通用地假设已有此访问权。当前实施未修改用户 ACL，也未把任何 helper 放到隔离后自动执行。 [受限 token](https://learn.microsoft.com/en-us/windows/win32/secauthz/restricted-tokens) · [CreateRestrictedToken](https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-createrestrictedtoken) · [AppContainer](https://learn.microsoft.com/en-us/windows/win32/secauthz/implementing-an-appcontainer)

## 原生 CI

在 x64、ARM64 各自的原生 Windows MSVC runner，使用已安装的原生 Git for Windows、对应架构的 SDK 和普通用户 NTFS 临时目录。以 PowerShell 执行，`$target` 分别设为 `x86_64-pc-windows-msvc` 和 `aarch64-pc-windows-msvc`。

```powershell
$env:TIG_NATIVE_GIT = (Get-Command git.exe -CommandType Application).Source
cargo +1.97.0 test --locked --target $target --bin tig --bin tig-pick --test windows_conpty -- --test-threads=1
$env:TIG_NATIVE_BINDIR = (Resolve-Path $unpackedDir).Path
cargo +1.97.0 test --locked --target $target --test windows_conpty -- --test-threads=1
```

第二条测试命令从显式目录取 `tig.exe` 和 `tig-pick.exe`，适用于独立解包的发布产物。默认取 Cargo 当次构建的 exe。Rust ConPTY 夹具生成 Unicode 路径的 NTFS 仓库，调用实际 Git，读取历史，通过键盘完成 pick，核对完整 OID、退出码、前后输入/输出模式与输出代码页。另对 status/show 的 ConPTY 内容、status/diff 的 Git 输出、关闭后仓库文件快照、输出文件选项、filter 拒绝和仓库外 canary 做断言。目标二进制单元测试覆盖 Job 子孙及宽参数。原生跑通过后，仍需单独验证 NTFS 编辑器交接、竞争条件和暂存事务；暂存写入保持关闭。

两个架构的可移植 GNU LLVM 交叉链接及 macOS 单测记录见 [构建日志](repository-policy-build.log)。原生 MSVC 构建和 Windows 运行都是独立验收门。
