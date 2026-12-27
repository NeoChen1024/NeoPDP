#!/bin/sh
# The second part of `make its-boot-pl`.
# Usage: pl.sh NEOKS10 MODEL DISK DIR
#
# neoks10 runs the start of the ITS boot (pl.script) on the Verilator model of the
# pipelined core with a record. The replay on the software processor must give
# the same CTY output and the same state.
set -e
neoks10=$1
model=$2
disk=$3
dir=$4
src=$(cd "$(dirname "$0")" && pwd)
fail() { echo "its-boot-pl: $*" >&2; exit 1; }

rm -rf "$dir"
mkdir -p "$dir"
cd "$dir"
cp "$src/its.toml" "$src/pl.script" .
cp "$disk" rp0.dsk
"$neoks10" run its.toml --cpu pl --pl-model "$model" --no-control --stats \
    --script pl.script --record pl.rec < /dev/null > pl.out 2> pl.err ||
    fail "the run failed, see $dir/pl.err"
cp "$disk" rp0.dsk
"$neoks10" run --no-control --replay pl.rec --cpu soft --stats < /dev/null > soft.out 2> soft.err ||
    fail "the replay failed, see $dir/soft.err"
cmp pl.out soft.out || fail "the replay gave a different output"
for name in pl soft; do
    grep '^neoks10: state' $name.err > $name.state || fail "$name.err has no state"
done
cmp pl.state soft.state || fail "the replay gave a different state"
rm -f rp0.dsk
echo "its-boot-pl: the replay on soft gave the same output and the same state"
