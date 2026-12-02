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
if [[ -n $suffix ]]; then
  RUSTC=$(cygpath -m "${RUSTC%$'\r'}")
  RUSTDOC=$(cygpath -m "${RUSTDOC%$'\r'}")
  cargo=$(cygpath -m "${cargo%$'\r'}")
  # The unpacked test changes USERPROFILE but uses the same prefetched Cargo registry.
  CARGO_HOME=$(cygpath -m "${CARGO_HOME:-${USERPROFILE:?}/.cargo}")
  export CARGO_HOME
fi
{
  uname -a
  printf 'runner=%s\ntarget=%s\ncommit=%s\n' "$RUNNER_ARCH" "$target" "$(git rev-parse HEAD)"
  "$RUSTC" -vV | tr -d '\r'
} > "$evidence/native.txt"
grep -Fx "host: $target" "$evidence/native.txt"

check_binary() {
  local binary=$1 header offset machine_id
  test -x "$binary" || return 1
  case "$target" in
    *-apple-darwin) test "$(lipo -archs "$binary")" = "$machine" ;;
    *-unknown-linux-gnu)
      header=$(od -An -tx1 -N6 "$binary" | tr -d ' \n')
      test "$header" = 7f454c460201 || return 1
      machine_id=3e00
      [[ $arch != aarch64 ]] || machine_id=b700
      test "$(od -An -tx1 -j18 -N2 "$binary" | tr -d ' \n')" = "$machine_id"
      ;;
    *-pc-windows-msvc)
      test "$(od -An -tx1 -N2 "$binary" | tr -d ' \n')" = 4d5a || return 1
      offset=$(od -An -tu4 -j60 -N4 "$binary" | tr -d ' \n') || return 1
      [[ $offset =~ ^[0-9]+$ ]] || return 1
      machine_id=6486
      [[ $arch != aarch64 ]] || machine_id=64aa
      test "$(od -An -tx1 -j"$offset" -N6 "$binary" | tr -d ' \n')" = "50450000$machine_id"
      ;;
  esac
}

find_native_git() {
  local candidates candidate converted version
  candidates=$(pwsh -NoProfile -NonInteractive -Command \
    '(Get-Command git.exe -All -CommandType Application -ErrorAction Stop).Source' | tr -d '\r') || return 1
  while IFS= read -r candidate; do
    [[ -n $candidate ]] || continue
    if ! converted=$(cygpath -m "$candidate") || [[ ! $converted =~ ^[A-Za-z]:/ ]]; then
      printf 'Skipping Git candidate %s: expected an absolute drive path\n' "$candidate" >&2
    elif ! check_binary "$converted"; then
      printf 'Skipping Git candidate %s: not an executable %s PE\n' "$converted" "$arch" >&2
    elif ! version=$("$converted" --version) || [[ $version != 'git version '* ]]; then
      printf 'Skipping Git candidate %s: git --version failed\n' "$converted" >&2
    else
      printf '%s\n' "$version" >&2
      printf '%s\n' "$converted"
      return 0
    fi
  done <<< "$candidates"
  printf 'No runnable native %s Git executable found on PATH\n' "$arch" >&2
  return 1
}

"$cargo" fetch --locked --target "$target"
if [[ -z $suffix ]]; then
  manifest=tools/p01/Cargo.toml
  # K02 reuses this runner cache after the smoke fixture home is removed.
  "$cargo" fetch --locked --target "$target" --manifest-path "$manifest"
  CARGO_TARGET_DIR="$CARGO_TARGET_DIR/p01" "$cargo" build --locked --offline --release --target "$target" \
    --manifest-path "$manifest" --bin tig-pty-baseline
  driver=$CARGO_TARGET_DIR/p01/$target/release/tig-pty-baseline
fi
if [[ -n $suffix ]]; then
  native_git=$(find_native_git)
  printf 'git=%s\n' "$native_git" >> "$evidence/native.txt"
  "$native_git" --version >> "$evidence/native.txt"
  unset TIG_NATIVE_BINDIR
  TIG_NATIVE_GIT="$native_git" "$cargo" test --locked --offline --release --target "$target" \
    --bin tig --bin tig-pick --test windows_conpty -- --test-threads=1 \
    2>&1 | tee "$evidence/windows-build-tests.log"
else
  "$cargo" test --locked --offline --release --target "$target"
fi
"$cargo" install --locked --offline --path . --target "$target" \
  --bin tig --bin tig-pick --root "$work/install"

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
  case "$target" in
    *-apple-darwin|*-unknown-linux-gnu)
      repo=$work/fixture
      git -C "$repo" init -q --object-format=sha1
      printf 'fixture\n' > "$repo/tracked"
      git -C "$repo" add tracked
      git -C "$repo" -c user.name=Smoke -c user.email=smoke@example.invalid commit -qm p01-small
      tig=$work/unpacked/bin/tig
      pick=$work/unpacked/bin/tig-pick
      export TIG_PTY_TIMEOUT_MS=10000
      "$driver" "$tig" "$repo" "$evidence/history" small
      touch "$repo/untracked.txt"
      "$driver" "$tig" "$repo" "$evidence/status" native-status
      rm "$repo/untracked.txt"
      "$driver" --native-pick "$pick" "$repo" "$evidence/pick"
      ;;
    *-pc-windows-msvc)
      TIG_NATIVE_GIT="$native_git" TIG_NATIVE_BINDIR="$work/unpacked/bin" \
        "$cargo" test --locked --offline --release --target "$target" \
          --test windows_conpty -- --test-threads=1 2>&1 | tee "$evidence/windows-unpacked-tests.log"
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
