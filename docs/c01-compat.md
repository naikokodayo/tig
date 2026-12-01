# C01 · 生产入口 C/Rust 配对

Rust 固定为集成本地提交 `58f6d35414a3755f0d19df9548fe645ddeeea113`。C 固定为上游 `d0e095978f15f90f273cb3dc7c496d65d290afe6`，沿用 P01 的 arm64 C 产物。两端同在 Apple Silicon、macOS 26.6（25G5057c）及 Apple Git 2.50.1 上运行。Rust 使用 1.97.0，从固定提交的归档以 `cargo build --locked --release --offline --target aarch64-apple-darwin` 构建生产 `tig`。

## 方法

- 隔离 HOME、Git 配置和仓库。夹具含两个固定提交，第一笔添加 `dir with space/nested`、`--stdin` 和字面文件 `literal*`，第二笔添加 `literalX`。另建 linked worktree、子模块、bare clone 和仓库外目录。无效 UTF-8 路径 `index-\xff` 在 APFS 上无法创建，通过 `git update-index -z --index-info` 写入隔离索引后提交。同一索引还含带换行的路径 `index-line\nbreak`。
- 每条 C/Rust 配对使用独立的 100×20 PTY。需要管道的案例把 fd 0 指向独立管道，保留 PTY 给实际键盘和画面。等待场景使用的锚点，必要时按 Enter，最后从 PTY 发退出键。记录原始输出、进程退出状态及运行前后的 termios。帮助、版本、`-C` 失败和无控制终端案例直接捕获 stdout/stderr。
- `rustc --edition 2024 tools/c01/git-trace.rs -o "$trace_bin/git"` 构建夹具专用代理。把代理目录放在 PATH 首位，设置绝对路径 `TIG_C01_TRACE`，同时打开 `GIT_TRACE2_EVENT`。代理将 cwd、所选 Git 环境和每个 argv 元素逐项十六进制写入日志，再以同 PID exec `/usr/bin/git`，保留 fd、工作目录及退出语义。用真实 Git 的 Trace2 核对失败码，用 PTY 锚点核对可见语义。C 的预探测请求和 Rust 的直接数据请求均保留。
- 上游原始断言在独立的固定 C 源码归档中用原测试工具执行，保留原脚本、输入和预期。以下生产差分独立运行两个实际二进制，依据 Git 请求及 PTY 行为判断。

## 原始 C 断言

`main/stdin-test`、`main/pretty-raw-test`、`main/git-alias-test`、`main/all-arg-test`、`refs/worktree-test`、`status/worktree-test` 和 `status/submodule-editor-test` 共 15 条原断言通过。Rust 对需要脚本、完整视图或外部编辑器调用的原断言仍有交付依赖。

## 生产配对结果

### argv、cwd 与 Git 环境

- **通过 · 参数边界**（`argv-space`、`argv-dash`）。`HEAD -- 'dir with space/nested'` 的路径在两端均为一个 argv 元素。`HEAD -- --stdin` 在终端 stdin 下将 `--stdin` 作为路径交给 Git。两端均只显示 `C01 FIRST`、退出 0 并恢复 termios。
- **通过 · 初始行**（`line`）。在无工作树的两提交仓库运行 `+2` 后按 Enter。两端的 `git show` 请求指向同一完整 OID `8182ee06958ce1b265b14f3469e6551d500f5df0`，Git show 和 Tig 均退出 0。C 额外执行的 `git describe --tags` 无匹配退出 128。
- **通过 · 逐层 cwd**（`chained-c`）。从仓库外执行 `-C <repo> -C 'dir with space' HEAD -- nested`。两端的数据 Git 请求都在子目录运行，均保留相对路径 `nested` 并只显示第一笔提交。
- **通过 · Git 环境**（`git-env`、`alias-env`、`alias-path`）。从仓库外设置绝对 `GIT_DIR` 与 `GIT_WORK_TREE`，两端在原 cwd 以相同环境读到同一历史。从仓库根模拟 Git alias 传入绝对 `GIT_DIR` 和 `GIT_PREFIX='dir with space/'`，数据请求都切到对应子目录、清空 `GIT_PREFIX` 并将 `GIT_WORK_TREE` 设为根。附加 `-- nested` 时两端只显示第一笔。真实 Git alias 的原 C 断言另见上节。
- **退出一致，输出有差异 · 帮助、版本和无效目录**（`help`、`version`、`bad-c-help`）。无控制终端、仓库外执行帮助与版本，两端 stdout 有内容、stderr 为空、无 Git 请求，退出 0。Rust 帮助的视图枚举较少，版本为 `0.1.0`，C 额外输出依赖版本。无法进入的 `-C missing` 优先于帮助执行，两端均无 stdout、退出 1。C 指明 `missing`，Rust 报 OS error 2。

