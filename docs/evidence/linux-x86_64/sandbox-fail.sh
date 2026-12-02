#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
set -eu
fixture=$(mktemp -d)
trap 'rm -rf "$fixture"' EXIT
cd "$fixture"
git init -q
git -c user.name=fixture -c user.email=fixture@example.invalid commit --allow-empty -qm base
printf 'original\n' > sentinel
git add sentinel
printf 'changed\n' > sentinel
git config filter.check.clean 'printf executed > unexpected-marker; cat'
printf 'sentinel filter=check\n' > .gitattributes
mkdir bin
cat >bin/git <<'GIT'
#!/bin/sh
printf '%s\n' "$*" >> /case/sandbox-fail-git.log
exec /usr/bin/git "$@"
GIT
chmod +x bin/git
export PATH="$fixture/bin:$PATH" TERM=xterm-256color TIGRC_SYSTEM= TIGRC_USER=
: > /case/sandbox-fail-git.log
snapshot() {
  tar --sort=name --format=gnu -cf - .git .gitattributes sentinel | sha256sum
}
before=$(snapshot)
result=0
script -qe -c '/build/debug/tig status' /dev/null > /case/sandbox-fail-tty.log 2>&1 || result=$?
after=$(snapshot)
printf 'tig exit: %s\nrepo before: %s\nrepo after: %s\n' "$result" "$before" "$after"
cat /case/sandbox-fail-git.log
test "$result" -eq 1
grep -F 'Function not implemented (os error 38)' /case/sandbox-fail-tty.log
if grep -E '^(status|diff(-files|-index)?|show-ref)( |$)' /case/sandbox-fail-git.log; then
  exit 1
fi
test "$before" = "$after"
test ! -e unexpected-marker
