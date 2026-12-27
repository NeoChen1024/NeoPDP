#!/bin/sh
# `make its-boot-neoks10`.
# Usage: boot.sh NEOKS10 DISK DIR
#
# The software processor and the microcode-level model boot ITS from a copy of
# DISK (boot.script) with a record. A replay of the record on a fresh copy must
# give the same CTY output.
set -e
neoks10=$1
disk=$2
dir=$3
src=$(cd "$(dirname "$0")" && pwd)
fail() { echo "its-boot-neoks10: $*" >&2; exit 1; }

rm -rf "$dir"
mkdir -p "$dir"
cd "$dir"
cp "$src/its.toml" "$src/boot.script" .
for cpu in soft uop; do
    cp "$disk" rp0.dsk
    "$neoks10" run its.toml --cpu $cpu --no-control --script boot.script --record $cpu.rec \
        < /dev/null > $cpu.out || fail "$cpu: the run failed"
    grep -q "FREE BLOCKS" $cpu.out || fail "$cpu: the run did not list SYS;"
    cp "$disk" rp0.dsk
    "$neoks10" run --no-control --replay $cpu.rec < /dev/null > $cpu-replay.out ||
        fail "$cpu: the replay failed"
    cmp $cpu.out $cpu-replay.out || fail "$cpu: the replay gave a different output"
done
rm -f rp0.dsk
echo "its-boot-neoks10: ITS booted on soft and uop, listed SYS;, and each replay gave the same output"
