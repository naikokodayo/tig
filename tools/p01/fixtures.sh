#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
set -eux

export GIT_AUTHOR_NAME='P01 Fixture' GIT_COMMITTER_NAME='P01 Fixture'
export GIT_AUTHOR_EMAIL=p01@example.invalid GIT_COMMITTER_EMAIL=p01@example.invalid
export GIT_AUTHOR_DATE=2020-01-02T03:04:05Z GIT_COMMITTER_DATE=2020-01-02T03:04:05Z

for repo in small merge large; do
    git init -q --template= --object-format=sha1 -b main "$repo"
done

printf 'p01-small-content\n' > small/haystack
git -C small add haystack
git -C small commit -qm p01-small
git -C small log --pretty=raw -1 > raw.in

git -C merge commit -q --allow-empty -m p01-base
git -C merge switch -qc side
printf 'side\n' > merge/side
git -C merge add side
git -C merge commit -qm p01-side
git -C merge switch -q main
printf 'main\n' > merge/main
git -C merge add main
git -C merge commit -qm p01-main
git -C merge merge -q --no-ff -m p01-merge side

# Fixed sequential seed; only the tip changes the long-diff file.
i=1
while [ "$i" -lt 256 ]; do
    git -C large commit -q --allow-empty -m "$(printf 'p01-history-%04d' "$i")"
    i=$((i + 1))
done
awk 'BEGIN {for (i=1; i<=4096; i++) printf "p01-line-%04d\n", i}' > large/long.txt
git -C large add long.txt
git -C large commit -qm p01-history-0256
