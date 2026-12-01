# 主历史中的未提交变更

迁移基线为 `a2313325c5817227f179768e1a90b7326a5046a6`，C 行为基准为 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。冻结测试树为 `ad43550d792f22dc2ecd3d5725b01ebb2b024fae`。主历史中的区段顺序、HEAD 锚点和请求语义来自 Tig 的 `main.c`。补丁读取和写入校验沿用既有接口。 [主历史 C 实现](../src/main.c) · [R05 只读路径](r05-status.md) · [W01 写入事务](w01-stage-write.md)

历史 Git 流和只读状态请求独立加载。主历史显示未跟踪、未暂存及已暂存区段。路径过滤隐藏 HEAD 时，变化排在过滤历史顶部。Enter 打开未跟踪状态或对应的 stage 补丁。路径以原始字节传给 Git，显式 pathspec 按当前目录解释。刷新时首行继续跟随视图顶部，其他行优先匹配原提交 OID 或变化区段。

手动刷新、外部命令结束和定时轮询复用历史与状态的请求。定时发现引用变化时重读历史，工作区变化在只读快照内比较，区段和补丁无变化时跳过重绘。`show-changes=no` 关闭主历史的 Git 状态请求。

## Apple Silicon 验收

实测 macOS 26.6（25G5057c）、Apple Git 2.50.1、Rust 1.97.0、arm64 Mach-O。锁定离线 release 构建成功，生产测试 29/29，P01 测试 8/8。七项冻结主历史脚本的 33 条原断言全部匹配 C，早期 K02 候选匹配其中 2 条。没有修改原脚本或断言。 [逐项计数](evidence/main-changes-arm64/results.tsv)

额外回放中 `status/refresh` 和 `prompt/exec` 分别通过 11 和 4 条原断言。`stage/default` 完成全部步骤并通过 12/14，包括从 status 到主历史、从两种变化行打开 stage、返回 status，以及部分暂存操作。剩余两处差异是阶段补丁跳转后的视口偏移和整区段暂存后 status 选中的文件。额外观察到既有 `main/start-on-line` 视口和 `main/no-matching-commmits` 的 stderr 差异。

实际 PTY 在新建的隔离仓库按隐式路径启动主历史。外部 Git 将该文件暂存，候选在没有键盘事件的情况下由周期刷新发现变化，Enter 打开从索引读取的补丁。前两轮空闲检测期间收到 0 字节终端输出。`show-changes=no` 通过 C02 的固定 Git 跟踪，只有预期的两次 `log` 和三次 `show`。十万提交 smoke 的首屏标题显示已收到 471 行，流完成后能跳到第十万行。上述 PTY 通过退出、termios 恢复和进程回收。W01 PTY 及三项 R05 PTY 也通过，R05 前后快照逐字节一致。

本轮二进制 SHA-256 为 `4fd00f4a78cf6cb5e79fa9032996af102d02a5c1355a67120f881aa6063f905c`，C 回放二进制为 `a0c8f2aee7e97564c86fa563183b3c4185a0cf86852d21d3c83d3e3919573eb4`。日志、冻结夹具、快照、屏幕和进程记录位于 `/private/tmp/tig-main-changes.mToEbA0O`。

## 复跑

```sh
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export RUSTDOC="$(rustup which --toolchain 1.97.0 rustdoc)"
cargo197="$(rustup which --toolchain 1.97.0 cargo)"
"$cargo197" build --locked --offline --release --target aarch64-apple-darwin
"$cargo197" test --locked --offline --release --target aarch64-apple-darwin
"$cargo197" build --locked --offline --release --manifest-path tools/p01/Cargo.toml
"$cargo197" test --locked --offline --release --manifest-path tools/p01/Cargo.toml
candidate="$PWD/target/aarch64-apple-darwin/release/tig"
driver="$PWD/tools/p01/target/release/tig-pty-baseline"
run="$(mktemp -d /private/tmp/tig-main-changes.XXXXXXXX)"
TERM=xterm-256color TIG_PTY_TIMEOUT_MS=7000 \
  "$driver" --main-refresh "$candidate" "$run/periodic"
TERM=xterm-256color TIG_PTY_TIMEOUT_MS=7000 \
  "$driver" --w01 "$candidate" "$run/write"
TERM=xterm-256color TIGRC_SYSTEM= TIGRC_USER= TIG_PTY_TIMEOUT_MS=8000 \
  "$driver" "$candidate" "$fixture/large100k" "$run/large" large-history
```

`fixture/large100k` 指向 P03 十万提交夹具。在独立的冻结源码副本分别用 C 和候选的 `tig` 链接置于 PATH 首位，并设独立 HOME、`GIT_CONFIG_NOSYSTEM=1`、`SYSTEM_TIG=1` 和 `TEST_OPTS=verbose`。通过原 Makefile 运行七项冻结脚本。

```sh
/usr/bin/script -q /dev/null /usr/bin/make -k -o test/tools/test-graph V=1 \
  CC=/usr/bin/clang test/main/show-changes-test test/main/filtered-changes-test \
  test/main/show-changes-after-rename-test test/main/untracked-test \
  test/main/update-unstaged-changes-test test/main/refresh-test \
  test/main/refresh-periodic-test < /dev/null
```

Git 无法用 `rev-parse` 无歧义地识别隐式路径时，历史保持原参数。可用 `--` 明确路径边界。本轮未复跑完整 K02 和 P04 配对性能门。

## R01 与 K01 集成复验

本地合并的两个父提交依次为 `7b9702e9f019d70bc59592eaf6b884d626c50572` 和 `513cd4f7c58a30dff00b5fe4f32b9164697ea1c5`。变更行使用 R01 的九字段记录和列格式化，记录图列的字节位置以延续 HEAD 左侧连线。变更行的列宽随行插入或移除，独立于真实提交累计的列宽。自动合入的引用装饰、配置刷新和屏幕导出接点已复核。

Rust 1.97.0 的 macOS arm64 锁定离线 release 构建与测试通过，生产测试 30/30，P01 测试 9/9。两侧通过上文七项主历史脚本的 33/33 条原断言，并通过 `main/{date,pretty-raw,stdin}` 和 `log/{pretty-format,diff-stat}` 的 16/16 条。复跑以 `K02_TEST_SHELL=1` 和 `TEST_SHELL="$run/k02"` 调用合并后的 Rust 驱动，保留原脚本退出码和断言。Rust 的 K01 `tigrc/tab-size`、`refs/default` 和 `blob/wrap-lines` 再通过 11 条，Rust 图工具通过 23 条，原框架跳过 ASan 专属脚本。

`stage/default` 单独计数为 C 14/14 和 Rust 12/14。Rust 的既有差异仍是补丁跳转后视口位置和整区段暂存后 status 的文件选择。

C02 取消 PTY 确认 Git 详情进程及其后代回收和 termios 恢复。R05 三组 PTY 前后快照字节一致，W01 隔离写入通过。定时刷新 PTY 仍在空闲两轮输出 0 字节。十万提交在已收到 260 行时显示首屏，随后显示完整计数并尾跳到最旧提交。此轮为功能 smoke。

证据位于 `/private/tmp/tig-main-integration.feTSNgGp`。arm64 `tig` SHA-256 为 `cab60c65172f0e0f8dc84e4b7271c9a065d68e27e3af55bcab53bfce6a87a17c`，`test-graph` 为 `50c99993a64e902fcbb3d56b90ca8f599062818c6d5b29f44475078c782f3239`。
