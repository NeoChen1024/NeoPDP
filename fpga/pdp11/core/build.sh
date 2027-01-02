#!/usr/bin/env sh
# Builds the core of the PDP-11 for the PYNQ-Z2 (rtl/pdp11/core/kb11_top.sv) with Vivado: the
# timing reports, and for a period of 10 ns the bitstream. Vivado builds for the speed grade -1 of the chip
# (timing.rpt), and the setup time must be right for the grade -2 (timing-2.rpt).
#
#   [VIVADO=/path/to/vivado] [PERIOD=10] [OUT=dir] sh fpga/pdp11/core/build.sh
#
# PERIOD is the clock period in ns. OUT is build/fpga/kb11-<PERIOD> by
# default; it gets the reports.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
renice -n 19 -p $$ >/dev/null 2>&1 || true
vivado="${VIVADO:-vivado}"
period="${PERIOD:-10}"

out="${OUT:-$root/build/fpga/kb11-$period}"
rm -rf "$out"
mkdir -p "$out"
cd "$out"
# The design reads the files of the front panel from this directory.
cp "$root/rtl/pdp11/gen/panel_map.hex" "$root/rtl/pdp11/gen/panel_tiles.hex" .
build="$(git -C "$root" rev-parse --short=8 HEAD)"
if [ -n "$(git -C "$root" status --porcelain -- rtl fpga)" ]; then
    echo "warning: rtl/ or fpga/ has changes that are not committed; BUILD $build does not identify the design" >&2
fi
"$vivado" -mode batch -nojournal -log build.log -source "$here/build.tcl" \
    -tclargs xc7z020clg400-1 "$period" "$build" "$here/core.xdc" \
    "$root/rtl/pdp11/core/kb11_pkg.sv" "$root/rtl/pdp11/core/kb11_decode.sv" "$root/rtl/pdp11/core/kb11_split.sv" \
    "$root/rtl/pdp11/core/kb11_alu.sv" "$root/rtl/pdp11/core/kb11_queue.sv" \
    "$root/rtl/pdp11/core/kb11_eis.sv" "$root/rtl/pdp11/core/kb11_fpu.sv" "$root/rtl/pdp11/core/kb11_fetch.sv" "$root/rtl/pdp11/core/kb11_dcache.sv" "$root/rtl/pdp11/core/kb11_banks.sv" \
    "$root/rtl/pdp11/core/kb11_core.sv" "$root/rtl/pdp11/gen/regmap_pkg.sv" \
    "$root/rtl/common/unibus/unibus_cells.sv" "$root/rtl/pdp11/core/kb11_mem.sv" \
    "$root/rtl/pdp11/gen/panel_pkg.sv" "$root/rtl/pdp11/core/kb11_panel.sv" "$root/rtl/common/panel/panel_lamps.sv" \
    "$root/rtl/common/panel/panel_video.sv" "$root/rtl/common/panel/panel_tmds.sv" "$root/rtl/common/panel/panel_dvi.sv" \
    "$root/rtl/common/panel/panel_hdmi.sv" \
    "$root/rtl/common/pl/pl_port.sv" "$root/rtl/common/pl/pl_link.sv" "$root/rtl/common/pl/pl_trace.sv" \
    "$root/rtl/pdp11/core/kb11_forget.sv" "$root/rtl/pdp11/core/kb11_regs.sv" "$root/rtl/pdp11/core/kb11_pl.sv" \
    "$root/rtl/pdp11/core/kb11_top.sv" \
    >build.out 2>&1 </dev/null || true
if grep -q '^ERROR' build.log; then
    echo "Vivado failed; see $out/build.log" >&2
    grep -E '^ERROR' build.log | head -5 >&2
    exit 1
fi
# If a name is used before its declaration, Vivado can make a second net without a
# driver, and only an INFO tells it. Verilator takes both as one net.
if grep -E 'Synth 8-(11241|8895|6901)\]' build.log >&2; then
    echo "a name is used before its declaration" >&2
    exit 1
fi
# If Vivado thinks that a signal is constant, it can remove most of the core, and the timing
# looks good.
luts="$(awk -F'|' '$2 ~ /kb11_top/ && $3 ~ /top/ { print $4 + 0; exit }' utilization.rpt)"
if [ "$luts" -lt 20000 ]; then
    echo "only $luts LUTs: a part of the core is not there" >&2
    exit 1
fi
echo "$luts LUTs"
# The setup slack and the hold slack of a report.
slacks() { awk '/WNS\(ns\) +TNS\(ns\)/ { getline; getline; print $1, $5; exit }' "$1"; }
for grade in 1:timing.rpt 2:timing-2.rpt; do
    slacks "${grade#*:}" | sed "s/\(.*\) \(.*\)/$period ns, speed grade -${grade%%:*}: setup slack \1 ns, hold slack \2 ns/"
done
if [ "$period" != 10 ]; then exit 0; fi
if [ ! -f core.bit ]; then
    echo "no bitstream; see $out/build.log" >&2
    exit 1
fi
# The hold time does not depend on the clock, so it must be right for the grade of the chip.
hold="$(slacks timing.rpt | cut -d' ' -f2)"
if grep -q 'Timing constraints are not met' timing-2.rpt || [ "${hold#-}" != "$hold" ]; then
    echo "timing is not met; see $out/timing-2.rpt, and $out/timing.rpt for the hold time" >&2
    rm -f core.bit
    exit 3
fi
echo "$out/core.bit"
