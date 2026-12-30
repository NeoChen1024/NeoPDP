#!/bin/sh
# `make gcc-pdp11`: binutils and GCC for the PDP-11, with gcc.patch.
# Usage: gcc.sh DIRECTORY JOBS BINUTILS.tar.xz GCC.tar.xz
# GCC gets its libraries (GMP, MPFR, MPC and ISL) with its own script, which checks them.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
prefix=$(cd "$1" && pwd) jobs=$2 binutils=$3 gcc=$4
work=$prefix/work
rm -rf "$work"
mkdir -p "$work/binutils" "$work/gcc" "$work/b" "$work/g"
tar xf "$binutils" -C "$work/binutils" --strip-components=1
tar xf "$gcc" -C "$work/gcc" --strip-components=1
patch -s -p1 -d "$work/gcc" <"$here/gcc.patch"

# build NAME DIRECTORY COMMAND...: with the output in DIRECTORY.log
build() {
    name=$1 log=$work/$2.log
    shift 2
    if ! "$@" >>"$log" 2>&1; then
        tail -n 20 "$log" >&2
        echo "gcc.sh: $name failed, see $log" >&2
        exit 1
    fi
}
cd "$work/gcc" && build "the libraries of GCC" g ./contrib/download_prerequisites
cd "$work/b"
build "the configuration of binutils" b ../binutils/configure --target=pdp11-aout --prefix="$prefix" --disable-nls \
    --disable-gdb --disable-werror MAKEINFO=true
build binutils b make -j "$jobs" MAKEINFO=true
build binutils b make install MAKEINFO=true
PATH=$prefix/bin:$PATH
cd "$work/g"
build "the configuration of GCC" g ../gcc/configure --target=pdp11-aout --prefix="$prefix" --enable-languages=c \
    --disable-nls --disable-libssp --disable-libquadmath --disable-shared --disable-threads --without-headers \
    --with-gnu-as --with-gnu-ld MAKEINFO=true
build GCC g make -j "$jobs" all-gcc all-target-libgcc MAKEINFO=true
build GCC g make install-gcc install-target-libgcc MAKEINFO=true
rm -rf "$work"
