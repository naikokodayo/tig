#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

test "$(uname -s)" = Darwin
test "$(uname -m)" = x86_64
test "${RUNNER_ARCH}" = X64
if [[ $(/usr/sbin/sysctl -in sysctl.proc_translated) == 1 ]]; then
  echo 'Rosetta cannot pass native Intel K02' >&2
  exit 1
fi
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
test "$(git rev-parse --is-shallow-repository)" = false

export K02_HOMEBREW_PREFIX
K02_HOMEBREW_PREFIX=$(brew --prefix)
test -x "$K02_HOMEBREW_PREFIX/bin/brew"
xcrun --find lipo
xcrun --find clang
test -x /usr/bin/sandbox-exec
for formula in ncurses readline pcre2; do
  if [ ! -d "$K02_HOMEBREW_PREFIX/opt/$formula/lib" ]; then
    HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 \
      "$K02_HOMEBREW_PREFIX/bin/brew" install "$formula"
  fi
  test -d "$K02_HOMEBREW_PREFIX/opt/$formula/lib"
done

evidence=$RUNNER_TEMP/tig-native-evidence
mkdir -p "$evidence"
work=$(mktemp -d /tmp/tig-intel-k02.XXXXXX)
archive_evidence() {
  local release=$work/release
  local file
  for file in "$release"/*.log "$release"/*.version \
    "$release/production-sha" "$release/release-passed" "$release/strict-exit" \
    "$release/release.tsv" "$release/inputs.sha256" "$release/production.tar" \
    "$release"/pair/*.log "$release/pair/inventory.txt" "$release/pair/results.tsv" \
    "$release/pair/upstream.tar" "$release"/history/*.diff "$release"/history/*.bin \
    "$release"/status/*.diff "$release/status/git-argv.bin" \
    "$release"/search-*/*/*/{*.screen,*.diff,termios.txt}; do
    if [[ -f $file ]]; then
      local relative=${file#"$release"/}
      mkdir -p "$evidence/k02/$(dirname "$relative")"
      cp "$file" "$evidence/k02/$relative"
    fi
  done
}
trap archive_evidence EXIT

rustc=$(rustup which --toolchain 1.97.0-x86_64-apple-darwin rustc)
"$rustc" --edition 2021 tools/compat/k02-release.rs -o "$work/k02-release"
"$work/k02-release" "$GITHUB_SHA" "$work/release" 2>&1 | tee "$evidence/intel-k02.log"
printf '%s\n' "$GITHUB_SHA" | cmp - "$work/release/production-sha"
printf '%s\n' "$GITHUB_SHA" | cmp - "$work/release/release-passed"
for binary in pair/c/src/tig product/release/tig product/release/test-graph driver/release/tig-pty-baseline; do
  test "$(lipo -archs "$work/release/$binary")" = x86_64
done
