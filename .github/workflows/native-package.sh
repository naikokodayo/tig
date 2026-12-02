#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

target=$TIG_TARGET
toolchain=1.97.0-$target
arch=${target%%-*}
expected=X64
[[ $arch != aarch64 ]] || expected=ARM64
test "$RUNNER_ARCH" = "$expected"

suffix=
case "$target" in
  *-apple-darwin)
    machine=$arch
    [[ $machine != aarch64 ]] || machine=arm64
    test "$(uname -s)" = Darwin
    test "$(uname -m)" = "$machine"
    if [[ $(sysctl -in sysctl.proc_translated) == 1 ]]; then
      echo 'Rosetta cannot pass native acceptance' >&2
      exit 1
    fi
    ;;
  *-unknown-linux-gnu)
    test "$(uname -s)" = Linux
    test "$(uname -m)" = "$arch"
    ;;
  *-pc-windows-msvc)
    os_arch=$(pwsh -NoProfile -NonInteractive -Command '[System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()' | tr -d '\r')
    case "$arch:$os_arch" in
      aarch64:Arm64|x86_64:X64) ;;
      *) echo 'Windows OS architecture does not match target' >&2; exit 1 ;;
    esac
    suffix=.exe
    RUNNER_TEMP=$(cygpath -m "$RUNNER_TEMP")
    CARGO_TARGET_DIR=$(cygpath -m "$CARGO_TARGET_DIR")
    ;;
  *) echo "Unknown target: $target" >&2; exit 1 ;;
esac

work=$(mktemp -d "$RUNNER_TEMP/tig-native.XXXXXX")
trap 'rm -rf "$work"' EXIT
evidence=$RUNNER_TEMP/tig-native-evidence
dist=$RUNNER_TEMP/tig-native-dist
mkdir "$evidence" "$work/unpacked" "$work/fixture" "$work/home"

rustup toolchain install "$toolchain" --profile minimal
export RUSTC RUSTDOC
RUSTC=$(rustup which --toolchain "$toolchain" rustc)
RUSTDOC=$(rustup which --toolchain "$toolchain" rustdoc)
cargo=$(rustup which --toolchain "$toolchain" cargo)
{
  uname -a
  printf 'runner=%s\ntarget=%s\ncommit=%s\n' "$RUNNER_ARCH" "$target" "$(git rev-parse HEAD)"
  "$RUSTC" -vV | tr -d '\r'
} > "$evidence/native.txt"
grep -Fx "host: $target" "$evidence/native.txt"
"$cargo" fetch --locked --target "$target"
"$cargo" test --locked --offline --release --target "$target"
"$cargo" install --locked --offline --path . --target "$target" \
  --bin tig --bin tig-pick --root "$work/install"

check_binary() {
  local binary=$1 header offset machine_id
  test -x "$binary"
  case "$target" in
    *-apple-darwin) test "$(lipo -archs "$binary")" = "$machine" ;;
    *-unknown-linux-gnu)
      header=$(od -An -tx1 -N6 "$binary" | tr -d ' \n')
      test "$header" = 7f454c460201
      machine_id=3e00
      [[ $arch != aarch64 ]] || machine_id=b700
      test "$(od -An -tx1 -j18 -N2 "$binary" | tr -d ' \n')" = "$machine_id"
      ;;
    *-pc-windows-msvc)
      test "$(od -An -tx1 -N2 "$binary" | tr -d ' \n')" = 4d5a
      offset=$(od -An -tu4 -j60 -N4 "$binary" | tr -d ' \n')
      machine_id=6486
      [[ $arch != aarch64 ]] || machine_id=64aa
      test "$(od -An -tx1 -j"$offset" -N6 "$binary" | tr -d ' \n')" = "50450000$machine_id"
      ;;
  esac
}

