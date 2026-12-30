// The PDP-11 core (docs/pdp11/core.md): out of order, and the end of the instructions in
// order. It starts and ends up to two places of the window in each clock.
//
// The stages after the front end (kb11_fetch.sv):
//
//   K  the instruction becomes places (kb11_decode.sv)
//   R  the registers become tags, and the place gets its number
//   Q  the parts go to the queues (kb11_queue.sv)
//   I  each queue selects a part, and wakes the parts that need it
//   G  the operands
//   X  the ALUs; the addresses
//   M  the data cache and the stores that wait
//   C  the end: the results go to the registers of the machine
//
// The core does not do all instructions. It stops before one that it does not have, and
// before one with an error. Then the registers are those before the instruction, all stores
// are in the memory, and the PS does it.
module kb11_core
  import kb11_pkg::*;
#(
    parameter int SET_BITS = 10,  // the sets of each cache. Fewer are for tests
    parameter int WIDTH = 2      // the instructions in each clock: 1 is for comparison
) (
    input  logic        clk,
    input  logic        reset,
    // The state, while the core is stopped. The second word is in the high half:
    //   0 to 7      two registers: R0 to R5 of each set, then the SP of the modes 0 to 3
    //   8           the PS and the PC. After a write, the last instruction was not SPL
    //   9           bits 2 to 0 of MMR3, the relocation, the addresses of 22 bits, bit 9 of MMR0, and
    //               a mark: no abort and no trap is in MMR0, and no maintenance mode (write only)
    //   10          the size of the memory in 64 bytes, the first address of the stack that needs
    //               no trap (write only)
    //   12, 13      the pages whose registers the program wrote. A write of 12 clears both
    //   14, 15      the pages with a write
    //   16 to 27    the halves of AC0 to AC5, the low one first
    //   28          the FPS
    //   64 to 127   the PAR and the PDR of a page
    // The PS can also write them while an access to a register waits for it.
    input  logic        set_valid,
    input  logic [6:0]  set_at,
    input  logic [31:0] set_data,
    input  logic [6:0]  get_at,
    output logic [31:0] get_data,
    input  logic        run,
    input  logic [31:0] limit,       // the number of instructions. An interrupt is not one
    output logic        stopped,
    output stop_e       cause,
    output logic [31:0] count,
    output logic        after_spl,   // after a stop: the last instruction was SPL
    output logic        changed,     // after a stop: the words 12 and 13 are not 0
    // An access to a register that the core does not have, or the vector of an interrupt.
    // `reg_at` is in the I/O page. After an error, the core stops before the instruction.
    output logic        reg_valid,
    output logic        reg_write,
    output logic        reg_vector,
    output logic [12:0] reg_at,
    output logic [15:0] reg_data,
    output logic [1:0]  reg_bytes,
    output logic        reg_ask,     // a write that must not go to the queue of the writes
    input  logic        reg_done,
    input  logic        reg_error,
    input  logic [15:0] reg_answer,
    input  logic [2:0]  request,     // the highest level of the interrupts that wait
    // The PS changed a line of the memory, while the core is stopped or waits for a register.
    input  logic        forget,
    input  logic [21:5] forget_at,
    // The memory: a line is 4 words of 64 bits. `write_idle`: each write has its answer.
    output logic        read,
    output logic [21:5] read_at,
    input  logic        read_ready,
    input  logic        data_valid,
    input  logic [63:0] data,
    output logic        write,
    output logic [21:1] write_at,
    output logic [15:0] write_data,
    output logic [1:0]  write_bytes,
    input  logic        write_ready,
    input  logic        write_idle,
    output view_t       view,        // for the front panel
    // After the end of each instruction: the registers and the PC.
    output logic [1:0]  record,      // how many ended
    output logic        record_interrupt,
    output logic [15:0][15:0] record_registers,
    output logic [15:0] record_ps,
    output logic [15:0] record_pc,
    output logic [15:0] record_fps,
    output logic [5:0][63:0] record_ac
);
  localparam int TOP = 4 + SET_BITS;  // the highest bit of an address that selects a set
  localparam int ALUQ = 6, LOADQ = 6, ADDRESSQ = 6, DATAQ = 6;

  // ---------------------------------------------------------------- the state of the machine
  logic [15:0] registers[16];
  flags_t flags;
  logic [15:0] pc;
  status_t status;
  logic relocate;  // MMR0 bit 0
  logic page_traps, mmr0_plain;  // MMR0 bit 9, and the bits 15 to 12 and 8 are off
  logic [2:0] spaces;  // MMR3 bits 2 to 0: a D space for the kernel, the supervisor, the user
  logic wide;  // addresses of 22 bits, else 18
  logic [15:0] memory_top;
  logic [15:0] stack_limit;  // the first address that needs no trap
  logic [63:0] written, accessed;  // W and A of the pages
  logic [63:0] new_pages;  // the program wrote their registers
  assign changed = new_pages != '0;
  (* ram_style = "distributed" *) logic [15:0] page_base[64];
  (* ram_style = "distributed" *) rule_t page_rule[64];

  // The clear of the tags and of the banks after a reset.
  logic clearing;
  logic [SET_BITS-1:0] clear_at;

  typedef enum logic [1:0] {S_STOPPED, S_RUN, S_ENDS} state_e;
  state_e state;

  // ------------------------------------------------------------- the signals between stages
  logic flush;       // everything in the window goes away
  logic redirect_q, late_q;
  logic late_next;  // a branch that is not in the table of targets starts the front end again
  logic [1:0] r_go;
  logic [15:0] r_next[2];
  logic x_any, x_first;  // a wrong branch in X; the second ALU has the older one
  logic [15:0] x_target[2];
  logic [15:0] redirect_pc, late_pc;
  logic wrong_valid;  // a wrong branch waits for its end
  num_t wrong_num;
  logic [15:0] wrong_pc;
  logic start_run;
  assign start_run = state == S_STOPPED && run && stopped;

  wake_t wake[BANKS], write_x[BANKS], write_q[BANKS];
  logic [15:0] result[BANKS], result_q[BANKS];
  flags_t x_flags[2], x_flags_q[2];

  // A stage uses these before the part of the file that makes them.
  // Two copies of kb11_eis.sv take the instructions in turn. An instruction of the floating point that uses one
  // is alone: kb11_fpu.sv does not know which one it is.
  logic eis_busy;
  logic [1:0] unit_busy, unit_hold;
  logic unit_next, unit_now, unit_fp;  // for the next instruction, of the last one, of the floating point
  logic fp_alone, r_fp_unit;  // the last instruction with a unit is one of the floating point; that in R is
  logic [1:0] r_unit, q_unit;
  logic x_taken[2], x_wrong[2], x_ok[2];
  logic m_error, m_unknown, m_hit0, m_hit1, m_ok, m_miss, m_any, m_forward;
  logic m_many;
  logic [STORES-1:0] m_same, m_covers;
  logic [STORES-1:0] s_covered, s_keeps, xa_covered;
  logic check_q;
  ring_t check_at;
  ring_t s_end_next;
  logic [1:0] c_store;
  logic i_busy;
  logic miss_alive, miss_answer;
  logic [LOADQ-1:0] miss_from;
  logic [4:1] miss_want;
  num_t miss_num;
  typedef enum logic [1:0] {REG_NO, REG_HERE, REG_AWAY} reg_e;
  reg_e reg_state;
  logic [LOADQ-1:0] wait_reg, reg_from;
  logic [12:0] reg_load_at[LOADQ];
  num_t reg_load_num[LOADQ];
  logic [1:0] reg_load_kind[LOADQ];
  logic reg_ends, reg_bad, reg_quiet, reg_oldest, reg_store, reg_did, reg_changed, page_write, reg_waits;
  logic reg_checked, reg_new;  // the write is done, and its effect on the instructions after it is known
  logic reg_is_ps;
  logic [STORES-1:0] s_valid;
  logic [STORES-1:0] s_page_waits;  // a store that writes, or can write, a register of a page
  logic [STORES-1:0] s_ps_waits;    // a store to the PS at a fixed address
  num_t reg_num;
  logic [5:0] reg_page, page_clear_at;
  logic page_clear;
  logic [15:0] reg_word, page_pdr;
  logic [4:0] s_at, s_at1;
  logic fp_full, fp_empty, fp_busy, fp_quiet, fp_done, fp_fail, fp_claim_end;
  fp_part_t fp_part;
  logic [15:0] fp_words[4], fp_result, fps;
  logic m_own_q;  // the load of the clock before has the place of a word of kb11_fpu.sv
  logic fp_give;
  ring_t fp_give_store;
  num_t fp_give_num;
  logic [1:0] fp_give_back;
  flags_t fp_flags;
  logic [31:0] eis_register;

  num_t head, tail, safe, safe_end;
  logic window_empty;
  logic fence, fence_code, fence_go, code_seen, new_seen, safe_here, at_limit;
  logic c_flush, c_go;  // all in the core starts again, or only what comes after a new state
  assign window_empty = head == tail;

  typedef struct packed {
    logic        last;
    logic        load_change;
    name_t       load_base;
    logic        store_change;
    name_t       store_base;
    logic        write;
    name_t       write_name;
    logic [1:0]  write_bank;
    logic        write_nzv, write_c;
    logic [1:0]  flag_bank;
    logic        store;
    special_e    special;
    logic [2:0]  level;
    logic        flow, condition, taken, fresh;
    logic        gone;  // the table of targets has a branch here, and there is none
    logic [1:0]  counter;
    logic [15:0] follow;
    logic [15:0] next;
    logic [11:0] path;
    logic [TRAIL-1:0] trail;
    logic        indirect;
    link_e       link;
  } ended_t;  // what the end of a place needs
  typedef struct packed {
    logic        taken;
    logic [15:0] next;
    logic [15:0] other;  // the other target of a condition, or the return address of a call
    path_t       path;
    link_e       link;
  } branch_t;

  // --------------------------------------------------------------------------- the front end
  logic f_take, f_busy, go, go_q;
  logic [1:0] f_valid, f_error, f_counter[2], f_likely;
  logic [15:0] f_word[2][3], f_pc[2], f_follow[2], f_guess[2], go_pc;
  need_t f_need[2];
  logic [1:0] f_one;
  logic f_view_valid;
  logic [21:0] f_view_pa;
  logic [15:0] f_view_pc, f_view_word;
  logic code_wait;  // the stores must be in the memory before the next fetch
  logic front_idle;
  logic [5:0] f_page_at[4];
  page_t f_page[4];
  always_comb for (int k = 0; k < 4; k++) f_page[k] = '{page_rule[f_page_at[k]], page_base[f_page_at[k]]};
  logic learn, learn_condition, learn_taken, learn_new, learn_gone;
  logic [15:0] learn_pc, learn_target;
  logic [1:0] learn_counter;
  logic look_hit, look_busy, code_remove, i_in_line;
  logic [21:5] look_at;
  logic [21:5] code_remove_at;
  logic i_read, m_read, i_waits, i_quiet, drain_done;
  logic [21:5] i_read_at, m_read_at;
  path_t f_path[2], ended_path, redirect_path, late_path, go_path;
  link_e redirect_link, late_link, go_link;
  logic redirect_taken, late_taken, go_push;
  logic [15:0] redirect_return, late_return, go_return;
  logic m_busy;
  // The places that end in this clock, the first one with a branch, and what the end needs.
  logic [1:0] c_valid, ends;
  ended_t c_ended[2];
  logic c_flow, c_trap;

  logic [2:0] f_map;  // a change of the mode starts the front end again, but not in the next clock
  always_ff @(posedge clk) f_map <= pages_of(status.mode, 1'b0, relocate, spaces);
  kb11_fetch #(
      .SET_BITS(SET_BITS),
      .WIDTH(WIDTH)
  ) fetch (
      .clk(clk),
      .reset(reset),
      .go(go),
      .go_pc(go_pc),
      .early(x_any && !flush || late_next),
      .early_pc(x_any ? x_target[x_first] : r_next[r_go[1]]),
      .go_path(go_path),
      .go_push(go_push),
      .go_push_r5(go_link == LINK_PUSH_R5),
      .go_return(go_return),
      .hold(code_wait),
      .halt(state != S_RUN),
      .busy(f_busy),
      .idle(front_idle),
      .waits(i_waits),
      .quiet(i_quiet),
      .in_line(i_in_line),
      .flushed(flush),
      .stored(drain_done),
      .stored_at(code_remove_at),
      .map(f_map),
      .wide(wide),
      .page_at(f_page_at),
      .page(f_page),
      .memory_top(memory_top),
      .valid(f_valid),
      .word(f_word),
      .need(f_need),
      .one(f_one),
      .pc(f_pc),
      .follow(f_follow),
      .guess(f_guess),
      .counter(f_counter),
      .likely(f_likely),
      .path(f_path),
      .error(f_error),
      .take(f_take),
      .learn(learn),
      .learn_pc(learn_pc),
      .learn_condition(learn_condition),
      .learn_taken(learn_taken),
      .learn_new(learn_new),
      .learn_gone(learn_gone),
      .learn_counter(learn_counter),
      .learn_target(learn_target),
      .learn_path(c_ended[c_flow].path),
      .learn_trail(c_ended[c_flow].trail),
      .learn_wrong(c_wrong[c_flow]),
      .learn_indirect(c_ended[c_flow].indirect),
      .learn_link(c_ended[c_flow].link),
      .ended_path(ended_path),
      .view_valid(f_view_valid),
      .view_pa(f_view_pa),
      .view_pc(f_view_pc),
      .view_word(f_view_word),
      .look_at(look_at),
      .look_hit(look_hit),
      .look_busy(look_busy),
      .remove(code_remove || forget),
      .remove_at(forget ? forget_at : code_remove_at),
      .read(i_read),
      .read_at(i_read_at),
      .read_ready(read_ready),
      .data_valid(data_valid && !m_busy),
      .data(data)
  );
  assign go = redirect_q || late_q || go_q || start_run;
  assign go_pc = redirect_q ? redirect_pc : late_q ? late_pc : pc;
  // The path after a wrong guess.
  assign go_link = redirect_q ? redirect_link : late_link;
  assign go_return = redirect_q ? redirect_return : late_return;
  assign go_push = (redirect_q || late_q) && go_link inside {LINK_PUSH_PC, LINK_PUSH_R5};
  always_comb
    if (redirect_q) go_path = path_after(redirect_path, redirect_taken, redirect_pc, redirect_link);
    else if (late_q) go_path = path_after(late_path, late_taken, late_pc, late_link);
    else go_path = ended_path;

  // ----------------------------------------------------------------------- K: the places
  // Two instructions come together, and leave before the next two come. In each clock, the
  // first one that is not done gives one place. If this is its last one, the next instruction
  // also gives one.
  logic [1:0] k_valid, k_error, r_valid, k_ends, k_waits_ps;
  logic r_ready, r_fire;
  logic [15:0] k_word[2][3], k_pc[2], k_follow[2], k_guess[2], k_store_data[2];
  logic [1:0] k_counter[2], k_likely;
  need_t k_need[2];
  place_t k_place[2];
  path_t k_path[2];
  logic k_at, k_begun;  // the instruction that gives a place, and if it gave one before
  logic k_last, k_done, k_go, k_pair, k_stop;
  logic k_end;  // a trap or a return has left: no instruction comes after it
  logic [15:0] new_ps;
  // The pushes of a trap need the new PS, and also the old flags: all before them is done.
  // If an interrupt waits, no new instruction leaves this stage. When the core is empty, the
  // interrupt comes. After SPL, one more instruction comes first.
  logic k_interrupt, k_waits, k_empty, k_take, interrupt_waits;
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
  assign k_at = !k_valid[0];
  always_comb
    for (int i = 0; i < 2; i++) begin
      k_is_fp[i] = k_word[i][0][15:12] == 4'hf;
      f_is_fp[i] = f_word[i][0][15:12] == 4'hf && !f_error[i];
      f_mode[i] = f_is_fp[i] && f_word[i][0][11:8] == 4'h0;
    end
  assign k_last = k_one[k_at];
  assign k_empty = state == S_RUN && window_empty && c_valid == '0 && r_valid == '0 && !go && !flush && !fence;
  // The instructions behind an SPL that lets an interrupt come leave this stage before its end.
  // So this stage knows it: one instruction, and then none until the core is empty.
  typedef enum logic [1:0] {SPL_NO, SPL_ONE, SPL_STOP} spl_e;
  spl_e k_spl;
  logic [1:0] k_opens;  // the instruction is such an SPL
  always_comb for (int i = 0; i < 2; i++)
    k_opens[i] = k_word[i][0][15:3] == 13'o00023 && status.mode == 2'd0 && request > k_word[i][0][2:0];
  assign k_waits = (interrupt_waits && !(k_empty && after_spl) || k_spl == SPL_STOP) && !k_interrupt && !k_begun;
  assign k_take = k_empty && !k_begun && !k_interrupt && !after_spl && !at_limit && request > status.level;
  assign k_go = k_valid != '0 && r_ready && !k_waits && !k_fp[k_at] &&
      !(k_previous[k_at] && !k_begun && k_ps_ahead) && !(k_waits_ps[k_at] && !(
      r_valid == '0 && safe == tail && head == safe_end && c_valid == '0));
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
  assign f_take = (k_valid == '0 || k_done) && !k_interrupt;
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
        .interrupt(k_interrupt),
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
  typedef struct packed {
    place_t      place;
    logic [15:0] store_data, follow, guess;
    logic [1:0]  counter;
    path_t       path;
    logic        names_ps;
    logic        likely;  // the guess for a branch with a condition
  } step_t;
  step_t k_step[2], r_step[2], spare[2];
  assign k_ps_ahead = r_valid[0] && r_step[0].names_ps || r_valid[1] && r_step[1].names_ps ||
      spare_valid[0] && spare[0].names_ps || spare_valid[1] && spare[1].names_ps || (s_ps_waits & s_valid) != '0;
  place_t r_place[2];
  path_t r_path[2];
  logic [15:0] r_follow[2], r_guess[2], r_store_data[2];
  logic [1:0] r_counter[2];
  assign r_ready = spare_valid == '0;
  always_comb
    for (int i = 0; i < 2; i++) begin
      logic from;
      from = i == 1 || k_at;
      k_step[i] = '{k_place[from], k_store_data[from], k_follow[from], k_guess[from], k_counter[from], k_path[from],
                    k_names_ps[from], k_likely[from]};
      r_place[i] = r_step[i].place;
      r_store_data[i] = r_step[i].store_data;
      r_follow[i] = r_step[i].follow;
      r_guess[i] = r_step[i].guess;
      r_counter[i] = r_step[i].counter;
      r_path[i] = r_step[i].path;
    end
  always_ff @(posedge clk) begin
    if (f_take) begin
      k_valid <= f_valid;
      k_error <= f_error;
      k_word <= f_word;
      k_need <= f_need;
      k_one <= f_one;
      k_pc <= f_pc;
      k_follow <= f_follow;
      k_guess <= f_guess;
      k_counter <= f_counter;
      k_likely <= f_likely;
      k_path <= f_path;
      k_begun <= 1'b0;
      for (int i = 0; i < 2; i++) begin
        // If no instruction before can change the modes, the places are known at once.
        k_fp[i] <= f_is_fp[i] && (k_modes_old || (k_valid & k_mode) != '0 || i == 1 && f_mode[0]);
        k_mode[i] <= f_mode[i];
        k_first[i] <= f_need[i][4];
        if (f_is_fp[i]) begin
          fp_shape_t s;
          s = fp_shape(f_word[i][0], k_double, k_long);
          k_need[i] <= fp_need(s);
          k_one[i] <= is_last(fp_need(s));
          k_first[i] <= f_mode[i] || s.pair || s.result;
        end
        k_previous[i] <= f_word[i][0][14:6] inside {9'o065, 9'o066};
        // An address relative to the PC can also be that of the PS. The sum would be too late here.
        k_names_ps[i] <= f_word[i][1] == 16'o177776 || f_word[i][2] == 16'o177776 || f_word[i][0][5:0] == 6'o67;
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
    if (k_take) begin
      k_interrupt <= 1'b1;
      k_valid <= '0;
    end
    // An interrupt is IOT with another vector.
    if (reg_vector && reg_done) begin
      k_valid <= 2'b01;
      k_error <= '0;
      k_word[0][0] <= 16'o4;
      {k_fp, k_previous} <= '0;
      k_need[0] <= FOR_TRAP;
      k_one[0] <= 1'b0;
      k_follow[0] <= pc;
      vector <= reg_answer;
    end
    if (k_modes_old && fp_empty && r_valid == '0 && spare_valid == '0 && !wrong_valid && !flush) begin
      {k_double, k_long} <= fps[7:6];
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
    if (k_spl == SPL_STOP && k_empty || state != S_RUN || reset) k_spl <= SPL_NO;
    // After a trap or a return, the core starts at the new PC.
    if (k_end || k_stop) {k_end, k_valid} <= 3'b100;
    if (r_valid == '0 || r_fire) begin
      r_valid <= r_ready ? {k_go && k_pair, k_go} : spare_valid;
      r_step <= r_ready ? k_step : spare;
      spare_valid <= '0;
    end else if (r_ready) begin
      spare_valid <= {k_go && k_pair, k_go};
    end
    if (r_ready) spare <= k_step;
    if (go || state != S_RUN || reset) {k_valid, k_begun, k_end, k_interrupt, r_valid, spare_valid} <= '0;
    if (reset) interrupt_waits <= 1'b0;
  end

  // -------------------------------------------------------------------------- R: the tags
  // Two places come in each clock, with numbers that follow each other. So one memory has the
  // even numbers, and another one the odd ones: each has one write port.
  logic [WINDOW-1:0] last_of, bad, code_of, register_of, trap_of, return_of, wait_alu, wait_load, wait_address, wait_data;
  logic [WINDOW-1:0] busy[BANKS];

  tag_t rat[NAMES];
  logic lane;  // the next ALU
  logic [1:0] r_lane;  // the places that leave R, and their ALUs
  num_t r_num[2];
  tag_t r_alu[2], r_load[2], r_load_base[2], r_store_base[2], r_write[2];
  tag_t r_a[2], r_b[2], r_c[2], r_at_load[2], r_at_store[2], r_data[2];
  logic [1:0] r_taken, r_late;
  logic r_flags_ok;
  logic window_room, ring_room;
  logic [15:0] r_other[2];
  ended_t r_ended[2];
  branch_t r_branch[2];
  ring_t r_store[2];
  localparam tag_t READY = '{done: 1'b1, bank: 3'd0, num: 6'd0};

  // The stores that wait, in a ring. The first ones are of instructions that ended.
  logic [STORES-1:0] s_ended, s_address, s_has_data, s_byte, s_code, s_unknown, s_register;
  logic [STORES-1:0] s_older[STORES];
  logic [21:0] s_pa[STORES];
  logic [15:0] s_data[STORES];
  logic [STORES-1:0] s_fp, s_given;  // kb11_fpu.sv gives the data: at all, and in this clock
  logic [1:0] s_fp_at[STORES];
  always_comb for (int k = 0; k < STORES; k++) s_given[k] = fp_give && fp_give_store - ring_t'(k) <= ring_t'(fp_give_back);
  logic [5:0] s_page[STORES];
  num_t s_num[STORES];
  ring_t s_tail, s_end, s_drain, s_check;
  logic s_free;
  ring_t s_free_at;
  logic [STORES-1:0] s_freed;
  assign s_freed = s_free ? STORES'(1) << s_free_at : '0;

  typedef struct packed {
    logic  valid;
    ring_t at;
  } store_wake_t;
  store_wake_t store_wake[2];
  function automatic logic [STORES-1:0] still(input logic [STORES-1:0] s, input store_wake_t w[2]);
    for (int k = 0; k < STORES; k++)
      still[k] = s[k] && !(w[0].valid && w[0].at == ring_t'(k)) && !(w[1].valid && w[1].at == ring_t'(k));
  endfunction

  // The tag of a name for the place 1: the place 0 can write it.
  function automatic tag_t tag_of(input name_t n, input logic second);
    tag_of = rat[n];
    if (second) begin
      if (r_place[0].load && r_place[0].load_at.change && r_place[0].load_at.base == n)
        tag_of = r_load_base[0];
      if (r_place[0].store && r_place[0].store_at.change && !r_place[0].rmw && r_place[0].store_at.base == n)
        tag_of = r_store_base[0];
      if ((r_place[0].write || r_place[0].write_load) && r_place[0].write_name == n) tag_of = r_write[0];
      if (r_place[0].write_nzv && n == N_NZV || r_place[0].write_c && n == N_C)
        tag_of = r_place[0].alu ? r_alu[0] : r_load[0];
    end
  endfunction
  // No two places of the window have the same number of 5 bits. Both limits are those of the
  // clock before, in which two places could come.
  always_ff @(posedge clk) begin
    window_room <= tail - head <= num_t'(WINDOW - 4) && !reset;
    ring_room <= !s_valid[s_tail+ring_t'(3)] && !reset;
  end
  assign r_num = '{tail, tail + 6'd1};
  assign r_store = '{s_tail, s_tail + ring_t'(r_place[0].store)};
  assign r_lane = {lane ^ r_place[0].alu, lane};
  // BHI and BLOS read both names of the flags through one tag. As the second place, they come
  // after an instruction that writes both (`k_flags`).
  assign r_flags_ok = !(r_place[0].needs_nzv && r_place[0].needs_c) || rat[N_NZV] == rat[N_C] ||
      rat[N_NZV].done && rat[N_C].done;
  always_comb begin
    for (int i = 0; i < 2; i++) begin
      place_t p;
      p = r_place[i];
      r_alu[i] = '{1'b0, {2'd0, r_lane[i]}, r_num[i]};
      r_load[i] = '{1'b0, 3'(B_LOAD), r_num[i]};
      r_load_base[i] = '{1'b0, 3'(B_LOAD_BASE), r_num[i]};
      r_store_base[i] = '{1'b0, 3'(B_STORE_BASE), r_num[i]};
      r_write[i] = p.alu && !p.write_load ? r_alu[i] : r_load[i];
      // The source has its value before the destination changes a register. The destination
      // and the address of the store see the change of the load.
      r_at_load[i] = p.load_at.based ? tag_of(p.load_at.base, i == 1) : READY;
      r_a[i] = p.a == FROM_NAME ? tag_of(p.a_name, i == 1) : p.a == FROM_LOAD ? r_load[i] : READY;
      r_b[i] = p.b == FROM_NAME ? tag_of(p.b_name, i == 1) : p.b == FROM_LOAD ? r_load[i] : READY;
      r_at_store[i] = p.store_at.based ? tag_of(p.store_at.base, i == 1) : READY;
      if (p.load && p.load_at.change) begin
        if (p.b == FROM_NAME && p.b_name == p.load_at.base) r_b[i] = r_load_base[i];
        if (p.store_at.based && p.store_at.base == p.load_at.base) r_at_store[i] = r_load_base[i];
      end
      r_c[i] = p.needs_nzv ? tag_of(N_NZV, i == 1) : p.needs_c ? tag_of(N_C, i == 1) : READY;
      unique case (p.data)
        FROM_NONE: r_data[i] = r_alu[i];
        FROM_LOAD: r_data[i] = r_load[i];
        FROM_NAME: r_data[i] = tag_of(p.data_name, i == 1);
        default:   r_data[i] = READY;
      endcase

      // The next address: the front end has a guess, and here a direct target is known.
      r_taken[i] = p.flow == FLOW_CONDITION && r_step[i].likely;
      unique case (p.flow)
        FLOW_NONE:      r_next[i] = r_follow[i];
        FLOW_DIRECT:    r_next[i] = p.target;
        FLOW_CONDITION: r_next[i] = r_taken[i] ? p.target : r_follow[i];
        default:        r_next[i] = r_guess[i];
      endcase
      r_other[i] = r_taken[i] || p.flow == FLOW_JUMP ? r_follow[i] : p.target;
      r_late[i] = p.last && !p.stop && r_next[i] != r_guess[i] && !(p.special inside {DO_TRAP, DO_RETURN});
      r_ended[i] = '{
          last: p.last,
          load_change: p.load && p.load_at.change,
          load_base: p.load_at.base,
          store_change: p.store && p.store_at.change && !p.rmw,
          store_base: p.store_at.base,
          write: (p.write || p.write_load) && !p.write_name[4],
          write_name: p.write_name,
          write_bank: r_write[i].bank[1:0],
          write_nzv: p.write_nzv,
          write_c: p.write_c,
          flag_bank: p.alu ? r_alu[i].bank[1:0] : 2'(B_LOAD),
          store: p.store,
          special: p.special,
          level: p.target[2:0],
          flow: p.flow != FLOW_NONE || r_late[i],
          condition: p.flow == FLOW_CONDITION,
          taken: r_taken[i],
          fresh: r_late[i],
          gone: p.flow == FLOW_NONE,
          counter: r_counter[i],
          follow: r_follow[i],
          next: r_next[i],
          path: r_path[i].older,
          trail: r_path[i].trail,
          indirect: p.flow == FLOW_JUMP,
          link: p.link
      };
      r_branch[i] = '{r_taken[i], r_next[i], r_other[i], r_path[i], p.link};
    end
  end

  // Both places leave together. If the guess after the first one was wrong, the second one is
  // not of the program.
  logic q_fire;
  logic [1:0] q_valid;
  assign r_fire = r_valid[0] && state == S_RUN && !go && !wrong_valid && !flush && window_room &&
      ring_room && r_flags_ok && (q_valid == '0 || q_fire) &&
      !(r_place[0].eis && eis_busy) && !((r_place[0].fp || r_valid[1] && r_place[1].fp) && fp_full);
  assign r_go = {r_fire && r_valid[1] && !r_late[0], r_fire};
  assign late_next = r_fire && r_late[r_go[1]] && !redirect_q && !flush;

  // ------------------------------------------------------------------------- Q: the queues
  place_t q_place[2];
  num_t q_num[2];
  logic [1:0] q_lane;
  ring_t q_store[2];
  logic [STORES-1:0] q_older[2], q_unknown[2];
  tag_t q_a[2], q_b[2], q_c[2], q_at_load[2], q_at_store[2], q_data[2];
  logic alu_full[2];
  logic [1:0] load_full, address_full, data_full;

  function automatic logic is_ready(input tag_t t, input logic [WINDOW-1:0] waits[BANKS],
                                    input wake_t w[BANKS]);
    is_ready = t.done;
    for (int b = 0; b < BANKS; b++)
      if (t.bank == 3'(b) && (!waits[b][t.num[4:0]] || w[b].valid && w[b].num == t.num))
        is_ready = 1'b1;
  endfunction

  // The parts of each kind. The first part of a queue comes from the place `*_from`, and the
  // second one from the place 1.
  logic [1:0] q_alu, q_load, q_address, q_word, q_put;
  logic load_from, address_from, word_from;
  always_comb
    for (int i = 0; i < 2; i++) begin
      q_alu[i] = q_valid[i] && q_place[i].alu;
      q_load[i] = q_valid[i] && q_place[i].load;
      q_address[i] = q_valid[i] && q_place[i].store && !q_place[i].rmw;
      q_word[i] = q_valid[i] && q_place[i].store && q_place[i].data != FROM_IMM && !q_place[i].fp_gives;
    end
  assign load_from = !q_load[0];
  assign address_from = !q_address[0];
  assign word_from = !q_word[0];
  assign q_fire = q_valid != '0 && !(q_alu[0] && alu_full[q_lane[0]]) && !(q_alu[1] && alu_full[q_lane[1]]) &&
      !(q_load != '0 && load_full[0]) && !(q_load == '1 && load_full[1]) &&
      !(q_address != '0 && address_full[0]) && !(q_address == '1 && address_full[1]) &&
      !(q_word != '0 && data_full[0]) && !(q_word == '1 && data_full[1]);
  assign q_put = {2{q_fire && !redirect_q}};

  always_ff @(posedge clk) begin
    late_q <= 1'b0;
    if (q_fire) q_valid <= '0;
    for (int i = 0; i < 2; i++) begin
      q_older[i] <= q_older[i] & ~s_freed;
      q_unknown[i] <= still(q_unknown[i], store_wake);
    end
    for (int b = 0; b < BANKS; b++) if (wake[b].valid) busy[b][wake[b].num[4:0]] <= 1'b0;
    s_unknown <= still(s_unknown, store_wake);
    // The numbers at `tail` are free if the window has room, so the other decisions of R are not necessary.
    // But a number has the same bit as the number 32 before it, and a place that waits in Q can have that
    // one as a source. So the bits change only when the places in Q leave.
    if (window_room && (q_valid == '0 || q_fire))
      for (int i = 0; i < 2; i++) begin
        if (r_place[i].alu) busy[{2'd0, r_lane[i]}][r_num[i][4:0]] <= 1'b1;
        if (r_place[i].load) begin
          busy[B_LOAD][r_num[i][4:0]] <= 1'b1;
          busy[B_LOAD_BASE][r_num[i][4:0]] <= 1'b1;
        end
        if (r_place[i].store) busy[B_STORE_BASE][r_num[i][4:0]] <= 1'b1;
      end
    if (r_fire) begin
      for (int i = 0; i < 2; i++) begin
        q_valid[i] <= r_go[i] && !r_place[i].stop && (r_place[i].alu || r_place[i].load || r_place[i].store);
        if (r_go[i]) begin
          if (r_place[i].store) s_unknown[r_store[i]] <= 1'b1;
        end
      end
      q_place <= r_place;
      q_unit <= r_unit;
      q_num <= r_num;
      q_lane <= r_lane;
      q_store <= r_store;
      q_older[0] <= s_valid & ~s_freed;
      q_older[1] <= s_valid & ~s_freed | (r_place[0].store ? STORES'(1) << r_store[0] : '0);
      q_unknown[0] <= still(s_unknown, store_wake);
      q_unknown[1] <= still(s_unknown, store_wake) | (r_place[0].store ? STORES'(1) << r_store[0] : '0);
      q_a <= r_a;
      q_b <= r_b;
      q_c <= r_c;
      q_at_load <= r_at_load;
      q_at_store <= r_at_store;
      q_data <= r_data;
      tail <= tail + 6'(r_go[0]) + 6'(r_go[1]);
      s_tail <= s_tail + ring_t'(r_place[0].store) + ring_t'(r_go[1] && r_place[1].store);
      lane <= lane ^ r_place[0].alu ^ (r_go[1] && r_place[1].alu);
      // The last place that leaves can go to another address than the front end.
      late_q <= r_late[r_go[1]];
      late_pc <= r_next[r_go[1]];
      late_path <= r_path[r_go[1]];
      late_link <= r_place[r_go[1]].link;
      late_return <= r_follow[r_go[1]];
      late_taken <= r_place[r_go[1]].flow inside {FLOW_DIRECT, FLOW_JUMP} || r_taken[r_go[1]];
    end
    if (redirect_q || flush) {q_valid, late_q} <= '0;
    if (flush) begin
      s_unknown <= '0;
      s_tail <= s_end_next;
    end
    if (reset) begin
      {q_valid, late_q, lane} <= '0;
      tail <= '0;
      s_tail <= '0;
      s_unknown <= '0;
    end
  end

  // What the end of a place and its branch need, for the even and the odd numbers.
  ended_t h_ended[2];
  branch_t g_branch[2];
  // If the window has room, the places at `tail` are free. So a write there needs no decision of R.
  for (genvar b = 0; b < 2; b++) begin : g_half
    (* ram_style = "distributed" *) logic [$bits(ended_t)-1:0] ended[WINDOW/2];
    (* ram_style = "distributed" *) logic [$bits(branch_t)-1:0] branches[WINDOW/2];
    logic from;  // the place with a number of this half
    logic [3:0] put_at;
    num_t end_at;
    ended_t end_word;
    branch_t word[2];
    logic [$bits(ended_t)-1:0] put_ended;
    logic [$bits(branch_t)-1:0] put_branch;
    assign from = tail[0] ^ 1'(b);
    assign put_at = r_num[from][4:1];
    assign put_ended = r_ended[from];
    assign put_branch = r_branch[from];
    assign end_at = head + 6'(head[0] ^ 1'(b));
    assign end_word = ended[end_at[4:1]];
    always_comb for (int g = 0; g < 2; g++) word[g] = branches[g_part[g].num[4:1]];
    always_ff @(posedge clk) if (window_room) ended[put_at] <= put_ended;
    always_ff @(posedge clk) if (window_room) branches[put_at] <= put_branch;
  end
  always_comb begin
    ended_t word[2];
    word = '{g_half[0].end_word, g_half[1].end_word};
    h_ended = '{word[head[0]], word[!head[0]]};
    for (int g = 0; g < 2; g++) g_branch[g] = g_part[g].num[0] ? g_half[1].word[g] : g_half[0].word[g];
  end

  // The table of the names. When a place ends, its results go to the registers.
  always_ff @(posedge clk) begin
    for (int n = 0; n < NAMES; n++)
      if (!rat[n].done && (ends[0] && rat[n].num == head || ends[1] && rat[n].num == head + 6'd1))
        rat[n] <= '{1'b1, 3'd0, 6'(n)};
    // After a write of the PS, its flags are in the registers.
    if (reg_ends && reg_write && !reg_bad && reg_state == REG_HERE && reg_is_ps && reg_bytes[0]) begin
      if (!rat[N_NZV].done && rat[N_NZV].num == safe) rat[N_NZV] <= '{1'b1, 3'd0, 6'(N_NZV)};
      if (!rat[N_C].done && rat[N_C].num == safe) rat[N_C] <= '{1'b1, 3'd0, 6'(N_C)};
    end
    for (int i = 0; i < 2; i++) begin
      if (r_go[i]) begin
        if (r_place[i].load && r_place[i].load_at.change) rat[r_place[i].load_at.base] <= r_load_base[i];
        if (r_place[i].store && r_place[i].store_at.change && !r_place[i].rmw)
          rat[r_place[i].store_at.base] <= r_store_base[i];
        if (r_place[i].write || r_place[i].write_load) rat[r_place[i].write_name] <= r_write[i];
        if (r_place[i].write_nzv) rat[N_NZV] <= r_place[i].alu ? r_alu[i] : r_load[i];
        if (r_place[i].write_c) rat[N_C] <= r_place[i].alu ? r_alu[i] : r_load[i];
      end
    end
    if (flush || reset) for (int n = 0; n < NAMES; n++) rat[n] <= '{1'b1, 3'd0, 6'(n)};
  end

  // A store to the PS changes the flags, but only its ALU part is in the table of the names. So a
  // place that needs a flag from before the end of such a store has a wrong one. `since_nzv` and
  // `since_c`: no place after the last store to the PS gives the flag. The place that reads it then
  // gets a mark (`flags_old`). If there is a mark at the write of the PS, all after it starts again.
  logic since_nzv, since_c;
  num_t since_num;
  logic [WINDOW-1:0] flags_old;
  logic [1:0] r_to_ps, r_flags_old;
  always_comb begin
    logic nzv, c;
    {nzv, c} = {since_nzv, since_c};
    for (int i = 0; i < 2; i++) begin
      r_to_ps[i] = r_place[i].store && is_fixed_register(r_place[i].store_at) &&
          r_place[i].store_at.number[12:1] == PS_AT[12:1];
      r_flags_old[i] = r_place[i].needs_nzv && nzv || r_place[i].needs_c && c;
      if (r_place[i].write_nzv) nzv = 1'b0;
      if (r_place[i].write_c) c = 1'b0;
      if (r_to_ps[i]) {nzv, c} = '1;
    end
  end
  always_ff @(posedge clk) begin
    if (reg_ends && reg_write && !reg_vector && since_num == safe) {since_nzv, since_c} <= '0;
    for (int i = 0; i < 2; i++) if (r_go[i]) begin
      flags_old[r_num[i][4:0]] <= r_flags_old[i];
      if (r_place[i].write_nzv) since_nzv <= 1'b0;
      if (r_place[i].write_c) since_c <= 1'b0;
      if (r_to_ps[i]) begin
        {since_nzv, since_c} <= '1;
        since_num <= r_num[i];
      end
    end
    if (flush || reset) {since_nzv, since_c, flags_old} <= '0;
  end
  // The pages of the current mode with words that the front end read.
  logic [7:0] code_pages;
  always_ff @(posedge clk) begin
    if (flush && c_go || state == S_STOPPED) code_pages <= '0;
    code_pages[f_page_at[0][2:0]] <= 1'b1;
    code_pages[f_page_at[1][2:0]] <= 1'b1;
  end
  logic [1:0] reg_kind;  // a write of the PS, a write of a register of a page
  logic reg_mode, reg_flags, reg_all;
  logic [2:0] reg_at_map, reg_at_page;
  assign {reg_at_map, reg_at_page} = page_of_register(reg_at);

  // The new PC and PS of a trap or of a return, when their loads are done.
  logic [15:0] new_pc;
  num_t new_pc_num, new_ps_num;
  logic new_pc_waits, new_ps_waits;
  status_t returned, new_status;  // the PS after a return, and after either
  always_ff @(posedge clk) begin
    if (write_q[B_LOAD].valid) begin
      if (new_pc_waits && write_q[B_LOAD].num == new_pc_num) begin
        new_pc <= result_q[B_LOAD];
        new_pc_waits <= 1'b0;
      end
      if (new_ps_waits && write_q[B_LOAD].num == new_ps_num) begin
        new_ps <= result_q[B_LOAD];
        new_ps_waits <= 1'b0;
      end
    end
    for (int i = 0; i < 2; i++) begin
      if (r_go[i] && r_place[i].new_pc) {new_pc_waits, new_pc_num} <= {1'b1, r_num[i]};
      if (r_go[i] && r_place[i].new_ps) {new_ps_waits, new_ps_num} <= {1'b1, r_num[i]};
    end
    if (flush || reset) {new_pc_waits, new_ps_waits} <= '0;
  end
  always_comb begin
    returned = status_of(new_ps);
    // Outside of the kernel mode, RTI cannot change the level or give more rights.
    if (status.mode != 2'd0) begin
      returned.mode |= status.mode;
      returned.previous |= status.previous;
      returned.set |= status.set;
      returned.level = status.level;
    end
    new_status = returned;
    if (c_trap) begin
      new_status = status_of(new_ps);
      new_status.previous = status.mode;
    end
  end

  // MUL, DIV, ASH and ASHC.
  logic [31:0] unit_pair[2];
  logic [15:0] unit_high[2], unit_low[2];
  flags_t unit_flags[2];
  logic [1:0] eis_pair, eis_start, eis_take_high, eis_take_low;
  always_comb begin
    for (int g = 0; g < 2; g++) begin
      eis_pair[g] = x_ok[g] && x_part[g].op == OP_PAIR;
      eis_start[g] = x_ok[g] && x_part[g].op inside {OP_MUL, OP_DIV, OP_ASH, OP_ASHC};
      eis_take_high[g] = x_ok[g] && x_part[g].op == OP_HIGH;
      eis_take_low[g] = x_ok[g] && x_part[g].op == OP_LOW;
    end
  end
  assign r_fp_unit = r_place[0].fp || r_place[0].fp_claims;
  assign eis_busy = r_fp_unit || fp_alone ? unit_busy != '0 : unit_busy[unit_next];
  assign r_unit = {2{r_place[0].eis ? unit_next : unit_now}};
  always_ff @(posedge clk) begin
    if (r_fire && r_place[0].eis) begin
      {unit_now, unit_next} <= {unit_next, !unit_next};
      fp_alone <= r_fp_unit;
      if (r_fp_unit) unit_fp <= unit_next;
    end
    if (reset) {unit_now, unit_next, unit_fp, fp_alone} <= '0;
  end
  assign eis_register = unit_pair[unit_fp];
  for (genvar u = 0; u < 2; u++) begin : g_unit
    logic [1:0] x_here, high_here;
    logic from, for_fp;
    always_comb
      for (int i = 0; i < 2; i++) begin
        x_here[i] = x_part[i].unit == 1'(u);
        high_here[i] = r_go[i] && r_unit[i] == 1'(u) && r_place[i].alu && r_place[i].op == OP_HIGH;
      end
    assign from = eis_start[1] && x_here[1];
    assign for_fp = unit_fp == 1'(u);
    kb11_eis eis (
        .clk(clk),
        .clear(flush || reset),
        .claim(r_fire && r_place[0].eis && unit_next == 1'(u)),
        .busy(unit_busy[u]),
        .hold(unit_hold[u]),
        .put_pair((eis_pair & x_here) != '0),
        .new_pair(eis_pair[1] && x_here[1] ? {x_a[1], x_b[1]} : {x_a[0], x_b[0]}),
        .start((eis_start & x_here) != '0),
        .start_op(x_part[from].op),
        .start_source(x_a[from]),
        .start_register(x_b[from]),
        .pair(unit_pair[u]),
        .fp_put(fp_done && fp_part.claims && for_fp),
        .fp_word(fp_result),
        .fp_flags(fp_flags),
        .fp_end(fp_claim_end && for_fp),
        .high_comes(high_here != '0),
        .take_high((eis_take_high & x_here) != '0),
        .take_low((eis_take_low & x_here) != '0),
        .high(unit_high[u]),
        .low(unit_low[u]),
        .flags(unit_flags[u])
    );
  end

  // The floating point. One place of R at most has an instruction for it.
  logic fp_lane;
  place_t fp_place;
  assign fp_lane = !r_place[0].fp;
  assign fp_place = r_place[fp_lane];
  logic [31:0] fp_get;
  logic [1:0] c_last_place;
  num_t c_num[2];
  always_ff @(posedge clk) c_num <= '{head, head + 6'd1};
  assign c_last_place = {c_valid[1] && c_ended[1].last, c_valid[0] && c_ended[0].last};
  kb11_fpu fpu (
      .clk(clk),
      .reset(reset),
      .flush(flush),
      .stopped(stopped),
      .set_valid(set_valid && set_at[6:4] == 3'd1),
      .set_at(set_at[3:0]),
      .set_data(set_data),
      .get_at(get_at[3:0]),
      .get_data(fp_get),
      .status(fps),
      .kernel(status.mode == 2'd0),
      .put((r_fire && r_place[0].fp || r_go[1] && r_place[1].fp) && !fp_place.stop),
      .put_part('{r_num[fp_lane], fp_place.target[11:0], fp_place.fp_loads, fp_place.fp_gives, r_store[fp_lane], fp_place.fp_back,
          fp_place.fp_ahead, fp_place.fp_pair, fp_place.fp_constant, fp_place.fp_claims, !fp_place.alu, fp_place.imm}),
      .full(fp_full),
      .empty(fp_empty),
      .busy(fp_busy),
      .quiet(fp_quiet),
      .next_free(window_room),
      .next(r_num),
      .load(write_q[B_LOAD]),
      .load_word(result_q[B_LOAD]),
      .load_own(m_own_q),
      .pair_claim(r_fire && r_place[0].eis),
      .pair_put(eis_pair != '0),
      .pair_word(eis_register[31:16]),
      .done(fp_done),
      .fail(fp_fail),
      .part(fp_part),
      .result_word(fp_result),
      .flags(fp_flags),
      .safe(safe),
      .claim_end(fp_claim_end),
      .give(fp_give),
      .give_store(fp_give_store),
      .give_num(fp_give_num),
      .give_back(fp_give_back),
      .words(fp_words),
      .ended(c_last_place),
      .ended_num(c_num),
      .record_status(record_fps),
      .record_ac(record_ac)
  );

  // ------------------------------------------------------------------- I and G: the ALUs
  typedef struct packed {
    num_t        num;
    op_e         op;
    logic        is_byte;
    logic [1:0]  imm_of;  // the operands that are the immediate number: B, A
    logic        c_done;
    logic [1:0]  flow;
    logic [15:0] imm;
    logic        unit;  // the copy of kb11_eis.sv
  } alu_part_t;
  typedef struct packed {
    num_t              num;
    logic              based;
    logic [15:0]       number;
    logic signed [4:0] step;
    logic              is_byte;
    logic              on_stack;
    logic [2:0]        map;
    logic              memory;
    logic              rmw;
    ring_t             store;
    logic              first, absolute;
    logic              fp;     // the word `fp_at` of an operand of kb11_fpu.sv
    logic [1:0]        fp_at;
  } address_part_t;
  typedef struct packed {
    num_t  num;
    ring_t store;
  } data_part_t;

  // The read ports: A and B of each ALU, the base of a load, the base of a store, the data
  // of a store.
  localparam int PORTS = 7;
  tag_t g_tag[PORTS], g_c[2];
  logic [15:0] g_word[PORTS], g_load[2];
  logic g_good[PORTS], g_c_good[2];
  flags_t g_flags[2];

  logic g_valid[2];
  logic [ALUQ-1:0] g_at[2];
  alu_part_t g_part[2];

  logic x_valid[2];
  logic [ALUQ-1:0] x_at[2];
  alu_part_t x_part[2];
  logic [2:0] x_good[2];
  logic [15:0] x_a[2], x_b[2], x_load[2];
  flags_t x_bank_flags[2], x_old[2];
  logic x_of_load[2];
  branch_t x_branch[2];
  logic [15:0] x_result[2];
  flags_t x_new[2];

  for (genvar g = 0; g < 2; g++) begin : g_alu
    alu_part_t put_part[1], start_part;
    tag_t put_tag[1][3], start_tag[3];
    logic [2:0] put_ready[1];
    logic i;  // the place with a part for this ALU
    assign i = !(q_alu[0] && q_lane[0] == 1'(g));
    logic [15:0] x_same, x_carry;
    logic start;
    logic [ALUQ-1:0] start_at, put_at[1];
    logic [ALUQ-1:0] takes[2];  // the parts that wait for a result, for each copy of kb11_eis.sv
    assign put_part[0] = '{
        num: q_num[i],
        op: q_place[i].op,
        is_byte: q_place[i].is_byte,
        imm_of: {q_place[i].b == FROM_IMM, q_place[i].a == FROM_IMM},
        c_done: q_c[i].done,
        flow: q_place[i].flow,
        imm: q_place[i].imm,
        unit: q_unit[i]
    };
    assign put_tag[0] = '{q_a[i], q_b[i], q_c[i]};
    assign put_ready[0] = {is_ready(q_c[i], busy, wake), is_ready(q_b[i], busy, wake), is_ready(q_a[i], busy, wake)};
    kb11_queue #(
        .N(ALUQ),
        .S(3),
        .W($bits(alu_part_t))
    ) queue (
        .clk(clk),
        .clear(flush || reset),
        .wake(wake),
        .full(alu_full[g]),
        .put(q_put[0] && q_alu[i] && q_lane[i] == 1'(g)),
        .put_tag(put_tag),
        .put_ready(put_ready),
        .put_data(put_part),
        .put_at(put_at),
        .hold(takes[0] & {ALUQ{unit_hold[0]}} | takes[1] & {ALUQ{unit_hold[1]}}),
        .start(start),
        .start_at(start_at),
        .start_tag(start_tag),
        .start_data(start_part),
        .done(x_valid[g]),
        .done_at(x_at[g]),
        .done_good(x_good[g]),
        .done_again(1'b0)
    );
    // The parts that wait for the result of kb11_eis.sv or kb11_fpu.sv.
    always_ff @(posedge clk)
      for (int k = 0; k < ALUQ; k++)
        if (put_at[0][k])
          for (int u = 0; u < 2; u++) takes[u][k] <= q_place[i].op inside {OP_HIGH, OP_LOW} && q_unit[i] == 1'(u);
    always_ff @(posedge clk) begin
      wake[g] <= '{start && !flush, start_part.num};
      g_valid[g] <= start && !flush && !reset;
      g_at[g] <= start_at;
      g_part[g] <= start_part;
      g_tag[2*g] <= start_tag[0];
      g_tag[2*g+1] <= start_tag[1];
      g_c[g] <= start_tag[2];
    end

    // X.
    always_ff @(posedge clk) begin
      x_valid[g] <= g_valid[g] && !flush && !reset;
      x_at[g] <= g_at[g];
      x_part[g] <= g_part[g];
      x_a[g] <= g_word[2*g];
      x_b[g] <= g_word[2*g+1];
      x_good[g] <= {g_c_good[g], g_good[2*g+1], g_good[2*g]};
      x_bank_flags[g] <= g_flags[g];
      x_load[g] <= g_load[g];
      x_of_load[g] <= !g_c[g].done && g_c[g].bank == 3'(B_LOAD);
      x_branch[g] <= g_branch[g];
    end
    // The flags of a load come from its data.
    assign x_old[g] = x_of_load[g] ? {x_load[g][15], x_load[g] == 16'd0, 2'b00} : x_bank_flags[g];
    kb11_alu alu (
        .op(x_part[g].op),
        .is_byte(x_part[g].is_byte),
        .a(x_a[g]),
        .b(x_b[g]),
        .imm(x_part[g].imm),
        .old(x_old[g]),
        .eis_high(unit_high[x_part[g].unit]),
        .eis_low(unit_low[x_part[g].unit]),
        .eis_flags(unit_flags[x_part[g].unit]),
        .result(x_result[g]),
        .flags(x_new[g]),
        .taken(x_taken[g])
    );
    assign x_ok[g] = x_valid[g] && x_good[g] == '1;
    // A + imm is the guess, without a carry chain: the carries that the guess needs are those
    // that the operands give.
    assign x_same = x_a[g] ^ x_part[g].imm ^ x_branch[g].next;
    assign x_carry = x_a[g] & x_part[g].imm | (x_a[g] | x_part[g].imm) & ~x_branch[g].next;
    assign x_wrong[g] = x_ok[g] && (x_part[g].flow == FLOW_CONDITION && x_taken[g] != x_branch[g].taken ||
        x_part[g].flow == FLOW_JUMP && x_same != {x_carry[14:0], 1'b0});
    assign x_target[g] = x_part[g].flow == FLOW_JUMP ? x_a[g] + x_part[g].imm : x_branch[g].other;
    assign result[g] = x_result[g];
    assign x_flags[g] = x_new[g];
    assign write_x[g] = '{x_ok[g], x_part[g].num};
  end

  // A wrong branch starts the front end at once. The window goes away at its end. A second
  // one counts only if it is older.
  logic x_second_older;
  logic x_older[2];  // than the branch that waits
  assign x_second_older = x_part[1].num - head < x_part[0].num - head;
  always_comb
    for (int g = 0; g < 2; g++)
      x_older[g] = x_wrong[g] && (!wrong_valid || x_part[g].num - head < wrong_num - head);
  assign x_first = x_older[1] && (!x_older[0] || x_second_older);
  assign x_any = x_older[0] || x_older[1];
  always_ff @(posedge clk) begin
    redirect_q <= x_any && !flush;
    if (x_any) begin
      wrong_valid <= 1'b1;
      wrong_num <= x_part[x_first].num;
      wrong_pc <= x_target[x_first];
      redirect_pc <= x_target[x_first];
      redirect_path <= x_branch[x_first].path;
      redirect_link <= x_branch[x_first].link;
      redirect_return <= x_branch[x_first].other;
      redirect_taken <= x_part[x_first].flow == FLOW_JUMP || !x_branch[x_first].taken;
    end
    if (flush || reset) {wrong_valid, redirect_q} <= '0;
  end

  // -------------------------------------------------------------------- the address units
  logic [LOADQ-1:0] load_at, load_put_at[2], load_new, load_hold, wait_fill, ga_load_at, xa_load_at, m_at;
  logic [ADDRESSQ-1:0] store_at, ga_store_at, xa_store_at, address_put_at[2];
  logic [STORES-1:0] load_older[LOADQ], load_unknown[LOADQ];
  // A load that needs the word of a store waits for it: up to the clock after the start of the
  // part with the word, or up to the end of the store if this has only one byte of it.
  logic [STORES-1:0] load_store[LOADQ], store_given;
  logic load_whole[LOADQ];
  address_part_t q_load_part[2], q_store_part[2], load_part, store_part, ga_load, ga_store, xa_load, xa_store;
  logic load_start, store_start, ga_load_valid, ga_store_valid, xa_load_valid, xa_store_valid;
  tag_t q_load_tag[2][1], q_store_tag[2][1], load_tag[1], store_tag[1];
  logic [0:0] q_load_ready[2], q_store_ready[2];
  logic [1:0] load_put, store_put;
  logic m_valid, m_good, m_done, xa_load_good, xa_store_good;
  logic [STORES-1:0] m_own;
  always_comb
    for (int p = 0; p < 2; p++) begin
      logic i;
      i = p == 1 || load_from;
      q_load_tag[p][0] = q_at_load[i];
      q_load_ready[p] = is_ready(q_at_load[i], busy, wake);
      q_load_part[p] = '{
          q_num[i],
          q_place[i].load_at.based,
          q_place[i].load_at.number,
          q_place[i].load_at.step,
          q_place[i].load_at.is_byte,
          q_place[i].load_at.on_stack && q_place[i].rmw,
          q_place[i].load_at.map,
          q_place[i].load_at.memory,
          q_place[i].rmw,
          q_store[i],
          q_place[i].load_at.first && !q_place[i].rmw,
          q_place[i].load_at.absolute,
          q_place[i].fp_loads,
          q_place[i].fp_at
      };
      i = p == 1 || address_from;
      q_store_tag[p][0] = q_at_store[i];
      q_store_ready[p] = is_ready(q_at_store[i], busy, wake);
      q_store_part[p] = '{
          q_num[i],
          q_place[i].store_at.based,
          q_place[i].store_at.number,
          q_place[i].store_at.step,
          q_place[i].store_at.is_byte,
          q_place[i].store_at.on_stack,
          q_place[i].store_at.map,
          q_place[i].store_at.memory,
          1'b0,
          q_store[i],
          1'b0,
          1'b0,
          1'b0,
          2'd0
      };
    end
  assign load_put = q_put & {q_load == '1, q_load != '0};
  assign store_put = q_put & {q_address == '1, q_address != '0};
  always_comb
    for (int k = 0; k < LOADQ; k++)
      load_new[k] = load_put[0] && load_put_at[0][k] || load_put[1] && load_put_at[1][k];
  always_comb
    for (int k = 0; k < LOADQ; k++)
      load_hold[k] = wait_fill[k] || wait_reg[k] || still(load_unknown[k], store_wake) != '0 ||
          load_store[k] != '0 || (load_older[k] & s_page_waits & s_valid) != '0;

  // The address of a store also waits for the older stores to a register of a page. A store at a
  // fixed address in the I/O page does not wait: if its page changes, all starts again.
  logic [ADDRESSQ-1:0] address_hold;
  logic [STORES-1:0] address_older[ADDRESSQ];
  always_comb
    for (int k = 0; k < ADDRESSQ; k++) address_hold[k] = (address_older[k] & s_page_waits & s_valid) != '0;
  always_ff @(posedge clk)
    for (int k = 0; k < ADDRESSQ; k++) begin
      address_older[k] <= address_older[k] & ~s_freed;
      for (int p = 0; p < 2; p++)
        if (store_put[p] && address_put_at[p][k])
          address_older[k] <= is_fixed_register(q_place[p==1||address_from].store_at) ? '0 :
              q_older[p==1||address_from] & ~s_freed;
    end

  kb11_queue #(
      .N(LOADQ),
      .S(1),
      .W($bits(address_part_t)),
      .P(2)
  ) load_queue (
      .clk(clk),
      .clear(flush || reset),
      .wake(wake),
      .full(load_full),
      .put(load_put),
      .put_tag(q_load_tag),
      .put_ready(q_load_ready),
      .put_data(q_load_part),
      .put_at(load_put_at),
      .hold(load_hold),
      .start(load_start),
      .start_at(load_at),
      .start_tag(load_tag),
      .start_data(load_part),
      .done(m_valid),
      .done_at(m_at),
      .done_good(m_good),
      .done_again(!m_done)
  );
  kb11_queue #(
      .N(ADDRESSQ),
      .S(1),
      .W($bits(address_part_t)),
      .P(2)
  ) address_queue (
      .clk(clk),
      .clear(flush || reset),
      .wake(wake),
      .full(address_full),
      .put(store_put),
      .put_tag(q_store_tag),
      .put_ready(q_store_ready),
      .put_data(q_store_part),
      .put_at(address_put_at),
      .hold(address_hold),
      .start(store_start),
      .start_at(store_at),
      .start_tag(store_tag),
      .start_data(store_part),
      .done(xa_store_valid),
      .done_at(xa_store_at),
      .done_good(xa_store_good),
      .done_again(1'b0)
  );

  logic [15:0] xa_load_base, xa_store_base;
  logic [STORES-1:0] xa_older, m_older;
  // The stores before the load that can have its address: the relocation does not change the bits 5 to 0.
  // This includes a store that gets its address in the same clock.
  logic [STORES-1:0] xa_near, m_near;
  // The words on their way into the stores: read (gd), and one clock before the store has it (xd). A load can
  // take the second one.
  data_part_t gd_part, xd_part;
  logic gd_valid, xd_valid, xd_good, m_xd;
  logic [15:0] xd_word;
  logic [STORES-1:0] m_words;  // the stores with a word
  assign m_words = s_has_data | (xd_valid && xd_good ? STORES'(1) << xd_part.store : '0);
  logic [63:0] miss_line[4];  // a line that comes from the memory
  logic [STORES/4-1:0] m_group;
  always_ff @(posedge clk) begin
    // The change of a base is ready one clock after the start. The data of a load are ready
    // two clocks after it, if the load has a hit: this is a guess.
    wake[B_LOAD_BASE] <= '{load_start && !flush, load_part.num};
    wake[B_STORE_BASE] <= '{store_start && !flush, store_part.num};
    wake[B_LOAD] <= '{ga_load_valid && !flush, ga_load.num};
    store_wake[0] <= '{store_start && !flush, store_part.store};
    store_wake[1] <= '{load_start && load_part.rmw && !flush, load_part.store};

    ga_load_valid <= load_start && !flush && !reset;
    ga_load_at <= load_at;
    ga_load <= load_part;
    g_tag[4] <= load_tag[0];
    ga_store_valid <= store_start && !flush && !reset;
    ga_store_at <= store_at;
    ga_store <= store_part;
    g_tag[5] <= store_tag[0];

    xa_load_valid <= ga_load_valid && !flush && !reset;
    xa_load_at <= ga_load_at;
    xa_load <= ga_load;
    xa_load_base <= ga_load.based ? g_word[4] : 16'd0;
    xa_load_good <= g_good[4];
    xa_older <= '0;
    for (int k = 0; k < LOADQ; k++) if (ga_load_at[k]) xa_older <= load_older[k] & ~s_freed;
    xa_store_valid <= ga_store_valid && !flush && !reset;
    xa_store_at <= ga_store_at;
    xa_store <= ga_store;
    xa_store_base <= ga_store.based ? g_word[5] : 16'd0;
    xa_store_good <= g_good[5];

    for (int k = 0; k < LOADQ; k++) begin
      load_older[k] <= load_older[k] & ~s_freed;
      load_unknown[k] <= still(load_unknown[k], store_wake);
      for (int p = 0; p < 2; p++) begin
        if (load_put[p] && load_put_at[p][k]) begin
          load_older[k] <= q_older[p == 1 || load_from] & ~s_freed;
          load_unknown[k] <= still(q_unknown[p == 1 || load_from], store_wake);
        end
      end
      load_store[k] <= load_store[k] & ~s_freed & ~(load_whole[k] ? store_given : '0);
      if (m_valid && m_good && !m_error && m_any && !m_forward && m_at[k]) begin
        load_store[k] <= m_many ? '0 : m_same & ~s_freed & ~((m_same & m_words) == '0 ? store_given : '0);
        load_whole[k] <= (m_same & m_words) == '0;
      end
      if (load_new[k]) load_store[k] <= '0;
    end
  end

  // X: the address, the change of the base, and the relocation.
  logic [15:0] load_va, store_va;
  logic [21:0] load_pa, store_pa;
  page_t load_page, store_page;
  assign load_va = xa_load_base + xa_load.number;
  assign store_va = xa_store_base + xa_store.number;
  assign load_page = '{page_rule[{xa_load.map, load_va[15:13]}], page_base[{xa_load.map, load_va[15:13]}]};
  assign store_page = '{page_rule[{xa_store.map, store_va[15:13]}], page_base[{xa_store.map, store_va[15:13]}]};
  function automatic logic [21:0] physical(input logic [15:0] base, input logic [12:0] va, input logic w);
    physical = {base, 6'd0} + 22'(va);
    if (!w) physical[21:18] = '0;
  endfunction
  assign load_pa = physical(load_page.base, load_va[12:0], wide);
  always_comb
    for (int k = 0; k < STORES; k++)
      xa_near[k] = s_address[k] ? s_pa[k][5:1] == load_va[5:1] :
          xa_store_valid && xa_store_good && xa_store.store == ring_t'(k) && store_va[5:1] == load_va[5:1];
  assign store_pa = physical(store_page.base, store_va[12:0], wide);
  assign result[B_LOAD_BASE] = xa_load_base + 16'(xa_load.step);
  assign result[B_STORE_BASE] = xa_store_base + 16'(xa_store.step);
  assign write_x[B_LOAD_BASE] = '{xa_load_valid && xa_load_good, xa_load.num};
  assign write_x[B_STORE_BASE] = '{xa_store_valid && xa_store_good, xa_store.num};

  // The I/O page. All other addresses are in the memory.
  function automatic logic in_registers(input logic [21:0] pa);
    in_registers = pa[17:13] == '1 && (!wide || pa[21:18] == '1);
  endfunction
  function automatic logic access_error(input page_t p, input logic [15:0] va, input logic [21:0] pa,
                                        input logic r, input logic w, input logic is_byte,
                                        input logic on_stack, input logic only_memory);
    access_error = !is_byte && va[0] || page_error(p, va[12:6], r, w) ||
        on_stack && (va < stack_limit || va >= 16'o177776) ||
        (in_registers(pa) ? only_memory || w && is_byte && is_page_register(pa[12:0]) :
         pa[21:6] >= memory_top);
  endfunction

  // ---------------------------------------------------------- M: the data cache, the stores
  (* ram_style = "block" *) logic [15:0] way0[16<<SET_BITS];
  (* ram_style = "block" *) logic [15:0] way1[16<<SET_BITS];
  typedef struct packed {
    logic       valid;
    logic [21:TOP+1] tag;
  } line_t;
  (* ram_style = "block" *) line_t tags0[1<<SET_BITS];
  (* ram_style = "block" *) line_t tags1[1<<SET_BITS];
  logic [15:0] m_word0, m_word1, m_va;
  line_t m_tag0, m_tag1;
  page_t m_page;
  logic [21:0] m_pa;
  address_part_t m_load;
  always_ff @(posedge clk) begin
    m_word0 <= way0[load_pa[TOP:1]];
    m_word1 <= way1[load_pa[TOP:1]];
    m_tag0 <= tags0[load_pa[TOP:5]];
    m_tag1 <= tags1[load_pa[TOP:5]];
    m_valid <= xa_load_valid && !flush && !reset;
    m_good <= xa_load_good;
    m_at <= xa_load_at;
    m_load <= xa_load;
    m_page <= load_page;
    m_pa <= load_pa;
    m_va <= load_va;
    m_older <= xa_older & ~s_freed & ~xa_covered;
    m_near <= xa_near & xa_older & ~s_freed & ~xa_covered;
  end

  // A word that comes to the load `answer_num` from the memory or from a register.
  logic answer_ready, m_answer, m_register;
  num_t answer_num;
  logic [15:0] answer;
  always_ff @(posedge clk) m_answer <= answer_ready && answer_num == xa_load.num;
  assign m_register = in_registers(m_pa);
  logic ms_valid;
  address_part_t ms_store;
  // The low half of the result, if it is a byte.
  function automatic logic [15:0] loaded(input logic [15:0] w, input logic is_byte, input logic high);
    logic [7:0] b;
    b = high ? w[15:8] : w[7:0];
    loaded = is_byte ? {{8{b[7]}}, b} : w;
  endfunction
  logic fill_now;  // a line is ready
  logic m_line;  // the address is in this line
  assign m_error = access_error(m_page, m_va, m_pa, 1'b1, m_load.rmw, m_load.is_byte, m_load.on_stack, m_load.memory);
  assign m_hit0 = m_tag0 == {1'b1, m_pa[21:TOP+1]};
  assign m_hit1 = m_tag1 == {1'b1, m_pa[21:TOP+1]};
  always_comb begin
    // After a write to a register of a page, the address of the load can be another one. One clock after
    // `s_address`, the core knows if a store is such a write.
    m_unknown = (m_older & s_valid & (~s_address | s_page_waits | (ms_valid ? STORES'(1) << ms_store.store : '0))) != '0;
    for (int k = 0; k < STORES; k++) begin
      m_same[k] = m_near[k] && s_pa[k][21:6] == m_pa[21:6];
      // kb11_fpu.sv knows its own results. So for a load of the same word of an operand, the place of the store
      // is enough, and the load does not wait for the word.
      m_own[k] = s_fp[k] && !s_has_data[k] && m_load.fp && s_fp_at[k] == m_load.fp_at;
      m_covers[k] = m_own[k] || m_words[k] && (!s_byte[k] || m_load.is_byte && s_pa[k][0] == m_pa[0]);
    end
    m_xd = xd_valid && (m_same & (STORES'(1) << xd_part.store)) != '0;
    // `m_older` does not have a store with a younger one to the same address, so there is one match
    // at most. If the check of the younger one is not done yet, the load starts again.
    m_any = m_same != '0;
    m_many = 1'b0;
    for (int g = 0; g < STORES / 4; g++) begin
      m_group[g] = m_same[4*g+:4] != '0;
      m_many |= (m_same[4*g+:4] & (m_same[4*g+:4] - 4'd1)) != '0;
    end
    m_many |= (m_group & (m_group - 1'b1)) != '0;
    m_forward = m_any && (m_same & ~m_covers) == '0 && !m_many;
    // A line at an address with 22 bits can have the address of a register with 18 bits.
    m_ok = m_valid && m_good && !m_error && !m_unknown &&
        (m_any ? m_forward && !m_register : m_answer || (m_hit0 || m_hit1 || m_line) && !m_register);
    m_miss = m_valid && m_good && !m_error && !m_unknown && !m_any && !m_answer && !m_hit0 && !m_hit1 && !m_line &&
        !m_register;
    // An error also ends the load: the instruction then stops the core.
    // Before that, the address of a load after a store with an unknown address is a guess: the store can
    // change the page.
    m_done = m_ok || m_good && m_error && !m_unknown;
    result[B_LOAD] = loaded(m_answer ? answer : m_line ? miss_line[m_pa[4:3]][16*m_pa[2:1]+:16] : m_hit1 ? m_word1 : m_word0, m_load.is_byte, m_pa[0]) & {16{!m_any}};
    for (int k = 0; k < STORES; k++)
      result[B_LOAD] |= loaded(s_data[k], m_load.is_byte, m_pa[0]) & {16{m_same[k] && s_has_data[k]}} |
          16'(k) & {16{m_same[k] && m_own[k]}};
    result[B_LOAD] |= loaded(xd_word, m_load.is_byte, m_pa[0]) & {16{m_xd}};
    write_x[B_LOAD] = '{m_ok, m_load.num};
  end

  // A store finds its address in X. Its errors come one clock later.
  logic ms_error;
  page_t ms_page;
  logic [15:0] ms_va;
  logic [21:0] ms_pa;
  assign ms_error = ms_valid && access_error(ms_page, ms_va, ms_pa, 1'b0, 1'b1, ms_store.is_byte, ms_store.on_stack, ms_store.memory);
  always_ff @(posedge clk) begin
    ms_valid <= xa_store_valid && xa_store_good && !flush && !reset;
    ms_store <= xa_store;
    ms_page <= store_page;
    ms_va <= store_va;
    ms_pa <= store_pa;
  end

  // ------------------------------------------------------------------ the data of a store
  data_part_t q_data_part[2], data_part;
  tag_t q_data_tag[2][1], data_tag[1];
  logic [0:0] q_data_ready[2];
  logic [1:0] data_put;
  logic data_start;
  logic [DATAQ-1:0] data_at, gd_at, xd_at, data_put_at[2];
  always_comb
    for (int p = 0; p < 2; p++) begin
      logic i;
      i = p == 1 || word_from;
      q_data_part[p] = '{q_num[i], q_store[i]};
      q_data_tag[p][0] = q_data[i];
      q_data_ready[p] = is_ready(q_data[i], busy, wake);
    end
  assign data_put = q_put & {q_word == '1, q_word != '0};
  kb11_queue #(
      .N(DATAQ),
      .S(1),
      .W($bits(data_part_t)),
      .P(2)
  ) data_queue (
      .clk(clk),
      .clear(flush || reset),
      .wake(wake),
      .full(data_full),
      .put(data_put),
      .put_tag(q_data_tag),
      .put_ready(q_data_ready),
      .put_data(q_data_part),
      .put_at(data_put_at),
      .hold('0),
      .start(data_start),
      .start_at(data_at),
      .start_tag(data_tag),
      .start_data(data_part),
      .done(xd_valid),
      .done_at(xd_at),
      .done_good(xd_good),
      .done_again(1'b0)
  );
  // In the next clock, a load can take this word from `xd_word`.
  assign store_given = (gd_valid ? STORES'(1) << gd_part.store : '0) | s_given;
  always_ff @(posedge clk) begin
    gd_valid <= data_start && !flush && !reset;
    gd_at <= data_at;
    gd_part <= data_part;
    g_tag[6] <= data_tag[0];
    xd_valid <= gd_valid && !flush && !reset;
    xd_at <= gd_at;
    xd_part <= gd_part;
    xd_word <= s_byte[gd_part.store] ? {2{g_word[6][7:0]}} : g_word[6];
    xd_good <= g_good[6];
  end

  // ----------------------------------------------------------------- G: the register banks
  always_ff @(posedge clk) begin
    result_q <= result;
    m_own_q <= (m_same & m_own) != '0;
    x_flags_q <= x_flags;
    for (int b = 0; b < BANKS; b++) write_q[b] <= '{write_x[b].valid && !flush && !reset, write_x[b].num};
  end
  // Two bits for each place of a bank say if the word is there: if they are different. A new
  // place makes them equal, and the result makes them different. So each of the two memories
  // has one write port.
  // The even and the odd numbers have a memory each for `fresh`, because two places come at once.
  // If the window is full, the next number can be that of a source 64 places before it, which the
  // oldest place still needs. So a write without `window_room` would take the word of this source away.
  logic [BANKS-1:0] filled_new[2], read_filled[PORTS], read_flags_filled[2];
  logic [BANKS-1:0] fresh_read[PORTS], fresh_flags[2], fresh_write;
  for (genvar h = 0; h < 2; h++) begin : g_fresh
    (* ram_style = "distributed" *) logic [BANKS-1:0] fresh[32];
    logic from;
    assign from = tail[0] ^ 1'(h);
    always_ff @(posedge clk) if (window_room) fresh[r_num[from][5:1]] <= filled_new[from];
  end
  always_comb begin
    for (int p = 0; p < PORTS; p++)
      fresh_read[p] = g_tag[p].num[0] ? g_fresh[1].fresh[g_tag[p].num[5:1]] : g_fresh[0].fresh[g_tag[p].num[5:1]];
    for (int g = 0; g < 2; g++)
      fresh_flags[g] = g_c[g].num[0] ? g_fresh[1].fresh[g_c[g].num[5:1]] : g_fresh[0].fresh[g_c[g].num[5:1]];
  end
  for (genvar b = 0; b < BANKS; b++) begin : g_filled
    (* ram_style = "distributed" *) logic filled[64];
    logic [BANKS-1:0] word;
    assign word = write_q[b].num[0] ? g_fresh[1].fresh[write_q[b].num[5:1]] : g_fresh[0].fresh[write_q[b].num[5:1]];
    assign fresh_write[b] = word[b];
    always_ff @(posedge clk) if (write_q[b].valid) filled[write_q[b].num] <= !fresh_write[b];
    always_comb for (int i = 0; i < 2; i++) filled_new[i][b] = filled[r_num[i]];
    always_comb begin
      for (int p = 0; p < PORTS; p++) read_filled[p][b] = filled[g_tag[p].num];
      for (int g = 0; g < 2; g++) read_flags_filled[g][b] = filled[g_c[g].num];
    end
  end
  logic [BANKS-1:0] unit_valid;
  assign unit_valid = {xa_store_valid, xa_load_valid, m_valid, x_valid[1], x_valid[0]};
  logic [15:0] g_number[2];
  always_comb
    for (int g = 0; g < 2; g++) g_number[g] = g_part[g].imm;
  logic [PORTS-1:0] g_imm_of;
  assign g_imm_of = {3'b000, g_part[1].imm_of, g_part[0].imm_of};
  for (genvar p = 0; p < PORTS; p++) begin : g_read
    logic [15:0] word[BANKS];
    // `now`: the unit has the word in this clock. `here`: it can have it. The word itself does
    // not wait for the check of the unit, because a word without `now` is not used.
    logic [BANKS-1:0] now, here, late, mine;
    for (genvar b = 0; b < BANKS; b++) begin : g_bank
      (* ram_style = "distributed" *) logic [15:0] ram[64];
      always_ff @(posedge clk) if (write_q[b].valid) ram[write_q[b].num] <= result_q[b];
      assign word[b] = ram[g_tag[p].num];
      assign mine[b] = !g_tag[p].done && g_tag[p].bank == 3'(b);
      assign now[b] = mine[b] && write_x[b] == {1'b1, g_tag[p].num};
      assign here[b] = mine[b] && unit_valid[b] && write_x[b].num == g_tag[p].num;
      assign late[b] = mine[b] && write_q[b] == {1'b1, g_tag[p].num};
    end
    // The ALUs and the loads have their word at the end of the clock, so all others go through one
    // more step before them.
    (* keep = "true" *) logic [15:0] rest;
    (* keep = "true" *) logic [1:0] from;
    always_comb begin
      rest = g_imm_of[p] ? g_number[p/2%2] : registers[g_tag[p].num[3:0]] & {16{g_tag[p].done}};
      g_good[p] = g_tag[p].done;
      for (int b = 0; b < BANKS; b++) begin
        if (b > B_LOAD) rest |= result[b] & {16{here[b]}};
        rest |= result_q[b] & {16{late[b]}};
        rest |= word[b] & {16{mine[b] && !here[b] && !late[b]}};
        g_good[p] |= now[b] || late[b] || mine[b] && read_filled[p][b] != fresh_read[p][b];
      end
      from = here[B_LOAD] ? 2'd3 : here[1] ? 2'd2 : here[0] ? 2'd1 : 2'd0;
      unique case (from)
        2'd3: g_word[p] = result[B_LOAD];
        2'd2: g_word[p] = result[1];
        2'd1: g_word[p] = result[0];
        default: g_word[p] = rest;
      endcase
    end
  end
  for (genvar g = 0; g < 2; g++) begin : g_read_flags
    flags_t word[2];
    (* ram_style = "distributed" *) logic [15:0] loads[64];
    logic [15:0] load;
    logic [BANKS-1:0] there;
    logic s, now, late, now_load, last_load;
    for (genvar b = 0; b < 2; b++) begin : g_bank
      (* ram_style = "distributed" *) flags_t ram[64];
      always_ff @(posedge clk) if (write_q[b].valid) ram[write_q[b].num] <= x_flags_q[b];
      assign word[b] = ram[g_c[g].num];
    end
    always_ff @(posedge clk) if (write_q[B_LOAD].valid) loads[write_q[B_LOAD].num] <= result_q[B_LOAD];
    assign there = read_flags_filled[g] ^ fresh_flags[g];
    assign load = loads[g_c[g].num];
    assign s = g_c[g].bank[0];
    assign now = write_x[{2'd0, s}] == {1'b1, g_c[g].num};
    assign late = write_q[{2'd0, s}] == {1'b1, g_c[g].num};
    assign now_load = write_x[B_LOAD] == {1'b1, g_c[g].num};
    assign last_load = write_q[B_LOAD] == {1'b1, g_c[g].num};
    assign g_flags[g] = g_c[g].done ? flags : now ? x_flags[s] : late ? x_flags_q[s] : word[s];
    assign g_load[g] = now_load ? result[B_LOAD] : last_load ? result_q[B_LOAD] : load;
    assign g_c_good[g] = g_c[g].done || (g_c[g].bank == 3'(B_LOAD) ?
        now_load || last_load || there[B_LOAD] : now || late || there[{2'd0, s}]);
  end

  // ---------------------------------------------------- the stores: address, data, the check
  // A store looks for its line in the instruction cache, in order. If it is there, the
  // instructions after the store start again. At the same time, the store gets the stores before
  // it that have the same address: a load after both does not need these (`s_covered`).
  ring_t s_covered_by[STORES];
  logic [21:1] check_pa;
  always_comb
    for (int k = 0; k < STORES; k++) begin
      // The stores of the instructions that ended stay after a flush.
      s_keeps[k] = s_ended[k] || c_store != '0 && s_end == ring_t'(k) ||
          c_store == '1 && s_end + 1'b1 == ring_t'(k);
      xa_covered[k] = s_covered[k] && xa_older[s_covered_by[k]];
    end
  always_ff @(posedge clk) begin
    check_pa <= s_pa[s_check][21:1];
    for (int k = 0; k < STORES; k++) begin
      if (flush && !s_keeps[s_covered_by[k]]) s_covered[k] <= 1'b0;
      if (check_q && s_older[check_at][k] && s_valid[k] && !s_covered[k] && s_pa[k][21:1] == check_pa &&
          !(flush && !s_keeps[check_at])) begin
        s_covered[k] <= 1'b1;
        s_covered_by[k] <= check_at;
      end
      if (!s_valid[k]) s_covered[k] <= 1'b0;
    end
    if (reset) s_covered <= '0;
  end
  logic check_now;
  // If the ring is full, the place after the last store has the oldest one, which had its look.
  logic [STORES-1:0] s_checked;
  assign check_now = s_valid[s_check] && s_address[s_check] && !s_checked[s_check] && !look_busy;
  // The stores to the line that the front end waits for.
  logic [STORES-1:0] s_in_line;
  assign i_in_line = s_in_line != '0;
  always_ff @(posedge clk)
    for (int k = 0; k < STORES; k++) s_in_line[k] <= s_valid[k] && s_address[k] && s_pa[k][21:5] == i_read_at;
  assign look_at = s_pa[s_check][21:5];
  assign c_store = {c_valid[1] && c_ended[1].store, c_valid[0] && c_ended[0].store};
  assign s_end_next = s_end + ring_t'(c_store[0]) + ring_t'(c_store[1]);
  always_ff @(posedge clk) begin
    if (xa_store_valid && xa_store_good) begin
      s_address[xa_store.store] <= 1'b1;
      s_pa[xa_store.store] <= store_pa;
      s_page[xa_store.store] <= {xa_store.map, store_va[15:13]};
    end
    if (xa_load_valid && xa_load_good && xa_load.rmw) begin
      s_address[xa_load.store] <= 1'b1;
      s_pa[xa_load.store] <= load_pa;
      s_page[xa_load.store] <= {xa_load.map, load_va[15:13]};
    end
    if (xd_valid && xd_good) begin
      s_has_data[xd_part.store] <= 1'b1;
      s_data[xd_part.store] <= xd_word;
    end
    for (int k = 0; k < STORES; k++)
      if (s_given[k]) begin
        s_has_data[k] <= 1'b1;
        s_data[k] <= fp_words[s_fp_at[k]];
      end
    check_q <= check_now && !flush && !reset;
    check_at <= s_check;
    s_checked <= s_checked & s_valid;
    if (check_now) begin
      s_check <= s_check + 1'b1;
      s_checked[s_check] <= 1'b1;
    end
    if (check_q) s_code[check_at] <= look_hit;
    // A free one takes what a new store there would need.
    for (int k = 0; k < STORES; k++) begin
      s_older[k] <= s_older[k] & ~s_freed;
      if (!s_valid[k]) begin
        logic i;
        i = !(r_place[0].store && r_store[0] == ring_t'(k));
        {s_ended[k], s_address[k]} <= '0;
        s_has_data[k] <= r_place[i].data == FROM_IMM;
        s_data[k] <= r_store_data[i];
        s_byte[k] <= r_place[i].is_byte;
        s_fp[k] <= r_place[i].fp_gives;
        s_fp_at[k] <= r_place[i].fp_at;
        s_page_waits[k] <= is_fixed_register(r_place[i].store_at) && is_page_register(r_place[i].store_at.number[12:0]);
        s_ps_waits[k] <= r_to_ps[i];
        s_num[k] <= r_num[i];
        s_older[k] <= s_valid & ~s_freed | (i && r_place[0].store ? STORES'(1) << r_store[0] : '0);
      end
    end
    if (ms_valid) s_page_waits[ms_store.store] <= in_registers(ms_pa) && is_page_register(ms_pa[12:0]);
    if (m_valid && m_good && m_load.rmw) s_page_waits[m_load.store] <= m_register && is_page_register(m_pa[12:0]);
    if (reg_did && !reg_checked) {s_page_waits[s_end], s_ps_waits[s_end]} <= '0;
    s_valid <= s_valid & ~s_freed;
    for (int i = 0; i < 2; i++) begin
      if (r_go[i] && r_place[i].store) s_valid[r_store[i]] <= 1'b1;
    end
    if (c_store != '0) s_ended[s_end] <= 1'b1;
    if (c_store == '1) s_ended[s_end+1'b1] <= 1'b1;
    s_end <= s_end_next;
    if (flush) begin
      for (int k = 0; k < STORES; k++)
        if (!s_keeps[k]) s_valid[k] <= 1'b0;
      s_check <= s_end_next;
    end
    if (reset) begin
      {s_valid, s_ended} <= '0;
      {s_end, s_check, check_q} <= '0;
    end
  end

  // ------------------------------------------------- the data cache: the stores and the lines
  // A store of an ended instruction writes the memory, and the cache if it has the line.
  typedef enum logic [1:0] {D_NO, D_WRITE} drain_e;
  drain_e drain;
  typedef enum logic [2:0] {M_NO, M_WAIT, M_ASK, M_DATA, M_WRITE, M_END} miss_e;
  miss_e miss;
  logic [21:5] miss_at;
  logic miss_way;
  logic [1:0] miss_word;
  logic [3:0] miss_write;
  (* ram_style = "distributed" *) logic last_way[1<<SET_BITS];
  line_t d_tag0, d_tag1;
  logic drain_start;
  // The memory answers the reads in their order. So a line for the instructions can still come
  // while this one asks.
  assign m_busy = miss == M_DATA;
  assign m_read = miss == M_ASK;
  assign i_quiet = drain == D_NO && write_idle && miss inside {M_NO, M_WRITE, M_END};
  assign m_read_at = miss_at;
  assign read = m_read || i_read;
  assign read_at = m_read ? m_read_at : i_read_at;
  // The loads can take the words of a complete line before these are in the cache. Those of another line
  // look again at the end, when the next miss can start.
  assign fill_now = miss == M_WRITE && miss_write == '0 || miss == M_END;
  assign m_line = miss inside {M_WRITE, M_END} && miss_at == m_pa[21:5];
  // While a line comes, the stores to other lines go on. Its words need the port of the cache.
  // A miss and a line for the instructions wait until the stores before them are in the memory, and
  // stop those after them. But both also wait for the end of an access to a register and for the
  // load that takes an answer, and these can need a store that waits.
  logic stores_first;
  assign stores_first = reg_state == REG_NO && !answer_ready;
  function automatic logic can_drain(input ring_t k);
    can_drain = s_valid[k] && s_ended[k] && !s_register[k] &&
        !(i_waits && stores_first) && (miss == M_NO || miss == M_WAIT && !stores_first ||
        miss == M_DATA && miss_word == '0 && s_pa[k][21:5] != miss_at);
  endfunction
  ring_t s_after;
  logic drain_more, drain_free;  // the next one, too; a store to a register, which is done
  assign s_after = s_drain + 1'b1;
  assign drain_start = drain == D_NO && can_drain(s_drain);
  assign drain_more = drain_done && can_drain(s_after);
  assign drain_free = drain == D_NO && s_valid[s_drain] && s_ended[s_drain] && s_register[s_drain];
  assign drain_done = drain == D_WRITE && write_ready;
  assign write = drain == D_WRITE;
  assign write_at = s_pa[s_drain][21:1];
  assign write_data = s_data[s_drain];
  assign write_bytes = s_byte[s_drain] ? {s_pa[s_drain][0], !s_pa[s_drain][0]} : 2'b11;
  // The instruction cache loses the line when the store is in the memory.
  assign code_remove = drain_done && s_code[s_drain];
  assign code_remove_at = s_pa[s_drain][21:5];

  // The second port of the arrays.
  logic [TOP:1] port_at;
  logic [15:0] port_data;
  logic [1:0] port_write0, port_write1;
  logic [SET_BITS-1:0] port_tag_at;
  logic port_tag0, port_tag1;
  line_t port_tag;
  always_comb begin
    port_at = s_pa[s_drain][TOP:1];
    port_data = s_data[s_drain];
    port_write0 = drain_done && d_tag0 == {1'b1, s_pa[s_drain][21:TOP+1]} ? write_bytes : 2'b00;
    port_write1 = drain_done && d_tag1 == {1'b1, s_pa[s_drain][21:TOP+1]} ? write_bytes : 2'b00;
    port_tag_at = drain_done ? s_pa[s_after][TOP:5] : s_pa[s_drain][TOP:5];
    {port_tag0, port_tag1} = '0;
    port_tag = '0;
    if (miss == M_WRITE && drain == D_NO) begin
      port_at = {miss_at[TOP:5], miss_write};
      port_data = miss_line[miss_write[3:2]][16*miss_write[1:0]+:16];
      port_write0 = {2{!miss_way}};
      port_write1 = {2{miss_way}};
    end
    // The old line goes away before the new words come.
    if (miss == M_ASK || miss == M_WRITE && drain == D_NO && miss_write == '1) begin
      port_tag_at = miss_at[TOP:5];
      port_tag0 = !miss_way;
      port_tag1 = miss_way;
      if (miss == M_WRITE) port_tag = {1'b1, miss_at[21:TOP+1]};
    end
    if (forget || clearing) begin
      port_tag_at = clearing ? clear_at : forget_at[TOP:5];
      {port_tag0, port_tag1} = '1;
      port_tag = '0;
    end
  end
  // A block RAM with a write of single bytes: one process for each.
  always_ff @(posedge clk)
    for (int h = 0; h < 2; h++) if (port_write0[h]) way0[port_at][8*h+:8] <= port_data[8*h+:8];
  always_ff @(posedge clk)
    for (int h = 0; h < 2; h++) if (port_write1[h]) way1[port_at][8*h+:8] <= port_data[8*h+:8];
  always_ff @(posedge clk) begin
    if (port_tag0) tags0[port_tag_at] <= port_tag;
    else d_tag0 <= tags0[port_tag_at];
    if (port_tag1) tags1[port_tag_at] <= port_tag;
    else d_tag1 <= tags1[port_tag_at];
  end

  always_ff @(posedge clk) begin
    s_free <= drain_done || drain_free;
    s_free_at <= s_drain;
    if (drain_start) drain <= D_WRITE;
    if (drain_done) begin
      if (!drain_more) drain <= D_NO;
      written[s_page[s_drain]] <= 1'b1;
    end
    if (drain_done || drain_free) s_drain <= s_after;
    if (reg_ends && reg_write && !reg_bad && !is_page_register(reg_at) && !is_mmr(reg_at)) written[s_page[s_end]] <= 1'b1;
    // A write to one of the two registers of a page clears A and W.
    // One clock after the write of the page, because of the time. No store to the page ends before this.
    page_clear <= page_write;
    page_clear_at <= reg_page;
    if (page_clear) {written[page_clear_at], accessed[page_clear_at]} <= '0;
    if (set_valid && set_at[6]) accessed[set_at[5:0]] <= set_data[23];

    for (int k = 0; k < LOADQ; k++) begin
      if (fill_now) wait_fill[k] <= 1'b0;
      if (m_miss && m_at[k] && !fill_now) wait_fill[k] <= 1'b1;
      if (load_new[k]) wait_fill[k] <= 1'b0;
      // The load of the miss gets its word before the line is in the cache.
      if (miss_answer && miss_from[k]) wait_fill[k] <= 1'b0;
      if (m_valid && m_good && !m_error && !m_unknown && m_register && !m_answer && m_at[k]) begin
        wait_reg[k] <= 1'b1;
        reg_load_at[k] <= m_pa[12:0];
        reg_load_num[k] <= m_load.num;
        reg_load_kind[k] <= {m_load.first, m_load.absolute};
      end
      if (reg_ends && !reg_write && !reg_vector && reg_from[k] || load_new[k] || flush)
        wait_reg[k] <= 1'b0;
    end
    if (m_ok && m_answer || flush) answer_ready <= 1'b0;
    if (miss_answer) begin
      answer_ready <= 1'b1;
      answer_num <= miss_num;
      answer <= data[16*miss_want[2:1]+:16];
    end
    if (reg_ends && !reg_write && !reg_vector) begin
      answer_ready <= 1'b1;
      answer_num <= reg_num;
      answer <= reg_word;
    end
    unique case (miss)
      M_NO:
      if (m_miss) begin
        miss <= M_WAIT;
        miss_at <= m_pa[21:5];
        miss_want <= m_pa[4:1];
        miss_num <= m_load.num;
        miss_from <= m_at;
        miss_alive <= 1'b1;
      end
      M_WAIT:
      if (drain == D_NO && write_idle && !i_busy && !answer_ready && reg_state == REG_NO) begin
        miss <= M_ASK;
        miss_way <= !last_way[miss_at[TOP:5]];
        miss_word <= '0;
      end
      M_ASK: if (read_ready) miss <= M_DATA;
      M_DATA:
      if (data_valid) begin
        miss_line[miss_word] <= data;
        miss_word <= miss_word + 2'd1;
        miss_write <= '0;
        if (miss_word == 2'd3) miss <= M_WRITE;
      end
      M_WRITE:
      if (drain == D_NO) begin
        miss_write <= miss_write + 4'd1;
        if (miss_write == '1) miss <= M_END;
      end
      default: begin
        last_way[miss_at[TOP:5]] <= miss_way;
        miss <= M_NO;
      end
    endcase
    if (flush) miss_alive <= 1'b0;
    if (set_valid && set_at[6:1] == 6'd7) written[32*set_at[0]+:32] <= set_data;
    if (page_write) new_pages[reg_page] <= 1'b1;
    if (set_valid && set_at == 7'd12) new_pages <= '0;
    if (reset) begin
      drain <= D_NO;
      miss <= M_NO;
      s_drain <= '0;
      {s_free, answer_ready, miss_alive} <= '0;
      wait_fill <= '0;
      wait_reg <= '0;
    end
  end
  assign i_busy = i_read;
  // The word that the load of the miss waits for.
  assign miss_answer = miss == M_DATA && data_valid && miss_word == miss_want[4:3] && miss_alive && !flush;

  // ---------------------------------------------------------------------- the registers
  // An access to the I/O page starts when it is the oldest work of the core. The PS and the
  // registers of the pages are here. The PS (the processor of the board) does the others.
  //
  // A load waits in its queue, and gets the word as an answer. A store happens before the end
  // of its instruction. Then all instructions after it start again, because it can change
  // the pages, the mode, the flags or the memory.
  logic reg_is_page, reg_is_mmr;
  status_t ps_status;
  flags_t ps_flags;
  assign reg_page = reg_state == REG_NO ? get_at[5:0] : page_of_register(reg_at);
  assign reg_is_page = !reg_vector && is_page_register(reg_at);
  assign reg_is_ps = !reg_vector && reg_at[12:1] == PS_AT[12:1];
  // MMR0 to MMR2 without an abort in MMR0, if the load comes directly after the words of its
  // instruction: MMR0 has the page of the last word, MMR1 the change of the PC, and MMR2 the PC. The
  // next word must not be in another page.
  logic reg_first, reg_absolute;
  logic [15:0] mmr_word;
  assign reg_is_mmr = !reg_vector && !reg_write && reg_first && relocate && mmr0_plain && pc[12:1] != '1 &&
      reg_at[12:1] inside {MMR0_AT[12:1], MMR1_AT[12:1], MMR2_AT[12:1]};
  always_comb
    unique case (reg_at[2:1])
      MMR0_AT[2:1]: mmr_word = {6'd0, page_traps, 2'd0, status.mode, 1'b0, pc[15:13], 1'b1};
      MMR1_AT[2:1]: mmr_word = reg_absolute ? 16'o27 : 16'd0;
      default: mmr_word = pc;
    endcase
  // A write of MMR0 that only changes the bits 0 and 9. The PS (the processor of the board) can learn of
  // it later.
  logic reg_mmr0, reg_mmr0_plain;
  assign reg_mmr0 = reg_write && reg_at[12:1] == MMR0_AT[12:1];
  assign reg_mmr0_plain = reg_bytes == 2'b11 && reg_data[15:12] == '0 && !reg_data[8];
  assign reg_ask = reg_mmr0 && !reg_mmr0_plain;
  // The store of the same place must have a right address first: an access cannot go back.
  assign reg_oldest = state == S_RUN && safe_here && head == safe_end && c_valid == '0 && !fence && !at_limit &&
      !bad[s_at] && !wait_address[s_at];
  // A miss and an access here have one register for their answer.
  logic reg_free, reg_drained;
  assign reg_free = miss inside {M_NO, M_WAIT};
  // The stores before a register of a page must have set its W bit. The PS can read the memory,
  // so for the other registers they must also be there.
  assign reg_drained = (s_valid & s_ended) == '0 && drain == D_NO && reg_free;
  // A write needs only the stores to the same page.
  logic [STORES-1:0] s_in_page, s_younger;
  logic page_drained;
  always_comb
    for (int k = 0; k < STORES; k++) begin
      s_in_page[k] = s_valid[k] && s_address[k] && s_page[k] == page_of_register(reg_at);
      s_younger[k] = !s_ended[k] && s_end != ring_t'(k);
    end
  assign page_drained = (s_in_page & s_ended) == '0;
  assign reg_quiet = reg_drained && write_idle;
  assign reg_store = register_of[s_at] && !reg_did && !wait_alu[s_at] && !wait_load[s_at] && !wait_data[s_at];
  always_comb for (int k = 0; k < LOADQ; k++) reg_from[k] = wait_reg[k] && reg_load_num[k] == safe;
  assign reg_valid = reg_state == REG_AWAY;
  // The PS changes the state during an access. The words 9 and 10 can come without a change. If the
  // access brings an interrupt, an SPL after it can already have left K without a stop.
  logic set_new;
  logic [2:0] request_q;
  assign set_new = set_valid && !(set_at == 7'd9 && set_data[4:0] == {wide, relocate, spaces} ||
                                  set_at == 7'd10 && set_data == {stack_limit, memory_top});
  // The value of the PS after a write. The T bit does not change.
  always_comb begin
    logic [15:0] w;
    w = status_word(status, flags);
    if (reg_bytes[0]) w[7:0] = reg_data[7:0];
    if (reg_bytes[1]) w[15:8] = reg_data[15:8];
    ps_status = status_of(w);
    ps_status.trace = status.trace;
    ps_flags = w[3:0];
    page_pdr = '0;
    {page_pdr[14:8], page_pdr[7], page_pdr[6]} =
        {page_rule[reg_page].length, accessed[reg_page], written[reg_page]};
    {page_pdr[3], page_pdr[2:0]} = {page_rule[reg_page].down, page_rule[reg_page].access};
    reg_word = reg_state == REG_AWAY ? reg_answer : reg_is_mmr ? mmr_word : reg_is_ps ? status_word(status, flags) :
        reg_at[5] ? page_base[reg_page] : page_pdr;
    reg_waits = !(reg_is_mmr && reg_free || reg_is_ps && (reg_free || reg_write) || reg_is_page && (reg_write ? page_drained : reg_drained));
    reg_ends = reg_state == REG_HERE ? !reg_waits : reg_state == REG_AWAY && reg_done;
    reg_bad = reg_ends && (reg_state == REG_AWAY ? reg_error :
        reg_write && reg_is_ps && ps_status.mode == 2'd2);
    page_write = reg_state == REG_HERE && reg_ends && reg_write && reg_is_page;
  end
  always_ff @(posedge clk) begin
    unique case (reg_state)
      REG_NO: begin
        reg_vector <= 1'b0;
        reg_num <= safe;
        // Only a write uses these.
        reg_data <= s_data[s_end];
        reg_bytes <= s_byte[s_end] ? {s_pa[s_end][0], !s_pa[s_end][0]} : 2'b11;
        if (k_take) begin
          reg_state <= REG_HERE;
          reg_vector <= 1'b1;
          reg_write <= 1'b0;
          reg_at <= '0;
        end else if (reg_oldest && reg_from != '0 && !answer_ready) begin
          reg_state <= REG_HERE;
          reg_write <= 1'b0;
          reg_at <= '0;
          for (int k = 0; k < LOADQ; k++)
            if (reg_from[k]) {reg_at, reg_first, reg_absolute} <= {reg_load_at[k], reg_load_kind[k]};
        end else if (reg_oldest && reg_store) begin
          reg_state <= REG_HERE;
          reg_write <= 1'b1;
          reg_at <= s_pa[s_end][12:0];
        end
      end
      REG_HERE:
      if (reg_ends) reg_state <= REG_NO;
      else if (!reg_is_page && !reg_is_ps && !reg_is_mmr && reg_quiet) reg_state <= REG_AWAY;
      default: if (reg_done) reg_state <= REG_NO;
    endcase
    // What a write changes for the instructions after it, one clock later. They start again only if one
    // of them can have used the old state:
    // - all, if the write turns the relocation on or off, and if R did not see that the store is to the
    //   PS word. For each access, the PS (the processor of the board) can also change the state of the
    //   core or the memory (`reg_changed`);
    // - the mode or the set of registers, or an interrupt that can come now;
    // - the flags (`flags_old`). MFPI and MTPI wait for the previous mode (`k_previous`);
    // - the page, for a store or for the words of the instructions. A load waits (`s_page_waits`).
    if (reg_ends && reg_write && !reg_vector) begin
      reg_kind <= {reg_state == REG_HERE && reg_is_ps && s_ps_waits[s_end], reg_state == REG_HERE && reg_is_page};
      reg_all <= reg_state == REG_HERE ? reg_is_ps && !s_ps_waits[s_end] :
          reg_mmr0 && reg_mmr0_plain && reg_data[0] != relocate;
      reg_mode <= ps_status.mode != status.mode || ps_status.set != status.set;
      reg_flags <= reg_bytes[0];
    end
    reg_new <= reg_all || request > status.level ||
        reg_kind[1] && (reg_mode || reg_flags && flags_old != '0) ||
        reg_kind[0] && ((s_in_page & s_younger) != '0 || reg_at_map == f_map && code_pages[reg_at_page]);
    request_q <= request;
    if (reg_valid && (forget || set_new || request > request_q)) reg_changed <= 1'b1;
    if (flush) reg_changed <= 1'b0;
    if (reset) begin
      reg_state <= REG_NO;
      {reg_changed, reg_vector} <= '0;
    end
  end
  always_ff @(posedge clk) begin
    if (page_write && reg_at[5]) page_base[reg_page] <= reg_data;
    else if (set_valid && set_at[6]) page_base[set_at[5:0]] <= set_data[15:0];
  end
  always_ff @(posedge clk) begin
    if (page_write) begin
      if (!reg_at[5]) page_rule[reg_page] <= rule_of(reg_data);
    end else if (set_valid && set_at[6]) page_rule[set_at[5:0]] <= rule_of(set_data[31:16]);
  end

  // ------------------------------------------------------------------- C: the end, in order
  // `safe` goes over the places that are complete. At the last place of an instruction, all
  // its places can end.
  typedef struct packed {
    logic valid;
    num_t num;
  } done_t;
  done_t done_alu[2], done_load, done_data;
  logic [1:0] safe_go, complete;
  logic [31:0] safe_count;
  logic c_code, c_flushes, ps_did;
  num_t ps_num;
  assign s_at = safe[4:0];
  assign s_at1 = s_at + 5'd1;
  assign safe_here = safe != tail;
  assign at_limit = safe == safe_end && safe_count == limit;
  // The software does a return to a program with the T bit, or to the mode that does not exist.
  logic wrong_return;
  assign wrong_return = return_of[s_at] && !wait_load[s_at] &&
      (returned.trace || returned.mode == 2'd2);
  logic safe_code, safe_new, safe_wrong;
  // A part that is done in this clock does not hold its place any more. An error of a load comes
  // together with `done_load`. A trap and a return need the new PC and PS in their registers.
  num_t safe1;
  assign safe1 = safe + 6'd1;
  function automatic logic alu_waits(input num_t n);
    alu_waits = wait_alu[n[4:0]] && done_alu[0] != {1'b1, n} && done_alu[1] != {1'b1, n};
  endfunction
  assign complete[0] = safe_here && !bad[s_at] && !alu_waits(safe) &&
      !(wait_load[s_at] && (done_load != {1'b1, safe} || safe_new)) && !wait_address[s_at] && !(wait_data[s_at] && done_data != {1'b1, safe});
  assign complete[1] = safe_here && safe1 != tail && !bad[s_at1] && !alu_waits(safe1) &&
      !(wait_load[s_at1] && done_load != {1'b1, safe1}) && !wait_address[s_at1] && !(wait_data[s_at1] && done_data != {1'b1, safe1});
  // What the instruction that ends at `safe` needs after it: a new start.
  assign safe_code = code_seen || code_of[s_at];
  assign safe_new = new_seen || trap_of[s_at] || return_of[s_at] || reg_did && reg_new || reg_changed;
  assign safe_wrong = wrong_valid && wrong_num == safe;
  // The store of the instruction to a register comes first. The second place must be a simple
  // one, and the first one must not need a new start.
  assign safe_go[0] = state == S_RUN && !fence && !at_limit && complete[0] && !wrong_return &&
      !(register_of[s_at] && !reg_checked);
  assign safe_go[1] = safe_go[0] && complete[1] && !register_of[s_at] && !register_of[s_at1] && !trap_of[s_at1] && !return_of[s_at1] &&
      !safe_new && !(last_of[s_at] && (safe_code || safe_wrong || safe_count + 32'd1 == limit));

  // Two places end in each clock, but only one branch. After a last place, there is no part of an
  // instruction, so that the state in the record is that after an instruction.
  num_t head1;
  assign head1 = head + 6'd1;
  assign ends[0] = head != safe_end;
  assign ends[1] = ends[0] && head1 != safe_end &&
      !(h_ended[0].last && (!h_ended[1].last || h_ended[0].flow && h_ended[1].flow));
  assign c_flushes = fence && (ends[1] ? head + 6'd2 == safe_end : ends[0] && head1 == safe_end);

  // The results, from the banks: the even and the odd numbers have a memory each.
  logic [15:0] h_word[2][BANKS];
  flags_t h_flags[2][2];
  for (genvar h = 0; h < 2; h++) begin : g_end
    num_t at;
    logic to;  // the place with a number of this half
    assign to = head[0] ^ 1'(h);
    assign at = head + 6'(to);
    logic [15:0] word[BANKS];
    flags_t word_flags[2];
    for (genvar b = 0; b < BANKS; b++) begin : g_bank
      (* ram_style = "distributed" *) logic [15:0] ram[32];
      always_ff @(posedge clk)
        if (write_q[b].valid && write_q[b].num[0] == 1'(h)) ram[write_q[b].num[5:1]] <= result_q[b];
      assign word[b] = ram[at[5:1]];
    end
    for (genvar b = 0; b < 2; b++) begin : g_flags
      (* ram_style = "distributed" *) flags_t ram[32];
      always_ff @(posedge clk)
        if (write_q[b].valid && write_q[b].num[0] == 1'(h)) ram[write_q[b].num[5:1]] <= x_flags_q[b];
      assign word_flags[b] = ram[at[5:1]];
    end
  end
  always_comb
    for (int i = 0; i < 2; i++) begin
      h_word[i] = head[0] ^ 1'(i) ? g_end[1].word : g_end[0].word;
      h_flags[i] = head[0] ^ 1'(i) ? g_end[1].word_flags : g_end[0].word_flags;
    end
  logic [15:0] c_write[2], c_load_base[2], c_store_base[2], c_next[2];
  flags_t c_flags[2];
  logic [1:0] c_wrong, c_last;
  always_comb begin
    c_trap = 1'b0;
    for (int i = 0; i < 2; i++) begin
      c_last[i] = c_valid[i] && c_ended[i].last;
      c_next[i] = c_wrong[i] ? wrong_pc : c_ended[i].special inside {DO_TRAP, DO_RETURN} ? new_pc : c_ended[i].next;
      if (c_valid[i] && c_ended[i].special == DO_TRAP) c_trap = 1'b1;
    end
    c_flow = !(c_last[0] && c_ended[0].flow);
  end
  assign flush = c_flush || state == S_ENDS;

  always_ff @(posedge clk) begin
    s_register <= s_register & s_valid;
    for (int g = 0; g < 2; g++) done_alu[g] <= '{x_ok[g] && !flush && !reset, x_part[g].num};
    done_load <= '{m_valid && m_done && !flush && !reset, m_load.num};
    done_data <= '{xd_valid && xd_good && !flush && !reset, xd_part.num};
    for (int g = 0; g < 2; g++) if (done_alu[g].valid) wait_alu[done_alu[g].num[4:0]] <= 1'b0;
    if (fp_done && fp_part.waits) wait_alu[fp_part.num[4:0]] <= 1'b0;
    // Without a result, the first store of the instruction has no data, and `safe` stays there.
    if (fp_fail) bad[fp_part.num[4:0]-(fp_part.gives ? 5'(fp_part.back) : 5'd0)] <= 1'b1;
    if (done_load.valid) wait_load[done_load.num[4:0]] <= 1'b0;
    if (done_data.valid) wait_data[done_data.num[4:0]] <= 1'b0;
    for (int k = 0; k < 4; k++)
      if (fp_give && 2'(k) <= fp_give_back) wait_data[fp_give_num[4:0]-5'(k)] <= 1'b0;
    if (check_q) begin
      wait_address[s_num[check_at][4:0]] <= 1'b0;
      code_of[s_num[check_at][4:0]] <= look_hit;
    end
    if (m_valid && m_good && m_error && !m_unknown) bad[m_load.num[4:0]] <= 1'b1;
    if (ms_error) bad[ms_store.num[4:0]] <= 1'b1;
    if (ms_valid && !ms_error && in_registers(ms_pa)) register_of[ms_store.num[4:0]] <= 1'b1;
    if (m_valid && m_good && m_load.rmw && m_register) register_of[m_load.num[4:0]] <= 1'b1;
    if (reg_bad && !reg_vector) bad[reg_num[4:0]] <= 1'b1;
    if (reg_did) reg_checked <= 1'b1;
    if (reg_ends && reg_write && !reg_bad) begin
      reg_did <= 1'b1;
      s_register[s_end] <= 1'b1;
      if (reg_state == REG_AWAY && reg_mmr0 && reg_mmr0_plain)
        {mmr0_plain, page_traps, relocate} <= {1'b1, reg_data[9], reg_data[0]};
      if (reg_state == REG_HERE && reg_is_ps) begin
        {status, flags} <= {ps_status, ps_flags};
        {ps_did, ps_num} <= {reg_bytes[0], safe};
      end
    end
    if (window_room) for (int i = 0; i < 2; i++) begin
      last_of[r_num[i][4:0]] <= r_place[i].last;
      bad[r_num[i][4:0]] <= r_place[i].stop;
      code_of[r_num[i][4:0]] <= 1'b0;
      register_of[r_num[i][4:0]] <= 1'b0;
      trap_of[r_num[i][4:0]] <= r_place[i].special == DO_TRAP;
      return_of[r_num[i][4:0]] <= r_place[i].special == DO_RETURN;
      wait_alu[r_num[i][4:0]] <= r_place[i].alu || r_place[i].fp;
      wait_load[r_num[i][4:0]] <= r_place[i].load;
      wait_address[r_num[i][4:0]] <= r_place[i].store;
      wait_data[r_num[i][4:0]] <= r_place[i].store && r_place[i].data != FROM_IMM;
    end

    if (safe_go[0]) begin
      safe <= safe + 6'd1;
      {code_seen, new_seen} <= {safe_code, safe_new};
      if (register_of[s_at]) {reg_did, reg_checked} <= '0;
      if (last_of[s_at]) begin
        safe_end <= safe + 6'd1;
        safe_count <= safe_count + 32'(!k_interrupt);
        {code_seen, new_seen} <= '0;
        if (safe_code) {fence, fence_code} <= '1;
        if (safe_new) {fence, fence_go} <= '1;
        if (safe_wrong) fence <= 1'b1;
      end
    end
    if (safe_go[1]) begin
      logic code;
      code = code_of[s_at1] || !last_of[s_at] && safe_code;
      safe <= safe + 6'd2;
      code_seen <= code;
      if (last_of[s_at1]) begin
        safe_end <= safe + 6'd2;
        safe_count <= safe_count + 32'(!k_interrupt) + 32'(last_of[s_at]);
        code_seen <= 1'b0;
        if (code) {fence, fence_code} <= '1;
        if (wrong_valid && wrong_num == safe + 6'd1) fence <= 1'b1;
      end
    end

    head <= head + 6'(ends[0]) + 6'(ends[1]);
    c_valid <= ends;
    c_ended <= h_ended;
    for (int i = 0; i < 2; i++) begin
      logic [15:0] load;
      load = h_word[i][B_LOAD];
      c_write[i] <= h_ended[i].write_bank[1] ? load : h_word[i][{2'd0, h_ended[i].write_bank[0]}];
      c_load_base[i] <= h_word[i][B_LOAD_BASE];
      c_store_base[i] <= h_word[i][B_STORE_BASE];
      c_flags[i] <= h_ended[i].flag_bank[1] ? {load[15], load == 16'd0, 2'b00} :
          h_flags[i][h_ended[i].flag_bank[0]];
      c_wrong[i] <= wrong_valid && wrong_num == head + 6'(i);
    end
    c_flush <= c_flushes;
    c_code <= c_flushes && fence_code;
    c_go <= c_flushes && fence_go;

    record <= 2'(c_last[0]) + 2'(c_last[1]);
    record_interrupt <= k_interrupt;
    count <= count + 32'(c_last[0] && !k_interrupt) + 32'(c_last[1] && !k_interrupt);
    for (int i = 0; i < 2; i++) if (c_valid[i]) begin
      if (c_ended[i].load_change) registers[c_ended[i].load_base[3:0]] <= c_load_base[i];
      if (c_ended[i].store_change) registers[c_ended[i].store_base[3:0]] <= c_store_base[i];
      if (c_ended[i].write) registers[c_ended[i].write_name[3:0]] <= c_write[i];
      // After a write of the low half of the PS, the flags are those of the word. Another
      // place of the instruction can end before it, and the next instruction with it.
      if (c_ended[i].write_nzv && !(ps_did && c_num[i] == ps_num))
        {flags.n, flags.z, flags.v} <= {c_flags[i].n, c_flags[i].z, c_flags[i].v};
      if (c_ended[i].write_c && !(ps_did && c_num[i] == ps_num)) flags.c <= c_flags[i].c;
      if (c_num[i] == ps_num) ps_did <= 1'b0;
      if (c_ended[i].special == DO_LEVEL) status.level <= c_ended[i].level;
      if (c_ended[i].special inside {DO_TRAP, DO_RETURN}) begin
        status <= new_status;
        flags <= new_ps[3:0];
      end
      if (c_ended[i].last) begin
        after_spl <= c_ended[i].special == DO_LEVEL;
        pc <= c_next[i];
      end
    end

    // After a store into the code: the store first, then the fetch.
    go_q <= c_flush && (c_code || c_go);
    if (c_flush && c_code) code_wait <= 1'b1;
    else if (!go_q && s_valid == '0 && drain == D_NO) code_wait <= 1'b0;

    if (flush) begin
      head <= tail;
      safe <= tail;
      safe_end <= tail;
      {fence, fence_code, fence_go, code_seen, new_seen, reg_did, reg_checked, ps_did} <= '0;
    end

    unique case (state)
      S_STOPPED: begin
        stopped <= !clearing && !f_busy && miss == M_NO && s_valid == '0 && write_idle && fp_quiet;
        if (start_run) begin
          state <= S_RUN;
          stopped <= 1'b0;
          cause <= STOP_NONE;
          safe_count <= '0;
          count <= '0;
        end
      end
      S_RUN:
      if (head == safe_end && c_valid == '0 && !fence && safe_here && (bad[s_at] || wrong_return) &&
          !at_limit) begin
        state <= S_ENDS;
        cause <= k_interrupt ? STOP_INTERRUPT : STOP_INSTRUCTION;
      end else if (reg_vector && reg_done && reg_error) begin
        state <= S_ENDS;
        cause <= STOP_INTERRUPT;
      end else if (head == safe_end && c_valid == '0 && !fence && at_limit) begin
        state <= S_ENDS;
        cause <= STOP_LIMIT;
      end
      default: state <= S_STOPPED;
    endcase

    clear_at <= clear_at + 1'b1;
    if (clear_at == '1) clearing <= 1'b0;

    if (set_valid) begin
      if (set_at < 7'd8) {registers[{set_at[2:0], 1'b1}], registers[{set_at[2:0], 1'b0}]} <= set_data;
      unique case (set_at)
        7'd8: begin
          flags <= set_data[3:0];
          status <= status_of(set_data[15:0]);
          pc <= set_data[31:16];
          after_spl <= 1'b0;
        end
        7'd9: {mmr0_plain, page_traps, wide, relocate, spaces} <= set_data[6:0];
        7'd10: {stack_limit, memory_top} <= set_data;
        default: ;
      endcase
    end
    if (reset) begin
      {head, safe, safe_end} <= '0;
      {fence, fence_code, fence_go, code_seen} <= '0;
      {c_valid, c_flush, c_code, c_go, go_q, code_wait, record, reg_did, reg_checked, ps_did, after_spl} <= '0;
      state <= S_STOPPED;
      stopped <= 1'b0;
      cause <= STOP_NONE;
      clearing <= 1'b1;
      clear_at <= '0;
    end
  end

  // No instruction is after the buffer of the front end.
  assign front_idle = window_empty && k_valid == '0 && r_valid == '0 && q_valid == '0 && c_valid == '0 && !go;

  always_comb begin
    ended_t e;
    e = c_ended[c_flow];
    learn = c_last[c_flow] && e.flow;
    learn_pc = e.follow - 16'd2;
    learn_condition = e.condition;
    learn_taken = !e.condition && !e.gone || e.taken ^ c_wrong[c_flow];
    learn_new = e.fresh || c_wrong[c_flow];
    learn_gone = e.gone;
    learn_counter = e.counter;
    learn_target = c_next[c_flow];
  end

  always_comb begin
    get_data = {registers[{get_at[2:0], 1'b1}], registers[{get_at[2:0], 1'b0}]};
    if (get_at[6]) get_data = {page_pdr, page_base[reg_page]};
    else if (get_at[4]) get_data = fp_get;
    else if (get_at[3])
      unique case (get_at[2:0])
        3'd0: get_data = {pc, status_word(status, flags)};
        3'd4: get_data = new_pages[31:0];
        3'd5: get_data = new_pages[63:32];
        3'd6: get_data = written[31:0];
        3'd7: get_data = written[63:32];
        default: ;
      endcase
  end
  always_comb for (int k = 0; k < 16; k++) record_registers[k] = registers[k];
  assign record_ps = status_word(status, flags);
  assign record_pc = pc;

  // The comparison in two parts gives the same as that of the complete addresses.
  always_ff @(posedge clk)
    if (m_valid && m_good && !flush)
      for (int k = 0; k < STORES; k++)
        assert (m_same[k] == (m_older[k] && s_valid[k] && s_address[k] && s_pa[k][21:1] == m_pa[21:1]))
        else $error("the address of store %0d", k);
  // ------------------------------------------------------------------- the front panel
  // The last address and the last word that went by, for lamps that follow with 30 ms. It takes only values
  // that are in registers, and the two can be of different references. A load or a store is more
  // important than the fetch of an instruction. Work that goes away later also shows.
  always_ff @(posedge clk) begin
    {view.status, view.flags, view.relocate, view.wide, view.spaces} <= {status, flags, relocate, wide, spaces};
    view.request <= request;
    view.fp <= !fp_empty;
    view.window <= tail - head;
    view.retired <= c_last_place;
    view.units <= {x_valid[0], x_valid[1], m_valid, ms_valid, unit_busy[0], unit_busy[1], fp_busy, reg_valid};
    view.i_miss <= f_busy;
    view.d_miss <= miss != M_NO;
    if (m_valid && m_good) {view.pa, view.va, view.d_space} <= {m_pa, m_va, m_load.map[0]};
    else if (ms_valid) {view.pa, view.va, view.d_space} <= {ms_pa, ms_va, ms_store.map[0]};
    else if (f_view_valid) {view.pa, view.va, view.d_space} <= {f_view_pa, f_view_pc, 1'b0};
    if (write_q[B_LOAD].valid) view.word <= result_q[B_LOAD];
    else if (write) view.word <= write_data & {{8{write_bytes[1]}}, {8{write_bytes[0]}}};
    else if (reg_valid && reg_write) view.word <= reg_data;
    else if (f_view_valid) view.word <= f_view_word;
  end

  wire unused_ok = &{1'b0, data_put_at[0], data_put_at[1], address_put_at[0], address_put_at[1], i_read_at};
endmodule
