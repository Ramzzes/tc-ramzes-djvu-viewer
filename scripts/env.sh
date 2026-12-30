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
# Keep local paths, and the user name in them, out of the DLLs.
export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo --remap-path-prefix=$PWD=. ${RUSTFLAGS:-}"
