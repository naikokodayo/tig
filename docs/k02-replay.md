# K02 · 冻结上游测试复跑

从仓库根目录运行。需要 Apple Silicon macOS、Command Line Tools、Rust 1.81 或更新版本，并且本地 Git 对象库须包含上游提交 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。该提交的 `test` 树为 `ad43550d792f22dc2ecd3d5725b01ebb2b024fae`，与迁移母线 `adb35f1fd8ea82e0d48f66b107bc2ce3f2acd7d8` 一致。固定提交包含 158 个 `*-test` 文件。

```sh
rustc --edition 2021 tools/compat/k02.rs -o /tmp/tig-k02
/tmp/tig-k02 /tmp/tig-k02-c
/tmp/tig-k02 /tmp/tig-k02-negative /usr/bin/true
/tmp/tig-k02 /tmp/tig-k02-paired /absolute/path/to/tig /absolute/path/to/test-graph
```

每次使用新目录，其父目录须已存在。调度器和运行目录路径只接受 ASCII 字母、数字及 `/._-`，供原 Makefile 和脚本中的命令与路径替换使用。运行目录保留上游归档、独立 C 源树及可选的候选源树。通过 macOS `script` 提供控制终端，串行调用原 `make -k test V=1 CC=/usr/bin/clang`。初始环境使用独立 HOME、禁用系统 Git 配置并隔离外层 Git 仓库。原框架随后为每个脚本另建 HOME 和 Git 夹具。候选二进制应在运行期间保持固定，写操作随原脚本在夹具中执行。

候选入口使用上游 Makefile 的 `SYSTEM_TIG=1`，以独立 `PATH` 目录提供名称为 `tig` 的候选。23 个专用图测试调用 `test-graph`，期待候选工具遵守同一参数、stdin 和 stdout 契约。候选侧以 make 的 `-o test/tools/test-graph` 阻止构建上游 C 图工具，提供候选图工具后再运行这 23 项。省略图工具时，这些项目各记为 `not-run`。同目录的 ASan 回归直接调用 `tig`，仍交由原脚本决定是否跳过。

## 结果与原始日志

`inventory.txt` 是冻结清单。`c.log` 和 `candidate.log` 保留命令、原始 PTY 运行输出及 make 退出状态。每侧 `test/tmp/` 保存脚本生成的 `.test-result`、跳过标记、stderr、期望和实际文件、产生的 Git 仓库，以及调度器记录的 `.k02-exit`。调度器通过原 Makefile 的 `TEST_SHELL` 钩子执行原脚本，记录退出值后原样交还 make。`TEST_OPTS=verbose` 仅增加日志详情。

`results.tsv` 每侧逐脚本记录退出值、原框架 `[OK]` 与 `[FAIL]` 的条数，以及跳过的子用例数。框架把超时、意外退出和夹具初始化失败也写成 `[FAIL]`。脚本退出非零或出现失败记录即为 `failed`。整项有上游跳过标记时为 `skipped`。未收到脚本退出记录为 `not-run`，正常退出但没有断言记录，或候选通过断言数少于 C 时为 `not-reached`。其余有成功断言的脚本为 `passed`。

配对要求每项通过或按 C 的相同理由跳过，且成功和失败记录数、跳过子用例标识、shell 退出码均匹配。`matches_c` 展示逐项结果，任一缺失或差异使调度器退出 1。夹具或调度器自身的 I/O 错误退出 2。文件内容、stdout、stderr 等仍由原断言按各自的严格或忽略空白规则比较。运行环境跳过与实际断言以本轮文件为准。默认维持原超时设置，个别脚本有自己的覆盖值。

## 候选接入条件

- `TIG_SCRIPT` 指向独立的按行操作文件。同一测试的 stdin 可另传 pager 数据、raw log 或修订集合。原框架在脚本尾部追加 `:quit`，将 `:save-display`、`:save-view` 和 `:save-options` 目标改写为测试 HOME 下的绝对路径。候选需按原按键和命令语义执行，包括 `<Enter>` 等键名及 `<LT>` 字面量。手册也定义了空 `TIG_SCRIPT` 从 stdin 读脚本的约定。 [原手册](../doc/tig.1.adoc) · [原框架](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/test/tools/libtest.sh)
- `TIG_NO_DISPLAY` 以空值导出，候选需按变量存在启用，仍保留屏幕状态和终端输入语义。框架默认 `TERM=dumb`、`LINES=30`、`COLUMNS=80`、`en_US.UTF-8` 和 UTC，部分脚本覆盖设置。屏幕导出按原布局生成纯文本，覆盖分栏内容和标题。视图导出需带选中行位置及行数据，选项导出应反映生效配置与绑定。 [导出实现](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/src/display.c) · [命令契约](../doc/manual.adoc)
- 框架设置空 `TIGRC_SYSTEM`，按各用例写入 `.tigrc`，并用 `tig --version` 的 `readline` 能力声明决定部分跳过。部分断言检查 `TIG_TRACE` 中的 Git 命令，部分使用 `TIG_LS_REMOTE` 和夹具里的自定义命令、编辑器及变量断言。退出码与 stderr 是既有行为的一部分。 [测试接口](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/test/API.adoc)
- 母线的 P02/P04 NSH 原型提供有限的历史、详情和管道动作。候选须接上脚本解释、无显示模式、三种导出、配置/命令/启动参数及各视图和写操作，还需提供专用图测试入口。发布门还要求实跑正式 Rust 候选与额外 PTY 用例。 [原型入口](../tools/p02/src/main.rs) · [K02 验收门](tasks.md)

## Apple Silicon 实测

2026-12-02 在 Apple M1 Pro、macOS 26.6（25G5057c）上，用 Apple Git 2.50.1、Apple Clang 21.0.0 和 Rust 1.81.0 复跑。C 链接 Homebrew ncursesw、readline 和 PCRE2。实测目录为 `/tmp/tig-k02-arm64-evidence`，负对照为 `/usr/bin/true`，未传候选图工具。

- C 的 158 个脚本全部有退出记录。156 项通过，共 591 条通过断言，失败记录和跳过子用例均为 0。缺少 `diff-highlight` 的颜色测试及 ASan 专属回归由原框架跳过。原 `show-results.sh` 汇总一致，make 退出 0。
- `/usr/bin/true` 一侧有 126 项失败、6 项通过、3 项上游跳过、23 项未运行、0 项未到达。日志含 117 条 `[OK]` 和 396 条 `[FAIL]`。readline 能力探测多跳过了 `test/main/search-preload-test`，该项配对失败。仅 8 项匹配 C。比如 `test/blame/blob-blame-test` 的 shell 退出 0，因缺少原断言要求的输出仍记为失败。23 个图测试无退出记录，全部配对失败。调度器退出 1。
- 用同轮 C 二进制经候选入口单独复跑 `test/graph/00-simple-test` 和 `test/script/default-test`，分别通过 1 和 5 条断言。Rust 单测另外检查零断言和断言计数不足的结果均不能匹配 C。

逐脚本 TSV 由原始标记另行复核。完整运行目录保留原夹具和二进制。归档包含两侧原始 PTY 日志、冻结清单及逐项断言、跳过和退出记录。 [逐脚本结果](../tools/compat/evidence-arm64/results.tsv) · [原始结果](../tools/compat/evidence-arm64/raw-results.tar.gz) · [候选入口试跑](../tools/compat/evidence-arm64/hook-smoke.tar.gz) · [SHA-256](../tools/compat/evidence-arm64/SHA256SUMS)
