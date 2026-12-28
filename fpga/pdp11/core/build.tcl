# Synthesis, place, route and bitstream of the core of the PDP-11, without a project.
# build.sh runs it in the output directory:
#
#   vivado -mode batch -source build.tcl -tclargs <part> <period> <build> <xdc> <source>...
set sources [lassign $argv part period build xdc]

read_verilog -sv $sources
synth_design -top kb11_top -part $part -generic "BUILD=32'h$build"
read_xdc $xdc
create_clock -name fclk0 -period $period [get_pins ps7_i/FCLKCLK[0]]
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

report_timing -max_paths 200 -nworst 1 -unique_pins -path_type summary -file paths.rpt
# FCLK0 has 100 MHz. Another period is only for the timing.
if {$period == 10} {
    report_drc -file drc.rpt
    write_bitstream -force core.bit
}
