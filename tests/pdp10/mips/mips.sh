#!/bin/sh
# `make mips`: the speed of a processor.
# Usage: mips.sh NEOKS10 DISK DIR CPU
#
# neoks10 runs the fixed workload (mips.script) three times, each time on a fresh
# copy of DISK, and prints the statistics of each run (`run --stats`). The number
# of instructions is the same in each run. CPU is soft or uop.
set -e
neoks10=$1
disk=$2
dir=$3
cpu=$4
src=$(cd "$(dirname "$0")" && pwd)
fail() { echo "mips: $*" >&2; exit 1; }

rm -rf "$dir"
mkdir -p "$dir"
cd "$dir"
cp "$src/its.toml" "$src/mips.script" .
for k in 1 2 3; do
    cp "$disk" rp0.dsk
    "$neoks10" run its.toml --cpu "$cpu" --no-control --script mips.script --stats \
        < /dev/null > run$k.out 2> run$k.err || fail "run $k failed, see $dir/run$k.err"
    grep -q ":KILL" run$k.out || fail "run $k did not come to the end of the workload"
    grep "^neoks10:" run$k.err || fail "run $k has no statistics"
done
rm -f rp0.dsk
