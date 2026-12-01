#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
set -eu

source=$1 run=$2 rounds=$3 prototype=$4
cd "$run"
upstream=d0e095978f15f90f273cb3dc7c496d65d290afe6
legacy=4508bc0f8ea07ba7c6a38277774589f17bb90c87
log() {
    (
        pwd -P
        set -x
        "$@"
    )
}
printf 'set refresh-mode = manual\nset show-changes = no\nbind main Z move-last-line\nbind diff Z move-last-line\n' > tigrc
{
    date -u '+%Y-%m-%dT%H:%M:%SZ'
    uname -mrs
    sw_vers
    sysctl hw.model hw.memsize hw.ncpu machdep.cpu.brand_string
    xcrun --show-sdk-version
    command -v git cc cargo rustc
    git --version
    cc --version
    /usr/bin/make --version
    cargo --version
    rustc -vV
    /usr/bin/env | sort
    printf 'warm_repetitions=%s\n' "$rounds"
    printf 'driver_checkout=%s\n' "$(git -C "$source" rev-parse HEAD)"
    shasum -a 256 "$source"/tools/p01/*.sh "$source"/tools/p01/summary.awk \
        "$source"/tools/p01/Cargo.toml "$source"/tools/p01/src/main.rs
} > environment.txt 2>&1

(
    log git clone --no-checkout --no-hardlinks "$source" c
    cd c
    log git checkout --detach "$upstream"
    [ "$(git rev-parse HEAD)" = "$upstream" ]
    log /usr/bin/make V=1 CC=/usr/bin/clang
) > c-build.log 2>&1
(
    log git init -q rust
    cd rust
    log git fetch --depth=1 https://github.com/naikokodayo/tig.git "$legacy"
    log git checkout --detach FETCH_HEAD
    [ "$(git rev-parse HEAD)" = "$legacy" ]
    log cargo build --release --locked --bin tig
) > rust-build.log 2>&1
{
    log cargo test --locked --manifest-path "$source/tools/p01/Cargo.toml" --target-dir "$run/driver"
    log cargo build --release --locked --manifest-path "$source/tools/p01/Cargo.toml" --target-dir "$run/driver"
} > driver-build.log 2>&1

{
    file c/src/tig rust/target/release/tig driver/release/tig-pty-baseline
    otool -L c/src/tig rust/target/release/tig driver/release/tig-pty-baseline
    log git -C c rev-parse HEAD
    log git -C rust rev-parse HEAD
    shasum -a 256 c/src/tig rust/target/release/tig driver/release/tig-pty-baseline \
        rust/Cargo.lock "$source/tools/p01/Cargo.lock" tigrc
    if [ -n "$prototype" ]; then
        file "$prototype"
        otool -L "$prototype"
        shasum -a 256 "$prototype"
    fi
} > binaries.txt 2>&1

log /bin/sh "$source/tools/p01/fixtures.sh" > fixtures.log 2>&1
{
    for repo in small merge large; do
        printf '%s\t' "$repo"
        git -C "$repo" rev-parse HEAD
        git -C "$repo" rev-list --all --parents | shasum -a 256
        git -C "$repo" archive HEAD | shasum -a 256
    done
    shasum -a 256 raw.in
} > fixtures.txt

mkdir samples
printf 'round\tscenario\timplementation\tfirst_us\tresponse_us\ttotal_us\texit\tsignal\tkilled\ttermios_restored\ttty_bytes\tpassed\tcursor_visible\tdriver_exit\n' > samples.tsv
i=0
while [ "$i" -le "$rounds" ]; do
    for scenario in small merge history diff pipe raw rev resize; do
        case "$scenario" in
            history|diff|resize) repo=large ;;
            merge) repo=merge ;;
            *) repo=small ;;
        esac
        for implementation in c rust ${prototype:+prototype}; do
            case "$implementation" in
                c) binary="$run/c/src/tig" ;;
                rust) binary="$run/rust/target/release/tig" ;;
                prototype) binary="$prototype" ;;
            esac
            sample="samples/$i-$scenario-$implementation"
            status=0
            driver/release/tig-pty-baseline "$binary" "$run/$repo" "$sample" "$scenario" \
                > "$sample.tsv" 2> "$sample.driver-stderr" || status=$?
            row=$(cat "$sample.tsv")
            if [ "$status" -gt 1 ] || [ ! -s "$sample/tty.bin" ]; then
                printf '%s 的 PTY 记录缺失或驱动异常\n' "$sample" >&2
            fi
            [ -n "$row" ] || row=$(printf '\t\t\t\t\t\t\t\tfalse\t')
            printf '%s\t%s\t%s\t%s\t%s\n' "$i" "$scenario" "$implementation" "$row" "$status" >> samples.tsv
        done
    done
    i=$((i + 1))
done

LC_ALL=C awk -f "$source/tools/p01/summary.awk" samples.tsv > summary.tsv
find samples -type f -exec shasum -a 256 {} + | LC_ALL=C sort -k 2 > samples.sha256
