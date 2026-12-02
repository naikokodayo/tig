# Windows 索引写入与 Linux 合并

Windows 工作区保留双父合并 `152653b8`，父提交为 Windows `33b5b69140fb7c7d95b85f120f34c03e48c7f5e2` 与 Linux `c3b7d31d02677dee76ab27f374721c6cb0c3bbcb`。Linux 的 bwrap 和 seccomp 仍负责受保护读取。Unix 子进程继续用 waitid 保留进程组身份直到回收，Windows 继续使用 kill-on-close Job。Darwin 的终端设备查询、Linux 的 /dev/tty 和 Windows 的 Win32 终端分别接回共享会话。

## 候选功能和限制

- 普通本地 NTFS 仓库已有 HEAD 时，可从 status 明确对单个现存常规文件触发 stage 或 unstage。范围为修改、添加或未跟踪文件。保留路径可表示性、普通文件、无重解析点、无短名称别名及重新获取状态的检查。目录、删除、重命名、冲突、批量、部分补丁以及未建立 HEAD 的仓库仍不支持。
- 先以独占方式创建真实 `.git/index.lock`。锁存在时原样报错，其内容和真实索引保持原样。固定的 Git 内置命令只改写私有索引，原索引时间戳复用到临时副本。配置仍受读取策略检查，hooks 查找路径指向该事务独有的临时目录，自动维护关闭。写侧校验其余索引项、HEAD 和真实索引快照后才发布。暂存可能增加不可变的 Git blob，索引发布失败时这些 blob 可成为普通悬空对象。
- 发布以 NTFS 同目录、持有原锁句柄的 `FileRenameInfo` 替换索引。索引数据先同步，目标被拒绝共享删除的句柄打开时应报错并清理自身的锁。正常运行中的失败没有退回复制或强制替换路径。主动绕过 Git 锁并并发篡改元数据不在支持范围。异常进程中止仍可能留下标准 Git 锁文件。 [Windows 重命名结构](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info) · [SetFileInformationByHandle](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileinformationbyhandle)
- 前台编辑器继续接管 Win32 控制台。工作树根和文件路径经检查，禁止重解析路径及 Git 元数据别名。在 NTFS 原生门通过前，discard、checkout、默认 commit/cherry-pick/stash/branch/reset 等写绑定仍禁用。涉及工作树替换、分支状态和多个文件的操作缺少原生竞争与部分失败证据。用户主动配置的自定义命令遵循已有前台和确认逻辑。

## 原生 CI 验收

沿用 [仓库策略的 CI 命令](repository-policy.md#原生-ci)。在 x64 与 ARM64 Windows MSVC runner 使用实际 Git for Windows，测试构建产物，再用 `TIG_NATIVE_BINDIR` 指向独立解包目录复验。原生测试临时创建仓库，在 ConPTY 中演练单文件暂存、取消暂存、已存在的 `index.lock`、索引读句柄冲突、拒绝 discard、原生 Windows PowerShell 作为前台编辑器和未选文件不被改动，并有配置 helper、完整 OID、控制台模式和子孙进程的既有测试。测试仅操作隔离夹具。两种 PE 架构的交叉链接、macOS 单测和 Linux 检查记录见 [构建日志](ntfs-index-build.log)；所有 Windows 运行断言仍须 MSVC runner 实测。