### 仓库与 stdin

- **通过 · 普通仓库、linked worktree、submodule、bare**（`normal`、`linked`、`submodule`、`bare`）。两端均以对应目录为 `git log` 的 cwd，普通仓库、linked worktree 和 bare 显示同两笔提交，submodule 显示独立的 `C01 SUBMODULE`。正常退出 0、termios 恢复。该结果覆盖生产历史入口利用 Git 发现仓库；探测 API 返回的元数据以及 refs、status 和编辑器操作仍有各自集成范围。
- **通过 · 普通 pager**（`repo-pager`、`outside-pager`）。仓库内外均把 `C01 PAGER` 送入 fd 0，两端从 PTY 看到同样文本，均无历史或详情数据请求，退出 0。C 在仓库外自行探测时 Git 返回 128，Rust 直接消费输入。
- **通过 · 仓库内 raw 管道**（`raw-pipe`）。将真实 `git log --pretty=raw` 输出送给 `tig --pretty=raw`。两端显示同两个提交，均无新的数据 `git log`，退出 0。
- **差异 · 仓库外 raw 管道**（`outside-raw-pipe`）。同一输入从仓库外启动，C 的参数预探测返回 128，应用报 `No revisions match` 并退出 1。Rust 直接读取 raw 提交并退出 0。此行为差异已经交协调者裁决。
- **通过 · revision 管道**（`rev-pipe`）。将第一笔 OID 加 LF 送给 `--no-walk --stdin`。两端数据请求均为含这两个选项的真实 `git log`，只显示第一笔，Git 和 Tig 均退出 0。
- **通过所测语义 · show 直接消费 diff**（`show-pipe`）。以真实 `git show <第二笔>` 输出做 stdin，运行 `tig show`。两端 PTY 可见同一提交标题，未另启动 Git show，均退出 0。C 另有 tags 探测。完整 diff 画面和浏览由 R02 继续验证。
- **通过所测语义 · show 转发 revision**（`show-rev-pipe`）。将第一笔 OID 送给 `tig show --stdin`，日志中两端都启动带 `--stdin` 的真实 `git show`，画面均出现第一笔提交，正常退出 0。
- **受视图限制 · 忽略 stdin**（`status-pipe`）。以 clean submodule 为 cwd，向 `tig status` 送入标记。C 明确报 `Ignoring stdin.` 并退出 1，Rust 以当前迁移阶段视图不可用退出 1。两端没有显示输入标记。未据此判定 Rust status 已具备相同的 stdin 行为。

### 路径字节和 literal pathspec

- **通过 · CLI literal pathspec**（`literal-magic`、`literal-env`、`glob-control`）。`HEAD -- ':(literal)literal*'` 与 `GIT_LITERAL_PATHSPECS=1 tig HEAD -- 'literal*'` 均只命中第一笔；去除 literal 约束的对照两端均命中第一、第二笔。日志确认 pathspec 字节完整、环境变量原样继承。这是用户显式 pathspec 的生产证据，视图所选路径进入 `literal_path_command` 的场景仍需相应视图集成。
- **通过 · 非 UTF-8 索引路径**（`nonutf8-index`）。实测 APFS 创建 `index-\xff` 返回 errno 92（Illegal byte sequence）。通过 Git index 写入并提交后，向两个 Tig 传入相同字节。两端用于读取历史的 `git log` 均收到单个 `696e6465782dff` 参数，只显示第一笔并退出 0。
- **差异 · 路径无匹配**（`no-path-match`）。`HEAD -- does-not-exist` 在两端实际执行的 `git log` 均成功退出 0。C 判定无匹配并退出 1，Rust 停留在空历史，按退出键后退出 0。
- **上游差异 · 含 LF 的路径**（`newline-index`）。C 初次 `rev-parse` 收到单个 `index-line\nbreak`，实际 `git log` 则收到 `index-line` 和 `break` 两个参数。C 退出 1；Rust 的真实 Git 请求保留单个 `696e6465782d6c696e650a627265616b`，显示第一笔并退出 0。Rust 结果符合迁移要求的原字节路径契约。

