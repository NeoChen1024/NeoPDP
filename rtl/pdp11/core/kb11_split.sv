// Stage K: an instruction becomes places of the window. kb11_decode.sv gives one place, and here is
// which instruction gives it, and when.
//
// Two instructions come together, and leave before the next two come. In each clock, the
// first one that is not done gives one place. If this is its last one, the next instruction
// also gives one.
module kb11_split
  import kb11_pkg::*;
(
    input  logic        clk,
    input  logic        reset,
    input  logic        running,
    input  logic        go,          // the front end starts at another address
    input  logic        flush,
    // The two instructions of the front end.
    input  logic [1:0]  in_valid,
    input  logic [1:0]  in_error,
    input  logic [1:0]  in_marked,  // a debugger wants to see it
    input  logic [15:0] in_word[2][3],
    input  need_t       in_need[2],
    input  logic [1:0]  in_one,
    input  logic [15:0] in_pc[2],
    input  logic [15:0] in_follow[2],
    input  logic [15:0] in_guess[2],
    input  logic [1:0]  in_counter[2],
    input  logic [1:0]  in_likely,
    input  path_t       in_path[2],
    output logic        take,
    // The state of the machine.
    input  logic [15:0] pc,
    input  status_t     status,
    input  flags_t      flags,
    input  logic        relocate,
    input  logic [2:0]  spaces,
    input  logic [15:0] new_ps,      // of a trap or a return
    input  logic [1:0]  fp_modes,    // D and L of the FPS, right if `fp_empty`
    input  logic        fp_empty,
    // What is in the core.
    input  logic        window_empty,  // and no place ends in this clock
    input  logic        all_ended,   // each place is certain to end
    input  logic        wrong,       // a wrong branch waits for its end
    input  logic        ps_store,    // a store to the PS at a fixed address waits
    // An interrupt: `interrupt_take` asks for its vector, and `interrupt` is there up to the new start.
    input  logic [2:0]  request,
    input  logic        after_spl,
    input  logic        at_limit,
    output logic        interrupt_take,
    output logic        interrupt,
    input  logic        vector_valid,
    input  logic [15:0] vector_word,
    // The places for R, which takes both with `fire`.
    output logic        idle,        // no instruction is here
    output logic [1:0]  valid,
    output step_t       step[2],
    input  logic        fire
);
  logic [1:0] k_valid, k_ends, k_waits_ps;
  logic [1:0] in_stop, k_error;  // the PS does the instruction: its words had an error, or a debugger wants to see it
  logic r_ready;
  logic [15:0] k_word[2][3], k_pc[2], k_follow[2], k_guess[2], k_store_data[2];
  logic [1:0] k_counter[2], k_likely;
  need_t k_need[2];
  place_t k_place[2];
  path_t k_path[2];
  logic k_at, k_begun;  // the instruction that gives a place, and if it gave one before
  logic k_last, k_done, k_go, k_pair, k_stop;
  logic k_end;  // a trap or a return has left: no instruction comes after it
  // The pushes of a trap need the new PS, and also the old flags: all before them is done.
  // If an interrupt waits, no new instruction leaves this stage. When the core is empty, the
  // interrupt comes. After SPL, one more instruction comes first.
  logic k_waits, k_empty, interrupt_waits;
  logic [15:0] vector;
  // The places of a floating point instruction depend on the FPS. So this instruction waits here for
  // one clock before its first place leaves (`k_fp`). This stage has its own copy of the modes. After
  // a new start and after LDFPS, it gets them again when no instruction before can change them.
  logic [1:0] k_fp;
  logic [1:0] k_is_fp, f_is_fp, k_mode, f_mode;  // `mode`: the instruction can change the FPS or read it
  logic [1:0] k_first;  // the instruction begins as the first place
  // MFPI, MTPI and the two for D wait for the stores to the PS before them, which can change the
  // previous mode.
  logic [1:0] k_previous;
  logic [1:0] k_names_ps;  // the instruction can be a store to the PS at a fixed address
  logic k_ps_ahead;
  logic [1:0] spare_valid;  // K gave two places, and R did not take the ones before them
  logic k_double, k_long, k_modes_old;
  need_t k_fp_need;
  assign k_fp_need = fp_need(fp_shape(k_word[k_at][0], k_double, k_long));
  logic [1:0] k_one;  // the instruction has one place that is not done
  function automatic logic is_last(input need_t n);
    is_last = (n & (n - 7'd1)) == '0;
  endfunction
  need_t k_after[2];  // without the place of this clock
  always_comb for (int i = 0; i < 2; i++) k_after[i] = k_need[i] & (k_need[i] - 7'd1);
  assign in_stop = in_error | in_marked;
  assign k_at = !k_valid[0];
  assign idle = k_valid == '0;
  always_comb
    for (int i = 0; i < 2; i++) begin
      k_is_fp[i] = k_word[i][0][15:12] == 4'hf;
      f_is_fp[i] = in_word[i][0][15:12] == 4'hf && !in_stop[i];
      f_mode[i] = f_is_fp[i] && in_word[i][0][11:8] == 4'h0;
    end
  assign k_last = k_one[k_at];
  assign k_empty = window_empty && valid == '0 && !go && !flush;
  // The instructions behind an SPL that lets an interrupt come leave this stage before its end.
  // So this stage knows it: one instruction, and then none until the core is empty.
  typedef enum logic [1:0] {SPL_NO, SPL_ONE, SPL_STOP} spl_e;
  spl_e k_spl;
  logic [1:0] k_opens;  // the instruction is such an SPL
  always_comb for (int i = 0; i < 2; i++)
    k_opens[i] = !k_error[i] && k_word[i][0][15:3] == 13'o00023 && status.mode == 2'd0 && request > k_word[i][0][2:0];
  assign k_waits = (interrupt_waits && !(k_empty && after_spl) || k_spl == SPL_STOP) && !interrupt && !k_begun;
  assign interrupt_take = k_empty && !k_begun && !interrupt && !after_spl && !at_limit && request > status.level;
  assign k_go = k_valid != '0 && r_ready && !k_waits && !k_fp[k_at] &&
      !(k_previous[k_at] && !k_begun && k_ps_ahead) && !(k_waits_ps[k_at] && !(
      valid == '0 && all_ended));
  // The instructions that use kb11_eis.sv wait for the one before them, so they begin as the first place
  // (`k_first`). kb11_fpu.sv takes one instruction in each clock. BHI
  // and BLOS need all flags from one place: the first instruction must be CMP or TST.
  logic k_flags;
  assign k_flags = k_word[1][0][15:9] == 7'o101 && k_word[0][0][14:12] != 3'd2 && k_word[0][0][14:6] != 9'o057;
  assign k_pair = !k_at && k_last && k_valid[1] && !k_ends[0] && !interrupt_waits && !k_flags &&
      !k_first[1] && !k_fp[1] && !(k_is_fp == '1 && k_one[1]) &&
      !(k_previous[1] && (k_names_ps[0] || k_ps_ahead)) &&
      k_spl == SPL_NO;
  assign k_stop = k_go && k_last && k_ends[k_at];
  assign k_done = k_go && (k_at ? k_last : k_last && (!k_valid[1] || k_pair && k_one[1]));
  // An instruction that comes together with an interrupt goes away: the front end starts again.
  assign take = (k_valid == '0 || k_done) && !interrupt;
  for (genvar i = 0; i < 2; i++) begin : g_decode
    place_t place;
    logic no_next;
    kb11_decode decode (
        .word(k_word[i]),
        .pc(k_pc[i]),
        .next(k_follow[i]),
        .status(status),
        .flags(flags),
        .relocate(relocate),
        .spaces(spaces),
        .interrupt(interrupt),
        .vector_in(vector),
        .new_ps(new_ps),
        .need(k_need[i]),
        .fp_double(k_double),
        .fp_long(k_long),
        .waits(k_waits_ps[i]),
        .ends(no_next),
        .store_data(k_store_data[i]),
        .place(place)
    );
    assign k_ends[i] = no_next && !k_error[i];
    always_comb begin
      k_place[i] = place;
      if (k_error[i]) begin
        k_place[i] = '0;
        {k_place[i].stop, k_place[i].last} = '1;
      end
    end
  end

  // If R keeps its places, those of K go to a spare pair. So K does not wait for the decision of
  // R in the same clock.
  step_t k_step[2], spare[2];
  assign k_ps_ahead = valid[0] && step[0].names_ps || valid[1] && step[1].names_ps ||
      spare_valid[0] && spare[0].names_ps || spare_valid[1] && spare[1].names_ps || ps_store;
  assign r_ready = spare_valid == '0;
  always_comb
    for (int i = 0; i < 2; i++) begin
      logic from;
      from = i == 1 || k_at;
      k_step[i] = '{k_place[from], k_store_data[from], k_follow[from], k_guess[from], k_counter[from], k_path[from],
                    k_names_ps[from], k_likely[from]};
    end
  always_ff @(posedge clk) begin
    if (take) begin
      k_valid <= in_valid;
      k_error <= in_stop;
      k_word <= in_word;
      k_need <= in_need;
      k_one <= in_one | in_stop;
      k_pc <= in_pc;
      k_follow <= in_follow;
      k_guess <= in_guess;
      k_counter <= in_counter;
      k_likely <= in_likely;
      k_path <= in_path;
      k_begun <= 1'b0;
      for (int i = 0; i < 2; i++) begin
        // If no instruction before can change the modes, the places are known at once.
        k_fp[i] <= f_is_fp[i] && (k_modes_old || (k_valid & k_mode) != '0 || i == 1 && f_mode[0]);
        k_mode[i] <= f_mode[i];
        k_first[i] <= in_need[i][4];
        if (f_is_fp[i]) begin
          fp_shape_t s;
          s = fp_shape(in_word[i][0], k_double, k_long);
          k_need[i] <= fp_need(s);
          k_one[i] <= is_last(fp_need(s));
          k_first[i] <= f_mode[i] || s.pair || s.result;
        end
        k_previous[i] <= in_word[i][0][14:6] inside {9'o065, 9'o066};
        // An address relative to the PC can also be that of the PS. The sum would be too late here.
        k_names_ps[i] <= in_word[i][1] == 16'o177776 || in_word[i][2] == 16'o177776 || in_word[i][0][5:0] == 6'o67;
      end
    end else if (k_fp[k_at] && !k_modes_old) begin
      k_fp[k_at] <= 1'b0;
      k_need[k_at] <= k_fp_need;
      k_one[k_at] <= is_last(k_fp_need);
    end else if (k_go) begin
      k_begun <= !k_last || k_pair;
      if (k_last) k_valid[k_at] <= 1'b0;
      else begin
        k_need[k_at] <= k_after[k_at];
        k_one[k_at] <= is_last(k_after[k_at]);
        // The address of the next word of a floating point operand.
        if (k_is_fp[k_at] && !k_need[k_at][0]) k_word[k_at][1] <= k_word[k_at][1] + 16'd2;
      end
      if (k_pair) begin
        if (k_is_fp[1] && !k_need[1][0]) k_word[1][1] <= k_word[1][1] + 16'd2;
        k_need[1] <= k_after[1];
        k_one[1] <= is_last(k_after[1]);
      end
    end
    if (interrupt_take) begin
      interrupt <= 1'b1;
      k_valid <= '0;
    end
    // An interrupt is IOT with another vector.
    if (vector_valid) begin
      k_valid <= 2'b01;
      k_error <= '0;
      k_word[0][0] <= 16'o4;
      {k_fp, k_previous} <= '0;
      k_need[0] <= FOR_TRAP;
      k_one[0] <= 1'b0;
      k_follow[0] <= pc;
      vector <= vector_word;
    end
    if (k_modes_old && fp_empty && valid == '0 && spare_valid == '0 && !wrong && !flush) begin
      {k_double, k_long} <= fp_modes;
      k_modes_old <= 1'b0;
    end
    if (k_go && k_last && k_word[k_at][0][15:8] == 8'o360 && !k_error[k_at])
      unique case (k_word[k_at][0][7:0])
        8'o001, 8'o011: k_double <= k_word[k_at][0][3];
        8'o002, 8'o012: k_long <= k_word[k_at][0][3];
        default: if (k_word[k_at][0][7:6] == 2'd1) k_modes_old <= 1'b1;
      endcase
    if (go || reset) k_modes_old <= 1'b1;
    interrupt_waits <= request > status.level;
    if (k_go && k_last) begin
      if (k_opens[k_at]) k_spl <= k_pair && k_one[1] ? SPL_STOP : SPL_ONE;
      else if (k_pair && k_one[1] && k_opens[1]) k_spl <= SPL_ONE;
      else if (k_spl == SPL_ONE) k_spl <= SPL_STOP;
    end
    // `interrupt_waits` has the new level one clock after the end of the SPL.
    // A new start of the front end does not change it: the SPL can be before the branch.
    if (k_spl == SPL_STOP && k_empty || !running || reset) k_spl <= SPL_NO;
    // After a trap or a return, the core starts at the new PC.
    if (k_end || k_stop) {k_end, k_valid} <= 3'b100;
    if (valid == '0 || fire) begin
      valid <= r_ready ? {k_go && k_pair, k_go} : spare_valid;
      step <= r_ready ? k_step : spare;
      spare_valid <= '0;
    end else if (r_ready) begin
      spare_valid <= {k_go && k_pair, k_go};
    end
    if (r_ready) spare <= k_step;
    if (go || !running || reset) {k_valid, k_begun, k_end, interrupt, valid, spare_valid} <= '0;
    if (reset) interrupt_waits <= 1'b0;
  end
endmodule
