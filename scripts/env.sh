# Sourced by the other scripts from the repository root.
export PATH="$HOME/.cargo/bin:$PATH"
# mingw-w64 unpacked by hand, for a machine without root access.
if [ -d .toolchain/mingw ]; then
    PATH="$PWD/.toolchain/mingw/usr/bin:$PATH"
fi
# Debian and Ubuntu have two variants of the compiler. Under the plain name there is
# usually the one with Windows threads, but only the one with POSIX threads is tested.
if command -v x86_64-w64-mingw32-gcc-posix >/dev/null 2>&1; then
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc-posix
fi
if command -v i686-w64-mingw32-gcc-posix >/dev/null 2>&1; then
    export CARGO_TARGET_I686_PC_WINDOWS_GNU_LINKER=i686-w64-mingw32-gcc-posix
fi
# This linker, the one of Ubuntu 24.04, damages the thread variables of a DLL that Windows
# loads to another address than the preferred one, which it does nearly always.
case $(x86_64-w64-mingw32-ld --version) in
*" 2.41.90."*)
    echo "binutils 2.41.90 builds a plugin that crashes, use another version" >&2
    exit 1
    ;;
esac
# Keep local paths, and the user name in them, out of the DLLs.
export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo --remap-path-prefix=$PWD=. ${RUSTFLAGS:-}"
