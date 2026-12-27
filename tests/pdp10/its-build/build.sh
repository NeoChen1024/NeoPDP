#!/bin/sh
# `make its-build`: the ITS build on neoks10.
# Usage: build.sh NEOKS10 DISK ITS_TREE DIR
#
# build/pdp10-ks/build.tcl of the ITS tree runs with its/build/neoks10/build.tcl
# for the emulator. DIR gets a copy of build/ of the ITS tree and the input tapes of
# the ITS build, which are next to DISK. The results are rp0.dsk and output.tape in
# DIR/out/neoks10, and DIR/build.log.
#
# Options, as variables of the command line of make or of the environment:
#   ITS_BUILD_CPU        soft or uop
#   ITS_BUILD_PACE       the --pace of neoks10
#   ITS_BUILD_MIPS       the --mips of soft
#   ITS_BUILD_UCYCLE_NS  the --ucycle-ns of uop
#   ITS_BUILD_WAIT       the wait before each text: instructions of quiet output, or
#                        host for 0.1 s of host time
#   ITS_BUILD_TYPIST     no types with the delays of build/build.tcl, and not with the
#                        rules of neoks10
set -e
neoks10=$1
tapes=$(dirname "$2")
its=$(cd "$3" && pwd)
dir=$4
root=$(cd "$(dirname "$0")/../../.." && pwd)
fail() { echo "its-build: $*" >&2; exit 1; }

rm -rf "$dir"
mkdir -p "$dir/out/neoks10"
cd "$dir"
cp -r "$its/build" build
cp -r "$root/its/build/neoks10" build/
for t in minsys minsrc salv dskdmp sources; do
    cp "$tapes/$t.tape" out/neoks10/
done
EMULATOR=neoks10 NEOKS10=$neoks10 \
    NEOKS10_CPU=${ITS_BUILD_CPU:-soft} NEOKS10_PACE=${ITS_BUILD_PACE:-fast} \
    NEOKS10_TYPIST=${ITS_BUILD_TYPIST:-yes} NEOKS10_WAIT=${ITS_BUILD_WAIT:-3400000} \
    NEOKS10_MIPS=${ITS_BUILD_MIPS:-30} NEOKS10_UCYCLE_NS=${ITS_BUILD_UCYCLE_NS:-40} \
    expect -f build/neoks10/build.tcl > build.log 2>&1 ||
    { tail -n 30 build.log; fail "failed, see $dir/build.log"; }
grep -q "MAIN BUILD SCRIPT DONE" build.log || fail "the build did not come to its end, see $dir/build.log"
echo "its-build: done, $dir/out/neoks10/rp0.dsk"
