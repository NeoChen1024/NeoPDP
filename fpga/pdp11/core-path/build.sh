#!/usr/bin/env sh
# Builds the timing experiment of the PDP-11 core (rtl/pdp11/core-path) with Vivado, to the
# routed design and its timing report (docs/pdp11/core.md, "The timing experiment").
#
#   [VIVADO=/path/to/vivado] [PAGE=0] [HIT=0] [ALUQ=6] [MEMQ=4] [PERIOD=10] [OUT=dir] \
#       sh fpga/pdp11/core-path/build.sh
#
# PAGE and HIT are the parameters GUESS_PAGE and GUESS_HIT, ALUQ and MEMQ those with the same
# names. PERIOD is the clock period in ns. OUT gets the reports. Its default is
# build/fpga/kb11-path-<PAGE>-<HIT>-<ALUQ>-<MEMQ>-<PERIOD>.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
renice -n 19 -p $$ >/dev/null 2>&1 || true
vivado="${VIVADO:-vivado}"
page="${PAGE:-0}"
hit="${HIT:-0}"
aluq="${ALUQ:-6}"
memq="${MEMQ:-4}"
period="${PERIOD:-10}"

out="${OUT:-$root/build/fpga/kb11-path-$page-$hit-$aluq-$memq-$period}"
mkdir -p "$out"
cd "$out"
rm -f timing.rpt groups.rpt
"$vivado" -mode batch -nojournal -log build.log -source "$here/build.tcl" \
    -tclargs xc7z020clg400-1 "$page" "$hit" "$aluq" "$memq" "$period" "$here/core_path.xdc" \
    "$root/rtl/pdp11/core-path/core_path.sv" "$root/rtl/pdp11/core-path/core_path_top.sv" \
    >build.out 2>&1 </dev/null || true
if grep -q '^ERROR' build.log || [ ! -f groups.rpt ]; then
    echo "Vivado failed; see $out/build.log" >&2
    grep -E '^ERROR' build.log | head -5 >&2
    exit 1
fi
awk -v g="page $page, hit $hit, queues $aluq and $memq" -v p="$period" '/WNS\(ns\) +TNS\(ns\)/ { getline; getline; printf "%s, %s ns: setup slack %s ns, hold slack %s ns\n", g, p, $1, $5; exit }' timing.rpt
cat groups.rpt
# The synthesis removes logic that has no effect. Then the numbers have no meaning.
if grep -q ': no ' groups.rpt; then
    echo "a part of the design is not there" >&2
    exit 1
fi
