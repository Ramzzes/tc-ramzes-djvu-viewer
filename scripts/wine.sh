#!/bin/sh
# Runs a Windows program under Wine. Uses the installed Wine if there is one,
# otherwise the copy unpacked into .toolchain/wine (no root needed: bwrap lays
# it over /usr for this process only).
root=$(cd "$(dirname "$0")/.." && pwd)
export WINEPREFIX="${WINEPREFIX:-$root/.toolchain/prefix}"
export WINEDEBUG="${WINEDEBUG:--all}"
export WINEDLLOVERRIDES="${WINEDLLOVERRIDES:-mscoree,mshtml=}"
if command -v wine >/dev/null 2>&1; then
    exec wine "$@"
fi
exec bwrap --dev-bind / / --overlay-src /usr --overlay-src "$root/.toolchain/wine/usr" \
    --ro-overlay /usr /usr/lib/wine/wine64 "$@"