### 退出、失败与未交付功能

- **退出一致，失败阶段有差异**（`outside-tty`、`outside-rev-pipe`、`bad-rev`、`injected-git`）。仓库外 TTY、仓库外 revision 管道、仓库内无效 revision 及显式指向不存在目录的 `GIT_DIR`，两端均退出 1。C 的 Git 预探测退出 128，向用户报告仓库或 revision 失败。Rust 启动数据 `git log`，保留 Git 128 并报告 Git stderr。
- **退出一致 · 转发后的 Git 失败**（`bad-rev-pipe`）。仓库内 `--stdin` 收到不存在的 revision，两个真实的数据 `git log` 都退出 128，Tig 均退出 1。C 报 `No revisions match`，Rust 报 Git 状态及具体错误。
- **退出一致 · 无控制终端**（`no-tty`）。断开控制终端后送入普通 stdin，两端均退出 1，无 stdout。C 报 `Failed to open tty for input`，Rust 报 `no controlling terminal`。
- **差异 · SIGTERM**（`terminate`）。见到同一历史锚点后从外部发 SIGTERM；C 正常退出 1，Rust 的 wait status 是由信号 15 终止。两端 termios 均恢复。这条只核对能看到的数据和终端交还，活动 Git 后代回收仍按 C02 的专项测试判定。
- **受视图和脚本限制**（`refs`）。C `refs` 实际调用 `show-ref --head --dereference` 并显示引用，Rust 退出 1 且报告视图未交付。C 的 `TIG_SCRIPT`、完整视图和外部编辑器断言原样保留，依赖 C03、R03、R04 和 R05 等后续入口。Rust 普通生产历史路径本轮未发起 `show-ref` 请求，模块级引用或分帧测试未计为生产配对。

## 证据与验收边界

- 36 个配对场景，72 次生产入口调用。其中 64 次使用真实 PTY，termios 恢复 64/64，无驱动超时。每条场景的应用状态、Git 请求、Git Trace2（有 Git 请求时）和 PTY 输出均保存在本地包 `/tmp/tig-c01-pair.Cmp0vPAE/c01-compat-evidence.tar.gz`，其 SHA-256 为 `14aafe7e3df6063ab7b07b47a62c272ea7a1797cc484e6c0083a9ad84e5d140e`。包内含 `matrix.py` 夹具及 PTY 驱动、`evidence/results.json`、解码摘录、构建日志和原始 C 断言结果。
- 复跑时解包，另选一个空目录作 `$work`，用上文命令把代理编译为 `$work/bin/git`，再执行 `python3 matrix.py "$work" "$rust_tig" "$c_tig"`。驱动在该目录创建隔离仓库及 `evidence/`。
- C 二进制 SHA-256 为 `b4aa28aff2bb8d85b0eaddd5aaede89b23cedcdd44463342cb917084012f688b`，Rust 二进制 SHA-256 为 `b518aa62d00b07a6178ea4d64431a405a1f5575237df92bce5bf706a65f4b820`。
- 本轮为 C01 的生产入口兼容证据。记录的运行时差异等待裁决，K02 完整发布门保持，正式性能未复跑。

## TIG_TRACE 与路径过滤复跑

本轮从生产 `01f137be2aafd41eecd0ceb93244010058268342` 开始。冻结 C 证据来自 `/tmp/tig-k02-round2.Sv4TOR/evidence/c/test/tmp/{main/filter-args-test,status/file-filter-test}`，另以相同 C 产物重跑两个原脚本。C 的 trace 在实际进程启动处记录原字节，以空格分隔并保留行末空格，随后以 LF 结尾。含 LF 的参数因此在 trace 上跨物理行。无效 revision 的 Git stderr 也出现在文件，父目录不存在时 trace 写入失败未取代原错误或退出状态。

