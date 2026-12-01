# macOS 发布入口

从仓库根目录按 [安装说明](../INSTALL.adoc) 用 Rust 和 Cargo 1.97.0、`Cargo.lock` 安装 `tig` 和 `tig-pick`。仓库内的 `test-graph` 是配对验收工具，单独构建。

GitHub Actions 使用 `macos-26` 的 arm64 runner，并完整 checkout 触发运行的 `GITHUB_SHA`。两个 Cargo 锁文件先下载对应 arm64 的依赖，随后离线运行单测和双产品安装，并对安装的 Tig 运行小仓库历史和 status 的 PTY 烟测。正式步骤由 [K02 发布门](k02-release.md) 从同一 SHA 独立归档和锁定离线构建。门禁须成功退出，`production-sha` 和 `release-passed` 均须逐字节指向 `GITHUB_SHA`。 [GitHub 托管 runner 列表](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)

## 冻结 C 对照

上游 Jonas Fonseca 的 C 实现、原 Makefile、手册及测试冻结在提交 `d0e095978f15f90f273cb3dc7c496d65d290afe6`。可浏览 [固定源码和手册](https://github.com/jonas/tig/tree/d0e095978f15f90f273cb3dc7c496d65d290afe6) 或把对象取到本地，用 `git archive` 生成 tar。

```sh
git fetch --no-tags --depth=1 https://github.com/jonas/tig.git d0e095978f15f90f273cb3dc7c496d65d290afe6
git archive --format=tar d0e095978f15f90f273cb3dc7c496d65d290afe6 > upstream-tig-c.tar
```

本机用 Apple Git 2.50.1 生成的 tar 的 SHA-256 为 `640a70234cfece7443e1d538c439fd3da544b9ea736c157867c8aef90c3e194f`。

[K02 调度器和历史证据](k02-replay.md) 记录 158 个原测试脚本、原断言、跳过语义及结果文件。调度器为 C 和候选各解包一份固定归档，串行运行原 `make -k test`，使用独立 HOME 和 Git 夹具。发布树从 Cargo 构建和安装。C 的 `make install` 和 `make test` 由固定归档提供。Rust 配对需要显式传入安装的 `tig` 和 Rust `test-graph`。

```sh
tig_probe="$(mktemp -d /tmp/tig-ci.XXXXXX)"
tig_cargo="$(rustup which --toolchain 1.97.0 cargo)"
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
export CARGO_TARGET_DIR="$tig_probe/target"
candidate="$(git rev-parse HEAD)"
"$tig_cargo" fetch --locked --target aarch64-apple-darwin
"$tig_cargo" fetch --locked --target aarch64-apple-darwin --manifest-path tools/p01/Cargo.toml
"$tig_cargo" test --locked --offline --release
"$tig_cargo" install --locked --offline --path . --bin tig --bin tig-pick --root "$tig_probe/install"
test ! -e "$tig_probe/install/bin/test-graph"
lipo -archs "$tig_probe/install/bin/tig"
lipo -archs "$tig_probe/install/bin/tig-pick"
"$tig_probe/install/bin/tig" --version
"$RUSTC" --edition 2021 tools/compat/k02-release.rs -o "$tig_probe/k02-release"
"$tig_probe/k02-release" "$candidate" "$tig_probe/release" &&
  printf '%s\n' "$candidate" | cmp - "$tig_probe/release/production-sha" &&
  printf '%s\n' "$candidate" | cmp - "$tig_probe/release/release-passed"
```

配对前确认候选包含 `27c78f45d74a8dda5e4b3cdac03e02d06898fc5f` 和固定上游 `d0e09597` 的完整 ancestry。冻结 C 使用 runner 上的系统工具和 Homebrew ncurses、readline、pcre2。CI 仅安装缺少的 formula，然后核验其库目录。安装失败或库目录仍缺失都会让任务失败。原配对的 `strict-exit`、`strict.log`、`pair/results.tsv` 和两侧 make 原日志与发布分类 `release.tsv` 分别保留。CI 在失败时也上传已生成证据，包括候选身份、哈希清单、冻结与候选源归档和定向补测输出。完整 target、依赖缓存、夹具仓库和宿主环境均不属于上传范围。定向 `--smoke` 只用于本地诊断。


本机在 `8545e5dedb88060d819dc8666904d02ea4e6378a` 校验了工作流 YAML、各 Bash 步骤语法、历史预检与身份检查。用同版门禁对相邻已验收提交 `dc66b0c8218ea77c0b9c4860a4105ae87aa28166` 执行 `k02-release --smoke <完整 SHA> <新目录>`，四个定向分类和输入哈希核验通过，未产生发布通过标记。工作流提取出的 small/status 步骤用这次构建的 Tig 通过真实 PTY 烟测。另用模拟退出值验证门禁非零退出或旧 SHA 标记都会阻断 CI。证据见 `/tmp/tig-ci.aGUX9X` 的 `gate.log`、`release/release.tsv`、`gate-tests.log`、`ci-smoke.log`、`ci-verdict-check.log` 和 `smoke-hashes.log`。完整第五轮、最终候选和真实 GitHub 运行仍待发布集成。

## 本机入口验收

候选源码基线为 `6505fbc7735d019b9bede6d906e87db1788a9873`。2026-12-02 在 Apple M1 Pro、macOS 26.6（25G5057c）、Apple Git 2.50.1、Apple Clang 21.0.0、SDK 26.5 上实测。Cargo 与 rustc 均为 1.97.0，release 单测通过 21 项。隔离 target 从只读开发 seed 经 `cp -cR` 克隆后传给 Cargo，安装命令显式选择 `--bin tig`。

安装目录只有 `bin/tig`，版本输出为 `tig version 0.1.0`。`file` 和 `lipo -archs` 确认是 arm64 Mach-O，可执行文件 42,774,864 字节，SHA-256 为 `7ebc665938704729da180c079bd5b91fa99ec1242af754a029eaebdee0a3573c`。`otool -L` 列出系统的 libncurses、IOSurface、CoreFoundation、libobjc、Foundation、libiconv 和 libSystem。`otool -l` 记录 SDK 26.5 和 minos 11.0。实机覆盖范围以本节的测试环境为准。

在临时 Git 仓库内创建一个提交，再修改已追踪文件。通过真实 PTY 运行 `tig` 并按 Enter 展开差分、`tig show HEAD`、`git log --oneline | tig` 和 `tig status`。四项均显示预期内容，按 `q` 退出后还原备用屏幕，进程退出 0。普通 status 验证系统的 `/usr/bin/sandbox-exec` 可用。release 单测 `status_read_blocks_writes_from_git_filters` 验证 Git clean filter 试图写入时被拒绝，索引字节保持一致。另在临时 PATH 中插入 Git 包装器，仅令沙箱内的 status 子进程返回 42。Tig 转述诊断、恢复屏幕和光标并退出 1。系统二进制缺失与交互刷新错误按 [R05 语义](r05-status.md) 记录，本次实测覆盖子进程失败。

在解除安装前，可从独立终端复跑烟测。每条 Tig 命令按 `q` 退出，历史视图先按 Enter。若仍在分栏中，再按一次 `q`。

```sh
(
  export HOME="$tig_probe/smoke-home" GIT_CONFIG_NOSYSTEM=1
  mkdir -p "$HOME"
  git init -q "$tig_probe/smoke-repo"
  cd "$tig_probe/smoke-repo" || exit
  printf 'before\n' > tracked
  git add tracked
  git -c user.name=Smoke -c user.email=smoke@example.invalid commit -qm release-smoke-commit
  printf 'changed\n' >> tracked
  tig_bin="$tig_probe/install/bin/tig"
  "$tig_bin"
  "$tig_bin" show HEAD
  git log --oneline | "$tig_bin"
  "$tig_bin" status
)
```

卸载时指定安装时用的根目录和二进制。当前候选的隔离安装清单有 `tig` 和 `tig-pick`，卸载后两个文件消失且安装清单为空。

```sh
"$tig_cargo" uninstall --root "$tig_probe/install" --bin tig --bin tig-pick tig
test ! -e "$tig_probe/install/bin/tig"
test ! -e "$tig_probe/install/bin/tig-pick"
```

## 本机 K02 配对结果

使用本次 Cargo 安装的 `tig` 与单独构建的 Rust `test-graph` 复跑。C 和 Rust 各收到 158 个原脚本的退出记录。冻结 C 通过 156 项、原框架跳过 2 项，591 条断言通过，make 退出 0。Rust 通过 72 项、失败 83 项、原框架跳过 3 项，308 条断言通过、274 条失败，make 退出 2。74/158 项匹配 C，K02 退出 1。比如 `test/tigrc/parse-test` 和 `test/tree/default-test` 有原断言失败，`test/main/search-preload-test` 的跳过决定与 C 不同。此基线尚未通过配对发布门。

本机运行目录为 `/tmp/tig-release-entry.Hmrhtw/paired`。保留了 `upstream.tar`、`inventory.txt`、`c.log`、`candidate.log`、两侧夹具和 `results.tsv`。逐脚本 TSV 的 SHA-256 为 `4388a344ef61712db569fb8e65c9ba1bf8f32cb97dce4c58d6c8554300a21989`。这些结果来自本机等价命令。GitHub Actions 尚未运行。

## 发布树边界

- 根 Makefile、Autoconf、旧安装/发布脚本、AppVeyor、Snap、RPM 和 Cygport 入口由固定历史提供。原 `test/` 树也从归档提供。镜像浅克隆时，CI 按完整 SHA 获取并检查 `FETCH_HEAD`，再由 K02 归档相同提交。
- Rust 配置校验和帮助共用[内置数据](../src/config/builtin.rs)，默认选项和按键继续由 [`tigrc`](../tigrc) 提供。内置数据沿用 Jonas Fonseca 的版权与 GPL-2.0-or-later。原 C 声明从冻结归档查阅，当前 Cargo 包直接携带 Rust 数据和 `tigrc`。
- 保留 [手册](../doc/manual.adoc)、[命令参考](../doc/tig.1.adoc)、[配置参考](../doc/tigrc.5.adoc) 和[内置默认配置](../tigrc)。Cargo 安装二进制，手册源和站点索引留在源码包。需格式化的上游手册可在冻结归档内使用原 `make doc-man`（AsciiDoc 与 xmlto）。后续自动安装当前手册时应接入独立的文档构建与安装步骤。
- 保留 [Bash 补全](../contrib/tig-completion.bash)、[Zsh 补全](../contrib/tig-completion.zsh) 和 [contrib 配置示例](../contrib/)。补全接入对应 shell，配置通过 `TIGRC_USER` 或 `source` 加载。Cargo 可同时安装 `tig` 和 `tig-pick`，选择器的 [配对证据](tig-pick.md) 覆盖 stdout、取消与终端恢复。仓库里的 [兼容入口](../contrib/tig-pick) 继续从 PATH 调用 Tig。可选的 `diff-highlight` 来自 Git 附带的脚本或用户指定程序；它由 Rust 预览入口调用。
- 最终集成功能、完整 K02、正式性能及目标系统的发布门仍按迁移计划验收。Apple SDK 的 `LC_BUILD_VERSION.minos` 只记录链接器部署标记。


## 剪裁后的干净克隆验证

在 Apple M1 Pro、macOS 26.6（25G5057c）以 `git clone --no-local --single-branch --no-tags` 克隆剪裁提交 `7c89c1610a8d066bee28bb6f8fc1be230e87c05d`。使用 rustup 解析出的 Cargo/rustc 1.97.0、已有的 registry 缓存和全新的 `CARGO_TARGET_DIR`，运行 `cargo build --locked --offline --release` 与 `cargo install --locked --offline --path . --bin tig --root <独立目录>`。构建得到 arm64 的 `tig` 和 `test-graph`，安装只添加 `tig`。会话中验证了历史 Enter、`show HEAD`、管道 pager 和 status，四项退出 0 并恢复备用屏幕。按同一根目录卸载后，二进制消失，Cargo 安装记录为空。主构建有两条既有 dead-code 警告。

`cargo package --locked --offline --list` 和 `cargo package --locked --offline --no-verify` 生成 130 文件的本地 crate。独立解包后的 `Cargo.lock` 与克隆相同，并以 `cargo build --locked --offline --release --manifest-path <解包目录>/Cargo.toml` 编译通过。包包含许可证、手册、补全、`tig-pick`、配置和五份编译期数据。包元数据仍缺描述、文档、主页和仓库字段，Cargo 给出提示。

固定 SHA 是克隆的祖先，其 `test` 树为 `ad43550d792f22dc2ecd3d5725b01ebb2b024fae`。固定 tar 中的 158 个 `*-test` 路径与 `git ls-tree` 的清单逐项一致。另在深度为 1 的独立克隆照 CI 获取精确 SHA，核对 `FETCH_HEAD` 后生成了字节相同的 tar。C 钩子使用系统 clang、make、script、Git 和 Homebrew 的 ncurses、readline、pcre2。Rust 侧从归档用 `SYSTEM_TIG=1 -o test/tools/test-graph` 安排两个 Rust 二进制。

两侧各用 K02 的 `TEST_SHELL` 钩子运行原 `test/script/default-test` 和 `test/graph/00-simple-test`，分别通过 5 条和 1 条断言。负控令 `/usr/bin/true` 充当 `tig`，第一项出现 1 条原断言失败，原 make 和脚本仍退出 0。K02 单测确认不完整的断言结果无法匹配 C。此次只运行选定钩子与负控，完整 K02、正式性能和 GitHub Actions 仍待验收。

证据位于 `/tmp/tig-release-trim.gispme`，其中 `build.log`、`install.log`、`binary.txt`、`uninstall.log`、`package-list.txt`、`package-build.log`、`shallow-fetch.log`、`archive-inventory.txt`、三份 `*-hook.log` 及 PTY 日志可复核。

## Rust 内置数据验收

以 `461ef22762f716b42d1fd88f3e462acfb89d87f1` 为父提交。逐项核对父提交从 C 声明读出的结果与 Rust 静态表。106 条选项声明按原先首项优先得到 86 个名字，弃用选项、颜色和绑定映射分别核对 12、24、25 条。61 个可接受请求包括 `none`，帮助沿用 14 个视图、60 条带描述的请求和 18 条切换项的原有顺序。内置 `tigrc` 的字节与冻结上游相同，包含 48 条 `set`、108 条 `bind` 和 117 条 `color` 声明。

Apple Silicon 上用 Rust/Cargo 1.97.0 运行 `cargo build --locked --offline --release` 和 `cargo test --locked --offline --release`，28 项单测通过。分别用冻结 C、父提交和新产物，通过冻结 Makefile 的 `SYSTEM_TIG=1 -o test/tools/test-graph` 运行 22 个原脚本。冻结 C 通过 132 条断言，父提交和新产物均通过 98 条、失败 34 条，逐项标记一致。三个 help 脚本共通过 5 条，`builtin-save`、`builtin-error` 各通过 1 条。34 条既有失败均为画面差分，`width` 为 27/54、`truncation` 为 7/14。五份帮助屏幕和 `builtin-save` 导出的选项在父子版本间逐字节一致。C03 驱动另在父子版本各通过 11 个 PTY 会话。

`cargo package --locked --offline --no-verify` 生成 127 文件的 crate。解包目录含锁文件、许可证、内置 Rust 表和 `tigrc`，独立运行同一锁定离线 release 构建得到 arm64 产物。父提交的编译依赖清单含五份 C/头文件，候选及解包 crate 的清单均改为 Rust 内置表和 `tigrc`。已有锁定依赖 `onig_sys` 与 `zstd-sys` 在冷构建中仍编译依赖自带的原生库，Apple 工具链依然是构建前提。

原脚本目标和复核日志位于 `/tmp/tig-macos-builtins.SldV2j`，包括 `replay.sh`、`results.tsv`、`audit.log`、`exports.log`、三侧 `*-tig.d` 和 `package-build.log`。


## 本地发布演练

候选为 `fd23110af615f4e3fa8a84a2932f45198755d58e`。在 Apple M1 Pro、macOS 26.6（25G5057c）和 Apple Git 2.50.1 上，用 Cargo/rustc 1.97.0 和独立 target 复跑锁定离线安装与卸载。安装目录只有 `tig`、`tig-pick`。两个 Mach-O 均为 arm64，动态链接均为系统的 libncurses、IOSurface、CoreFoundation、libobjc、Foundation、libiconv 和 libSystem。SDK 26.5 的 minos 11.0 是链接标记，实机范围仍为上述环境。隔离仓库中，Tig status 经真实 PTY 正常退出，安装的 `tig-pick` 按 Enter 后 stdout 逐字节等于 40 位选中提交 ID 加 LF，stderr 为空。

`cargo package --locked --offline --no-verify` 从切换后的克隆生成 137 文件的 crate。对比解包与工作树中的两个许可证、锁文件、`tigrc`、手册源和 Rust 内置表，字节一致。当前树和解包的 crate 均无 `.c`、`.h` 文件，两个产物的 rustc 依赖清单也无 Tig 自有 C 依赖。Apple Command Line Tools 提供 SDK、链接和第三方原生库的工具链。Cargo 锁图的 `onig_sys` 经 syntect 和 nsh-base 引入，`zstd-sys` 经 zstd 和 nsh-updater 引入。两者的原生代码来自第三方 crate。

演练只对临时本地 bare 仓库操作。旧 `main` 取本机已有的真实 fork 提交 `4508bc0f8ea07ba7c6a38277774589f17bb90c87`。该旧对照仓库是浅克隆，种子 fetch 用 `--update-shallow` 保留其浅边界。发送仓库同时持有旧对象和候选及其历史。以下命令从该发送仓库执行，`bare` 是临时本地绝对路径，`old`、`candidate` 分别为上文完整 SHA。

```sh
rollback=refs/heads/rollback/pre-macos
git push --atomic --force-with-lease="refs/heads/main:$candidate" \
  --force-with-lease="${rollback}:" "$bare" "${old}:$rollback" "${candidate}:refs/heads/main"
git push --atomic --force-with-lease="refs/heads/main:$old" \
  --force-with-lease="${rollback}:" "$bare" "${old}:$rollback" "${candidate}:refs/heads/main"
git push --atomic --force-with-lease="refs/heads/main:$candidate" \
  --force-with-lease="${rollback}:$old" "$bare" "${old}:$rollback" "${old}:refs/heads/main"
```

第一条因 main lease 错误而拒绝整个操作，前后的 ref 清单字节一致，回滚 ref 仍未创建。第二条使 `main` 指向候选，同时创建指向旧 SHA 的回滚 ref。切换后独立克隆的 HEAD 等于候选。第三条使 `main` 回到旧 SHA，并保留回滚 ref，回滚后独立克隆的 HEAD 等于旧 SHA。切换克隆中确认 `d0e09597` 是祖先，固定归档与前次归档字节一致，含全部 158 个原脚本。回滚后仍可从该切换克隆重取同一归档。用归档和 K02 的 `TEST_SHELL` 复跑原 `test/script/default-test`，冻结 C 通过 5 条原断言。

本机证据位于 `/tmp/tig-release-rehearsal.FobqxL`，包括 `refs-*.txt`、`wrong-lease.log`、`switch.log`、`rollback.log`、`archive-scripts.txt`、`c-hook.log`、`binaries.txt`、`installed.txt`、`uninstall.log`、`package-list.txt` 和 `pick.stdout`。真实远端没有被调用。严格 K02、正式性能和远端 CI 继续按独立门验收。
