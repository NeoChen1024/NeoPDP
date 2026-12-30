// What the parts of the core do in each clock, for emu/pdp11/kb11-mca (docs/pdp11/mca.md). This module is only in
// the testbench tb_mca. It prints a line for each clock in which the core runs:
//
//   p EVENT...    each event is a letter, and the number of a place of the window in hexadecimal:
//
//   rNUM,LAST,NEXT  the place gets its number in stage R. LAST is 1 for the last place of an instruction, and NEXT is
//                   the address after the instruction
//   aNUM  bNUM      the ALU 0 or 1 does its operation
//   lNUM  mNUM      the address of a load, and its word
//   hNUM,REASON     the load must look for its word again, because: M the line is not in the cache, U a store before it
//                   has no address yet, W a store before it has no word yet, or only a part of it, R a register, O another
//                   reason
//   vNUM            the operation started, but a load did not give its operand in time: it starts again
//   sNUM  dNUM      the address of a store, and its word
//   fNUM  gNUM      kb11_fpu.sv starts an operation, and ends it
//   zREASON         kb11_fpu.sv could start an instruction that it has, and does not, because: L a word of its operand is not
//                   there, P the integer is not there, S the state after a wrong branch is not there, E the instruction
//                   before it is done, but too many results wait for the end of a branch
//   cNUM            the place ends
//   xREASON         no place gets a number, because (the first one that is right):
//                     B a wrong branch waits for its end, N the core starts again for another reason, W the window is
//                     full, S the ring of the stores is full, I both units for MUL, DIV and the shifts are busy, F the
//                     queue of kb11_fpu.sv is full, the queue of the ALU 0 (A), of the ALU 1 (G), of the loads (L), of the
//                     addresses of stores (T) or of their words (D) is full, C the flags of BHI or BLOS come from two
//                     instructions, M stage K waits for the modes of the FPS, K the next instruction is still in stage K,
//                     E the front end has no instruction, O another reason
//   yREASON         stage K gives one place and not two, because: P the instruction needs more places, E the front end
//                   gave no second instruction, 1 the second instruction must be the first of two, F both are for
//                   kb11_fpu.sv, M the second one waits for the modes of the FPS, C the second one is BHI or BLOS and needs the flags of the first one, O another reason
//   wNUM,KIND       a branch ends, and its guess was wrong. KIND is 0 for a condition, 1 for a jump, 2 for a return with the
//                   PC, 3 for a return with R5
//   nNUM            the branch was not in the table of targets
//   o               the second predictor is of another opinion than the first one
//   uBITS           busy: 1 kb11_fpu.sv, 2 and 4 the units for MUL, DIV and the shifts, 8 a line of data comes from the
//                   memory, 10 a line of instructions
module kb11_probe
  import kb11_pkg::*;
