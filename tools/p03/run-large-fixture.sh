#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-or-later
set -euo pipefail

if [[ $# -lt 2 || $# -gt 3 ]]; then
    printf 'usage: bash run-large-fixture.sh GENERATOR NEW_REPO [COMMITS]\n' >&2
    exit 2
fi
generator=$1
repo=$2
count=${3-100000}
if [[ ! -x "$generator" || ! $count =~ ^[1-9][0-9]{0,9}$ ]] ||
    (( count < 4 || count > 4294967295 )); then
    printf 'expected an executable generator and a commit count in 4..4294967295\n' >&2
    exit 2
fi
if [[ $generator != */* ]]; then
    generator=./$generator
fi

fixture_git() {
    env -i PATH="$PATH" TMPDIR=/tmp LC_ALL=C GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null git "$@"
}

mkdir -- "$repo"
fixture_git -C "$repo" init --quiet --template= --initial-branch=main --object-format=sha1
"$generator" "${@:3}" | fixture_git -C "$repo" fast-import --quiet
fixture_git -C "$repo" reset --hard --quiet HEAD

commits=$(fixture_git -C "$repo" rev-list --count HEAD)
merges=$(fixture_git -C "$repo" rev-list --count --min-parents=2 --max-parents=2 HEAD)
diffstat=$(fixture_git -C "$repo" diff --no-ext-diff --no-textconv --numstat HEAD^1 HEAD -- long-diff.txt)
head=$(fixture_git -C "$repo" rev-parse HEAD)
blob=$(fixture_git -C "$repo" rev-parse HEAD:long-diff.txt)
printf 'schema=p03-large-fixture-v1\n'
fixture_git --version
printf 'commits=%s\nmerges=%s\nlong_diff_numstat=%s\n' "$commits" "$merges" "$diffstat"
printf 'HEAD=%s\nlong_diff_blob=%s\n' "$head" "$blob"

if [[ $commits != "$count" || $merges != "$(( (count - 4) / 1000 + 1 ))" ||
    $diffstat != "$(printf '4096\t0\tlong-diff.txt')" ]]; then
    printf 'fixture verification failed\n' >&2
    exit 1
fi
