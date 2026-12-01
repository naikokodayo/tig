#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
set -eu
umask 022

if [ "$#" != 1 ] || [ "$(uname -sm)" != 'Darwin arm64' ]; then
    echo "usage on Apple Silicon macOS: $0 NEW-RUN-DIR" >&2
    exit 2
fi
source=$(cd "$(dirname "$0")/../.." && pwd -P)
mkdir "$1"
run=$(cd "$1" && pwd -P)
cd "$run"
mkdir home samples
target=aarch64-apple-darwin
toolchain=1.97.0
export RUSTC RUSTDOC
RUSTC=$(rustup which --toolchain "$toolchain" rustc)
RUSTDOC=$(rustup which --toolchain "$toolchain" rustdoc)
cargo() {
    rustup run "$toolchain" cargo "$@"
}
fixture_env() {
    /usr/bin/env -i PATH="$PATH" HOME="$run/home" LC_ALL=en_US.UTF-8 TZ=UTC TERM=xterm-256color \
        GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_SYSTEM=/dev/null \
        TIGRC_SYSTEM= TIGRC_USER="$run/tigrc" "$@"
}
printf 'set refresh-mode = manual\nset show-changes = no\nbind main Z move-last-line\nbind diff Z move-last-line\n' > tigrc

{
    date -u '+%Y-%m-%dT%H:%M:%SZ'
    uname -mrs
    sw_vers
    sysctl hw.model hw.memsize hw.ncpu machdep.cpu.brand_string
    xcrun --show-sdk-version
    fixture_env git --version
    fixture_env /usr/bin/env | LC_ALL=C sort
    "$RUSTC" -vV
    cargo -V
    git -C "$source" rev-parse HEAD
} > environment.txt
(
    cd "$source"
    shasum -a 256 tools/p01/Cargo.* tools/p01/fixtures.sh tools/p01/src/main.rs \
        tools/p02/Cargo.* tools/p02/check.sh tools/p02/src/*.rs
) > source.sha256

manifest="$source/tools/p02/Cargo.toml"
(
    set -x
    cargo build --locked --release --target "$target" --manifest-path "$manifest" --target-dir "$run/build"
) > build.log 2>&1
(
    set -x
    cargo tree --locked --target "$target" --manifest-path "$manifest" -e features
) > features.txt 2>features-command.log
cargo tree --locked --target "$target" --manifest-path "$manifest" --prefix none --format '{p}' \
    | sed 's/ (\*)$//' | LC_ALL=C sort -u > packages.txt
awk '/^nsh-/ { if ($2 != "v0.7.2") exit 1; count++ } END { if (count != 6) exit 1 }' packages.txt
if grep -Ei 'quickjs|rquickjs|nsh-platform-tui feature "(js|dev|websocket|net|updater|svg)"|nsh-engine feature "js"' features.txt; then
    echo "unexpected NSH release feature" >&2
    exit 1
fi
grep -q '^ratatui-core v0\.1\.2$' packages.txt
[ "$(grep -c '^ratatui-core ' packages.txt)" -eq 1 ]

(
    set -x
    cargo test --locked --manifest-path "$source/tools/p01/Cargo.toml" --target-dir "$run/driver"
    cargo build --locked --release --manifest-path "$source/tools/p01/Cargo.toml" --target-dir "$run/driver"
) > driver-build.log 2>&1
prototype="build/$target/release/tig-nsh-prototype"
driver=driver/release/tig-pty-baseline
shasum -a 256 "$prototype" "$driver" > binaries.sha256
{
    file "$prototype" "$driver"
    otool -L "$prototype" "$driver"
    xcrun vtool -show-build "$prototype"
} > binaries.txt

fixture_env /bin/sh "$source/tools/p01/fixtures.sh" > fixtures.log 2>&1
{
    for repo in small merge large; do
        printf '%s\t' "$repo"
        fixture_env git -C "$repo" rev-parse HEAD
        fixture_env git -C "$repo" rev-list --all --parents | shasum -a 256
        fixture_env git -C "$repo" archive HEAD | shasum -a 256
    done
    shasum -a 256 raw.in
} > fixtures.txt

printf 'scenario\tfirst_us\tresponse_us\ttotal_us\texit\tsignal\tkilled\ttermios_restored\ttty_bytes\tpassed\tcursor_visible\tdriver_exit\n' > checks.tsv
failed=0
for scenario in small merge history diff pipe raw rev resize focus pager-scroll signal suspend startup-error runtime-error no-tty; do
    case "$scenario" in
        history|diff|resize|focus|signal|suspend) repo=large ;;
        merge) repo=merge ;;
        *) repo=small ;;
    esac
    sample="samples/$scenario"
    status=0
    fixture_env /usr/bin/env TIG_PTY_TIMEOUT_MS=5000 "$run/$driver" "$run/$prototype" "$run/$repo" "$sample" "$scenario" \
        > "$sample.tsv" 2> "$sample.driver-stderr" || status=$?
    [ "$status" = 0 ] || failed=1
    row=$(cat "$sample.tsv")
    [ -n "$row" ] || row=$(printf '\t\t\t\t\t\t\t\tfalse\t')
    printf '%s\t%s\t%s\n' "$scenario" "$row" "$status" >> checks.tsv
done
find samples -type f -exec shasum -a 256 {} + | LC_ALL=C sort -k 2 > samples.sha256
cat checks.tsv
printf '\nPrototype binary: %s/%s\n' "$run" "$prototype"
exit "$failed"
