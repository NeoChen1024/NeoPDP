# Synthesis, place and route of the timing experiment of the PDP-11 core, without a project
# and without a bitstream. build.sh runs it in the output directory:
#
#   vivado -mode batch -source build.tcl -tclargs <part> <guess page> <guess hit> <aluq> <memq> <period> <xdc> <source>...
set sources [lassign $argv part page hit aluq memq period xdc]

read_verilog -sv $sources
synth_design -top core_path_top -part $part -generic GUESS_PAGE=1'b$page -generic GUESS_HIT=1'b$hit -generic ALUQ=$aluq -generic MEMQ=$memq
read_xdc $xdc
create_clock -name fclk0 -period $period [get_pins ps7_i/FCLKCLK[0]]
opt_design
place_design
phys_opt_design
route_design
report_timing_summary -max_paths 20 -file timing.rpt
report_utilization -hierarchical -file utilization.rpt

# The worst path into each group of end points: the stage that it closes.
set groups {
    {F1-next-fetch   {f_targets f_counters f_way f_tag f_pa f_next history f_target f_counter f_word f_t0 f_t1}}
    {F2-way          {b_word b_valid buffer}}
    {D-head          {head_reg count_reg}}
    {D-instructions  {d0_reg d1_reg d_valid}}
    {R-table         {rat_reg saved}}
    {R-tags          {q_part}}
    {Q-queues        {.part_reg waits unknown}}
    {I-ready         {.rdy_reg .valid_reg older_reg full_reg second}}
    {I-wake          {/wake_reg store_wake}}
    {I-selected      {i_part i_valid}}
    {G-operands      {g_alu[0].a_reg g_alu[0].b_reg g_alu[1].a_reg g_alu[1].b_reg base_reg a_data bank_q load_q}}
    {X-branch        {redirect restore}}
    {X-address       {m_pa m_way m_tag m_word m_t0 m_t1 s_pa}}
    {M-data          {result_q x_flags_n_q write_q}}
}
set f [open groups.rpt w]
foreach g $groups {
    lassign $g name pats
    set cells {}
    foreach p $pats {
        set cells [concat $cells [get_cells -quiet -hierarchical -filter "(IS_SEQUENTIAL || PRIMITIVE_GROUP == BMEM) && NAME =~ \"core/*$p*\""]]
    }
    if {[llength $cells] == 0} { puts $f "$name: no cells"; continue }
    set path [get_timing_paths -quiet -to $cells -max_paths 1 -nworst 1]
    if {[llength $path] == 0} { puts $f "$name: no path"; continue }
    set need [expr {$period - [get_property SLACK $path]}]
    puts $f [format "%-15s %6.3f ns  %2d levels  %s -> %s" $name $need \
        [get_property LOGIC_LEVELS $path] \
        [get_property STARTPOINT_PIN $path] [get_property ENDPOINT_PIN $path]]
}
close $f
report_timing -max_paths 5 -nworst 1 -unique_pins -path_type full -file paths.rpt
