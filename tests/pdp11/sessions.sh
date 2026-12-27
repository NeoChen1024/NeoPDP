#!/bin/sh
# `make rt11-boot` and `make unix-boot`.
# Usage: sessions.sh NEOKB11 IMAGE DIR SCRIPT...
#
# neokb11 runs each NAME.script on its own copy of the disk image, DIR/NAME.dsk, and
# writes the console to DIR/NAME.out. A script fails if a text that it waits for does
# not come. A second run does each instruction of the loops that only wait (--no-idle):
# it must print the same, and end in the same state with the same disk.
set -e
neokb11=$1
image=$2
dir=$3
shift 3

fail() { echo "$*" >&2; exit 1; }

# run NAME SCRIPT [OPTION]
run() {
    name=$1
    script=$2
    shift 2
    cp "$image" "$name.dsk"
    chmod u+w "$name.dsk"
    "$neokb11" --no-control --stats --script "$script" "$@" "$name.dsk" \
        < /dev/null > "$name.out" 2> "$name.err"
}

rm -rf "$dir"
mkdir -p "$dir"
for script; do
    name=$dir/$(basename "$script" .script)
    run "$name-steps" "$script" --no-idle &
    run "$name" "$script" || fail "$script failed, see $name.out"
    wait $! || fail "$script failed with --no-idle, see $name-steps.out"
    for k in "$name" "$name-steps"; do
        grep -a "state .* at " "$k.err" > "$k.state" || fail "$k.err has no state"
    done
    for k in out dsk state; do
        cmp "$name.$k" "$name-steps.$k" || fail "$script: --no-idle is not the same"
    done
    rm "$name-steps.dsk"
    echo "$(basename "$script") is done"
done
