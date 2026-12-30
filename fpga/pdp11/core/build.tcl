# Synthesis, place, route and bitstream of the core of the PDP-11, without a project.
# build.sh runs it in the output directory:
#
#   vivado -mode batch -source build.tcl -tclargs <part> <period> <build> <xdc> <source>...
set sources [lassign $argv part period build xdc]

read_verilog -sv $sources
# If a name is used before its declaration, Vivado can make a second net without a driver. And it can make registers of
# an array that has a `ram_style`, if the array has structures and not only bits (Synth 8-7186).
foreach id {{Synth 8-11241} {Synth 8-8895} {Synth 8-6901} {Synth 8-7186}} { set_msg_config -id $id -new_severity ERROR }
synth_design -top kb11_top -part $part -generic "BUILD=32'h$build"
read_xdc $xdc
create_clock -name fclk0 -period $period [get_pins ps7_i/FCLKCLK[0]]
# The clocks of the HDMI output. Between them and the clock of the core there are
# a memory with two clocks and one synchronizer (rtl/common/panel/panel_lamps.sv).
set_clock_groups -asynchronous -group fclk0 \
    -group [get_clocks -of_objects [get_pins {hdmi/mmcm/CLKOUT0 hdmi/mmcm/CLKOUT1}]]
opt_design
# Most of the delay of the longest paths is in the wires, so the placement
# decides the slack.
place_design -directive ExtraTimingOpt
phys_opt_design -directive AggressiveExplore
route_design -directive AggressiveExplore
# The placement changes with each name and each constant of the design, so the slack
# does too, by more than 0.1 ns. This step repairs a small miss.
if {[get_property SLACK [get_timing_paths]] < 0} {
    phys_opt_design -directive AggressiveExplore
}
report_timing_summary -max_paths 20 -file timing.rpt
report_clocks -file clocks.rpt
report_utilization -hierarchical -file utilization.rpt
report_cdc -details -file cdc.rpt

report_timing -max_paths 200 -nworst 1 -unique_pins -path_type summary -file paths.rpt
# FCLK0 has 100 MHz. Another period is only for the timing.
if {$period == 10} {
    report_drc -file drc.rpt
    write_bitstream -force core.bit
}
# The chip has the speed grade -1, and all steps above are for it. The setup time must only be right for the
# grade -2 (docs/pdp11/core.md, "The clock"), so this report decides.
set_speed_grade -2
report_timing_summary -max_paths 20 -file timing-2.rpt
