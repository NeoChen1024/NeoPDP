#!/bin/sh
# `make rt11-boot`, `make unix-boot` and `make bsd-boot`.
# Usage: sessions.sh NEOKB11 IMAGE DIR SCRIPT...
#
# neokb11 runs each NAME.script in its own directory DIR/NAME, which has a copy of the
# disk image, system.dsk. The script attaches it. The console goes to DIR/NAME/out. A
# script fails if a text that it waits for does not come. A second run does each
# instruction of the loops that only wait (--no-idle): it must print the same, and end in
# the same state with the same disks.
set -e
neokb11=$(realpath "$1")
image=$2
dir=$3
shift 3

fail() { echo "$*" >&2; exit 1; }

# run DIR SCRIPT [OPTION]
run() (
    mkdir "$1"
    cp "$image" "$1/system.dsk"
    chmod u+w "$1/system.dsk"
    script=$(realpath "$2")
    cd "$1"
    shift 2
    "$neokb11" --no-control --stats --script "$script" "$@" < /dev/null > out 2> err
)

rm -rf "$dir"
mkdir -p "$dir"
for script; do
    name=$dir/$(basename "$script" .script)
    run "$name-steps" "$script" --no-idle &
    run "$name" "$script" || fail "$script failed, see $name/out"
    wait $! || fail "$script failed with --no-idle, see $name-steps/out"
    for k in "$name" "$name-steps"; do
        grep -a "state .* at " "$k/err" > "$k/state" || fail "$k/err has no state"
        rm "$k/err"
    done
    diff -r "$name" "$name-steps" || fail "$script: --no-idle is not the same"
    rm -r "$name-steps"
    echo "$(basename "$script") is done"
done
