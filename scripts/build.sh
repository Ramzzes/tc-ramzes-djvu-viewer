#!/bin/sh
# Builds both DLLs and packs dist/tc-ramzes-djvu-viewer-<version>.zip, which Total Commander
# installs by itself.
set -eu
cd "$(dirname "$0")/.."
. scripts/env.sh

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
stage=target/package
expected="ListCloseWindow
ListGetDetectString
ListGetPreviewBitmapW
ListLoad
ListLoadW
ListPrintW
ListSearchTextW
ListSendCommand
ListSetDefaultParams"

rm -rf "$stage"
mkdir -p "$stage" dist

build() { # architecture, file name for Total Commander
    cargo build --release --locked -p tc-ramzes-djvu-viewer --target "$1-pc-windows-gnu"
    dll=target/$1-pc-windows-gnu/release/tc_ramzes_djvu_viewer.dll
    # Total Commander looks the functions up by these exact names. 32-bit
    # compilers like to decorate them (_ListLoadW@12).
    exports=$("$1-w64-mingw32-objdump" -p "$dll" |
        sed -n '/^\[Ordinal\/Name Pointer\] Table/,/^$/p' | awk '/^[[:space:]]*\[/ && NR > 1 {print $NF}' | LC_ALL=C sort)
    if [ "$exports" != "$expected" ]; then
        printf 'unexpected exports in %s:\n%s\n' "$dll" "$exports" >&2
        exit 1
    fi
    # The catalog of plugins takes the version from here and refuses a DLL without it.
    if ! "$1-w64-mingw32-windres" -J coff -O rc "$dll" | grep -q "\"FileVersion\", \"$version\""; then
        echo "no version $version in $dll" >&2
        exit 1
    fi
    cp "$dll" "$stage/$2"
}
build i686 TCRamzesDjvuViewer.wlx
build x86_64 TCRamzesDjvuViewer.wlx64

sed "s/@VERSION@/$version/; s/\$/\r/" packaging/pluginst.inf >"$stage/pluginst.inf"
for text in LICENSE THIRD-PARTY-LICENSES.txt README.md; do
    sed 's/$/\r/' "$text" >"$stage/$(basename "$text" .txt | sed 's/^LICENSE$/LICENSE.txt/; s/^THIRD-PARTY-LICENSES$/THIRD-PARTY-LICENSES.txt/')"
done

archive=dist/tc-ramzes-djvu-viewer-$version.zip
rm -f "$archive"
(cd "$stage" && zip -q -X -9 "../../$archive" ./*)
echo "$archive"
