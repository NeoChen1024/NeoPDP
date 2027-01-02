// The floating point processor (docs/pdp11/core.md, "The floating point"). It does one
// instruction at a time, in the order of the program.
//
// An instruction starts when its operands are there, also if a branch before it can still be
// wrong. The next one uses its result at once, from a second copy of the accumulators and the FPS. The
// result waits until the instruction is certain to end: only then the first copy changes. If the core
// starts again before that, the second copy becomes the first one. If the instruction has a trap, the core
// stops before it and the PS does it.
//
// The numbers are those of kb11-core-soft (fpp.rs): the exact result, chopped or rounded, but a sum
// has 3 bits more than the fraction, and loses the bits below them.
module kb11_fpu
  import kb11_pkg::*;
(
    input  logic               clk,
    input  logic               reset,
    input  logic               flush,
    // The state, while the core is stopped: 0 to 11 are the halves of AC0 to AC5, the low one
    // first, and 12 is the FPS.
    input  logic               stopped,
    input  logic               set_valid,
    input  logic        [ 3:0] set_at,
    input  logic        [31:0] set_data,
    input  logic        [ 3:0] get_at,
    output logic        [31:0] get_data,
    output logic        [15:0] status,
    input  logic               kernel,
    // An instruction that comes from R. `empty`: none is here.
    input  logic               put,
    input  fp_part_t           put_part,
    output logic               full,
    output logic               empty,
    output logic               busy,   // it does the steps of an instruction
    output logic               quiet,  // the state is complete
    // The words of the loads, and the numbers that R gives next.
    input  logic               next_free,
    input  num_t               next[2],
    input  wake_t              load,
    input  logic        [15:0] load_word,
    input  logic               load_own,  // the word is a result of this unit: `load_word` has its place in the ring
    // The word of an integer register, from each unit of kb11_eis.sv.
    input  logic        [ 1:0] pair_claim,
    input  logic        [ 1:0] pair_put,
    input  logic        [15:0] pair_word[2],
    // The result: `done` with `result_word` and `flags`, or `fail` if the PS must do the instruction.
    output logic               done,
    output logic               fail,
    output fp_part_t           part,
    output logic        [15:0] result_word,
    output flags_t             flags,
    // The places before `safe` are certain to end.
    input  num_t               safe,
    // The words for the stores, one clock after `done`: the last one goes to `give_store`, and the
    // `give_back` ones before it to the stores before that.
    output logic               give,
    output ring_t              give_store,
    output num_t               give_num,
    output logic        [ 1:0] give_back,
    output logic        [15:0] words[4],
    // The state after the instructions that ended, for the comparison in the simulation.
    input  logic        [ 1:0] ended,
    input  num_t               ended_num[2],
    output logic        [15:0] record_status,
    output logic   [5:0][63:0] record_ac
);
  // The bits of the FPS: the traps, then the modes. Bits 3 to 0 are N, Z, V and C.
  localparam int UNDEFINED = 11, UNDERFLOW = 10, OVERFLOW = 9, CONVERSION = 8;
  localparam int DOUBLE = 7, LONG = 6, CHOP = 5, MAINTENANCE = 4;
  localparam logic [15:0] USED = 16'o147777;

  // ----------------------------------------------------- the names that more than one part uses
  typedef enum logic [3:0] {
    F_IDLE, F_OP, F_ALIGN, F_ADD, F_INTEGER, F_MULTIPLY, F_DIVIDE, F_COUNT, F_SHIFT, F_PARTS, F_ROUND,
    F_PACK, F_DONE, F_SECOND, F_STUCK
  } state_e;
  state_e state;
  logic [3:0] f;  // the instruction: bits 11 to 8 and 7 to 6
  logic [1:0] g;
  logic memory;
  assign {f, g} = part.word[11:6];
  assign memory = part.word[5:3] != '0;
  // The result, and what it changes. MODF also has a second one.
  // What an instruction gives. In F_OP it comes from the operands (`simple`), and later from `kept`.
  typedef struct packed {
    logic [63:0] number;
    logic [15:0] status;
    logic        writes, writes_low;
    logic [2:0]  writes_at;
  } given_t;
  given_t gives, kept;
  logic at_once;  // the instruction ends in F_OP or in F_ROUND
  logic [63:0] result, result_second;
  logic [15:0] new_status;
  logic writes, writes_low, writes_second;
  logic [2:0] writes_at;
  assign {result, new_status, writes, writes_low, writes_at} = gives;
  // The end of an instruction: its result goes to the second copy and to those that wait. The next
  // one can start in the same clock.
  logic start, push, push_second, leaves;
  logic [2:0] to_at;
  logic [63:0] to_data;
  assign push_second = state == F_DONE && writes_second;
  assign leaves = push && !push_second;
  assign done = leaves;
  assign to_at = push_second ? writes_at | 3'd1 : writes_at;
  assign to_data = push_second ? result_second : result;

  // -------------------------------------------------------------- the instructions that wait
  (* ram_style = "distributed" *) logic [$bits(fp_part_t)-1:0] queue[4];
  fp_part_t first;
  logic [1:0] at, to;
  logic [2:0] count;
  assign first = queue[at];
  assign full = count[2];
  assign empty = count == '0 && state == F_IDLE && quiet;
  assign busy = state != F_IDLE;
  always_ff @(posedge clk) begin
    if (put) queue[to] <= put_part;
    if (put) to <= to + 2'd1;
    if (start) at <= at + 2'd1;
    count <= count + 3'(put) - 3'(start);
    if (flush || reset) {at, to, count} <= '0;
  end

  // The words that the loads gave, by the number of their place. The words of an instruction have
  // numbers that follow each other, so each one is in another memory.
  logic [63:0] loaded;
  logic [1:0] pair_ready;
  num_t from;
  logic [16:0] bank_word[4];
  logic [3:0] there;
  logic [63:0] from_loads;
  assign from = first.num - 6'(first.back);
  for (genvar b = 0; b < 4; b++) begin : g_bank
    (* ram_style = "distributed" *) logic [16:0] ram[16];
    logic [3:0] row;
    always_ff @(posedge clk) if (load.valid && load.num[1:0] == 2'(b)) ram[load.num[5:2]] <= {load_own, load_word};
    assign row = from[5:2] + 4'(3'(b) < {1'b0, from[1:0]});
    assign bank_word[b] = ram[row];
    assign there[b] = loaded[{row, 2'(b)}];
  end
  // A load can need the word that an instruction before this one gives to a store. It does not wait for
  // that: this unit does the instructions in their order, so it has the word when it needs it. Each word
  // is at the place of its store in the ring.
  logic [15:0] own_word[4];
  logic [3:0] given;  // the words that the instruction has for stores
  assign given = part.gives ? 4'd15 >> ~part.back : '0;
  for (genvar k = 0; k < 4; k++) begin : g_own
    (* ram_style = "distributed" *) logic [15:0] ram[STORES];
    ring_t put_at, get_from;
    assign put_at = part.store - ring_t'(part.back) + ring_t'(k);
    assign get_from = ring_t'(bank_word[from[1:0]+2'(k)]);
    always_ff @(posedge clk) if (leaves && given[k]) ram[put_at] <= result[63-16*k-:16];
    assign own_word[k] = leaves && given[k] && put_at == get_from ? result[63-16*k-:16] : ram[get_from];
  end
  logic arrived;
  always_comb begin
    arrived = 1'b1;
    from_loads = '0;
    for (int k = 0; k < 4; k++)
      if (2'(k) <= first.back) begin
        from_loads[63-16*k-:16] = bank_word[from[1:0]+2'(k)][16] ? own_word[k] : 16'(bank_word[from[1:0]+2'(k)]);
        if (!there[from[1:0]+2'(k)]) arrived = 1'b0;
      end
  end
  always_ff @(posedge clk) begin
    if (next_free) {loaded[next[0]], loaded[next[1]]} <= '0;
    if (load.valid) loaded[load.num] <= 1'b1;
    pair_ready <= (pair_ready | pair_put) & ~pair_claim & {2{!reset}};
  end

  // -------------------------------------------------------------------------- the state
  // The first copy of the accumulators has the results of the instructions that are certain to end. The
  // second one, `next_high` and `next_low`, also has those of the others.
  (* ram_style = "distributed" *) logic [31:0] high[8];
  (* ram_style = "distributed" *) logic [31:0] low[8];
  (* ram_style = "distributed" *) logic [31:0] next_high[8];
  (* ram_style = "distributed" *) logic [31:0] next_low[8];
  logic [15:0] status_first;
  // The results that wait. MODF has two of them.
  localparam int WAITS = 4, WAIT = $clog2(WAITS);
  typedef struct packed {
    num_t        num, last;
    logic        writes, writes_low;
    logic [2:0]  to;
    logic [15:0] status;
  } wait_t;
  wait_t waits[WAITS];
  (* ram_style = "distributed" *) logic [63:0] wait_result[WAITS];
  logic [WAIT-1:0] wait_in, wait_out;
  logic [WAIT:0] wait_count, wait_stays;
  logic [WAITS-1:0] wait_passed;
  wait_t oldest;
  logic commit, repair;
  logic [2:0] repair_at;
  // The places of an instruction before `safe` are certain to end. `last` is of use only after `num`.
  function automatic logic is_before(input num_t n, input num_t s);
    num_t left;
    left = n - s;
    is_before = left[5];
  endfunction
  always_comb begin
    logic all;
    wait_stays = '0;
    all = 1'b1;
    for (int k = 0; k < WAITS; k++) wait_passed[k] = is_before(waits[k].num, safe) && is_before(waits[k].last, safe);
    for (int k = 0; k < WAITS; k++) begin
      all &= (WAIT + 1)'(k) < wait_count && wait_passed[wait_out+WAIT'(k)];
      if (all) wait_stays = (WAIT + 1)'(k + 1);
    end
  end
  assign oldest = waits[wait_out];
  assign commit = wait_count != '0 && wait_passed[wait_out];
  assign quiet = wait_count == '0 && !repair;
  always_ff @(posedge clk) begin
    if (push) begin
      waits[wait_in] <= '{part.num, part.num + 6'(part.ahead),
          push_second || writes, writes_low, to_at, push_second ? status : new_status};
      wait_result[wait_in] <= to_data;
    end
    if (push && !flush) wait_in <= wait_in + 1'b1;
    if (commit) begin
      wait_out <= wait_out + 1'b1;
      status_first <= oldest.status;
    end
    wait_count <= wait_count + (WAIT + 1)'(push) - (WAIT + 1)'(commit);
    // After a flush, only the results stay that are certain. Then the second copy is made again.
    if (flush) begin
      wait_count <= wait_stays - (WAIT + 1)'(commit);
      wait_in <= wait_out + wait_stays[WAIT-1:0];
      if (wait_count != '0 || push) repair <= 1'b1;
    end
    if (!repair) repair_at <= '0;
    else if (wait_count == '0) begin
      repair_at <= repair_at + 3'd1;
      if (repair_at == 3'd5 && !flush) repair <= 1'b0;
    end
    if (set_valid && set_at == 4'd12) status_first <= set_data[15:0];
    if (reset) begin
      {wait_in, wait_out, wait_count, repair} <= '0;
      status_first <= '0;
    end
  end

  logic [2:0] first_at, write_at, next_at;
  logic write_high, write_low, next_write_high, next_write_low;
  logic [63:0] write_data, next_data, first_read, a_read, b_read;
  assign first_at = stopped ? get_at[3:1] : repair_at;
  assign first_read = {high[first_at], low[first_at]};
  assign get_data = get_at[3:2] == 2'b11 ? {16'd0, status} : get_at[0] ? first_read[63:32] : first_read[31:0];
  always_comb begin
    {write_high, write_low} = {2{commit && oldest.writes}} & {1'b1, oldest.writes_low};
    {write_at, write_data} = {oldest.to, wait_result[wait_out]};
    {next_write_high, next_write_low} = {2{push && (push_second || writes)}} & {1'b1, writes_low};
    {next_at, next_data} = {to_at, to_data};
    if (repair) begin
      {next_write_high, next_write_low} = '1;
      {next_at, next_data} = {repair_at, first_read};
    end
    if (set_valid && set_at < 4'd12) begin
      {write_high, write_low} = {set_at[0], !set_at[0]};
      {next_write_high, next_write_low} = {set_at[0], !set_at[0]};
      {write_at, next_at} = {2{set_at[3:1]}};
      {write_data, next_data} = {4{set_data}};
    end
  end
  always_ff @(posedge clk) begin
    if (write_high) high[write_at] <= write_data[63:32];
    if (write_low) low[write_at] <= write_data[31:0];
    if (next_write_high) next_high[next_at] <= next_data[63:32];
    if (next_write_low) next_low[next_at] <= next_data[31:0];
  end

  // ------------------------------------------------------------------------- the operands
  // A is the accumulator, and B the other operand. Each number has the format of the memory.
  logic [63:0] a, b;
  logic b_double;
  assign start = (state == F_IDLE || leaves) && count != '0 && !flush && !repair && !(first.loads && !arrived) &&
      !(first.pair && !pair_ready[first.unit]);
  logic [15:0] status_now;
  assign push = (at_once || state == F_DONE && !fail || state == F_SECOND) && !wait_count[WAIT];
  assign status_now = leaves ? new_status : status;
  always_ff @(posedge clk) begin
    give <= leaves && part.gives && !flush && !reset;
    {give_store, give_num, give_back} <= {part.store, part.num, part.back};
    for (int k = 0; k < 4; k++) words[k] <= result[63-16*k-:16];
  end
  function automatic logic [63:0] newest(input logic [2:0] n);
    newest = {next_high[n], next_low[n]};
    if (leaves && writes && writes_at == n) newest = {result[63:32], writes_low ? result[31:0] : next_low[n]};
  endfunction
  // LDCDF has a source of the other precision.
  assign b_double = status_now[DOUBLE] ^ (first.word[11:8] == 4'hf);
  assign a_read = newest({1'b0, first.word[7:6]});
  always_comb begin
    b_read = newest(first.word[2:0]);
    if (!b_double) b_read[31:0] = '0;
    if (first.loads) b_read = from_loads;
    if (first.constant) b_read = {first.imm, 48'd0};
    if (first.pair) b_read = {pair_word[first.unit], 48'd0};
  end

  logic a_zero, b_zero, b_sign, not_less, same, undefined, not_long;
  logic [7:0] ae, be;
  logic [8:0] more, less, apart;
  assign {ae, be} = {a[62:55], b[62:55]};
  assign {a_zero, b_zero} = {ae == '0, be == '0};
  assign b_sign = b[63] ^ (f == 4'h6);
  assign not_less = a[62:0] >= b[62:0];
  assign same = a[62:0] == b[62:0];
  assign more = {1'b0, ae} - {1'b0, be};
  assign less = {1'b0, be} - {1'b0, ae};
  assign apart = not_less ? more : less;
  assign undefined = b[63] && b_zero && status[UNDEFINED] && memory;
  assign not_long = !status[LONG];

  // CMPF: the source against the accumulator.
  logic c_less, c_equal;
  always_comb begin
    c_equal = a_zero && b_zero;
    if (a_zero || b_zero) c_less = !c_equal && (a_zero ? b[63] : !a[63]);
    else if (a[63] != b[63]) c_less = b[63];
    else begin
      c_equal = same;
      c_less = !same && not_less ^ a[63];
    end
  end

  // The number that a step works on: the sign, the exponent with its excess of 200, and the
  // fraction with its first bit.
  logic xs, zero, subtract, single, second, over_parts;
  logic signed [9:0] xe;
  logic [63:0] xf;
  logic [58:0] y;
  logic [5:0] amount, steps;

  // The source of LDCIF, and its magnitude.
  logic [31:0] whole, magnitude;
  assign whole = status[LONG] ? b[63:32] : {{16{b[63]}}, b[63:48]};
  assign magnitude = whole[31] ? -whole : whole;
  // LDEXP.
  logic too_large, too_small;
  assign too_large = !b[63] && b[62:55] != '0;
  assign too_small = b[63] && (b[62:55] != '1 || b[54:48] == '0);

  // The result that needs no more steps.
  logic [63:0] simple;
  always_comb begin
    unique case (f)
      4'h1: simple = {g == 2'd1 ? b[63] : g[0] && !b[63], b[62:0]} & {64{g == 2'd1 || g != 2'd0 && !b_zero}};
      4'h5: simple = b;
      4'ha: simple = {{8{!ae[7]}}, !ae[7], ae[6:0], 48'd0};  // the exponent without its excess
      4'hd: simple = too_large || too_small ? '0 : {a[63], !b[55], b[54:48], a[54:0]};
      4'h7: simple = '0;
      default: simple = a;
    endcase
    if (f == 4'h0) simple = {status, 48'd0};
  end

  // MULF and MODF: 28 bits of B in each clock, the last ones first.
  logic [27:0] digit;
  logic [83:0] product0, product1, sum;
  logic [55:0] af, bf;
  assign {af, bf} = {1'b1, a[54:0], 1'b1, b[54:0]};
  assign digit = steps[0] ? bf[55:28] : bf[27:0];
  always_ff @(posedge clk) begin
    product0 <= af * digit;
    product1 <= product0;
    sum <= (steps < 6'd3 ? '0 : 84'(sum[83:28])) + product1;
  end

  // DIVF: four bits in each clock, from 15 subtractions at the same time. The first digit has the 2 bits that
  // A < 2 * B can give. 11 and 13 times B are not there yet in its clock, but any B makes them more than 4 * B,
  // so they do not fit.
  logic [59:0] times3, times5, times7, times9, times11, times13, times15;
  logic [59:0] times[16];
  logic [60:0] rest, after[16];
  logic [15:0] fits;
  logic [3:0] quotient;
  always_ff @(posedge clk) begin
    times3 <= {4'd0, bf} + {3'd0, bf, 1'b0};
    times5 <= {4'd0, bf} + {2'd0, bf, 2'd0};
    times7 <= {1'd0, bf, 3'd0} - {4'd0, bf};
    times9 <= {1'd0, bf, 3'd0} + {4'd0, bf};
    times15 <= {bf, 4'd0} - {4'd0, bf};
    times11 <= {1'd0, bf, 3'd0} + times3;
    times13 <= {bf, 4'd0} - times3;
    rest <= state == F_OP ? {4'd0, af, 1'b0} : {after[quotient][56:0], 4'd0};
  end
  always_comb begin
    times = '{
        '0,
        {4'd0, bf},
        {3'd0, bf, 1'b0},
        times3,
        {2'd0, bf, 2'd0},
        times5,
        times3 << 1,
        times7,
        {1'd0, bf, 3'd0},
        times9,
        times5 << 1,
        times11,
        times3 << 2,
        times13,
        times7 << 1,
        times15
    };
    for (int k = 0; k < 16; k++) begin
      after[k] = rest - {1'b0, times[k]};
      fits[k] = !after[k][60];
    end
    // If a multiple fits, those before it fit too.
    quotient[3] = fits[8];
    quotient[2] = fits[{quotient[3], 3'd4}];
    quotient[1] = fits[{quotient[3:2], 2'd2}];
    quotient[0] = fits[{quotient[3:1], 1'd1}];
  end

  // Random programs find an error in the last bit of a multiple only with luck.
  always_ff @(posedge clk)
    if (state == F_DIVIDE && !reset)
      for (int k = 0; k < 16; k++)
        assert (times[k] == 60'(k) * {4'd0, bf} || steps == 6'd1 && k inside {11, 13} && !fits[k]);

  // ADDF and SUBF.
  logic [59:0] total;
  assign total = subtract ? {1'b0, xf[63:5]} - {1'b0, y} : {1'b0, xf[63:5]} + {1'b0, y};

  // The integer part of a product: the bits before the binary point.
  logic [63:0] whole_bits;
  logic signed [9:0] point;
  assign point = xe - 10'sd128;
  always_comb for (int k = 0; k < 64; k++) whole_bits[63-k] = 10'(k) < point && (status[DOUBLE] || k < 24) && k < 56;

  // The number of zeros before the first 1.
  function automatic logic [5:0] zeros(input logic [63:0] w);
    logic [63:0] v;
    v = w;
    for (int k = 5; k >= 0; k--) begin
      zeros[k] = 1'b1;
      for (int j = 0; j < 64; j++) if (j >= 64 - (1 << k) && v[j]) zeros[k] = 1'b0;
      if (zeros[k]) v = v << (1 << k);
    end
  endfunction

  logic [56:0] rounded;
  logic round_up;
  assign round_up = !status[CHOP] && (single ? xf[39] : xf[7]);
  assign rounded = {1'b0, xf[63:8]} + {24'd0, single && round_up, 31'd0, !single && round_up};

  // The end of STCFI: a magnitude in Y.
  logic integer_large;
  logic [31:0] integer_value;
  always_comb begin
    integer_large = status[LONG] ? y[31] && !(xs && y[30:0] == '0) : y[15] && !(xs && y[14:0] == '0);
    if (zero) integer_large = over_parts;
    integer_value = xs ? -y[31:0] : y[31:0];
    if (not_long) integer_value = integer_value << 16;
    if (integer_large || zero) integer_value = '0;
  end

  // The end of a number: the fraction gets its last bit, and a carry changes the exponent.
  logic over, under, no_number, carry, rounds, trap;
  logic [55:0] fraction;
  logic [7:0] exponent;
  assign carry = state == F_ROUND && rounded[56];
  assign over = !zero && (xe > 10'sd255 || carry && xe == 10'sd255);
  assign under = !zero && (carry ? xe < 10'sd0 : xe <= 10'sd0);
  assign no_number = zero || over || under;
  assign exponent = carry ? xe[7:0] + 8'd1 : xe[7:0];
  assign fraction = carry ? '0 : {rounded[55:32], single ? 32'd0 : rounded[31:0]};

  // ------------------------------------------------------------------------------ the steps
  function automatic logic [3:0] codes_of(input logic [63:0] w, input logic v);
    codes_of = {w[63], w[62:55] == '0, v, 1'b0};
  endfunction
  // An instruction whose result is `simple` ends in its first clock, and one with a number in F_ROUND, if it has
  // no exception and no second result.
  assign rounds = state inside {F_ROUND, F_PACK};
  assign trap = over && status[OVERFLOW] || under && status[UNDERFLOW];
  assign at_once = rounds && !trap && !writes_second ||
      state == F_OP && (f == 4'h0 && g != 2'd1 || f inside {4'h8, 4'ha} || f inside {4'h1, 4'h5, 4'h7} && !undefined);
  always_comb begin
    gives = kept;
    if (rounds) begin
      gives.number = no_number ? '0 : {xs, exponent, fraction[54:0]};
      gives.status[3:0] = {!no_number && xs, no_number, over || over_parts, 1'b0};
    end
    if (state == F_OP) begin
      gives = '{simple, status, 1'b0, status[DOUBLE], {1'b0, part.word[7:6]}};
      unique case (f)
        // Outside of the kernel mode, the maintenance mode stays off.
        4'h0:
        if (g == 2'd1) gives.status = b[63:48] & USED & ~(16'd1 << MAINTENANCE);
        else if (g == 2'd0 && part.word[1:0] != 2'd0) gives.status[part.word[1]?LONG : DOUBLE] = part.word[3];
        4'h1: begin
          gives.status[3:0] = codes_of(simple, 1'b0);
          if (g != 2'd1) {gives.writes, gives.writes_at} = {!memory, part.word[2:0]};
        end
        4'h5: begin
          gives.status[3:0] = codes_of(b, 1'b0);
          gives.writes = 1'b1;
        end
        4'h7: begin
          gives.status[3:0] = {c_less, c_equal, 2'b00};
          gives.writes = a_zero && b_zero;
        end
        4'h8: {gives.writes, gives.writes_at} = {!memory, part.word[2:0]};
        4'ha: gives.status[3:0] = {simple[63], simple[63:48] == '0, 2'b00};
        4'hb: ;
        // The accumulator gets both halves.
        4'hc: {gives.writes, gives.writes_low, gives.writes_at} = {!memory, 1'b1, part.word[2:0]};
        4'hd: begin
          gives.status[3:0] = codes_of(simple, too_large);
          gives.writes = 1'b1;
        end
        default: gives.writes = 1'b1;
      endcase
    end
  end
  always_ff @(posedge clk) begin
    fail <= 1'b0;
    unique case (state)
      F_OP: begin
        steps <= steps + 6'd1;
        single <= !status[DOUBLE];
        kept <= gives;
        writes_second <= 1'b0;
        xs <= a[63];
        xe <= {2'b00, ae};
        xf <= {af, 8'd0};
        state <= at_once && push ? F_IDLE : F_DONE;
        unique case (f)
          // The PS turns the maintenance mode on.
          4'h0: fail <= g == 2'd1 && kernel && b[48+MAINTENANCE];
          4'h1: fail <= g == 2'd1 && undefined;
          4'h5, 4'h7: fail <= undefined;
          4'h8, 4'ha: ;
          4'hd: fail <= too_large && status[OVERFLOW] || too_small && status[UNDERFLOW];
          4'hb: begin
            // The magnitude has the bits before the binary point.
            state <= F_ALIGN;
            y <= {af, 3'd0};
            amount <= 6'd59 - ae[5:0];
            zero <= ae <= 8'd128 || ae > 8'd128 + (status[LONG] ? 8'd32 : 8'd16);
            over_parts <= ae > 8'd128 + (status[LONG] ? 8'd32 : 8'd16);
          end
          4'he: begin
            state <= F_COUNT;
            xs <= whole[31];
            xe <= 10'sd160;
            xf <= {magnitude, 32'd0};
          end
          4'hc: begin
            state <= F_ROUND;
            single <= status[DOUBLE];
            zero <= a_zero;
          end
          default: begin
            unique case (f)
              4'hf: begin
                state <= F_ROUND;
                {xs, xe, xf} <= {b[63], 2'b00, be, bf, 8'd0};
                zero <= b_zero;
              end
              4'h4, 4'h6: begin
                xs <= not_less ? a[63] : b_sign;
                xf <= {not_less ? af : bf, 8'd0};
                y <= {not_less ? bf : af, 3'd0};
                subtract <= a[63] != b_sign;
                amount <= apart > (status[DOUBLE] ? 9'd57 : 9'd25) ? '1 : apart[5:0];
                if (a_zero || b_zero) begin
                  zero <= a_zero && b_zero;
                  xe <= {2'b00, a_zero ? be : ae};
                  xs <= a_zero ? b_sign : a[63];
                  xf <= {a_zero ? bf : af, 8'd0};
                  state <= F_ROUND;
                end else begin
                  // A carry can come.
                  xe <= {2'b00, not_less ? ae : be} + 10'sd1;
                  state <= F_ALIGN;
                end
              end
              default: begin
                xs <= a[63] ^ b[63];
                xf <= '0;
                y <= {3'd0, af};
                writes_second <= f == 4'h3;
                result_second <= '0;
                xe <= f == 4'h9 ? 10'(ae) - 10'(be) + (status[DOUBLE] ? 10'sd129 : 10'sd161) :
                    10'(ae) + 10'(be) - 10'sd128;
                state <= f == 4'h9 ? F_DIVIDE : F_MULTIPLY;
                if (a_zero || b_zero) begin
                  zero <= 1'b1;
                  state <= F_PACK;
                end
                if (f == 4'h9 && b_zero) begin
                  state <= F_DONE;
                  fail <= 1'b1;
                end
              end
            endcase
            if (undefined) begin
              state <= F_DONE;
              fail <= 1'b1;
            end
          end
        endcase
      end
      F_ALIGN: begin
        y <= y >> amount;
        state <= f == 4'hb ? F_INTEGER : F_ADD;
      end
      F_ADD: begin
        // Most results need a shift of one bit at most.
        xf <= {total, 4'd0};
        state <= F_COUNT;
        if (total[59:58] != '0) begin
          if (!total[59]) begin
            xf <= {total[58:0], 5'd0};
            xe <= xe - 10'sd1;
          end
          state <= F_ROUND;
        end
      end
      F_INTEGER: begin
        kept.number <= {integer_value, 32'd0};
        kept.status[3:0] <= {integer_value[31], integer_value == '0, 1'b0, integer_large};
        state <= F_DONE;
        fail <= integer_large && status[CONVERSION];
      end
      F_MULTIPLY: begin
        // The first digit is there at step 0, and its product in the sum at step 3.
        steps <= steps + 6'd1;
        if (steps == 6'd4) begin
          xf <= sum[83] ? sum[83:20] : sum[82:19];
          xe <= sum[83] ? xe : xe - 10'sd1;
          state <= f == 4'h3 ? F_PARTS : F_ROUND;
        end
      end
      F_DIVIDE: begin
        steps <= steps + 6'd1;
        xf <= {xf[59:6], quotient, 6'd0};
        if (steps == (status[DOUBLE] ? 6'd15 : 6'd7)) state <= F_COUNT;
      end
      F_COUNT: begin
        amount <= zeros(xf);
        state <= F_SHIFT;
        // Most results need a shift of one bit at most.
        if (xf[63:62] != '0) begin
          if (!xf[63]) begin
            xf <= xf << 1;
            xe <= xe - 10'sd1;
          end
          state <= F_ROUND;
        end
        if (xf == '0) begin
          zero <= 1'b1;
          state <= F_PACK;
        end
      end
      F_SHIFT: begin
        xf <= xf << amount;
        // The fraction of MODF comes here a first time to lose the integer part.
        second <= 1'b0;
        if (second) state <= F_COUNT;
        else begin
          xe <= xe - 10'(amount);
          state <= F_ROUND;
        end
      end
      F_PARTS: begin
        // The product has 59 bits here.
        xf[4:0] <= '0;
        state <= F_ROUND;
        if (point > 10'sd0) begin
          over_parts <= xe > 10'sd255;
          if (xe <= 10'sd255) result_second <= {xs, xe[7:0], xf[62:8] & whole_bits[62:8]};
          amount <= point[5:0];
          xe <= 10'sd128;
          second <= 1'b1;
          state <= F_SHIFT;
          if (point > (status[DOUBLE] ? 10'sd56 : 10'sd24)) begin
            zero <= 1'b1;
            state <= F_PACK;
          end
          if (xe > 10'sd255 && status[OVERFLOW]) begin
            state <= F_DONE;
            fail <= 1'b1;
          end
        end
      end
      // F_PACK is for a result that is 0.
      F_ROUND, F_PACK: begin
        kept <= gives;
        state <= at_once && push ? F_IDLE : F_DONE;
        fail <= trap;
      end
      F_DONE: begin
        if (push) state <= push_second ? F_SECOND : F_IDLE;
        // The core stops before this instruction.
        if (fail) state <= F_STUCK;
      end
      F_SECOND: if (push) state <= F_IDLE;
      default: ;
    endcase
    if (start) begin
      part <= first;
      a <= {a_read[63:32], status_now[DOUBLE] ? a_read[31:0] : 32'd0};
      b <= b_read;
      state <= F_OP;
      steps <= '0;
      {zero, second, over_parts} <= '0;
    end
    if (leaves) status <= new_status;
    if (repair) status <= status_first;
    if (set_valid && set_at == 4'd12) status <= set_data[15:0];
    if (flush) state <= F_IDLE;
    if (reset) begin
      state <= F_IDLE;
      status <= '0;
    end
    if (flush || reset) fail <= 1'b0;
  end
  assign flags = new_status[3:0];
  assign result_word = result[63:48];


  // ------------------------------------------------------- the record of the simulation
  // The state changes some clocks before the end of the instruction. Here it changes at the end.
  typedef struct packed {
    wait_t       change;
    logic [63:0] result;
  } change_t;
  // A result leaves `waits` when it is certain, and is here until the end of its instruction.
  localparam int CHANGES = WINDOW;
  typedef logic [$clog2(CHANGES)-1:0] change_at_t;
  change_t changes[CHANGES];
  change_at_t change_in, change_out;
  always_ff @(posedge clk) if (push && !reset) assert (change_in + 1'b1 != change_out);
  always_ff @(posedge clk) begin
    change_at_t out;
    out = change_out;
    if (push) begin
      changes[change_in] <= '{'{part.num, part.num + 6'(part.ahead), push_second || writes,
          writes_low, to_at, new_status}, to_data};
      if (!flush) change_in <= change_in + 1'b1;
    end
    if (flush) change_in <= change_in - change_at_t'(wait_count) + change_at_t'(wait_stays);
    for (int i = 0; i < 2; i++)
      if (ended[i])
        for (int k = 0; k < 2; k++)
          if (change_in != out && ended_num[i] == changes[out].change.last) begin
            record_status <= changes[out].change.status;
            if (changes[out].change.writes) begin
              record_ac[changes[out].change.to][63:32] <= changes[out].result[63:32];
              if (changes[out].change.writes_low)
                record_ac[changes[out].change.to][31:0] <= changes[out].result[31:0];
            end
            out = out + 1'b1;
          end
    change_out <= out;
    if (set_valid && set_at < 4'd12) record_ac[set_at[3:1]][32*set_at[0]+:32] <= set_data;
    if (set_valid && set_at == 4'd12) record_status <= set_data[15:0];
    if (reset) {change_in, change_out} <= '0;
  end
endmodule
