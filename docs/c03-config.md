# C03 · 配置、请求和脚本入口

以固定上游 C `d0e095978f15f90f273cb3dc7c496d65d290afe6` 为行为基准。实现从 `dc3a7b895931488417da6cdb6cc5fcf4d28926c0` 开始。上游脚本及断言保持原样。

- 生产入口按系统 tigrc、用户 tigrc、Git 配置载入，保留 `TIGRC_SYSTEM` 与 `TIGRC_USER` 空串语义。用户配置默认查 XDG 路径，再回退 `~/.tigrc`。终端主题读取颜色、索引色和属性，分栏读取方向、尺寸与 `focus-child`，默认打开详情后聚焦子栏。
- PTY 按键和脚本都在同一个 Browser 分发，接通视图请求、运行时配置、正向和反向搜索、提示、外部命令及三种导出。空 `TIG_SCRIPT` 从 stdin 取脚本，指定脚本文件时可同时从 stdin 载入 pager 数据。`TIG_NO_DISPLAY` 以环境变量存在为准，并沿用原控制终端的输入和恢复路径。
- 绑定与命令变量在 argv 元素内处理，保留空元素、带空格的元素和原字节。外部命令按明确配置的可执行文件与参数启动，确认型命令等待输入。冻结测试的写操作和额外确认回归都在独立夹具中执行。

## 复跑

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.97.0 rustdoc)"
cargo197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo197" test --locked --offline --release --target aarch64-apple-darwin
"$cargo197" build --locked --offline --release --target aarch64-apple-darwin
binary="$PWD/target/aarch64-apple-darwin/release/tig"
smoke="$(mktemp -d /tmp/tig-c03-smoke.XXXXXX)"
RUSTC="$(rustup which --toolchain 1.81.0 rustc)" \
  "$(rustup which --toolchain 1.81.0 cargo)" build --locked --offline --release \
  --manifest-path tools/p01/Cargo.toml
tools/p01/target/release/tig-pty-baseline --c03 "$binary" "$smoke/cases"
```

配对测试把固定上游树分别解包到独立 C 和候选目录，每侧使用隔离 HOME 和 PATH，PATH 中的 `tig` 分别指向已构建的上游 C 与本地候选。通过原 Makefile 的 `SYSTEM_TIG=1` 钩子保留原测试框架。

```sh
GIT_CONFIG_NOSYSTEM=1 TEST_OPTS=verbose /usr/bin/script -q /dev/null \
  /usr/bin/make -k SYSTEM_TIG=1 -o test/tools/test-graph \
  test/script/default-test test/script/comment-test \
  test/tigrc/empty-quoted-args-test test/tigrc/escape-var-test \
  test/tigrc/quote-test test/tigrc/tab-size-test \
  test/main/unbind-default-quit-key-test test/main/search-test \
  test/tigrc/save-option-test test/tigrc/xdg-config-home-test test/prompt/exec-test
