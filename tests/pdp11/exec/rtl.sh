#!/bin/sh
# All instructions of some programs of 2.11BSD on the Verilator model of the core, with a comparison of each result, for
# `make cosim-exec-pdp11`: the shell with its signals for more memory, the C compiler, a program with overlays, and
# floating point.
#
# usage: rtl.sh NEOKB11-EXEC ROOT TESTBENCH DIRECTORY
set -e
here=$(dirname "$0")
rm -rf "$4"
mkdir -p "$4"
cp "$here/prog.c" "$here/words" "$4"
"$1" --root "$2" --testbench "$3" --work "$4" --detail --sample 0,100000,100000 sh -c '
	cc -O -o prog prog.c && ./prog 9
	echo "define(x,3)x+eval(x*x)" | m4; sort words | uniq -c | sort -rn | sed 2q
	awk "BEGIN { for (i = 1; i < 9; i++) print i, sqrt(i), exp(i) }" </dev/null' \
	>"$4/out" 2>"$4/report"
# The samples have no gap, so each instruction of the run is in one of them.
awk '/^Instructions in them/ { n = $4; all = $6 } /^Instructions that the PS does/ { ps = $NF }
	END { print all, "instructions,", ps + 0, "for the PS"; exit !(all > 1000000 && n + ps == all) }' "$4/report"