(
    input logic        clk,
    input logic        runs,
    input logic  [1:0] go,
    input num_t        num[2],
    input place_t      place[2],
    input logic [15:0] next[2],
    input logic  [1:0] alu,
    input num_t        alu_num[2],
    input wake_t       load,
    input wake_t       loaded,
    input wake_t       again,
    input logic  [7:0] again_why,
    input logic  [2:0] late,
    input num_t        late_num[3],
    input wake_t       store,
    input wake_t       stored,
    input wake_t       fp_start,
    input wake_t       fp_end,
    input logic        fp_waits,
    input logic  [7:0] fp_why,
    input logic  [1:0] ends,
    input num_t        head,
    // The reason is a letter, or 0.
    input logic  [7:0] why,
    input logic  [7:0] single,
    // A wrong guess comes from stage X. An older one can still take its place, so it counts at its end.
    input logic        found,
    input logic  [1:0] found_kind,
    input logic        wrong,
    input num_t        wrong_num,
    input wake_t       unknown,
    input logic        fix,
    input logic  [4:0] busy
);
  logic [1:0] wrong_kind;
  always_ff @(posedge clk) if (found) wrong_kind <= found_kind;

  always_ff @(posedge clk)
    if (runs) begin
      $write("p");
      for (int i = 0; i < 2; i++) if (go[i]) $write(" r%x,%x,%x", num[i], place[i].last, next[i]);
      if (alu[0]) $write(" a%x", alu_num[0]);
      if (alu[1]) $write(" b%x", alu_num[1]);
      if (load.valid) $write(" l%x", load.num);
      if (loaded.valid) $write(" m%x", loaded.num);
      if (again.valid) $write(" h%x,%s", again.num, again_why);
      for (int i = 0; i < 3; i++) if (late[i]) $write(" v%x", late_num[i]);
      if (store.valid) $write(" s%x", store.num);
      if (stored.valid) $write(" d%x", stored.num);
      if (fp_start.valid) $write(" f%x", fp_start.num);
      if (fp_end.valid) $write(" g%x", fp_end.num);
      if (fp_waits) $write(" z%s", fp_why);
      for (int i = 0; i < 2; i++)
        if (ends[i] && wrong && wrong_num == head + 6'(i)) $write(" w%x,%x", wrong_num, wrong_kind);
      if (ends[0]) $write(" c%x", head);
      if (ends[1]) $write(" c%x", head + 6'd1);
      if (go == '0) $write(" x%s", why);
      if (single != 8'd0) $write(" y%s", single);
      if (unknown.valid) $write(" n%x", unknown.num);
      if (fix) $write(" o");
      if (busy != '0) $write(" u%x", busy);
      $write("\n");
    end
endmodule

bind kb11_core kb11_probe probe (
    .clk(clk),
    .runs(state != S_STOPPED),
    .go(r_go),
    .num(r_num),
    .place(r_place),
    .next(r_follow),
    .alu({x_ok[1], x_ok[0]}),
    .alu_num('{x_part[0].num, x_part[1].num}),
    .load('{xa_load_valid && xa_load_good, xa_load.num}),
    .loaded(write_x[B_LOAD]),
    .again('{m_valid && m_good && !m_done, m_load.num}),
    .again_why(m_unknown ? "U" : m_any ? "W" : m_register ? "R" : !m_answer && !m_hit ? "M" : "O"),
    .late({xa_load_valid && !xa_load_good, x_valid[1] && !x_ok[1], x_valid[0] && !x_ok[0]}),
    .late_num('{x_part[0].num, x_part[1].num, xa_load.num}),
    .store('{xa_store_valid && xa_store_good, xa_store.num}),
    .stored('{xd_valid && xd_good, xd_part.num}),
    .fp_start('{fpu.start, fpu.first.num}),
    .fp_end('{fp_done, fp_part.num}),
    // The clock in which the last instruction leaves can already start the next one.
    .fp_waits(!fpu.start && !flush && fpu.count != '0 && (!fpu.busy || fpu.leaves || (fpu.wait_count[fpu.WAIT] && (fpu.at_once || fpu.state == fpu.F_DONE && !fpu.fail || fpu.state == fpu.F_SECOND)))),
    .fp_why((fpu.wait_count[fpu.WAIT] && (fpu.at_once || fpu.state == fpu.F_DONE && !fpu.fail || fpu.state == fpu.F_SECOND)) ? "E" : fpu.repair ? "S" : fpu.first.loads && !fpu.arrived ? "L" : "P"),
    .ends(ends),
    .head(head),
    .why(wrong_valid ? "B" : go || flush ? "N" :
         !r_valid[0] ? (k_idle ? "E" : split.k_fp[split.k_at] ? "M" : "K") :
         !window_room ? "W" : !ring_room ? "S" : r_place[0].eis && eis_busy ? "I" :
         (r_place[0].fp || r_valid[1] && r_place[1].fp) && fp_full ? "F" :
         q_valid == '0 || q_fire ? (!r_flags_ok ? "C" : "O") :
         q_alu[0] && alu_full[q_lane[0]] ? (q_lane[0] ? "G" : "A") :
         q_alu[1] && alu_full[q_lane[1]] ? (q_lane[1] ? "G" : "A") :
         q_load != '0 && load_full[0] || q_load == '1 && load_full[1] ? "L" :
         q_address != '0 && address_full[0] || q_address == '1 && address_full[1] ? "T" : "D"),
    .single(!split.k_go || split.k_pair ? 8'd0 : !split.k_last ? "P" : split.k_at || !split.k_valid[1] ? "E" :
            split.k_flags ? "C" : split.k_is_fp == '1 && split.k_one[1] ? "F" : split.k_first[1] ? "1" :
            split.k_fp[1] ? "M" : "O"),
    .found(x_any && !flush),
    .found_kind(x_part[x_first].flow == FLOW_CONDITION ? 2'd0 : x_branch[x_first].link == LINK_POP_PC ? 2'd2 :
                x_branch[x_first].link == LINK_POP_R5 ? 2'd3 : 2'd1),
    .wrong(wrong_valid),
    .wrong_num(wrong_num),
    .unknown('{late_next, r_num[r_go[1]]}),
    .fix(fetch.b_fix),
    .busy({f_busy, !miss_idle, unit_busy, fp_busy})
);
