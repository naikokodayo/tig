# Tig 的 NSH 终端依赖

本目录来自 crates.io 的 `nsh-platform-tui 0.7.2`。发布源码的上游提交为 `0c29b5e3351128f489fe53bfb167160801707191`，记录在 `.cargo_vcs_info.json`。Tig 将内置控件注册表设为可选，Cargo 在恢复测试目录后自动发现同名 `tui` 测试入口。 [固定上游源码](https://github.com/longbridge/nsh/tree/0c29b5e3351128f489fe53bfb167160801707191/crates/nsh-platform-tui) · [Apache-2.0 许可](../../doc/NSH-LICENSE-APACHE)

`upstream-tests.tar.xz` 含原发布包的 `tests/` 和独立 `Cargo.lock`，另含同一提交中的 `examples/counter/App.tsx`。上游 JavaScript 计数器测试在编译时读取该示例。SHA-256 为 `a2cf573c88db9039d7446ed9b175cc80d58690edf5f35c8b712ba844497531be`。Tig 按根锁文件构建依赖。在仓库根目录运行以下命令，可离线恢复测试源码，并在隔离目录运行上游 TUI 测试。Cargo 依赖预取后可离线测试。

```sh
work=$(mktemp -d)
mkdir "$work/vendor" "$work/doc"
cp -R vendor/nsh-platform-tui "$work/vendor/"
cp doc/NSH-LICENSE-APACHE "$work/doc/"
tar -xf vendor/nsh-platform-tui/upstream-tests.tar.xz -C "$work"
manifest="$work/vendor/nsh-platform-tui/Cargo.toml"
export RUSTC="$(rustup which --toolchain 1.97.0 rustc)"
cargo_197=$(rustup which --toolchain 1.97.0 cargo)
"$cargo_197" fetch --locked --manifest-path "$manifest"
"$cargo_197" test --locked --offline --release --manifest-path "$manifest" --test tui
```
