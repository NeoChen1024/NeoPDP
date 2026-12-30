// What the parts of the core do in each clock, for emu/pdp11/kb11-mca (docs/pdp11/mca.md). This module is only in
// the testbench tb_mca. It prints a line for each clock in which the core runs:
//
//   p EVENT...    each event is a letter, and the number of a place of the window in hexadecimal:
//
//   rNUM,LAST,NEXT  the place gets its number in stage R. LAST is 1 for the last place of an instruction, and NEXT is
//                   the address after the instruction
//   aNUM  bNUM      the ALU 0 or 1 does its operation
//   lNUM  mNUM      the address of a load, and its word
//   sNUM  dNUM      the address of a store, and its word
//   fNUM  gNUM      kb11_fpu.sv starts an operation, and ends it
//   cNUM            the place ends
//   xREASON         no place gets a number, because (the first one that is right):
//                     B a wrong branch, W the window is full, S the ring of the stores is full, I both units for MUL,
//                     DIV and the shifts are busy, F the queue of kb11_fpu.sv is full, Q a queue is full, C the flags
//                     of BHI or BLOS come from two instructions, K the next instruction is still in stage K, E the front
//                     end has no instruction, O another reason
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
    input wake_t       store,
    input wake_t       stored,
    input wake_t       fp_start,
    input wake_t       fp_end,
    input logic  [1:0] ends,
    input num_t        head,
    input logic        wrong,
    input logic        full,
    input logic        ring_full,
    input logic        eis_wait,
    input logic        fp_wait,
    input logic        queue_full,
    input logic        flags_wait,
    input logic        valid,
    input logic        k_idle,
    input logic  [4:0] busy
);
  always_ff @(posedge clk)
    if (runs) begin
      $write("p");
      for (int i = 0; i < 2; i++) if (go[i]) $write(" r%x,%x,%x", num[i], place[i].last, next[i]);
      if (alu[0]) $write(" a%x", alu_num[0]);
      if (alu[1]) $write(" b%x", alu_num[1]);
      if (load.valid) $write(" l%x", load.num);
      if (loaded.valid) $write(" m%x", loaded.num);
      if (store.valid) $write(" s%x", store.num);
      if (stored.valid) $write(" d%x", stored.num);
      if (fp_start.valid) $write(" f%x", fp_start.num);
      if (fp_end.valid) $write(" g%x", fp_end.num);
      if (ends[0]) $write(" c%x", head);
      if (ends[1]) $write(" c%x", head + 6'd1);
      if (go == '0)
        $write(" x%s", wrong ? "B" : !valid ? (k_idle ? "E" : "K") : full ? "W" : ring_full ? "S" : eis_wait ? "I" :
               fp_wait ? "F" : queue_full ? "Q" : flags_wait ? "C" : "O");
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
    .store('{xa_store_valid && xa_store_good, xa_store.num}),
    .stored('{xd_valid && xd_good, xd_part.num}),
    .fp_start('{fpu.start, fpu.first.num}),
    .fp_end('{fp_done, fp_part.num}),
    .ends(ends),
    .head(head),
    .wrong(go || wrong_valid || flush),
    .full(!window_room),
    .ring_full(!ring_room),
    .eis_wait(r_place[0].eis && eis_busy),
    .fp_wait((r_place[0].fp || r_valid[1] && r_place[1].fp) && fp_full),
    .queue_full(q_valid != '0 && !q_fire),
    .flags_wait(!r_flags_ok),
    .valid(r_valid[0]),
    .k_idle(k_idle),
    .busy({f_busy, !miss_idle, unit_busy, fp_busy})
);
