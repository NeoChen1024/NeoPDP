// The timing experiment of the PDP-11 core (docs/pdp11/core.md, "The timing experiment"):
// the paths that decide the clock of a core out of order, with the widths that it needs.
//
// The stages, and the loops that must close in one clock (*):
//
//   F1  the next fetch: the table of targets and the counters (*)
//   F2  the way of the instruction cache, the buffer
//   D   two instructions from the buffer, and the new head of the buffer (*)
//   R   the registers get their tags (*)
//   Q   the tags that are ready, the queues
//   I   the results wake the queues, and each queue selects a part (*)
//   G   the operands: the register banks and the bypass
//   X   the ALUs (* with G), the branch; the address units with the page address registers
//   M   the way of the data cache, the queue of the stores
//
// A tag is a bank and a place in it. Each unit writes its own bank, so that a bank has one
// write port: 0 and 1 for the ALUs, 2 for the loads, 3 and 4 for the address registers that
// the address units change.
//
// This is not the core. Nothing checks the function. What is not in these paths comes from
// `ext_in`: the misses, the traps, the end of the instructions and the free lists.
(* shreg_extract = "no" *)
module core_path #(
    // The page of an address: 0 = after the first adder; 1 = that of the base register, with
    // one adder of three numbers, and a check in M.
    parameter bit GUESS_PAGE = 1'b0,
    // The data of a load wake the queues: 0 = after the hit; 1 = before it.
    parameter bit GUESS_HIT  = 1'b0,
    // The places of the queue of each ALU, and of the queues of the loads and of the stores.
    parameter int ALUQ = 6,
    parameter int MEMQ = 4
) (
    input  logic        clk,
    input  logic [63:0] ext_in,
    output logic [63:0] probe
);
  localparam int BANKS = 5;
  localparam int STORES = 8;

  typedef struct packed {
    logic [2:0] bank;
    logic [4:0] place;
  } tag_t;
  typedef struct packed {
    logic       valid;
    logic [4:0] place;
  } wake_t;

  // The copies of ext for the parts, so that its fan-out is not a path.
  (* keep = "true" *)logic [63:0] ext, ext_f, ext_r, ext_q, ext_x, ext_m;
  always_ff @(posedge clk) begin
    ext   <= ext_in;
    ext_f <= ext;
    ext_r <= {ext[31:0], ext[63:32]};
    ext_q <= {ext[15:0], ext[63:16]};
    ext_x <= {ext[47:0], ext[63:48]};
    ext_m <= {ext[7:0], ext[63:8]};
  end
  // Without a reset, the synthesis selects the first state itself. It takes one in which the
  // queues are full and no part is ready, for ever: then most of the design is constant.
  logic reset;
  always_ff @(posedge clk) reset <= &ext[63:60];


  // -------------------------------------------------------------------- F1, F2: the fetch
  // The addresses are physical: the table of targets has the physical address of a target,
  // and F2 compares it with the page address register (not here).
  typedef struct packed {
    logic [9:0]  tag;
    logic        valid;
    logic [1:0]  kind;    // conditional, jump, return
    logic [21:3] target;
  } target_t;
  logic redirect_q;
  logic [21:3] redirect_pa_q, next_pa, f_pa, f_next, return_q;
  logic [11:0] history;
  logic [11:0] f_index;
  (* ram_style = "block" *)target_t f_targets[1024];
  (* ram_style = "block" *)logic [7:0] f_counters[4096];
  target_t f_target;
  logic [7:0] f_counter;
  logic f_hit, f_taken;
  assign f_hit = f_target.valid && f_target.tag == {f_pa[21:13], ext_f[0]};
  assign f_taken = f_hit && (f_target.kind != 2'd0 || f_counter[{f_pa[4:3], 1'b1}]);
  always_comb begin
    next_pa = f_next;
    if (f_taken) next_pa = f_target.kind == 2'd2 ? return_q : f_target.target;
    if (redirect_q) next_pa = redirect_pa_q;
  end
  assign f_index = next_pa[14:3] ^ history;
  always_ff @(posedge clk) begin
    if (!ext_f[1]) begin
      f_pa <= next_pa;
      f_next <= next_pa + 19'd1;
      f_target <= f_targets[next_pa[12:3]];
      f_counter <= f_counters[f_index];
      history <= {history[10:0], f_taken};
    end
    if (ext_f[2]) f_targets[ext_f[12:3]] <= ext_f[44:13];
    if (ext_f[45]) f_counters[ext_f[57:46]] <= ext_f[20:13];
    if (ext_f[58]) return_q <= ext_f[31:13];
  end

  (* ram_style = "block" *)logic [63:0] f_way0[2048];
  (* ram_style = "block" *)logic [63:0] f_way1[2048];
  (* ram_style = "block" *)logic [8:0] f_tag0[512];
  (* ram_style = "block" *)logic [8:0] f_tag1[512];
  logic [63:0] f_word0, f_word1, b_word;
  logic [8:0] f_t0, f_t1;
  logic b_valid;
  always_ff @(posedge clk) begin
    if (!ext_f[1]) begin
      f_word0 <= f_way0[next_pa[13:3]];
      f_word1 <= f_way1[next_pa[13:3]];
      f_t0 <= f_tag0[next_pa[13:5]];
      f_t1 <= f_tag1[next_pa[13:5]];
    end
    if (ext_f[59]) f_way0[ext_f[13:3]] <= ext;
    if (ext_f[60]) f_way1[ext_f[13:3]] <= ext;
    if (ext_f[61]) f_tag0[ext_f[13:5]] <= ext_f[22:14];
    if (ext_f[62]) f_tag1[ext_f[13:5]] <= ext_f[22:14];
    b_word <= f_t1 == {1'b1, f_pa[21:14]} ? f_word1 : f_word0;
    b_valid <= f_t1 == {1'b1, f_pa[21:14]} || f_t0 == {1'b1, f_pa[21:14]};
  end

  // ---------------------------------------------------------------------- D: the decoder
  // The buffer has 16 words. With each word is its number of words, as if an instruction
  // starts there: the decoder of the lengths is before the buffer.
  function automatic logic more(input logic [5:0] spec);
    more = spec[5:4] == 2'b11 || spec == 6'o27 || spec == 6'o37;
  endfunction
  function automatic logic [1:0] length(input logic [15:0] w);
    logic two;
    two = w[14:12] != 3'd0 && w[14:12] != 3'd7;
    length = 2'd1 + {1'b0, two && more(w[11:6])} +
        {1'b0, more(w[5:0]) && (two || w[14:12] == 3'd7 && w[11:9] != 3'd7 || w[11:9] == 3'd5)};
  endfunction
  typedef struct packed {
    logic [1:0]  words;
    logic [15:0] word;
  } entry_t;
  entry_t buffer[16];
  logic [1:0] tail;
  logic [3:0] head;
  logic [4:0] count;
  entry_t d_word[6], d0_w[3], d1_w[3];
  logic [2:0] d_used;
  logic d_two, d_stall;
  always_comb begin
    for (int k = 0; k < 6; k++) d_word[k] = buffer[head+4'(k)];
    d_two = count >= 5'(d_word[0].words) + 5'(d_word[3'(d_word[0].words)].words);
    for (int k = 0; k < 3; k++) begin
      d0_w[k] = d_word[k];
      d1_w[k] = d_word[3'(d_word[0].words)+3'(k)];
    end
    d_used = 3'd0;
    if (!d_stall && count >= 5'(d_word[0].words)) begin
      d_used = 3'(d_word[0].words);
      if (d_two) d_used = 3'(d_word[0].words) + 3'(d1_w[0].words);
    end
  end
  entry_t d0[3], d1[3];
  logic [1:0] d_valid;
  always_ff @(posedge clk) begin
    if (b_valid) begin
      for (int k = 0; k < 4; k++)
      buffer[{tail, 2'(k)}] <= {length(b_word[16*k+:16]), b_word[16*k+:16]};
      tail <= tail + 2'd1;
    end
    head <= redirect_q || reset ? 4'd0 : head + 4'(d_used);
    count <= redirect_q || reset ? 5'd0 : count + (b_valid ? 5'd4 : 5'd0) - 5'(d_used);
    if (!d_stall) begin
      d0 <= d0_w;
      d1 <= d1_w;
      d_valid <= redirect_q ? 2'd0 : {d_two, d_used != 3'd0};
    end
  end

  // ------------------------------------------------------------------------ R: the tags
  // An instruction has two registers for operands, and it changes two at most. The names 16
  // and 17 are the flags N, Z, V and the flag C.
  typedef logic [4:0] name_t;
  function automatic name_t register(input logic [2:0] r, input logic set, input logic [1:0] mode);
    register = r == 3'd6 ? {3'b011, mode} : {1'b0, set && r < 3'd6, r};
  endfunction
  tag_t rat[18], rat_n[18], saved[4][18];
  name_t r_a[2], r_b[2], r_w0[2], r_w1[2];
  logic r_v0[2], r_v1[2], r_vf[2], r_vc[2];
  tag_t r_t0[2], r_t1[2], r_tf[2];
  tag_t r_ta[2], r_tb[2], r_tc[2];
  logic [15:0] r_word[2];
  always_comb begin
    r_word[0] = d0[0].word;
    r_word[1] = d1[0].word;
    for (int i = 0; i < 2; i++) begin
      logic [15:0] w;
      logic two;
      w = r_word[i];
      two = w[14:12] != 3'd0 && w[14:12] != 3'd7;
      r_a[i] = register(w[8:6], ext_r[0], ext_r[2:1]);
      r_b[i] = register(w[2:0], ext_r[0], ext_r[2:1]);
      // The first change is that of the source operand, the second that of the other one or
      // the result.
      r_w0[i] = r_a[i];
      r_w1[i] = r_b[i];
      r_v0[i] = d_valid[i] && two && w[11] != w[10] && w[8:6] != 3'd7;
      r_v1[i] = d_valid[i] && (w[5] != w[4] || w[5:3] == 3'd0) && w[2:0] != 3'd7;
      r_vf[i] = d_valid[i] && w[14:8] > 7'd8;
      r_vc[i] = r_vf[i] && w[14:12] != 3'd1 && w[14:12] != 3'd3 && w[14:12] != 3'd4;
      // The free lists give a place of each bank.
      r_t0[i] = {3'd3 + 3'(i), ext_r[4+10*i+:5]};
      r_t1[i] = {w[5:3] == 3'd0 ? 3'(i) : 3'd4 - 3'(i), ext_r[9+10*i+:5]};
      r_tf[i] = {two && w[14:12] == 3'd1 && w[5:3] == 3'd0 ? 3'd2 : 3'(i), ext_r[24+5*i+:5]};
    end
    // The operands: the table, then the changes of the instructions before.
    for (int i = 0; i < 2; i++) begin
      r_ta[i] = rat[r_a[i]];
      r_tb[i] = rat[r_b[i]];
      r_tc[i] = rat[r_word[i][15] ? 5'd17 : 5'd16];
    end
    if (r_v0[0] && r_w0[0] == r_b[0]) r_tb[0] = r_t0[0];
    if (r_v0[0] && r_w0[0] == r_a[1]) r_ta[1] = r_t0[0];
    if (r_v1[0] && r_w1[0] == r_a[1]) r_ta[1] = r_t1[0];
    if (r_v0[0] && r_w0[0] == r_b[1]) r_tb[1] = r_t0[0];
    if (r_v1[0] && r_w1[0] == r_b[1]) r_tb[1] = r_t1[0];
    if (r_v0[1] && r_w0[1] == r_b[1]) r_tb[1] = r_t0[1];
    if (r_word[1][15] ? r_vc[0] : r_vf[0]) r_tc[1] = r_tf[0];
    rat_n = rat;
    for (int i = 0; i < 2; i++) begin
      if (r_v0[i]) rat_n[r_w0[i]] = r_t0[i];
      if (r_v1[i]) rat_n[r_w1[i]] = r_t1[i];
      if (r_vf[i]) rat_n[16] = r_tf[i];
      if (r_vc[i]) rat_n[17] = r_tf[i];
    end
  end
  logic restore_q;
  logic [1:0] restore_n_q;
  always_ff @(posedge clk) begin
    if (restore_q) rat <= saved[restore_n_q];
    else if (!d_stall) rat <= rat_n;
    // A branch saves the table.
    if (ext_r[40]) saved[ext_r[42:41]] <= rat;
  end

  // ------------------------------------------------- Q: ready or not, then the queues
  typedef struct packed {
    logic        valid;
    tag_t        a, b, c;
    logic [4:0]  place;
    logic [7:0]  op;
    logic [15:0] number;
    logic [4:0]  rob;
  } part_t;
  part_t q_part[2];
  logic [31:0] busy[BANKS];
  wake_t wake[BANKS];
  always_ff @(posedge clk) begin
    for (int i = 0; i < 2; i++) begin
      if (!d_stall) begin
        q_part[i] <= '{
            valid: d_valid[i] && !redirect_q,
            a: r_ta[i],
            b: r_tb[i],
            c: r_tc[i],
            place: r_t1[i].place,
            op: r_word[i][15:8] ^ {5'd0, r_word[i][5:3]},
            number: i == 0 ? d0[1].word : d1[1].word,
            rob: ext_r[47:43]
        };
      end
    end
    for (int b = 0; b < BANKS; b++) begin
      if (wake[b].valid) busy[b][wake[b].place] <= 1'b0;
      for (int i = 0; i < 2; i++) begin
        if (r_v0[i] && r_t0[i].bank == 3'(b)) busy[b][r_t0[i].place] <= 1'b1;
        if (r_v1[i] && r_t1[i].bank == 3'(b)) busy[b][r_t1[i].place] <= 1'b1;
      end
    end
  end
  function automatic logic woken(input tag_t t, input wake_t w[BANKS]);
    woken = 1'b0;
    for (int b = 0; b < BANKS; b++)
    if (t.bank == 3'(b) && w[b].valid && w[b].place == t.place) woken = 1'b1;
  endfunction
  function automatic logic ready(input tag_t t, input logic [31:0] u[BANKS], input wake_t w[BANKS]);
    ready = woken(t, w);
    for (int b = 0; b < BANKS; b++) if (t.bank == 3'(b) && !u[b][t.place]) ready = 1'b1;
  endfunction
  logic [2:0] q_ready[2];
  always_comb
    for (int i = 0; i < 2; i++)
    q_ready[i] = {
      ready(q_part[i].c, busy, wake),
      ready(q_part[i].b, busy, wake),
      ready(q_part[i].a, busy, wake)
    };

  // ----------------------------------------------- I: the queues of the ALUs and the memory
  logic [3:0] full;
  logic [1:0] both;
  logic [1:0] second;  // the queues that still get the part of instruction 1
  assign d_stall = (full != 4'd0 || both != 2'd0) && !redirect_q;
  always_ff @(posedge clk) second <= full == 4'd0 && !redirect_q ? both : 2'd0;

  // A load waits for the addresses of the stores before it. A store that the queue selects
  // has its address in time for a load of the next clock.
  typedef struct packed {
    logic       valid;
    logic [2:0] store;
  } store_wake_t;
  store_wake_t store_wake;
  logic [STORES-1:0] unknown;
  function automatic logic [STORES-1:0] still(input logic [STORES-1:0] s, input store_wake_t w);
    for (int k = 0; k < STORES; k++) still[k] = s[k] && !(w.valid && w.store == 3'(k));
  endfunction
  logic [2:0] i_store;
  always_ff @(posedge clk) begin
    store_wake <= {i_any[3], i_store};
    unknown <= still(unknown, store_wake);
    for (int i = 0; i < 2; i++)
    if (q_part[i].valid && q_part[i].op[5:3] != 3'd0 && !d_stall) unknown[q_part[i].rob[2:0]] <= 1'b1;
    if (redirect_q) unknown <= unknown & ext_q[59:52];
    if (reset) unknown <= '0;
  end

  part_t i_part[4];
  logic [3:0] i_valid, i_any;
  logic [4:0] i_place[4];
  for (genvar g = 0; g < 4; g++) begin : g_queue
    localparam int N = g < 2 ? ALUQ : MEMQ;
    part_t part[N];
    logic [2:0] rdy[N];
    logic [N-1:0] valid, older[N], request, grant, free, put;
    logic [STORES-1:0] waits[N];  // for the loads: the stores without an address
    part_t new_part;
    logic [2:0] new_ready;
    logic new_valid;
    if (g < 2) begin : g_alu_part
      // Instruction 0 goes to the first ALU and instruction 1 to the second one.
      assign new_part  = q_part[g];
      assign new_ready = q_ready[g];
      assign new_valid = q_part[g].valid && !d_stall;
    end else begin : g_memory_part
      // Each of the two can have a load and a store. If both have the same, the second one
      // waits one clock.
      logic [1:0] has;
      for (genvar i = 0; i < 2; i++) begin : g_has
        assign has[i] = q_part[i].valid && !(second != 2'd0 && (i == 0 || !second[g-2])) &&
            (g == 2 ? q_part[i].op[2:0] != 3'd0 : q_part[i].op[5:3] != 3'd0);
      end
      assign new_part  = has[0] ? q_part[0] : q_part[1];
      assign new_ready = has[0] ? q_ready[0] : q_ready[1];
      assign new_valid = has != 2'd0 && full == 4'd0;
      assign both[g-2] = has == 2'b11;
    end
    always_comb begin
      logic [2:0] now;
      for (int k = 0; k < N; k++) begin
        now = rdy[k] | {woken(part[k].c, wake), woken(part[k].b, wake), woken(part[k].a, wake)};
        request[k] = valid[k] && (g < 2 ? now == 3'b111 : now[0]);
        if (g == 2) request[k] = request[k] && still(waits[k], store_wake) == '0;
      end
      for (int k = 0; k < N; k++) grant[k] = request[k] && (request & older[k]) == '0;
      free = ~valid;
      put  = free & (~free + 1'b1);
    end
    always_ff @(posedge clk) begin
      for (int k = 0; k < N; k++) begin
        rdy[k] <= rdy[k] | {woken(
            part[k].c, wake
        ), woken(
            part[k].b, wake
        ), woken(
            part[k].a, wake
        )};
        if (grant[k]) valid[k] <= 1'b0;
        // The place that a new part gets is younger than all others.
        if (new_valid && put[k]) begin
          part[k] <= new_part;
          rdy[k] <= new_ready;
          valid[k] <= 1'b1;
          older[k] <= valid & ~grant;
          waits[k] <= still(unknown, store_wake);
        end else begin
          waits[k] <= still(waits[k], store_wake);
          older[k] <= older[k] & ~grant;
        end
      end
      if (redirect_q) valid <= valid & ext_q[8*g+:N];
      if (reset) valid <= '0;
      full[g] <= (valid & ~grant | put & {N{new_valid}}) == '1 || ext_q[60+g];
      i_valid[g] <= grant != '0 && !redirect_q;
      i_part[g] <= '0;
      for (int k = 0; k < N; k++) if (grant[k]) i_part[g] <= part[k];
    end
    assign i_any[g] = grant != '0;
    always_comb begin
      i_place[g] = '0;
      for (int k = 0; k < N; k++) i_place[g] |= part[k].place & {5{grant[k]}};
    end
    if (g == 3) begin : g_store
      always_comb begin
        i_store = '0;
        for (int k = 0; k < N; k++) i_store |= part[k].rob[2:0] & {3{grant[k]}};
      end
    end
  end

  // A result of one clock wakes the queues in the next clock.
  logic m_wake;
  logic [4:0] m_place;
  always_ff @(posedge clk) begin
    wake[0] <= {i_any[0], i_place[0]};
    wake[1] <= {i_any[1], i_place[1]};
    wake[2] <= {m_wake, m_place};
    wake[3] <= {i_any[2], i_place[2]};
    wake[4] <= {i_any[3], i_place[3]};
  end

  // ----------------------------------------------- G: the banks of the registers, the bypass
  logic [15:0] result[BANKS], result_q[BANKS];  // at the end of X or M, and one clock later
  wake_t write[BANKS], write_q[BANKS];  // the places of these results
  tag_t read_tag[7];
  logic [15:0] read_word[7];
  assign read_tag = '{
          i_part[0].a,
          i_part[0].b,
          i_part[1].a,
          i_part[1].b,
          i_part[2].a,
          i_part[3].a,
          i_part[3].b
      };
  for (genvar p = 0; p < 7; p++) begin : g_read
    logic [15:0] word[BANKS];
    logic [BANKS-1:0] now, last;
    for (genvar b = 0; b < BANKS; b++) begin : g_bank
      (* ram_style = "distributed" *)logic [15:0] ram[32];
      always_ff @(posedge clk) if (write_q[b].valid) ram[write_q[b].place] <= result_q[b];
      assign word[b] = ram[read_tag[p].place];
      assign now[b]  = read_tag[p].bank == 3'(b) && write[b] == {1'b1, read_tag[p].place};
      assign last[b] = read_tag[p].bank == 3'(b) && write_q[b] == {1'b1, read_tag[p].place};
    end
    always_comb begin
      read_word[p] = '0;
      for (int b = 0; b < BANKS; b++) begin
        read_word[p] |= result[b] & {16{now[b]}};
        read_word[p] |= result_q[b] & {16{last[b]}};
        read_word[p] |= word[b] & {16{read_tag[p].bank == 3'(b) && !now[b] && !last[b]}};
      end
    end
  end
  always_ff @(posedge clk) begin
    result_q <= result;
    write_q  <= write;
  end
  // The flags N, Z, V, C of the ALUs have two banks. For the flags of a load, the user reads
  // the data and finds N and Z itself.
  logic [3:0] x_flags_n[2], x_flags_n_q[2], read_flags[2];
  logic [15:0] read_load[2];
  for (genvar p = 0; p < 2; p++) begin : g_read_flags
    logic [3:0] word[2];
    logic [1:0] now, last;
    tag_t c;
    assign c = i_part[p].c;
    for (genvar b = 0; b < 2; b++) begin : g_bank
      (* ram_style = "distributed" *)logic [3:0] ram[32];
      always_ff @(posedge clk) if (write_q[b].valid) ram[write_q[b].place] <= x_flags_n_q[b];
      assign word[b] = ram[c.place];
      assign now[b]  = write[b] == {1'b1, c.place};
      assign last[b] = write_q[b] == {1'b1, c.place};
    end
    logic s;
    assign s = c.bank[0];
    assign read_flags[p] = now[s] ? x_flags_n[s] : last[s] ? x_flags_n_q[s] : word[s];
    (* ram_style = "distributed" *)logic [15:0] loads[32];
    always_ff @(posedge clk) if (write_q[2].valid) loads[write_q[2].place] <= result_q[2];
    assign read_load[p] = write[2] == {1'b1, c.place} ? result[2] :
        write_q[2] == {1'b1, c.place} ? result_q[2] : loads[c.place];
  end
  always_ff @(posedge clk) x_flags_n_q <= x_flags_n;

  // ------------------------------------------------------------- X: the ALUs and the branch
  logic [1:0] x_wrong;
  logic [21:3] x_target[2];
  logic [3:0] x_flags[2];
  for (genvar g = 0; g < 2; g++) begin : g_alu
    logic [15:0] a, b, shifted, logical, load_q;
    logic [16:0] sum;
    logic [7:0] op;
    logic [3:0] bank_q, flags_q, flags;  // N, Z, V, C
    logic carry, taken, valid, guess, of_load;
    logic [4:0] place;
    logic [21:3] target;
    always_ff @(posedge clk) begin
      a <= read_word[2*g];
      b <= i_part[g].op[7] ? i_part[g].number : read_word[2*g+1];
      op <= i_part[g].op;
      place <= i_part[g].place;
      valid <= i_valid[g] && !redirect_q;
      guess <= i_part[g].rob[0];
      target <= {3'd0, i_part[g].number};
      bank_q <= read_flags[g];
      load_q <= read_load[g];
      of_load <= i_part[g].c.bank == 3'd2;
    end
    assign flags_q = of_load ? {load_q[15], load_q == 16'd0, 1'b0, bank_q[0]} : bank_q;
    assign carry = bank_q[0];
    assign x_flags_n[g] = flags;
    always_comb begin
      sum = {1'b0, a} + {1'b0, b ^ {16{op[3]}}} + 17'(op[4] ? carry : op[3]);
      unique case (op[1:0])
        2'd0: logical = a & b;
        2'd1: logical = a | b;
        2'd2: logical = a & ~b;
        default: logical = b;
      endcase
      unique case (op[1:0])
        2'd0: shifted = {op[4] ? carry : b[15], b[15:1]};
        2'd1: shifted = {b[14:0], op[4] && carry};
        2'd2: shifted = {b[7:0], b[15:8]};
        default: shifted = {16{flags_q[3]}};
      endcase
      unique case (op[6:5])
        2'd0: result[g] = sum[15:0];
        2'd1: result[g] = logical;
        2'd2: result[g] = shifted;
        default: result[g] = {{8{b[7]}}, b[7:0]};
      endcase
      flags = {
        result[g][15], result[g] == 16'd0, a[15] == b[15] && sum[15] != a[15], sum[16] ^ op[3]
      };
      unique case (op[2:1])
        2'd0: taken = flags_q[2];
        2'd1: taken = flags_q[3] ^ flags_q[1];
        2'd2: taken = flags_q[2] || flags_q[3] ^ flags_q[1];
        default: taken = flags_q[0];
      endcase
      write[g] = {valid, place};
      x_wrong[g] = valid && op[7:6] == 2'b01 && (taken ^ op[0]) != guess;
      x_target[g] = target;
      x_flags[g] = flags_q;
    end
  end
  always_ff @(posedge clk) begin
    redirect_q <= x_wrong != 2'd0;
    redirect_pa_q <= x_wrong[0] ? x_target[0] : x_target[1];
    restore_q <= x_wrong != 2'd0;
    restore_n_q <= x_wrong[0] ? ext_x[3:2] : ext_x[5:4];
  end

  // --------------------------------------------------- X: the address units, the relocation
  // The page address registers of the current mode: 8 pages of the D space.
  logic [15:0] par[8];
  always_ff @(posedge clk) if (ext_x[6]) par[ext_x[9:7]] <= ext_x[25:10];
  logic [21:0] a_pa[2];
  logic [1:0] a_valid, a_same_page;
  logic [4:0] a_place[2];
  logic [21:0] m_pa;
  logic [15:0] a_data;
  for (genvar g = 0; g < 2; g++) begin : g_address
    logic [15:0] base, number, va;
    always_ff @(posedge clk) begin
      base <= read_word[4+g];
      number <= i_part[2+g].number;
      a_place[g] <= i_part[2+g].place;
      a_valid[g] <= i_valid[2+g] && !redirect_q;
    end
    assign va = base + number;
    if (GUESS_PAGE) begin : g_guess
      // The three numbers in one adder. Bits 5 to 0 have no page address.
      logic [21:0] page;
      assign page = {par[base[15:13]], 6'd0};
      assign a_pa[g] = page + {9'd0, base[12:0]} + {{9{number[12]}}, number[12:0]};
    end else begin : g_after
      assign a_pa[g] = {par[va[15:13]], 6'd0} + {9'd0, va[12:0]};
    end
    assign a_same_page[g] = !GUESS_PAGE || va[15:13] == base[15:13];
    assign result[3+g] = va;
    assign write[3+g]  = {a_valid[g], a_place[g]};
  end

  // ---------------------------------------------------------- M: the data cache, the stores
  (* ram_style = "block" *)logic [15:0] m_way0[8192];
  (* ram_style = "block" *)logic [15:0] m_way1[8192];
  (* ram_style = "block" *)logic [8:0] m_tag0[512];
  (* ram_style = "block" *)logic [8:0] m_tag1[512];
  logic [15:0] m_word0, m_word1;
  logic [8:0] m_t0, m_t1;
  logic [21:0] s_pa[STORES];
  logic [15:0] s_data[STORES];
  logic [STORES-1:0] s_valid, s_ready, s_older[STORES], m_before, m_match, m_last;
  logic m_valid, m_hit, m_byte, m_same_page;
  logic [4:0] m_place_q;
  logic [2:0] s_head;
  always_ff @(posedge clk) begin
    m_word0 <= m_way0[a_pa[0][13:1]];
    m_word1 <= m_way1[a_pa[0][13:1]];
    m_t0 <= m_tag0[a_pa[0][13:5]];
    m_t1 <= m_tag1[a_pa[0][13:5]];
    m_pa <= a_pa[0];
    m_valid <= a_valid[0];
    m_place_q <= a_place[0];
    m_byte <= ext_m[0];
    m_before <= ext_m[8:1];
    m_same_page <= a_same_page[0];
    // The oldest store goes to the cache.
    if (ext_m[9]) m_way0[s_pa[s_head][13:1]] <= s_data[s_head];
    if (ext_m[10]) m_way1[s_pa[s_head][13:1]] <= s_data[s_head];
    if (ext_m[11]) m_tag0[ext_m[20:12]] <= ext_m[29:21];
    if (ext_m[12]) m_tag1[ext_m[20:12]] <= ext_m[29:21];
    s_head <= s_head + 3'(ext_m[9]);
    a_data <= read_word[6];
    if (ext_m[30]) begin
      s_pa[ext_m[33:31]] <= a_pa[1];
      s_valid[ext_m[33:31]] <= a_valid[1] && a_same_page[1];
      s_older[ext_m[33:31]] <= s_valid;
    end
    if (ext_m[34]) begin
      s_data[ext_m[37:35]]  <= a_data;
      s_ready[ext_m[37:35]] <= ext_m[38];
    end
  end
  logic [15:0] m_cache, m_store, m_data;
  always_comb begin
    for (int k = 0; k < STORES; k++)
    m_match[k] = s_valid[k] && m_before[k] && s_pa[k][21:1] == m_pa[21:1];
    // The youngest store before the load: no other match has it among its older ones.
    for (int k = 0; k < STORES; k++) begin
      m_last[k] = m_match[k];
      for (int j = 0; j < STORES; j++) if (m_match[j] && s_older[j][k]) m_last[k] = 1'b0;
    end
    m_store = '0;
    for (int k = 0; k < STORES; k++) m_store |= s_data[k] & {16{m_last[k]}};
    m_cache = m_t1 == {1'b1, m_pa[21:14]} ? m_word1 : m_word0;
    m_data = m_match != '0 ? m_store : m_cache;
    result[2] = m_byte ? {8'd0, m_pa[0] ? m_data[15:8] : m_data[7:0]} : m_data;
    m_hit = m_valid && m_same_page && (m_match != '0 ? (m_last & s_ready) != '0 :
        m_t1 == {1'b1, m_pa[21:14]} || m_t0 == {1'b1, m_pa[21:14]});
    write[2] = {m_valid, m_place_q};
    // Without a guess, the hit wakes the users of the data. With one, the load does it two
    // clocks before, and the hit is only for the repair.
    m_wake = GUESS_HIT ? i_valid[2] : m_hit;
    m_place = GUESS_HIT ? i_part[2].place : m_place_q;
  end

  // -------------------------------------------------------------------------- the probe
  // The state that no path here reads goes to the PS7 cell, after two registers.
  logic [63:0] p0, p1;
  always_ff @(posedge clk) begin
    p0 <= {result_q[2], result_q[3], result_q[4], result_q[0] ^ result_q[1]};
    p1 <= {
      d0[2].word ^ d1[2].word,
      i_part[0].rob ^ i_part[1].rob ^ i_part[2].rob ^ i_part[3].rob,
      m_hit,
      i_part[0].number[9:0] ^ i_part[1].number[9:0],
      s_ready,
      x_flags[0],
      x_flags[1],
      d0[0].word[15:0] ^ d1[0].word[15:0]
    };
    probe <= p0 ^ p1;
  end
endmodule
