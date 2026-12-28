#!/bin/sh
# The programs of core-seeds.txt on the core of the PDP-11:
#   core-seeds.sh KB11-COSIM TESTBENCH TESTBENCH-WITH-SMALL-CACHES
set -e
fail=0
while read -r caches seed first last; do
    case $caches in
        large) bench=$2 ;;
        small) bench=$3 ;;
        *) continue ;;
    esac
    # The third number is the default of the program: the instructions of each one.
    "$1" "$bench" "$seed" $((last + 1)) 3000 "$first" </dev/null || fail=1
done <"$(dirname "$0")/core-seeds.txt"
exit $fail