候选在同步读取、异步读取及 Git 写命令的实际进程入口记录 argv，去掉外层 `sandbox-exec` 启动器并保留 Git 自己收到的 argv，包括全局选项。同步捕获的 stderr 和异步读出的 Git stderr 追加到同文件，仍交给原有错误处理。应用继续使用原有 stdout 批次、取消、进程组和 I/O 隔离。空值禁用 trace，打开失败、锁冲突或文件写入失败采用尽力记录。相对路径从解析 `-C` 和 alias 前缀后的启动目录解析。该文件是调用方显式指定的输出。

显式 `--` 直接提供路径；隐式路径使用一次实际消费的 `rev-parse --no-revs --no-flags`，将结果按原 argv 后缀匹配，保留空格、LF 和非 UTF-8 字节。历史与 status 使用同一个分类方法。过滤关闭、空 argv 或已知显式分隔符时省掉相应分类请求。已启用的 status 过滤仍由 sandboxed porcelain v2 提供 NUL 状态记录、branch、staged、unstaged、rename、conflict 和 untracked，保留禁用 optional locks、lazy fetch 与 fsmonitor 的配置。

### 冻结断言与真实请求差异

- `main/filter-args-test`：C 的 3 条原断言通过。候选产生实际 trace，显示相同的 25 条提交正文。选中行为仍有差异，C 为第 1 行，候选为第 15 行。固定生产 `01f137be` 单独构建重跑得到与候选逐字节相同的画面。旧脚本寻找精确前缀 `git rev-parse` 和 `git log`，实际命令前有 `--no-pager` 或额外安全选项，grep 提前退出。C 的前三条分类查询用于拆分自己的 argv；候选已有显式 `-- common tracer`，直接保留路径及 `--exclude`、`--all` 给真实 `git log`。实际的 repo 查询用绝对 git-dir 和独立 toplevel 输出，避免在混合的换行分隔字段中误拆路径。候选的 Git 历史格式为按显示需求选列的 NUL 字段，保留异步首批与 Git 重写父提交，输出格式、选项次序和 C 的 raw 记录不同。
- `status/file-filter-test`：C 的 6 条原断言通过。候选保留原屏幕和 stderr 两条通过断言，实际 trace 有一次分类和一次安全的 `status --porcelain=v2 -z ... -- subdir`。旧 grep 因全局选项提前退出。后续精确 `diff-index`、`diff-files`、`ls-files` 同样没有对应请求。这三类数据已经由有路径过滤的 porcelain 查询提供，额外执行会重复读取。候选 trace 中无 `update-index`。
- 两个脚本及旧预期均保留。记录安全选项、区域设置所需的数据格式和真实请求，K02 不将该差异视为原断言通过。

### 验收记录

- 工作区合并 `a8b1b0ac` 保留原 C01 证据提交并引入固定生产基线。可单独合入的行为提交为 `2b1c2a8b0ca559def78048eabfe8a48d6b6d5185`。
- Rust 1.97.0、Apple Git 2.50.1、macOS arm64。执行 `cargo test --locked --offline --release --target aarch64-apple-darwin` 与对应的 `cargo build`，31 条单测通过。候选二进制 SHA-256 为 `27701ec44890056729f1744bf50d90988a1c230d702f4c71c6f0d9ea2b2f737f`。两份原脚本逐个用 `script -q /dev/null /bin/sh <原脚本>`、冻结源码归档及各自 PATH 中的二进制运行，候选两个退出码均为 1。
- 隔离 status 夹具验证目录过滤、隐式及显式 LF 路径、相对 trace、空值与不存在的父目录、Git stderr。过滤屏幕排除目录外改动，实际 argv 保留 LF，只有隐式路径执行分类，仓库文件（含索引和引用）的内容 SHA-256、inode 和 mtime 前后相同，无 `update-index`。
- 固定 100,000 提交夹具启用 trace，`tig-pty-baseline ... large-history` 通过首屏、流式完整加载、跳到第一笔、退出 0、termios/光标恢复及进程组回收。单次 smoke 未计入正式性能门。原 `--w01` PTY 验收也在独立写夹具开启 trace 通过，保留锁冲突和过期资料拒绝。
- 本地证据包为 `/tmp/tig-c01-trace.cxXYEb7H/evidence.tar.gz`，SHA-256 为 `0aa373e4aba2147e0fdb9eea35b64456d90bb820e484e3a6d0b3b1d5080fd0d8`。K02 的原始断言仍保留为红。

## 统一基线后的 trace 复验

