#!/bin/sh
# `make rt11-boot` and `make unix-boot`.
# Usage: sessions.sh NEOKB11 IMAGE DIR SCRIPT...
#
# neokb11 runs each NAME.script on its own copy of the disk image, DIR/NAME.dsk, and
# writes the console to DIR/NAME.out. A script fails if a text that it waits for does
# not come.
set -e
neokb11=$1
image=$2
dir=$3
shift 3

rm -rf "$dir"
mkdir -p "$dir"
for script; do
    name=$(basename "$script" .script)
    cp "$image" "$dir/$name.dsk"
    chmod u+w "$dir/$name.dsk"
    "$neokb11" --no-control --pace fast --script "$script" "$dir/$name.dsk" \
        < /dev/null > "$dir/$name.out" || { echo "$name.script failed, see $dir/$name.out" >&2; exit 1; }
    echo "$name.script is done"
done
