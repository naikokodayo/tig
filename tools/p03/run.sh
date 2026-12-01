#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
set -eu
umask 022
if [ "$#" -ne 4 ] || [ "$(uname -sm)" != 'Darwin arm64' ]; then
    echo "usage on arm64 macOS: $0 NEW-RUN-DIR C-BINARY LEGACY-BINARY NSH-BINARY" >&2
    exit 2
fi
root=$(cd "$(dirname "$0")/../.." && pwd -P)
if [ "${TIG_P03_ISOLATED:-}" != 1 ]; then
    mkdir "$1"
    run=$(cd "$1" && pwd -P)
    mkdir "$run/home"
    exec env -i PATH="$PATH" HOME="$run/home" TERM=xterm-256color LC_ALL=en_US.UTF-8 TZ=UTC \
        GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_SYSTEM=/dev/null \
        TIGRC_SYSTEM= TIGRC_USER="$run/tigrc" TIG_P03_ISOLATED=1 \
        TIG_PTY_TIMEOUT_MS=5000 TIG_P03_ROUNDS="${TIG_P03_ROUNDS:-30}" /bin/sh "$0" "$run" "$2" "$3" "$4"
fi
run=$1
cp "$2" "$run/c"
cp "$3" "$run/legacy"
cp "$4" "$run/nsh"
cd "$run"
printf 'set refresh-mode = manual\nset show-changes = no\nset focus-child = no\nbind main Z move-last-line\nbind diff Z move-last-line\n' > tigrc
{
    date -u
    uname -mrs
    sw_vers
    sysctl hw.model hw.memsize hw.ncpu machdep.cpu.brand_string
    pmset -g batt
    git --version
    rustc -vV
    env | sort
    git -C "$root" rev-parse HEAD
    shasum -a 256 "$root"/tools/p01/src/*.rs "$root"/tools/p01/Cargo.lock "$root"/tools/p03/* c legacy nsh tigrc
    file c legacy nsh
    otool -L c legacy nsh
} > environment.txt
set -x
cargo test --locked --manifest-path "$root/tools/p01/Cargo.toml" --target-dir "$run/build" > build.log 2>&1
cargo build --locked --release --manifest-path "$root/tools/p01/Cargo.toml" --target-dir "$run/build" >> build.log 2>&1
driver="$run/build/release/tig-pty-baseline"
rustc -D warnings -O "$root/tools/p03/large-fixture.rs" -o fixture
/bin/sh "$root/tools/p01/fixtures.sh" > fixture-p01.log 2>&1
./fixture --repo "$run/large100k" > fixtures.txt
git -C large100k fsck --full > fsck.log 2>&1
for repo in small merge large large100k; do
    git -C "$repo" rev-parse HEAD >> fixtures.txt
    git -C "$repo" rev-list --all --parents > parents
    shasum -a 256 parents >> fixtures.txt
    git -C "$repo" archive HEAD > tree.tar
    shasum -a 256 tree.tar >> fixtures.txt
    git -C "$repo" status --porcelain > status
    test ! -s status
done
shasum -a 256 raw.in "$driver" fixture >> fixtures.txt
set +x
mkdir samples
printf 'round\tscenario\timplementation\tfirst_us\tresponse_us\ttotal_us\texit\tsignal\tkilled\ttermios_restored\ttty_bytes\tpassed\tcursor_visible\tdriver_exit\n' > samples.tsv
case "$TIG_P03_ROUNDS" in ''|*[!0-9]*) exit 2 ;; esac
round=0
while [ "$round" -le "$TIG_P03_ROUNDS" ]; do
    for scenario in small merge history split diff large-history large-split large-diff pipe raw rev resize; do
        case "$scenario" in
            large-*) repo=large100k ;;
            history|split|diff|resize) repo=large ;;
            merge) repo=merge ;;
            *) repo=small ;;
        esac
        case $((round % 3)) in
            0) order='c legacy nsh' ;;
            1) order='legacy nsh c' ;;
            2) order='nsh c legacy' ;;
        esac
        for impl in $order; do
            sample="samples/$round-$scenario-$impl"
            status=0
            TIG_P03_RESOURCES=1 "$driver" "$run/$impl" "$run/$repo" "$sample" "$scenario" \
                > "$sample.tsv" 2> "$sample.driver-stderr" || status=$?
            row=$(cat "$sample.tsv")
            [ -n "$row" ] || row=$(printf '\t\t\t\t\t\t\t\tfalse\t')
            printf '%s\t%s\t%s\t%s\t%s\n' "$round" "$scenario" "$impl" "$row" "$status" >> samples.tsv
        done
    done
    round=$((round + 1))
done
