#!/bin/sh
# Builds the plugin with the self test and runs the test host for both
# architectures under Wine. With --build-only it stops after the build.
set -eu
cd "$(dirname "$0")/.."
. scripts/env.sh
# The test host reads numbers, but unit tests and pictures should be the same
# everywhere.
export LC_ALL=${LC_ALL:-C.UTF-8}
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER="$PWD/scripts/wine.sh"
export CARGO_TARGET_I686_PC_WINDOWS_GNU_RUNNER="$PWD/scripts/wine.sh"

for arch in i686 x86_64; do
    echo "== $arch"
    out=target/selftest/$arch-pc-windows-gnu/release
    cargo build --release --locked --workspace --features tc-ramzes-djvu-viewer/selftest \
        --target "$arch-pc-windows-gnu" --target-dir target/selftest
    [ "${1:-}" != --build-only ] || continue
    cargo test --release --locked -p tc-ramzes-djvu-viewer --lib \
        --target "$arch-pc-windows-gnu" --target-dir target/selftest
    # The controls of Windows that Total Commander uses, not the oldest ones.
    cp host/wlx-host.exe.manifest "$out/"
    mkdir -p "target/selftest/pictures-$arch"
    timeout 600 scripts/wine.sh "$out/wlx-host.exe" "$out/tc_ramzes_djvu_viewer.dll" tests/data \
        "target/selftest/pictures-$arch"
done
