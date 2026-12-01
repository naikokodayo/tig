#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
set -eu
umask 022

if [ "$#" -lt 1 ] || [ "$#" -gt 3 ]; then
    echo "usage: $0 NEW-RUN-DIR [WARM-REPETITIONS] [PROTOTYPE-BINARY]" >&2
    exit 2
fi
[ "$(uname -s)" = Darwin ] || { echo 'P01 requires macOS' >&2; exit 2; }
rounds=${2:-30}
case "$rounds" in ''|*[!0-9]*) exit 2 ;; esac
prototype=
if [ "$#" = 3 ]; then
    prototype=$(cd "$(dirname "$3")" && pwd -P)/$(basename "$3")
    [ -x "$prototype" ] || exit 2
fi
source=$(cd "$(dirname "$0")/../.." && pwd -P)
mkdir "$1"
run=$(cd "$1" && pwd -P)
mkdir "$run/home"
# Use the caller's tool search path while excluding Git, Tig, linker and locale overrides.
exec /usr/bin/env -i PATH="$PATH" HOME="$run/home"     LC_ALL=en_US.UTF-8 TZ=UTC TERM=xterm-256color     GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_SYSTEM=/dev/null     TIGRC_SYSTEM= TIGRC_USER="$run/tigrc"     /bin/sh "$source/tools/p01/measure.sh" "$source" "$run" "$rounds" "$prototype"