version=$("$work/install/bin/tig$suffix" --version | tr -d '\r')
[[ $version =~ ^tig\ version\ ([[:alnum:].+-]+)$ ]]
name=tig-${BASH_REMATCH[1]}-$target
mkdir -p "$work/package/bin"
for product in tig tig-pick; do
  check_binary "$work/install/bin/$product$suffix"
  cp -p "$work/install/bin/$product$suffix" "$work/package/bin/"
done
cp -R COPYING COPYING.GPL-3.0 tigrc doc "$work/package/"
if [[ -n $suffix ]]; then
  native_tar="$(cygpath -m "$WINDIR")/System32/tar.exe"
  name=$name.zip
  "$native_tar" -a -cf "$work/$name" -C "$work/package" bin COPYING COPYING.GPL-3.0 tigrc doc
  "$native_tar" -xf "$work/$name" -C "$work/unpacked"
else
  name=$name.tar.gz
  tar -czf "$work/$name" -C "$work/package" .
  tar -xzf "$work/$name" -C "$work/unpacked"
fi
for product in tig tig-pick; do check_binary "$work/unpacked/bin/$product$suffix"; done
test "$("$work/unpacked/bin/tig$suffix" --version | tr -d '\r')" = "$version"

(
  while IFS= read -r key; do
    case "$key" in GIT_*|TIG_*) unset "$key" ;; esac
  done < <(compgen -e)
  export HOME="$work/home" USERPROFILE="$work/home" XDG_CONFIG_HOME="$work/home"
  export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$work/home/.gitconfig" TERM=xterm-256color
  repo=$work/fixture
  git -C "$repo" init -q --object-format=sha1
  printf 'fixture\n' > "$repo/tracked"
  git -C "$repo" add tracked
  git -C "$repo" -c user.name=Smoke -c user.email=smoke@example.invalid commit -qm p01-small
  touch "$repo/untracked.txt"
  tig=$work/unpacked/bin/tig$suffix
  pick=$work/unpacked/bin/tig-pick$suffix
  case "$target" in
    *-apple-darwin|*-unknown-linux-gnu)
      manifest=tools/p01/Cargo.toml
      "$cargo" fetch --locked --target "$target" --manifest-path "$manifest"
      CARGO_TARGET_DIR="$CARGO_TARGET_DIR/p01" "$cargo" build --locked --offline --release --target "$target" \
        --manifest-path "$manifest" --bin tig-pty-baseline
      driver=$CARGO_TARGET_DIR/p01/$target/release/tig-pty-baseline
      export TIG_PTY_TIMEOUT_MS=10000
      "$driver" "$tig" "$repo" "$evidence/history" small
      "$driver" "$tig" "$repo" "$evidence/status" native-status
      "$driver" --native-pick "$pick" "$repo" "$evidence/pick"
      ;;
    *-pc-windows-msvc)
      manifest=tools/native-conpty/Cargo.toml
      test -f "$manifest" || { echo "Native terminal acceptance requires $manifest" >&2; exit 1; }
      "$cargo" fetch --locked --target "$target" --manifest-path "$manifest"
      CARGO_TARGET_DIR="$CARGO_TARGET_DIR/conpty" "$cargo" run --locked --offline --release \
        --target "$target" --manifest-path "$manifest" -- \
        "$tig" "$pick" "$repo" "$evidence"
      for product in tig tig-pick; do grep -aqF p01-small "$evidence/$product.pty"; done
      git -C "$repo" rev-parse HEAD | tr -d '\r' > "$work/oid"
      tr -d '\r' < "$evidence/tig-pick.stdout" | cmp "$work/oid" -
      ;;
  esac
)
"$cargo" uninstall --root "$work/install" --bin tig --bin tig-pick tig
for product in tig tig-pick; do test ! -e "$work/install/bin/$product$suffix"; done
mkdir "$dist"
if [[ $target == *-apple-darwin ]]; then
  (cd "$work" && shasum -a 256 "$name") > "$dist/$name.sha256"
else
  (cd "$work" && sha256sum "$name") > "$dist/$name.sha256"
fi
mv "$work/$name" "$dist/"