本轮从 `df8eccccdf00b75e4c8d02fe1621efff159a1de1` 快进。冻结 C 在不存在 revision 的隔离夹具中调用 `git rev-parse --no-revs --no-flags <operand>`。Git 返回 128，给出 ambiguous argument 及 unknown revision or path 诊断。Tig stderr 是 `tig: No revisions match the given arguments.`、退出 1，未创建脚本要求的屏幕文件，也未启动历史查询。

初始历史沿用已有的隐式路径分类请求。该请求以 C locale 识别 unknown revision，随后给出同一用户诊断。无需分类的输入继续由异步 Git 日志处理，识别到对应 Git 失败时给出同一诊断。仓库错误等其他 128 仍由原错误路径处理。无参数和显式 pathspec 的正常启动没有新增探测，trace 是否设置不改变输入或查询计划。

Git 子进程用 `GIT_PAGER=cat` 禁止分页。只读沙箱通常将自己的 `core.fsmonitor=false` 追加到调用方的 `GIT_CONFIG_COUNT` 项，保留其他配置及顺序。Apple Git 实测编号配置的最后一项优先，但 `GIT_CONFIG_PARAMETERS` 又优先于编号项。遇到非空 `GIT_CONFIG_PARAMETERS` 或不能安全扩展的 count 时，继续使用 `-c core.fsmonitor=false`。禁写沙箱、`GIT_OPTIONAL_LOCKS=0` 和 `GIT_NO_LAZY_FETCH=1` 均保留。

- **status** 继续消费一次 sandboxed porcelain v2 的真实数据。该查询已经提供分支、ahead/behind、冲突、重命名、未追踪和供写操作校验的原始记录。原 `diff-index`、`diff-files`、`ls-files` 三条不能替代分支数据及现有快照校验，追加它们会重复读取。
- **历史** 继续消费按显示需求投影的 NUL 字段，显式分隔的路径无需经过三次分类。冻结 C 历史格式把 `%N` 紧贴 `%x03` 终止符。隔离 Git notes 夹具在一行只放 ETX 后，真实 C 格式对一个提交产生两个独立的 ETX 行。冻结 C 的 notes 状态以独立 ETX 行结束。Rust 查询对此提交仍产生一条带八个 NUL 分隔符的记录，notes 内容没有进入该历史记录的分帧。

冻结 C 三脚本共通过 11 条断言。候选复跑结果如下。

- `main/no-matching-commmits-test` 两条原断言通过。stderr 逐字匹配，未生成禁用的屏幕文件。
- `main/filter-args-test` 的 grep 现在捕获真实 `git rev-parse` 和 `git log`，两条原追踪断言均失败并留下实际差分。提交正文一致，选中行仍为第 15 行对 C 的第 1 行，屏幕断言失败。原脚本进程返回 0，K02 按断言判红。
- `status/file-filter-test` 的屏幕和 stderr 通过，实际 trace 含 `git rev-parse --no-revs --no-flags subdir` 和一次过滤的 `git status --porcelain=v2`。原脚本在寻找 `diff-index` 时以 1 退出，后续断言未到达。实际 trace 无 `update-index`。

行为提交 `f6eec2aa98286c3dac722b278c9aa24fc7485293`。Rust 1.97 arm64 的 `cargo build --locked --offline --release --target aarch64-apple-darwin` 通过，同参数的 test 中 `tig` 和 `tig-pick` 各通过 34 条。LF 隐式及显式、用户编号配置和 `GIT_CONFIG_PARAMETERS` 回退的隔离 status 各有实际 trace，文件、索引与 refs 快照不变。W01 锁验收及 R05 普通、过滤和 APFS 非 UTF-8 索引夹具通过，R05 对应前后快照逐字节一致。固定十万提交仓库的未设置、空值和显式 trace 三次增量 PTY smoke 均通过首屏、跳至第一笔及恢复回收。未运行正式性能门。

本地证据包 `/tmp/tig-c01-close.oVomyUaF/evidence.tar.gz` 的 SHA-256 为 `2c00cef97f3e34eabe52cf806f94926d591eb51f4c0e139d94fc0cebeb881f4a`。候选二进制 SHA-256 为 `10dabf65ccc6c39b658c956a734f6e52861ad341ed0ef815658c72e0fa928d14`。