```

## Apple Silicon 结果

macOS 26.6（25G5057c）、Apple Git 2.50.1、Rust 1.97.0。锁定 release 产物为 arm64 Mach-O，NSH 0.7.2 与 Ratatui Core 0.1.2 各一份。10 个 Rust 单测均通过。独立候选 SHA-256 为 `5c32d8fd9bfd3e074b2ca010ea45bf757a4d18639433bfe2176018a0784700c3`。

- 六个冻结脚本与 C 一致，共通过 25 条断言。脚本关闭 5 条，空 argv 元素 2 条，变量转义 1 条，引号和交互变量 6 条，tab 宽度 8 条，解绑和组合键 3 条。
- 额外真实 PTY 回归通过默认与自定义 `focus-child`、smart-case 搜索、空 `TIG_SCRIPT` 的 stdin 优先、独立脚本与 pager stdin、仓库变量、无显示终端零输出、确认拒绝和同意、选项导出往返及用户配置路径。
- 最终 release 通过 C02 的 session、cancel、signal。P04 两组冻结分栏用例沿用原 tigrc 的 `focus-child=no`，C 和候选均复现到 diff 末尾以及退出恢复。最终候选的两次首屏分别为 54.92 和 57.71 ms，仅作为动作复跑记录。
- `script/comment-test` 的标题一致，三行历史仍缺 R01 的日期、作者、引用和图。原 `main/search-test` 的 8 条屏幕断言未通过，选取依赖同一批历史字段。`save-option-test`、`xdg-config-home-test` 和 `prompt/exec-test` 在这个分支执行 `tig status` 时停在尚未迁移的视图入口。原样保留上述差异。
- 完整视图数据、更多选项行为、Git 颜色映射及前台子进程交接仍需集成复验。保留 P04 夹具使用的 `Z` 翻至末尾路径。正式发布门仍为 K02。

初轮与扩展配对日志以及夹具保存在本机 `/tmp/tig-c03.k0sGZx`。

## 与 R01、C02 集成

在 C03 分支合入协调者冻结的 `4ce3d0f013bdb353937d5d040cda518ca8c14399`。保留 R01 的 main/log 切换、图和历史刷新，配置变更仍经脚本与 PTY 共用的请求路由。C02 的信号退出沿用集成点的清理及退出码。

- 合入后 arm64 release 再次构建，12 个 Rust 单测和 C03 PTY 回归通过。额外验证 `:set commit-order = reverse` 重载历史选项，`:view-log`、`:view-main` 切换到对应视图，原 C 无匹配诊断及退出 1 保留。
- 合入后的 C02 session、cancel、signal 及 P04 两组分栏动作全部通过，termios 恢复且进程回收。此轮仅验证动作和恢复。
- 合入后重跑保留的配置、脚本、解绑、注释和搜索原断言，六个脚本仍通过 25 条断言。注释和搜索屏幕仍有日期、引用等显示差异。产物 SHA-256 为 `feeba6075b71f39b8542aa5d7636071a8a7a758137a7f61169a010938a47b720`。


## Rust 验收入口

`tig-pty-baseline --c03` 创建隔离 Git 仓库和 HOME，复用 P01 的 PTY 会话和五秒 C03 超时。11 个会话保留原 smoke 的所有断言，每个会话另核对 termios 恢复，并在结果目录保留输入脚本和原始 PTY 字节。

在 macOS arm64 上通过 11 个 C03 会话、12 个生产单测和 5 个驱动单测。使用冻结夹具、tigrc 和原 P01 场景名复跑 small、merge、history、diff、pipe、raw、rev、resize，固定 C 和 Rust 候选各通过 8/8。锁定离线 release 构建通过，日志和原始结果位于本机 `/tmp/tig-c03-rust.EgIe6E`。

## K02 配置差分复验

在 `bb2d8b2b77e0750ad88423f9ffac02802c8eadc1` 上开发，冻结上游为 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。配置加载保留系统、用户、环境和 Git 的既有顺序。续行按物理终止行报错，`source -q` 只抑制文件缺失，普通 `source` 以及语法错误保留文件、行号和汇总诊断。只有 argv 列表可以用 `+=`，仍逐个保留参数字节。单列和整视图设置按写入顺序生效，整视图重设会清除旧列覆盖。

沿用前面的冻结 Makefile 命令，追加 `test/tigrc/append-option-test`、`test/tigrc/compat-error-test`、`test/tigrc/parse-test`、`test/tigrc/source-test`、`test/tigrc/view-column-test`、`test/tigrc/width-test` 和 `test/tigrc/truncation-test`。移除本轮未涉及的五个目标 `comment-test`、`search-test`、`save-option-test`、`xdg-config-home-test` 与 `exec-test`。

- `append-option` 2/2、`compat-error` 1/1、`parse` 2/2、`source` 10/10。既有六个脚本仍通过 25 条原始断言，Rust C03 的 11 个 PTY 会话及 24 个生产单测均通过。
- `view-column` 的原始 stderr 断言通过，画面仍缺主历史的自定义日期、作者简称及宽度、提交者邮箱用户名和行号。图与引用显示已读取同一列选项状态。最小后续接点是 `HistoryOptions`、`History::row/display` 与 `PaneState::display_row` 的历史分支。
- `width` 为 27/54，`truncation` 为 7/14，两者通过的均为原 stderr 断言。配置单测覆盖列宽、百分比最大宽度、空或超宽分隔符的回退和 Unicode 分隔符。后续由各视图消费 `Config::column`，主历史接入 `History::display`，tree/grep 接入 `display_path_row`，refs 接入 `References::rows`。列级截断需要在各列拼接前应用分隔符，当前整行导出裁剪无法替代这一步。

锁定 arm64 release 构建通过，本轮原始结果位于本机 `/tmp/tig-c03-syntax.UkzW2H`。
