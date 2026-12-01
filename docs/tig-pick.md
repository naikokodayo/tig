# tig-pick 选择契约

固定对照为 Jonas Fonseca 的 Tig C 提交 `d0e095978f15f90f273cb3dc7c496d65d290afe6`，最初的 picker 在 `3d31b6cc3c5adb3ca9353b5ef406a6cb988c2daa` 上交付。本轮将该验收提交 `27a3e25ec95f71d34813f90de21b95652c7e8f70` 与固定生产提交 `35d726ff73a84c812a4c42f405ecc295f1feaddc` 合并。冻结代码采用 GPL-2.0-or-later。仓库内的 shell 文件现在执行 PATH 上的 Rust Tig，Cargo 另提供原生 `tig-pick` 入口。 [原包装器](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/contrib/tig-pick) [终端交接](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/src/display.c) [前台子进程](https://github.com/jonas/tig/blob/d0e095978f15f90f273cb3dc7c496d65d290afe6/src/io.c)

原脚本转发参数并保留 stdin。Tig 根据 stdin 是否为 tty 选择历史或 pager；`--pretty=raw` 解析传入的历史，`--stdin` 交给 Git。普通历史下，原包装器将 curses 输出发到自己的 stderr，将 Tig 的 stderr 放入命令替换。原 C 前台进程把 stdin 接到控制终端，并继承输出描述符，使绑定的 Enter 能通过 stderr 返回提交 ID。Rust 前台命令有意将三个描述符都接到控制终端供交互程序使用。若沿用旧绑定，OID 会写到 tty，包装器只看到空结果。

Rust 在主历史的 Enter 分派中读取选中行，恢复屏幕和 termios 后把完整的 40 个十六进制字节及一个 LF 写入 stdout。原 C 的本地更改行给出 40 个零，选择器沿用这个值。TUI 走控制终端。取消及非选择退出保持空 stdout 和退出 1。找不到仓库、修订或 `-C` 目录时向 stderr 报告错误。脚本触发选择同样沿用无结果的退出语义。

选择器按原顺序加载系统配置、非空 `TIGRC_USER` 或 `~/.tigrc`、选择绑定和 Git 配置。选择器跳过 XDG 用户配置，Git 配置仍可覆盖 Enter。Rust 将绑定留在当前会话内。普通 Tig 继续通过现有配置和终端路径运行。

## 在 Apple Silicon 复跑

需要冻结归档构建出的 C `tig` 所在目录和终端类型 `xterm-256color`。测试创建自己的仓库、工作树和子模块。

```sh
probe="$(mktemp -d /tmp/tig-pick.XXXXXX)"
tig_cargo="$(rustup which --toolchain 1.97.0 cargo)"
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export CARGO_TARGET_DIR="$probe/target"
"$tig_cargo" build --locked --offline --release
"$tig_cargo" install --locked --offline --path . --bin tig --bin tig-pick --root "$probe/install"
git show d0e095978f15f90f273cb3dc7c496d65d290afe6:contrib/tig-pick > "$probe/original"
chmod +x "$probe/original"
"$tig_cargo" build --manifest-path tools/p01/Cargo.toml --locked --offline --release
"$CARGO_TARGET_DIR/release/tig-pty-baseline" --tig-pick "$probe/original" "$c_bin_dir" \
  "$probe/install/bin/tig-pick" contrib/tig-pick "$probe/paired"
```

每个场景保留 `stdout`、`stderr`、`tty`、原始 `wait` 和前后两份 `termios`。对于 stdin 为 tty 的原 C 交互项目，stderr 接向同一控制终端，故 curses 输出和取消时 stderr 的换行共同位于 `tty`。候选的 stdout、stderr 和 tty 独立捕获。原 C 的纯管道 pager、脚本和启动错误可单独捕获 stderr。实测将原 C 交互 stderr 接到第二个 PTY 后，Enter 选择超时，因此真实配对保留原控制终端接线。对比的是 OID、诊断、wait 状态和终端恢复，渲染字节采用各自实现。

本机为 Apple M1 Pro 和 macOS 26.6（25G5057c）。冻结 C 二进制 SHA-256 为 `9b0e7b74184243e1b5c75a7e9f46fd971a5acb4940c4d09fc23689f5240e4c72`，原包装器为 `de85aa86709806461f1cc28d21989a6e06957d9592b196fee12057f6c58a90b3`。原始文件和日志见 `/tmp/tig-pick-worker/accepted`。C 和 Rust 以相同的 16 项场景配对，候选另外验证了兼容入口、普通历史、普通管道 pager 和编辑器 tty 交接。Cargo 源码包的独立安装根含 arm64 的 `tig` 和 `tig-pick`，源包保留锁文件、许可证和兼容入口。

本轮复用 P01 的 Rust PTY、前台进程监督和 Git 夹具。保留原 16 组配对及四组候选专项，另补测一组无 `--` 的含空格路径参数，并断言 Rust Git trace 记录了生产的 `rev-parse --no-revs --no-flags` 分类调用。两侧使用同一隔离的双提交 SHA-1 夹具。选择结果同时与 Git 的完整 OID、另一侧的 stdout 及原始 wait 对照。合并后的证据见 `/tmp/tig-pick-rust-merge`，此前证据仍保留在 `/tmp/tig-pick-worker/accepted`。

## 初始行与 Enter

在 `b21bc579f8604d30cf84ded3d2d495bf5fddbc07` 上复现 `tig-pick +2` 的竞态。冻结 C 返回第二行的 `7503463c591ef49d9625c59bded5b1a5d19cef15`，Rust 提前返回第一行的 `837b31f18cd831d83eaacc1c7dd4d97ac0ac917b`。两侧均退出 0 并恢复 termios。历史行已经可以显示时，本地更改行的投影仍未完成，初始行号也尚未应用。选择绑定现在记住 Enter，并使用原有初始行解析得到的行完成选择。

修复范围是 picker 的选择绑定及其延迟完成。普通 Tig 的历史加载、初始行解析、视口及 Git 参数处理保持现有路径。已经定位的 picker 行继续立即选择。路径、`--stdin`、本地更改行、管道 pager 及编辑器交接在原有 17 项冻结配对和四项候选专项里复跑。普通历史另用 P01 的 `large-history` 读取 10 万提交并按 `Z` 到尾。冻结 `test/main/start-on-line-test` 的普通 `+42` 屏幕断言在候选父提交和修复后均失败，两版输出逐字节相同，显示第 15 行及相同 OID；冻结 C 显示第 42 行。

协调者的原始失败见 `/tmp/tig-final-pick.ftqcH0/pty.log` 及其 `paired/{c,rust}/initial-line/`。独立复现、复跑和普通历史对照见 `/tmp/tig-pick-initial-fix`。上述 Rust 1.97.0 离线锁定构建和 `--tig-pick` 复跑命令仍适用；大历史另用 `tig-pty-baseline BIN FIXTURE NEW-EVIDENCE-DIR large-history`。
