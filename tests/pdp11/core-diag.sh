#!/bin/sh
# DEC diagnostics on the core of the PDP-11, each instruction against kb11-core-soft:
#   core-diag.sh KB11-COSIM TESTBENCH XXDP-IMAGE
# EKBE and EKBF do one pass, with the number of errors that `make diag-pdp11` knows. EKBB runs up to
# its question to the operator, because it has long loops after that. A pass of the others has 10
# to 70 million instructions, because it does each test many times. Of these, the first ones run.
cosim=$1 bench=$2 image=$3
bell=$(printf '\a')
diag() { "$cosim" "$bench" diag "$image" "$@" </dev/null & pids="$pids $!"; }
pids=
diag EKBBF0 'TYPE A CHARACTER TO CONTINUE'
diag EKBEE1 'TOTAL ERRORS SINCE LAST REPORT      0'
diag EKBFD1 'TOTAL ERRORS SINCE LAST REPORT     10'
diag EKBAD0 'END PASS' 5000000
diag EFPAA0 'END PASS' 5000000
diag EFPBA1 'END PASS' 5000000
for name in CKBAB0 CKBBB0 CKBCC0 CKBDC0 CKBEC0 CKBIB0; do
    diag $name "$bell" 2000000
done
fail=0
for pid in $pids; do wait "$pid" || fail=1; done
exit $fail
