// The PDP-11 core (docs/pdp11/core.md): out of order, and the end of the instructions in
// order. This form starts one place of the window in each clock.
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
    parameter int SET_BITS = 9  // the sets of each cache. Fewer are for tests
) (
    input  logic        clk,
    input  logic        reset,
    // The state, while the core is stopped: 0 to 15 the registers, 16 the PS, 17 the PC,
    // 18 the bits of MMR0 and MMR3 that the core needs, 20 the size of the memory, 21 the
    // stack limit, 32 and 33 the pages with a write, 64 to 127 the pages (PDR, PAR). The PS
    // can also write them while an access to a register waits for it.
    input  logic        set_valid,
    input  logic [6:0]  set_at,
    input  logic [31:0] set_data,
    input  logic [6:0]  get_at,
    output logic [31:0] get_data,
    input  logic        run,
    input  logic [31:0] limit,       // the number of instructions
    output logic        stopped,
    output stop_e       cause,
    output logic [31:0] count,
    // An access to a register that the core does not have, or the vector of an interrupt.
    // `reg_at` is in the I/O page. After an error, the core stops before the instruction.
    output logic        reg_valid,
    output logic        reg_write,
    output logic        reg_vector,
    output logic [12:0] reg_at,
    output logic [15:0] reg_data,
    output logic [1:0]  reg_bytes,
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
    // After the end of each instruction: the registers and the PC.
    output logic        record,
    output logic        record_interrupt,
    output logic [15:0][15:0] record_registers,
    output logic [15:0] record_ps,
    output logic [15:0] record_pc
);
  localparam int TOP = 4 + SET_BITS;  // the highest bit of an address that selects a set
  localparam int ALUQ = 6, LOADQ = 4, ADDRESSQ = 4, DATAQ = 4;

  // ---------------------------------------------------------------- the state of the machine
  logic [15:0] registers[16];
  flags_t flags;
  logic [15:0] pc;
  status_t status;
  logic relocate;  // MMR0 bit 0
  logic [2:0] spaces;  // MMR3 bits 2 to 0: a D space for the kernel, the supervisor, the user
  logic wide;  // addresses of 22 bits, else 18
  logic [15:0] memory_top;
  logic [15:0] stack_limit;  // the first address that needs no trap
  logic [63:0] written, accessed;  // W and A of the pages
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
  logic [15:0] redirect_pc, late_pc;
  logic wrong_valid;  // a wrong branch waits for its end
  num_t wrong_num;
  logic [15:0] wrong_pc;
  logic start_run;
  assign start_run = state == S_STOPPED && run && stopped;

  wake_t wake[BANKS], write_x[BANKS], write_q[BANKS];
  logic [15:0] result[BANKS], result_q[BANKS];
  flags_t x_flags[2], x_flags_q[2];

  num_t head, tail, safe, safe_end;
  logic window_empty;
  assign window_empty = head == tail;

  // --------------------------------------------------------------------------- the front end
  logic f_valid, f_error, f_take, f_busy, go, go_q;
  logic [15:0] f_word[3], f_pc, f_follow, f_guess, go_pc;
  logic [1:0] f_words, f_counter;
  logic code_wait;  // the stores must be in the memory before the next fetch
  logic front_idle;
  logic [5:0] f_page_at[4];
  page_t f_page[4];
  always_comb for (int k = 0; k < 4; k++) f_page[k] = '{page_rule[f_page_at[k]], page_base[f_page_at[k]]};
  logic learn, learn_condition, learn_taken, learn_new;
  logic [15:0] learn_pc, learn_target;
  logic [1:0] learn_counter;
  logic look_hit, code_remove;
  logic [21:5] look_at;
  logic [21:5] code_remove_at;
  logic i_read, m_read;
  logic [21:5] i_read_at, m_read_at;

  kb11_fetch #(
      .SET_BITS(SET_BITS)
  ) fetch (
      .clk(clk),
      .reset(reset),
      .go(go),
      .go_pc(go_pc),
      .go_path(go_path),
      .go_push(go_push),
      .go_push_r5(go_link == LINK_PUSH_R5),
      .go_return(go_return),
      .hold(code_wait),
      .halt(state != S_RUN),
      .busy(f_busy),
      .idle(front_idle),
      .map(pages_of(status.mode, 1'b0, relocate, spaces)),
      .wide(wide),
      .page_at(f_page_at),
      .page(f_page),
      .memory_top(memory_top),
      .valid(f_valid),
      .word(f_word),
      .words(f_words),
      .pc(f_pc),
      .follow(f_follow),
      .guess(f_guess),
      .counter(f_counter),
      .path(f_path),
      .error(f_error),
      .take(f_take),
      .learn(learn),
      .learn_pc(learn_pc),
      .learn_condition(learn_condition),
      .learn_taken(learn_taken),
      .learn_new(learn_new),
      .learn_counter(learn_counter),
      .learn_target(learn_target),
      .learn_path(c_ended.path),
      .learn_indirect(c_ended.indirect),
      .learn_link(c_ended.link),
      .ended_path(ended_path),
      .look_at(look_at),
      .look_hit(look_hit),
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
  path_t f_path, ended_path, redirect_path, late_path, go_path;
  link_e redirect_link, late_link, go_link;
  logic redirect_taken, late_taken, go_push;
  logic [15:0] redirect_return, late_return, go_return;
  assign go_link = redirect_q ? redirect_link : late_link;
  assign go_return = redirect_q ? redirect_return : late_return;
  assign go_push = (redirect_q || late_q) && go_link inside {LINK_PUSH_PC, LINK_PUSH_R5};
  always_comb
    if (redirect_q) go_path = path_after(redirect_path, redirect_taken, redirect_pc, redirect_link);
    else if (late_q) go_path = path_after(late_path, late_taken, late_pc, late_link);
    else go_path = ended_path;

  // ----------------------------------------------------------------------- K: the places
  logic k_valid, k_error, r_valid, r_ready, r_fire;
  logic [15:0] k_word[3], k_pc, k_follow, k_guess;
  logic [1:0] k_counter;
  logic [2:0] k_phase, k_next_phase;
  place_t k_place, k_decoded;
  logic k_done, k_go, k_trap, k_end;
  logic [15:0] k_store_data;
  // The pushes of a trap need the new PS, and also the old flags: all before them is done.
  // If an interrupt waits, no new instruction leaves this stage. When the core is empty, the
  // interrupt comes. After SPL, one more instruction comes first.
  logic k_interrupt, k_waits, k_empty, k_take, interrupt_waits, after_spl;
  logic [15:0] vector;
  assign k_empty = state == S_RUN && window_empty && !c_valid && !r_valid && !go && !flush && !fence;
  assign k_waits = interrupt_waits && !k_interrupt && k_phase == '0 && !(k_empty && after_spl);
  assign k_take = k_empty && k_phase == '0 && !k_interrupt && !after_spl && !at_limit &&
      request > status.level;
  assign k_go = k_valid && r_ready && !k_waits && !(k_trap && k_phase == 3'd2 && !(
      !r_valid && safe == tail && head == safe_end && !c_valid));
  assign k_done = k_go && k_place.last;
  assign f_take = (!k_valid || k_done) && !k_interrupt && !k_take;
  kb11_decode decode (
      .word(k_word),
      .pc(k_pc),
      .next(k_follow),
      .status(status),
      .flags(flags),
      .relocate(relocate),
      .spaces(spaces),
      .interrupt(k_interrupt),
      .vector_in(vector),
      .new_ps(new_ps),
      .phase(k_phase),
      .next_phase(k_next_phase),
      .trap(k_trap),
      .store_data(k_store_data),
      .place(k_decoded)
  );
  always_comb begin
    k_place = k_decoded;
    if (k_error) begin
      k_place = '0;
      {k_place.stop, k_place.last} = '1;
    end
  end

  place_t r_place;
  path_t k_path, r_path;
  logic [15:0] r_follow, r_guess, r_store_data;
  logic [1:0] r_counter;
  assign r_ready = !r_valid || r_fire;
  always_ff @(posedge clk) begin
    if (f_take) begin
      k_valid <= f_valid;
      k_error <= f_error;
      k_word <= f_word;
      k_pc <= f_pc;
      k_follow <= f_follow;
      k_guess <= f_guess;
      k_counter <= f_counter;
      k_path <= f_path;
      k_phase <= '0;
    end else if (k_go) begin
      k_phase <= k_next_phase;
    end
    // After a trap or a return, the core starts at the new PC.
    if (k_take) begin
      k_interrupt <= 1'b1;
      k_valid <= 1'b0;
    end
    if (reg_vector && reg_done) begin
      k_valid <= 1'b1;
      k_error <= 1'b0;
      k_word[0] <= 16'o4;
      k_follow <= pc;
      vector <= reg_answer;
    end
    interrupt_waits <= request > status.level;
    if (k_end || k_done && k_place.special inside {DO_TRAP, DO_RETURN}) {k_end, k_valid} <= 2'b10;
    if (r_ready) begin
      r_valid <= k_go;
      r_store_data <= k_store_data;
      r_place <= k_place;
      r_follow <= k_follow;
      r_guess <= k_guess;
      r_counter <= k_counter;
      r_path <= k_path;
    end
    if (go || state != S_RUN) {k_valid, k_end, k_interrupt, r_valid} <= '0;
    if (reset) {k_valid, k_end, k_interrupt, r_valid, interrupt_waits} <= '0;
  end

  // -------------------------------------------------------------------------- R: the tags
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
    logic [1:0]  counter;
    logic [15:0] follow;
    logic [15:0] next;
    logic [11:0] path;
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
  (* ram_style = "distributed" *) ended_t ended[WINDOW];
  (* ram_style = "distributed" *) branch_t branches[WINDOW];
  logic [WINDOW-1:0] last_of, bad, code_of, register_of, trap_of, return_of, wait_alu, wait_load, wait_address, wait_data;
  logic [WINDOW-1:0] busy[BANKS];

  tag_t rat[NAMES];
  logic lane;  // the next ALU
  tag_t r_alu, r_load, r_load_base, r_store_base, r_write;
  tag_t r_a, r_b, r_c, r_at_load, r_at_store, r_data;
  logic r_taken, r_late, r_flags_ok, window_full;
  logic [15:0] r_next, r_other;
  localparam tag_t READY = '{done: 1'b1, bank: 3'd0, num: 6'd0};

  // The stores that wait, in a ring. The first ones are of instructions that ended.
  logic [STORES-1:0] s_valid, s_ended, s_address, s_has_data, s_byte, s_code, s_unknown, s_register;
  logic [STORES-1:0] s_older[STORES];
  logic [21:0] s_pa[STORES];
  logic [15:0] s_data[STORES];
  logic [5:0] s_page[STORES];
  num_t s_num[STORES];
  logic [2:0] s_tail, s_end, s_drain, s_check;
  logic s_free;
  logic [2:0] s_free_at;
  logic [STORES-1:0] s_freed;
  assign s_freed = s_free ? STORES'(1) << s_free_at : '0;

  typedef struct packed {
    logic       valid;
    logic [2:0] at;
  } store_wake_t;
  store_wake_t store_wake[2];
  function automatic logic [STORES-1:0] still(input logic [STORES-1:0] s, input store_wake_t w[2]);
    for (int k = 0; k < STORES; k++)
      still[k] = s[k] && !(w[0].valid && w[0].at == 3'(k)) && !(w[1].valid && w[1].at == 3'(k));
  endfunction

  // The table of the names forgets a place two clocks after `head` leaves it. Until then, no new
  // place can have its bit in `busy`.
  assign window_full = tail - head >= num_t'(WINDOW - 2);
  always_comb begin
    r_alu = '{1'b0, {2'd0, lane}, tail};
    r_load = '{1'b0, 3'(B_LOAD), tail};
    r_load_base = '{1'b0, 3'(B_LOAD_BASE), tail};
    r_store_base = '{1'b0, 3'(B_STORE_BASE), tail};
    r_write = r_place.alu && !r_place.write_load ? r_alu : r_load;
    // The source has its value before the destination changes a register. The destination
    // and the address of the store see the change of the load.
    r_at_load = r_place.load_at.based ? rat[r_place.load_at.base] : READY;
    r_a = r_place.a == FROM_NAME ? rat[r_place.a_name] : r_place.a == FROM_LOAD ? r_load : READY;
    r_b = r_place.b == FROM_NAME ? rat[r_place.b_name] : r_place.b == FROM_LOAD ? r_load : READY;
    r_at_store = r_place.store_at.based ? rat[r_place.store_at.base] : READY;
    if (r_place.load && r_place.load_at.change) begin
      if (r_place.b == FROM_NAME && r_place.b_name == r_place.load_at.base) r_b = r_load_base;
      if (r_place.store_at.based && r_place.store_at.base == r_place.load_at.base)
        r_at_store = r_load_base;
    end
    r_c = r_place.needs_nzv ? rat[N_NZV] : r_place.needs_c ? rat[N_C] : READY;
    unique case (r_place.data)
      FROM_NONE: r_data = r_alu;
      FROM_LOAD: r_data = r_load;
      FROM_NAME: r_data = rat[r_place.data_name];
      default:   r_data = READY;
    endcase
    // BHI and BLOS read both names of the flags through one tag.
    r_flags_ok = !(r_place.needs_nzv && r_place.needs_c) || rat[N_NZV] == rat[N_C] ||
        rat[N_NZV].done && rat[N_C].done;

    // The next address: the front end has a guess, and here a direct target is known.
    r_taken = r_place.flow == FLOW_CONDITION && r_counter[1];
    unique case (r_place.flow)
      FLOW_NONE:      r_next = r_follow;
      FLOW_DIRECT:    r_next = r_place.target;
      FLOW_CONDITION: r_next = r_taken ? r_place.target : r_follow;
      default:        r_next = r_guess;
    endcase
    r_other = r_taken || r_place.flow == FLOW_JUMP ? r_follow : r_place.target;
    r_late = r_place.last && !r_place.stop && r_next != r_guess &&
        !(r_place.special inside {DO_TRAP, DO_RETURN});
  end

  logic q_valid, q_fire;
  assign r_fire = r_valid && state == S_RUN && !go && !wrong_valid && !flush &&
      !window_full && !(r_place.store && s_valid[s_tail]) && r_flags_ok && (!q_valid || q_fire) &&
      !(r_place.eis && eis_busy);

  // ------------------------------------------------------------------------- Q: the queues
  place_t q_place;
  num_t q_num;
  logic q_lane;
  logic [2:0] q_store;
  logic [STORES-1:0] q_older, q_unknown;
  tag_t q_a, q_b, q_c, q_at_load, q_at_store, q_data;
  logic alu_full[2], load_full, address_full, data_full;

  function automatic logic is_ready(input tag_t t, input logic [WINDOW-1:0] waits[BANKS],
                                    input wake_t w[BANKS]);
    is_ready = t.done;
    for (int b = 0; b < BANKS; b++)
      if (t.bank == 3'(b) && (!waits[b][t.num[4:0]] || w[b].valid && w[b].num == t.num))
        is_ready = 1'b1;
  endfunction

  logic q_own_address, q_needs_data;
  assign q_own_address = q_place.store && !q_place.rmw;
  assign q_needs_data = q_place.store && q_place.data != FROM_IMM;
  assign q_fire = q_valid && !(q_place.alu && alu_full[q_lane]) && !(q_place.load && load_full) &&
      !(q_own_address && address_full) && !(q_needs_data && data_full);

  always_ff @(posedge clk) begin
    late_q <= 1'b0;
    if (q_fire) q_valid <= 1'b0;
    q_older <= q_older & ~s_freed;
    q_unknown <= still(q_unknown, store_wake);
    for (int b = 0; b < BANKS; b++) if (wake[b].valid) busy[b][wake[b].num[4:0]] <= 1'b0;
    s_unknown <= still(s_unknown, store_wake);
    if (r_fire) begin
      q_valid <= !(r_place.stop) && (r_place.alu || r_place.load || r_place.store);
      q_place <= r_place;
      q_num <= tail;
      q_lane <= lane;
      q_store <= s_tail;
      q_older <= s_valid & ~s_freed;
      q_unknown <= still(s_unknown, store_wake);
      {q_a, q_b, q_c, q_at_load, q_at_store, q_data} <= {r_a, r_b, r_c, r_at_load, r_at_store, r_data};
      late_q <= r_late;
      late_pc <= r_next;
      late_path <= r_path;
      late_link <= r_place.link;
      late_return <= r_follow;
      late_taken <= r_place.flow == FLOW_DIRECT || r_place.flow == FLOW_JUMP || r_taken;
      tail <= tail + 6'd1;
      if (r_place.alu) begin
        lane <= !lane;
        busy[{2'd0, lane}][tail[4:0]] <= 1'b1;
      end
      if (r_place.load) begin
        busy[B_LOAD][tail[4:0]] <= 1'b1;
        busy[B_LOAD_BASE][tail[4:0]] <= 1'b1;
      end
      if (r_place.store) busy[B_STORE_BASE][tail[4:0]] <= 1'b1;
      if (r_place.store) begin
        s_unknown[s_tail] <= 1'b1;
        s_tail <= s_tail + 3'd1;
      end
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
  always_ff @(posedge clk) begin
    if (r_fire) begin
      ended[tail[4:0]] <= '{
          last: r_place.last,
          load_change: r_place.load && r_place.load_at.change,
          load_base: r_place.load_at.base,
          store_change: r_place.store && r_place.store_at.change && !r_place.rmw,
          store_base: r_place.store_at.base,
          write: (r_place.write || r_place.write_load) && !r_place.write_name[4],
          write_name: r_place.write_name,
          write_bank: r_write.bank[1:0],
          write_nzv: r_place.write_nzv,
          write_c: r_place.write_c,
          flag_bank: r_place.alu ? r_alu.bank[1:0] : 2'(B_LOAD),
          store: r_place.store,
          special: r_place.special,
          level: r_place.target[2:0],
          flow: r_place.flow != FLOW_NONE,
          condition: r_place.flow == FLOW_CONDITION,
          taken: r_taken,
          fresh: r_late,
          counter: r_counter,
          follow: r_follow,
          next: r_next,
          path: r_path.older,
          indirect: r_place.flow == FLOW_JUMP,
          link: r_place.link
      };
      branches[tail[4:0]] <= '{r_taken, r_next, r_other, r_path, r_place.link};
    end
  end

  // The table of the names. After the end of a place, its results are in the registers.
  logic c_valid;
  num_t c_num;
  ended_t c_ended;
  always_ff @(posedge clk) begin
    if (c_valid) begin
      for (int n = 0; n < NAMES; n++)
        if (!rat[n].done && rat[n].num == c_num) rat[n] <= '{1'b1, 3'd0, 6'(n)};
    end
    if (r_fire) begin
      if (r_place.load && r_place.load_at.change) rat[r_place.load_at.base] <= r_load_base;
      if (r_place.store && r_place.store_at.change && !r_place.rmw)
        rat[r_place.store_at.base] <= r_store_base;
      if (r_place.write || r_place.write_load) rat[r_place.write_name] <= r_write;
      if (r_place.write_nzv) rat[N_NZV] <= r_place.alu ? r_alu : r_load;
      if (r_place.write_c) rat[N_C] <= r_place.alu ? r_alu : r_load;
    end
    if (flush || reset) for (int n = 0; n < NAMES; n++) rat[n] <= '{1'b1, 3'd0, 6'(n)};
  end

  // The new PC and PS of a trap or of a return, when their loads are done.
  logic [15:0] new_pc, new_ps;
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
    if (r_fire && r_place.new_pc) {new_pc_waits, new_pc_num} <= {1'b1, tail};
    if (r_fire && r_place.new_ps) {new_ps_waits, new_ps_num} <= {1'b1, tail};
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
    if (c_ended.special == DO_TRAP) begin
      new_status = status_of(new_ps);
      new_status.previous = status.mode;
    end
  end

  // MUL, DIV, ASH and ASHC.
  logic eis_busy, eis_hold, eis_lane;
  logic [15:0] eis_high, eis_low;
  flags_t eis_flags;
  logic [1:0] eis_pair, eis_start, eis_take_high, eis_take_low;
  always_comb begin
    for (int g = 0; g < 2; g++) begin
      eis_pair[g] = x_ok[g] && x_part[g].op == OP_PAIR;
      eis_start[g] = x_ok[g] && x_part[g].op inside {OP_MUL, OP_DIV, OP_ASH, OP_ASHC};
      eis_take_high[g] = x_ok[g] && x_part[g].op == OP_HIGH;
      eis_take_low[g] = x_ok[g] && x_part[g].op == OP_LOW;
    end
    eis_lane = eis_start[1];
  end
  kb11_eis eis (
      .clk(clk),
      .clear(flush || reset),
      .claim(r_fire && r_place.eis),
      .busy(eis_busy),
      .hold(eis_hold),
      .put_pair(eis_pair != '0),
      .new_pair(eis_pair[1] ? {x_a[1], x_b[1]} : {x_a[0], x_b[0]}),
      .start(eis_start != '0),
      .start_op(x_part[eis_lane].op),
      .start_source(x_a[eis_lane]),
      .start_register(x_b[eis_lane]),
      .take_high(eis_take_high != '0),
      .take_low(eis_take_low != '0),
      .high(eis_high),
      .low(eis_low),
      .flags(eis_flags)
  );

  // ------------------------------------------------------------------- I and G: the ALUs
  typedef struct packed {
    num_t        num;
    op_e         op;
    logic        is_byte;
    logic        a_imm, b_imm;
    logic        c_done;
    logic [1:0]  flow;
    logic [15:0] imm;
  } alu_part_t;
  typedef struct packed {
    num_t              num;
    logic              based;
    logic [15:0]       number;
    logic signed [3:0] step;
    logic              is_byte;
    logic              on_stack;
    logic [2:0]        map;
    logic              memory;
    logic              rmw;
    logic [2:0]        store;
  } address_part_t;
  typedef struct packed {
    num_t       num;
    logic [2:0] store;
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
  logic x_taken[2], x_wrong[2], x_ok[2];
  logic [15:0] x_target[2];

  for (genvar g = 0; g < 2; g++) begin : g_alu
    alu_part_t put_part, start_part;
    tag_t put_tag[3], start_tag[3];
    logic [2:0] put_ready;
    logic [15:0] x_same, x_carry;
    logic start;
    logic [ALUQ-1:0] start_at, put_at;
    assign put_part = '{
        num: q_num,
        op: q_place.op,
        is_byte: q_place.is_byte,
        a_imm: q_place.a == FROM_IMM,
        b_imm: q_place.b == FROM_IMM,
        c_done: q_c.done,
        flow: q_place.flow,
        imm: q_place.imm
    };
    assign put_tag = '{q_a, q_b, q_c};
    assign put_ready = {is_ready(q_c, busy, wake), is_ready(q_b, busy, wake), is_ready(q_a, busy, wake)};
    kb11_queue #(
        .N(ALUQ),
        .S(3),
        .W($bits(alu_part_t))
    ) queue (
        .clk(clk),
        .clear(flush || reset),
        .wake(wake),
        .full(alu_full[g]),
        .put(q_fire && !redirect_q && q_place.alu && q_lane == 1'(g)),
        .put_tag(put_tag),
        .put_ready(put_ready),
        .put_data(put_part),
        .put_at(put_at),
        .hold(eis_hold ? takes : '0),
        .start(start),
        .start_at(start_at),
        .start_tag(start_tag),
        .start_data(start_part),
        .done(x_valid[g]),
        .done_at(x_at[g]),
        .done_good(x_good[g]),
        .done_again(1'b0)
    );
    // The parts that wait for the result of kb11_eis.sv.
    logic [ALUQ-1:0] takes;
    always_ff @(posedge clk)
      for (int k = 0; k < ALUQ; k++) if (put_at[k]) takes[k] <= q_place.op inside {OP_HIGH, OP_LOW};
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
      x_a[g] <= g_part[g].a_imm ? g_part[g].imm : g_word[2*g];
      x_b[g] <= g_part[g].b_imm ? g_part[g].imm : g_word[2*g+1];
      x_good[g] <= {g_c_good[g], g_good[2*g+1], g_good[2*g]};
      x_bank_flags[g] <= g_flags[g];
      x_load[g] <= g_load[g];
      x_of_load[g] <= !g_c[g].done && g_c[g].bank == 3'(B_LOAD);
      x_branch[g] <= branches[g_part[g].num[4:0]];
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
        .eis_high(eis_high),
        .eis_low(eis_low),
        .eis_flags(eis_flags),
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
  logic x_first;  // the older one of two
  logic x_any, x_second_older;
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
  logic [LOADQ-1:0] load_at, load_put_at, load_hold, wait_fill, ga_load_at, xa_load_at, m_at;
  logic [ADDRESSQ-1:0] store_at, ga_store_at, xa_store_at, address_put_at;
  logic [STORES-1:0] load_older[LOADQ], load_unknown[LOADQ];
  address_part_t q_load_part, q_store_part, load_part, store_part, ga_load, ga_store, xa_load, xa_store;
  logic load_start, store_start, ga_load_valid, ga_store_valid, xa_load_valid, xa_store_valid;
  tag_t q_at_load_tag[1], q_at_store_tag[1], load_tag[1], store_tag[1];
  logic m_valid, m_good, m_done;
  assign q_at_load_tag[0] = q_at_load;
  assign q_at_store_tag[0] = q_at_store;
  assign q_load_part = '{
      q_num,
      q_place.load_at.based,
      q_place.load_at.number,
      q_place.load_at.step,
      q_place.load_at.is_byte,
      q_place.load_at.on_stack && q_place.rmw,
      q_place.load_at.map,
      q_place.load_at.memory,
      q_place.rmw,
      q_store
  };
  assign q_store_part = '{
      q_num,
      q_place.store_at.based,
      q_place.store_at.number,
      q_place.store_at.step,
      q_place.store_at.is_byte,
      q_place.store_at.on_stack,
      q_place.store_at.map,
      q_place.store_at.memory,
      1'b0,
      q_store
  };
  always_comb
    for (int k = 0; k < LOADQ; k++)
      load_hold[k] = wait_fill[k] || wait_reg[k] || still(load_unknown[k], store_wake) != '0;

  logic load_put, store_put;
  assign load_put = q_fire && !redirect_q && q_place.load;
  assign store_put = q_fire && !redirect_q && q_own_address;
  kb11_queue #(
      .N(LOADQ),
      .S(1),
      .W($bits(address_part_t))
  ) load_queue (
      .clk(clk),
      .clear(flush || reset),
      .wake(wake),
      .full(load_full),
      .put(load_put),
      .put_tag(q_at_load_tag),
      .put_ready(is_ready(q_at_load, busy, wake)),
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
      .W($bits(address_part_t))
  ) address_queue (
      .clk(clk),
      .clear(flush || reset),
      .wake(wake),
      .full(address_full),
      .put(store_put),
      .put_tag(q_at_store_tag),
      .put_ready(is_ready(q_at_store, busy, wake)),
      .put_data(q_store_part),
      .put_at(address_put_at),
      .hold('0),
      .start(store_start),
      .start_at(store_at),
      .start_tag(store_tag),
      .start_data(store_part),
      .done(xa_store_valid),
      .done_at(xa_store_at),
      .done_good(xa_store_good),
      .done_again(1'b0)
  );

  logic xa_load_good, xa_store_good;
  logic [15:0] xa_load_base, xa_store_base;
  logic [STORES-1:0] ga_older, xa_older, m_older;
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
    ga_older <= '0;
    for (int k = 0; k < LOADQ; k++) if (load_at[k]) ga_older <= load_older[k] & ~s_freed;
    ga_store_valid <= store_start && !flush && !reset;
    ga_store_at <= store_at;
    ga_store <= store_part;
    g_tag[5] <= store_tag[0];

    xa_load_valid <= ga_load_valid && !flush && !reset;
    xa_load_at <= ga_load_at;
    xa_load <= ga_load;
    xa_load_base <= ga_load.based ? g_word[4] : 16'd0;
    xa_load_good <= g_good[4];
    xa_older <= ga_older & ~s_freed;
    xa_store_valid <= ga_store_valid && !flush && !reset;
    xa_store_at <= ga_store_at;
    xa_store <= ga_store;
    xa_store_base <= ga_store.based ? g_word[5] : 16'd0;
    xa_store_good <= g_good[5];

    for (int k = 0; k < LOADQ; k++) begin
      load_older[k] <= load_older[k] & ~s_freed;
      load_unknown[k] <= still(load_unknown[k], store_wake);
      if (load_put && load_put_at[k]) begin
        load_older[k] <= q_older & ~s_freed;
        load_unknown[k] <= still(q_unknown, store_wake);
      end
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
    m_older <= xa_older & ~s_freed;
  end

  // A word that comes to the load `answer_num` from the memory or from a register.
  logic answer_ready, m_answer, m_register;
  num_t answer_num;
  logic [15:0] answer;
  always_ff @(posedge clk) m_answer <= answer_ready && answer_num == xa_load.num;
  assign m_register = in_registers(m_pa);
  logic m_error, m_unknown, m_hit0, m_hit1, m_ok, m_miss, m_any, m_forward;
  logic [STORES-1:0] m_same, m_youngest, m_covers;
  logic [15:0] m_store, m_data;
  logic fill_now;  // a line is ready
  assign m_error = access_error(m_page, m_va, m_pa, 1'b1, m_load.rmw, m_load.is_byte, m_load.on_stack, m_load.memory);
  assign m_hit0 = m_tag0 == {1'b1, m_pa[21:TOP+1]};
  assign m_hit1 = m_tag1 == {1'b1, m_pa[21:TOP+1]};
  always_comb begin
    m_unknown = (m_older & s_valid & ~s_address) != '0;
    for (int k = 0; k < STORES; k++) begin
      m_same[k] = m_older[k] && s_valid[k] && s_address[k] && s_pa[k][21:1] == m_pa[21:1];
      m_covers[k] = s_has_data[k] && (!s_byte[k] || m_load.is_byte && s_pa[k][0] == m_pa[0]);
    end
    // No other match has the youngest one among its older stores.
    for (int k = 0; k < STORES; k++) begin
      m_youngest[k] = m_same[k];
      for (int j = 0; j < STORES; j++) if (m_same[j] && s_older[j][k]) m_youngest[k] = 1'b0;
    end
    m_any = m_same != '0;
    m_forward = (m_youngest & m_covers) != '0;
    m_store = '0;
    for (int k = 0; k < STORES; k++) m_store |= s_data[k] & {16{m_youngest[k]}};
    m_data = m_any ? m_store : m_answer ? answer : m_hit1 ? m_word1 : m_word0;
    // No line of the caches is in the I/O page.
    m_ok = m_valid && m_good && !m_error && !m_unknown &&
        (m_any ? m_forward && !m_register : m_answer || m_hit0 || m_hit1);
    m_miss = m_valid && m_good && !m_error && !m_unknown && !m_any && !m_answer && !m_hit0 && !m_hit1 &&
        !m_register;
    // An error also ends the load: the instruction then stops the core.
    m_done = m_ok || m_good && m_error;
    result[B_LOAD] = m_data;
    if (m_load.is_byte) begin
      result[B_LOAD][7:0] = m_pa[0] ? m_data[15:8] : m_data[7:0];
      result[B_LOAD][15:8] = {8{result[B_LOAD][7]}};
    end
    write_x[B_LOAD] = '{m_ok, m_load.num};
  end

  // A store finds its address in X. Its errors come one clock later.
  logic ms_valid, ms_error;
  address_part_t ms_store;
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
  data_part_t q_data_part, data_part, gd_part, xd_part;
  tag_t q_data_tag[1], data_tag[1];
  logic data_start, gd_valid, xd_valid, xd_good;
  logic [DATAQ-1:0] data_at, gd_at, xd_at, data_put_at;
  logic [15:0] xd_word;
  assign q_data_part = '{q_num, q_store};
  assign q_data_tag[0] = q_data;
  kb11_queue #(
      .N(DATAQ),
      .S(1),
      .W($bits(data_part_t))
  ) data_queue (
      .clk(clk),
      .clear(flush || reset),
      .wake(wake),
      .full(data_full),
      .put(q_fire && !redirect_q && q_needs_data),
      .put_tag(q_data_tag),
      .put_ready(is_ready(q_data, busy, wake)),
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
  always_ff @(posedge clk) begin
    gd_valid <= data_start && !flush && !reset;
    gd_at <= data_at;
    gd_part <= data_part;
    g_tag[6] <= data_tag[0];
    xd_valid <= gd_valid && !flush && !reset;
    xd_at <= gd_at;
    xd_part <= gd_part;
    xd_word <= g_word[6];
    xd_good <= g_good[6];
  end

  // ----------------------------------------------------------------- G: the register banks
  always_ff @(posedge clk) begin
    result_q <= result;
    x_flags_q <= x_flags;
    for (int b = 0; b < BANKS; b++) write_q[b] <= '{write_x[b].valid && !flush && !reset, write_x[b].num};
  end
  // Two bits for each place of a bank say if the word is there: if they are different. A new
  // place makes them equal, and the result makes them different. So each of the two memories
  // has one write port.
  (* ram_style = "distributed" *) logic [BANKS-1:0] fresh[64];
  logic [BANKS-1:0] filled_at_tail, read_filled[PORTS], read_flags_filled[2];
  always_ff @(posedge clk) if (r_fire) fresh[tail] <= filled_at_tail;
  for (genvar b = 0; b < BANKS; b++) begin : g_filled
    (* ram_style = "distributed" *) logic filled[64];
    always_ff @(posedge clk) if (write_q[b].valid) filled[write_q[b].num] <= !fresh[write_q[b].num][b];
    assign filled_at_tail[b] = filled[tail];
    always_comb begin
      for (int p = 0; p < PORTS; p++) read_filled[p][b] = filled[g_tag[p].num];
      for (int g = 0; g < 2; g++) read_flags_filled[g][b] = filled[g_c[g].num];
    end
  end
  logic [BANKS-1:0] unit_valid;
  assign unit_valid = {xa_store_valid, xa_load_valid, m_valid, x_valid[1], x_valid[0]};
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
    always_comb begin
      g_word[p] = registers[g_tag[p].num[3:0]] & {16{g_tag[p].done}};
      g_good[p] = g_tag[p].done;
      for (int b = 0; b < BANKS; b++) begin
        g_word[p] |= result[b] & {16{here[b]}};
        g_word[p] |= result_q[b] & {16{late[b]}};
        g_word[p] |= word[b] & {16{mine[b] && !here[b] && !late[b]}};
        g_good[p] |= now[b] || late[b] || mine[b] && read_filled[p][b] != fresh[g_tag[p].num][b];
      end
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
    assign there = read_flags_filled[g] ^ fresh[g_c[g].num];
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
  // instructions after the store start again.
  logic check_q;
  logic [2:0] check_at;
  logic [2:0] s_end_next;
  logic check_now;
  assign check_now = s_valid[s_check] && s_address[s_check];
  assign look_at = s_pa[s_check][21:5];
  assign s_end_next = s_end + 3'(c_valid && c_ended.store);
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
      s_data[xd_part.store] <= s_byte[xd_part.store] ? {2{xd_word[7:0]}} : xd_word;
    end
    check_q <= check_now && !flush && !reset;
    check_at <= s_check;
    if (check_now) s_check <= s_check + 3'd1;
    if (check_q) s_code[check_at] <= look_hit;
    for (int k = 0; k < STORES; k++) s_older[k] <= s_older[k] & ~s_freed;
    s_valid <= s_valid & ~s_freed;
    if (r_fire && r_place.store) begin
      s_valid[s_tail] <= 1'b1;
      s_ended[s_tail] <= 1'b0;
      s_address[s_tail] <= 1'b0;
      s_has_data[s_tail] <= r_place.data == FROM_IMM;
      s_data[s_tail] <= r_store_data;
      s_byte[s_tail] <= r_place.is_byte;
      s_num[s_tail] <= tail;
      s_older[s_tail] <= s_valid & ~s_freed;
    end
    if (c_valid && c_ended.store) s_ended[s_end] <= 1'b1;
    s_end <= s_end_next;
    if (flush) begin
      for (int k = 0; k < STORES; k++)
        if (!s_ended[k] && !(c_valid && c_ended.store && s_end == 3'(k))) s_valid[k] <= 1'b0;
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
  logic miss_way, m_busy;
  logic [1:0] miss_word;
  logic [3:0] miss_write;
  logic [63:0] miss_line[4];
  (* ram_style = "distributed" *) logic last_way[1<<SET_BITS];
  line_t d_tag0, d_tag1;
  logic drain_start, drain_done;
  // The memory answers the reads in their order. So a line for the instructions can still come
  // while this one asks.
  assign m_busy = miss == M_DATA;
  assign m_read = miss == M_ASK;
  assign m_read_at = miss_at;
  assign read = m_read || i_read;
  assign read_at = m_read ? m_read_at : i_read_at;
  assign fill_now = miss == M_END;
  // While a line comes, the stores to other lines go on. Its words need the port of the cache.
  // An access to a register waits for the stores, and a miss waits for this access.
  function automatic logic can_drain(input logic [2:0] k);
    can_drain = s_valid[k] && s_ended[k] && !s_register[k] &&
        (miss == M_NO || miss == M_WAIT && reg_state != REG_NO || miss == M_DATA && miss_word == '0 && s_pa[k][21:5] != miss_at);
  endfunction
  logic [2:0] s_after;
  logic drain_more, drain_free;  // the next one, too; a store to a register, which is done
  assign s_after = s_drain + 3'd1;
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
    if (page_write) {written[reg_page], accessed[reg_page]} <= '0;
    if (set_valid && set_at[6]) accessed[set_at[5:0]] <= set_data[23];

    for (int k = 0; k < LOADQ; k++) begin
      if (fill_now) wait_fill[k] <= 1'b0;
      if (m_miss && m_at[k] && !fill_now) wait_fill[k] <= 1'b1;
      if (load_put && load_put_at[k]) wait_fill[k] <= 1'b0;
      // The load of the miss gets its word before the line is in the cache.
      if (miss_answer && miss_from[k]) wait_fill[k] <= 1'b0;
      if (m_valid && m_good && !m_error && m_register && !m_answer && m_at[k]) begin
        wait_reg[k] <= 1'b1;
        reg_load_at[k] <= m_pa[12:0];
        reg_load_num[k] <= m_load.num;
      end
      if (reg_ends && !reg_write && !reg_vector && reg_from[k] || load_put && load_put_at[k] || flush)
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
    if (set_valid && set_at[6:1] == 6'd16) written[32*set_at[0]+:32] <= set_data;
    if (reset) begin
      drain <= D_NO;
      miss <= M_NO;
      s_drain <= '0;
      {s_free, answer_ready, miss_alive} <= '0;
      wait_fill <= '0;
      wait_reg <= '0;
    end
  end
  logic i_busy;
  assign i_busy = i_read;
  // The word that the load of the miss waits for.
  logic miss_alive, miss_answer;
  logic [LOADQ-1:0] miss_from;
  logic [4:1] miss_want;
  num_t miss_num;
  assign miss_answer = miss == M_DATA && data_valid && miss_word == miss_want[4:3] && miss_alive && !flush;

  // ---------------------------------------------------------------------- the registers
  // An access to the I/O page starts when it is the oldest work of the core. The PS and the
  // registers of the pages are here. The PS (the processor of the board) does the others.
  //
  // A load waits in its queue, and gets the word as an answer. A store happens before the end
  // of its instruction. Then all instructions after it start again, because it can change
  // the pages, the mode, the flags or the memory.
  typedef enum logic [1:0] {REG_NO, REG_HERE, REG_AWAY} reg_e;
  reg_e reg_state;
  logic [LOADQ-1:0] wait_reg, reg_from;
  logic [12:0] reg_load_at[LOADQ];
  num_t reg_load_num[LOADQ];
  logic reg_ends, reg_bad, reg_quiet, reg_oldest, reg_store, reg_did, reg_changed, page_write, reg_waits;
  num_t reg_num;
  logic [5:0] reg_page;
  logic [15:0] reg_word, page_pdr;
  logic reg_is_page, reg_is_ps;
  status_t ps_status;
  flags_t ps_flags;
  assign reg_page = reg_state == REG_NO ? get_at[5:0] : page_of_register(reg_at);
  assign reg_is_page = !reg_vector && is_page_register(reg_at);
  assign reg_is_ps = !reg_vector && reg_at[12:1] == PS_AT[12:1];
  // The store of the same place must have a right address first: an access cannot go back.
  assign reg_oldest = state == S_RUN && safe_here && head == safe_end && !c_valid && !fence && !at_limit &&
      !bad[s_at] && !wait_address[s_at];
  // A miss and an access here have one register for their answer.
  logic reg_free;
  assign reg_free = miss inside {M_NO, M_WAIT};
  assign reg_quiet = (s_valid & s_ended) == '0 && drain == D_NO && write_idle && reg_free;
  assign reg_store = register_of[s_at] && !reg_did && !wait_alu[s_at] && !wait_load[s_at] && !wait_data[s_at];
  always_comb for (int k = 0; k < LOADQ; k++) reg_from[k] = wait_reg[k] && reg_load_num[k] == safe;
  assign reg_valid = reg_state == REG_AWAY;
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
    reg_word = reg_state == REG_AWAY ? reg_answer : reg_is_ps ? status_word(status, flags) :
        reg_at[5] ? page_base[reg_page] : page_pdr;
    reg_waits = !(reg_is_ps && reg_free || reg_is_page && reg_quiet);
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
        if (k_take) begin
          reg_state <= REG_HERE;
          reg_vector <= 1'b1;
          reg_write <= 1'b0;
          reg_at <= '0;
        end else if (reg_oldest && reg_from != '0 && !answer_ready) begin
          reg_state <= REG_HERE;
          reg_write <= 1'b0;
          reg_at <= '0;
          for (int k = 0; k < LOADQ; k++) if (reg_from[k]) reg_at <= reg_load_at[k];
        end else if (reg_oldest && reg_store) begin
          reg_state <= REG_HERE;
          reg_write <= 1'b1;
          reg_at <= s_pa[s_end][12:0];
          reg_data <= s_data[s_end];
          reg_bytes <= s_byte[s_end] ? {s_pa[s_end][0], !s_pa[s_end][0]} : 2'b11;
        end
      end
      REG_HERE:
      if (reg_ends) reg_state <= REG_NO;
      else if (!reg_is_page && !reg_is_ps && reg_quiet) reg_state <= REG_AWAY;
      default: if (reg_done) reg_state <= REG_NO;
    endcase
    if (forget && reg_valid) reg_changed <= 1'b1;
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
  logic fence, fence_code, fence_go, code_seen, safe_here, safe_go, at_limit;
  logic [31:0] safe_count;
  logic c_flush, c_code, c_go, c_flushes, ps_did;
  logic [4:0] s_at;
  assign s_at = safe[4:0];
  assign safe_here = safe != tail;
  assign at_limit = safe == safe_end && safe_count == limit;
  // The software does a return to a program with the T bit, or to the mode that does not exist.
  logic wrong_return;
  assign wrong_return = return_of[s_at] && !wait_load[s_at] &&
      (returned.trace || returned.mode == 2'd2);
  // The store of the instruction to a register comes first.
  assign safe_go = state == S_RUN && !(register_of[s_at] && !reg_did) && safe_here && !fence && !bad[s_at] && !wrong_return && !wait_alu[s_at] &&
      !wait_load[s_at] && !wait_address[s_at] && !wait_data[s_at] && !at_limit;
  logic ends;  // the place at `head` ends
  ended_t h_ended;
  assign ends = head != safe_end;
  assign h_ended = ended[head[4:0]];
  assign c_flushes = ends && fence && head + 6'd1 == safe_end;

  // The results, from the banks.
  (* ram_style = "distributed" *) logic [15:0] c_bank0[64], c_bank1[64], c_bank2[64], c_bank3[64], c_bank4[64];
  (* ram_style = "distributed" *) flags_t c_flags0[64], c_flags1[64];
  always_ff @(posedge clk) begin
    if (write_q[0].valid) c_bank0[write_q[0].num] <= result_q[0];
    if (write_q[1].valid) c_bank1[write_q[1].num] <= result_q[1];
    if (write_q[2].valid) c_bank2[write_q[2].num] <= result_q[2];
    if (write_q[3].valid) c_bank3[write_q[3].num] <= result_q[3];
    if (write_q[4].valid) c_bank4[write_q[4].num] <= result_q[4];
    if (write_q[0].valid) c_flags0[write_q[0].num] <= x_flags_q[0];
    if (write_q[1].valid) c_flags1[write_q[1].num] <= x_flags_q[1];
  end
  logic [15:0] h_load, c_write, c_load_base, c_store_base, c_next;
  flags_t c_flags;
  logic c_wrong;
  assign h_load = c_bank2[head];
  assign c_next = c_wrong ? wrong_pc : c_ended.special inside {DO_TRAP, DO_RETURN} ? new_pc : c_ended.next;
  assign flush = c_flush || state == S_ENDS;

  always_ff @(posedge clk) begin
    for (int g = 0; g < 2; g++) done_alu[g] <= '{x_ok[g] && !flush && !reset, x_part[g].num};
    done_load <= '{m_valid && m_done && !flush && !reset, m_load.num};
    done_data <= '{xd_valid && xd_good && !flush && !reset, xd_part.num};
    for (int g = 0; g < 2; g++) if (done_alu[g].valid) wait_alu[done_alu[g].num[4:0]] <= 1'b0;
    if (done_load.valid) wait_load[done_load.num[4:0]] <= 1'b0;
    if (done_data.valid) wait_data[done_data.num[4:0]] <= 1'b0;
    if (check_q) begin
      wait_address[s_num[check_at][4:0]] <= 1'b0;
      code_of[s_num[check_at][4:0]] <= look_hit;
    end
    if (m_valid && m_good && m_error) bad[m_load.num[4:0]] <= 1'b1;
    if (ms_error) bad[ms_store.num[4:0]] <= 1'b1;
    if (ms_valid && !ms_error && in_registers(ms_pa)) register_of[ms_store.num[4:0]] <= 1'b1;
    if (m_ok && m_load.rmw && m_register) register_of[m_load.num[4:0]] <= 1'b1;
    if (reg_bad && !reg_vector) bad[reg_num[4:0]] <= 1'b1;
    if (reg_ends && reg_write && !reg_bad) begin
      reg_did <= 1'b1;
      s_register[s_end] <= 1'b1;
      if (reg_state == REG_HERE && reg_is_ps) begin
        {status, flags} <= {ps_status, ps_flags};
        ps_did <= reg_bytes[0];
      end
    end
    if (r_fire) begin
      last_of[tail[4:0]] <= r_place.last;
      bad[tail[4:0]] <= r_place.stop;
      code_of[tail[4:0]] <= 1'b0;
      register_of[tail[4:0]] <= 1'b0;
      if (r_place.store) s_register[s_tail] <= 1'b0;
      trap_of[tail[4:0]] <= r_place.special == DO_TRAP;
      return_of[tail[4:0]] <= r_place.special == DO_RETURN;
      wait_alu[tail[4:0]] <= r_place.alu;
      wait_load[tail[4:0]] <= r_place.load;
      wait_address[tail[4:0]] <= r_place.store;
      wait_data[tail[4:0]] <= r_place.store && r_place.data != FROM_IMM;
    end

    if (safe_go) begin
      safe <= safe + 6'd1;
      code_seen <= code_seen || code_of[s_at];
      if (last_of[s_at]) begin
        safe_end <= safe + 6'd1;
        safe_count <= safe_count + 32'd1;
        code_seen <= 1'b0;
        if (code_seen || code_of[s_at] || reg_did || reg_changed) {fence, fence_code} <= '1;
        if (trap_of[s_at] || return_of[s_at]) {fence, fence_go} <= '1;
        if (wrong_valid && wrong_num == safe) fence <= 1'b1;
      end
    end

    if (ends) head <= head + 6'd1;
    c_valid <= ends && !reset;
    c_num <= head;
    c_ended <= h_ended;
    c_write <= h_ended.write_bank == 2'd0 ? c_bank0[head] :
        h_ended.write_bank == 2'd1 ? c_bank1[head] : h_load;
    c_load_base <= c_bank3[head];
    c_store_base <= c_bank4[head];
    c_flags <= h_ended.flag_bank == 2'd0 ? c_flags0[head] : h_ended.flag_bank == 2'd1 ?
        c_flags1[head] : {h_load[15], h_load == 16'd0, 2'b00};
    c_wrong <= wrong_valid && wrong_num == head;
    c_flush <= c_flushes;
    c_code <= c_flushes && fence_code;
    c_go <= c_flushes && fence_go;

    record <= c_valid && c_ended.last;
    record_interrupt <= k_interrupt;
    if (c_valid) begin
      if (c_ended.load_change) registers[c_ended.load_base[3:0]] <= c_load_base;
      if (c_ended.store_change) registers[c_ended.store_base[3:0]] <= c_store_base;
      if (c_ended.write) registers[c_ended.write_name[3:0]] <= c_write;
      // After a write of the low half of the PS, the flags are those of the word.
      if (c_ended.write_nzv && !ps_did) {flags.n, flags.z, flags.v} <= {c_flags.n, c_flags.z, c_flags.v};
      if (c_ended.write_c && !ps_did) flags.c <= c_flags.c;
      if (c_ended.special == DO_LEVEL) status.level <= c_ended.level;
      if (c_ended.last) after_spl <= c_ended.special == DO_LEVEL;
      if (c_ended.special inside {DO_TRAP, DO_RETURN}) begin
        status <= new_status;
        flags <= new_ps[3:0];
      end
      if (c_ended.last) begin
        pc <= c_next;
        count <= count + 32'd1;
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
      {fence, fence_code, fence_go, code_seen, reg_did, ps_did} <= '0;
    end

    unique case (state)
      S_STOPPED: begin
        stopped <= !clearing && !f_busy && miss == M_NO && s_valid == '0 && write_idle;
        if (start_run) begin
          state <= S_RUN;
          stopped <= 1'b0;
          cause <= STOP_NONE;
          safe_count <= '0;
          count <= '0;
          after_spl <= 1'b0;
        end
      end
      S_RUN:
      if (head == safe_end && !c_valid && !fence && safe_here && (bad[s_at] || wrong_return) &&
          !at_limit) begin
        state <= S_ENDS;
        cause <= k_interrupt ? STOP_INTERRUPT : STOP_INSTRUCTION;
      end else if (reg_vector && reg_done && reg_error) begin
        state <= S_ENDS;
        cause <= STOP_INTERRUPT;
      end else if (head == safe_end && !c_valid && !fence && at_limit) begin
        state <= S_ENDS;
        cause <= STOP_LIMIT;
      end
      default: state <= S_STOPPED;
    endcase

    clear_at <= clear_at + 1'b1;
    if (clear_at == '1) clearing <= 1'b0;

    if (set_valid) begin
      if (set_at < 7'd16) registers[set_at[3:0]] <= set_data[15:0];
      unique case (set_at)
        7'd16: begin
          flags <= set_data[3:0];
          status <= status_of(set_data[15:0]);
        end
        7'd17: pc <= set_data[15:0];
        7'd18: {wide, relocate, spaces} <= set_data[4:0];
        7'd20: memory_top <= set_data[15:0];
        7'd21: stack_limit <= set_data[15:0];
        default: ;
      endcase
    end
    if (reset) begin
      {head, safe, safe_end} <= '0;
      {fence, fence_code, fence_go, code_seen} <= '0;
      {c_valid, c_flush, c_code, c_go, go_q, code_wait, record, reg_did, ps_did, after_spl} <= '0;
      state <= S_STOPPED;
      stopped <= 1'b0;
      cause <= STOP_NONE;
      clearing <= 1'b1;
      clear_at <= '0;
    end
  end

  // A line for the instruction cache needs an empty core.
  assign front_idle = window_empty && !k_valid && !r_valid && !q_valid && !c_valid && s_valid == '0 &&
      drain == D_NO && write_idle && miss == M_NO && !go;

  always_comb begin
    learn = c_valid && c_ended.last && c_ended.flow;
    learn_pc = c_ended.follow - 16'd2;
    learn_condition = c_ended.condition;
    learn_taken = !c_ended.condition || c_ended.taken ^ c_wrong;
    learn_new = c_ended.fresh || c_wrong;
    learn_counter = c_ended.counter;
    learn_target = c_next;
  end

  always_comb begin
    get_data = get_at[6] ? {page_pdr, page_base[reg_page]} : 32'(registers[get_at[3:0]]);
    unique case (get_at)
      7'd16: get_data = 32'(status_word(status, flags));
      7'd17: get_data = 32'(pc);
      7'd22: get_data = 32'(vector);
      7'd32: get_data = written[31:0];
      7'd33: get_data = written[63:32];
      default: ;
    endcase
  end
  always_comb for (int k = 0; k < 16; k++) record_registers[k] = registers[k];
  assign record_ps = status_word(status, flags);
  assign record_pc = pc;

  wire unused_ok = &{1'b0, f_words, f_pc[0], data_put_at, address_put_at, i_read_at};
endmodule
