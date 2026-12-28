#!/bin/sh
# The core of the PDP-11 on samples of a workload, against kb11-core-soft:
#   core-samples.sh KB11-COSIM TESTBENCH SCRIPT DISK DIRECTORY PARTS
# PARTS processes work at the same time, each on a copy of DISK in DIRECTORY. The report has
# the instructions for each clock, and what the core left to the PS in 1000 instructions.
set -eu
cosim=$1 testbench=$2 script=$3 disk=$4 directory=$5 parts=$6
files='' pids='' part=0
while [ "$part" -lt "$parts" ]; do
    mkdir -p "$directory/$part"
    cat "$disk" >"$directory/$part/system.dsk"
    "$cosim" "$testbench" real "$script" "$directory/$part" "$part" "$parts" >"$directory/$part.txt" &
    pids="$pids $!" files="$files $directory/$part.txt" part=$((part + 1))
done
for pid in $pids; do
    wait "$pid"
done
# shellcheck disable=SC2086
awk '
    $1 == "why" { n = $2; sub(/^why [0-9]+ /, ""); why[$0] += n; next }
    { count[$1] += $2 }
    END {
        i = count["instructions"]
        printf "%d instructions, %.3f for each clock, %.2f stops in 1000\n", i, i / count["clocks"], 1000 * count["stops"] / i
        for (w in why) printf "%9.3f  %s\n", 1000 * why[w] / i, w | "sort -rn"
    }' $files
