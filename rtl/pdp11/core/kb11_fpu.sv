// The floating point processor (docs/pdp11/core.md, "The floating point"). It does one
// instruction at a time, in the order of the program.
//
// An instruction starts when its operands are there, also if a branch before it can still be
// wrong. Its result waits until the instruction is certain to end: only then the accumulators and
// the FPS change. If the instruction has a trap, the core stops before it and the PS does it.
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
    // The words of the loads, and the numbers that R gives next.
    input  logic               next_free,
    input  num_t               next[2],
    input  wake_t              load,
    input  logic        [15:0] load_word,
    // The word of an integer register.
    input  logic               pair_claim,
    input  logic               pair_put,
    input  logic        [15:0] pair_word,
    // The result: `done` with `words` and `flags`, or `fail` if the PS must do the instruction.
    output logic               done,
    output logic               fail,
    output fp_part_t           part,
    output logic        [15:0] words[4],
    output flags_t             flags,
    // The places before `safe` are certain to end.
    input  num_t               safe,
    output logic               commit,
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

  // -------------------------------------------------------------- the instructions that wait
  (* ram_style = "distributed" *) fp_part_t queue[4];
  fp_part_t first;
  logic [1:0] at, to;
  logic [2:0] count;
  assign first = queue[at];
  assign full = count[2];
  assign empty = count == '0;
  always_ff @(posedge clk) begin
    if (put) queue[to] <= put_part;
    if (put) to <= to + 2'd1;
    if (commit && !empty) at <= at + 2'd1;
    count <= count + 3'(put) - 3'(commit && !empty);
    if (flush || reset) {at, to, count} <= '0;
  end

  // The words that the loads gave, by the number of their place. The words of an instruction have
  // numbers that follow each other, so each one is in another memory.
  logic [63:0] loaded;
  logic pair_ready;
  num_t from;
  logic [15:0] bank_word[4];
  logic [3:0] there;
  logic [63:0] from_loads;
  assign from = first.num - 6'(first.back);
  for (genvar b = 0; b < 4; b++) begin : g_bank
    (* ram_style = "distributed" *) logic [15:0] ram[16];
    logic [3:0] row;
    always_ff @(posedge clk) if (load.valid && load.num[1:0] == 2'(b)) ram[load.num[5:2]] <= load_word;
    assign row = from[5:2] + 4'(3'(b) < {1'b0, from[1:0]});
    assign bank_word[b] = ram[row];
    assign there[b] = loaded[{row, 2'(b)}];
  end
  logic arrived;
  always_comb begin
    arrived = 1'b1;
    from_loads = '0;
    for (int k = 0; k < 4; k++)
      if (2'(k) <= first.back) begin
        from_loads[63-16*k-:16] = bank_word[from[1:0]+2'(k)];
        if (!there[from[1:0]+2'(k)]) arrived = 1'b0;
      end
  end
  always_ff @(posedge clk) begin
    if (next_free) {loaded[next[0]], loaded[next[1]]} <= '0;
    if (load.valid) loaded[load.num] <= 1'b1;
    if (pair_put) pair_ready <= 1'b1;
    if (pair_claim || reset) pair_ready <= 1'b0;
  end

  // -------------------------------------------------------------------------- the state
  (* ram_style = "distributed" *) logic [31:0] high[8];
  (* ram_style = "distributed" *) logic [31:0] low[8];
  logic [2:0] a_at, write_at;
  logic write_high, write_low;
  logic [63:0] write_data, a_read, b_read;
  assign a_at = stopped ? get_at[3:1] : {1'b0, first.word[7:6]};
  assign a_read = {high[a_at], low[a_at]};
  assign get_data = get_at[3:2] == 2'b11 ? {16'd0, status} : get_at[0] ? a_read[63:32] : a_read[31:0];
  always_ff @(posedge clk) begin
    if (write_high) high[write_at] <= write_data[63:32];
    if (write_low) low[write_at] <= write_data[31:0];
  end

  // ------------------------------------------------------------------------- the operands
  // A is the accumulator, and B the other operand. Each number has the format of the memory.
  typedef enum logic [3:0] {
    F_IDLE, F_OP, F_ALIGN, F_ADD, F_INTEGER, F_MULTIPLY, F_DIVIDE, F_COUNT, F_SHIFT, F_PARTS, F_ROUND,
    F_PACK, F_DONE, F_SECOND
  } state_e;
  state_e state;
  logic [63:0] a, b;
  logic start, b_double;
  assign start = state == F_IDLE && !empty && !flush && !(first.loads && !arrived) && !(first.pair && !pair_ready);
  // LDCDF has a source of the other precision.
  assign b_double = status[DOUBLE] ^ (first.word[11:8] == 4'hf);
  always_comb begin
    b_read = {high[first.word[2:0]], b_double ? low[first.word[2:0]] : 32'd0};
    if (first.loads) b_read = from_loads;
    if (first.constant) b_read = {first.imm, 48'd0};
    if (first.pair) b_read = {pair_word, 48'd0};
  end

  logic [3:0] f;
  logic [1:0] g;
  logic a_zero, b_zero, b_sign, not_less, same, undefined, memory, not_long;
  logic [7:0] ae, be;
  logic [8:0] more, less, apart;
  assign {f, g} = part.word[11:6];
  assign memory = part.word[5:3] != '0;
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
  logic passed;  // the instruction is certain to end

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

  // MULF and MODF: 14 bits of B in each clock, from the last ones on.
  logic [13:0] digit;
  logic [69:0] product0, product1, sum;
  logic [55:0] af, bf;
  assign {af, bf} = {1'b1, a[54:0], 1'b1, b[54:0]};
  assign digit = bf[14*steps[1:0]+:14];
  always_ff @(posedge clk) begin
    product0 <= af * digit;
    product1 <= product0;
    sum <= (steps < 6'd3 ? '0 : 70'(sum[69:14])) + product1;
  end

  // DIVF: one bit in each clock.
  logic [57:0] rest;
  assign rest = {1'b0, y[56:0]} - {2'b00, bf};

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

  logic over, under, no_number;
  assign over = !zero && xe > 10'sd255;
  assign under = !zero && xe <= 10'sd0;
  assign no_number = zero || over || under;

  // ------------------------------------------------------------------------------ the steps
  logic [63:0] result, result_second;
  logic [15:0] new_status;
  logic writes, writes_low, writes_second;
  logic [2:0] writes_at;
  function automatic logic [3:0] codes_of(input logic [63:0] w, input logic v);
    codes_of = {w[63], w[62:55] == '0, v, 1'b0};
  endfunction
  always_ff @(posedge clk) begin
    {done, fail} <= '0;
    unique case (state)
      F_IDLE: begin
        if (start) begin
          part <= first;
          a <= {a_read[63:32], status[DOUBLE] ? a_read[31:0] : 32'd0};
          b <= b_read;
          state <= F_OP;
        end
        steps <= '0;
        {zero, second, over_parts} <= '0;
      end
      F_OP: begin
        steps <= steps + 6'd1;
        single <= !status[DOUBLE];
        new_status <= status;
        result <= simple;
        {writes, writes_second} <= '0;
        writes_low <= status[DOUBLE];
        writes_at <= {1'b0, part.word[7:6]};
        xs <= a[63];
        xe <= {2'b00, ae};
        xf <= {af, 8'd0};
        // Most instructions end here.
        state <= F_DONE;
        done <= 1'b1;
        unique case (f)
          4'h0:
          if (g == 2'd1) begin
            // The PS turns the maintenance mode on. Outside of the kernel mode, it stays off.
            new_status <= b[63:48] & USED & ~(16'd1 << MAINTENANCE);
            if (kernel && b[48+MAINTENANCE]) {done, fail} <= 2'b01;
          end
          else if (g == 2'd0 && part.word[1:0] != 2'd0) new_status[part.word[1]?LONG : DOUBLE] <= part.word[3];
          4'h1: begin
            new_status[3:0] <= codes_of(simple, 1'b0);
            if (g != 2'd1) {writes, writes_at} <= {!memory, part.word[2:0]};
            else if (undefined) {done, fail} <= 2'b01;
          end
          4'h8: {writes, writes_at} <= {!memory, part.word[2:0]};
          4'ha: new_status[3:0] <= {simple[63], simple[63:48] == '0, 2'b00};
          4'hd: begin
            new_status[3:0] <= codes_of(simple, too_large);
            writes <= 1'b1;
            if (too_large && status[OVERFLOW] || too_small && status[UNDERFLOW]) {done, fail} <= 2'b01;
          end
          4'hb: begin
            // The magnitude has the bits before the binary point.
            done <= 1'b0;
            state <= F_ALIGN;
            y <= {af, 3'd0};
            amount <= 6'd59 - ae[5:0];
            zero <= ae <= 8'd128 || ae > 8'd128 + (status[LONG] ? 8'd32 : 8'd16);
            over_parts <= ae > 8'd128 + (status[LONG] ? 8'd32 : 8'd16);
          end
          4'he: begin
            done <= 1'b0;
            state <= F_COUNT;
            writes <= 1'b1;
            xs <= whole[31];
            xe <= 10'sd160;
            xf <= {magnitude, 32'd0};
          end
          4'hc: begin
            // The accumulator gets both halves.
            done <= 1'b0;
            state <= F_ROUND;
            single <= status[DOUBLE];
            {writes, writes_low, writes_at} <= {!memory, 1'b1, part.word[2:0]};
            zero <= a_zero;
          end
          default: begin
            writes <= 1'b1;
            unique case (f)
              4'h5: new_status[3:0] <= codes_of(b, 1'b0);
              4'h7: begin
                new_status[3:0] <= {c_less, c_equal, 2'b00};
                writes <= a_zero && b_zero;
              end
              4'hf: begin
                done <= 1'b0;
                state <= F_ROUND;
                {xs, xe, xf} <= {b[63], 2'b00, be, bf, 8'd0};
                zero <= b_zero;
              end
              4'h4, 4'h6: begin
                done <= 1'b0;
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
                done <= 1'b0;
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
              {done, fail} <= 2'b01;
            end
          end
        endcase
      end
      F_ALIGN: begin
        y <= y >> amount;
        state <= f == 4'hb ? F_INTEGER : F_ADD;
      end
      F_ADD: begin
        xf <= {subtract ? {1'b0, xf[63:5]} - {1'b0, y} : {1'b0, xf[63:5]} + {1'b0, y}, 4'd0};
        state <= F_COUNT;
      end
      F_INTEGER: begin
        result <= {integer_value, 32'd0};
        new_status[3:0] <= {integer_value[31], integer_value == '0, 1'b0, integer_large};
        state <= F_DONE;
        {done, fail} <= integer_large && status[CONVERSION] ? 2'b01 : 2'b10;
      end
      F_MULTIPLY: begin
        // The first digit is there at step 0, and its product in the sum at step 3.
        steps <= steps + 6'd1;
        if (steps == 6'd6) begin
          xf <= sum[69] ? sum[69:6] : sum[68:5];
          xe <= sum[69] ? xe : xe - 10'sd1;
          state <= f == 4'h3 ? F_PARTS : F_ROUND;
        end
      end
      F_DIVIDE: begin
        steps <= steps + 6'd1;
        y <= {1'b0, rest[57] ? y[56:0] : rest[56:0], 1'b0};
        xf <= {xf[62:6], !rest[57], 6'd0};
        if (steps == (status[DOUBLE] ? 6'd58 : 6'd26)) state <= F_COUNT;
      end
      F_COUNT: begin
        amount <= zeros(xf);
        state <= F_SHIFT;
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
      F_ROUND: begin
        xf <= {rounded[56] ? 56'(1) << 55 : rounded[55:0], 8'd0};
        if (single && !rounded[56]) xf[39:0] <= '0;
        if (rounded[56]) xe <= xe + 10'sd1;
        state <= F_PACK;
      end
      F_PACK: begin
        result <= no_number ? '0 : {xs, xe[7:0], xf[62:8]};
        new_status[3:0] <= {!no_number && xs, no_number, over || over_parts, 1'b0};
        state <= F_DONE;
        {done, fail} <= over && status[OVERFLOW] || under && status[UNDERFLOW] ? 2'b01 : 2'b10;
      end
      F_DONE: if (passed) state <= writes_second ? F_SECOND : F_IDLE;
      default: state <= F_IDLE;
    endcase
    if (passed && state == F_DONE) status <= new_status;
    if (set_valid && set_at == 4'd12) status <= set_data[15:0];
    if (flush && !(state == F_DONE && passed)) state <= F_IDLE;
    if (reset) begin
      state <= F_IDLE;
      status <= '0;
    end
    if (flush || reset) {done, fail} <= '0;
  end

  // The last place of the instruction is before `safe`. `ahead` is of use only after the first one.
  logic [5:0] first_left, last_left;
  assign first_left = part.num - safe;
  assign last_left = part.num + 6'(part.ahead) - safe;
  assign passed = first_left[5] && last_left[5];
  assign commit = state == F_DONE && passed && !writes_second || state == F_SECOND;

  always_comb begin
    write_high = state == F_DONE && passed && (writes || writes_second) || state == F_SECOND;
    write_low = write_high && writes_low;
    write_at = state == F_DONE && writes_second ? writes_at | 3'd1 : writes_at;
    write_data = state == F_DONE && writes_second ? result_second : result;
    if (set_valid && set_at < 4'd12) begin
      {write_high, write_low} = {set_at[0], !set_at[0]};
      write_at = set_at[3:1];
      write_data = {2{set_data}};
    end
  end
  always_comb for (int k = 0; k < 4; k++) words[k] = result[63-16*k-:16];
  assign flags = new_status[3:0];

  // ------------------------------------------------------- the record of the simulation
  // The state changes some clocks before the end of the instruction. Here it changes at the end.
  typedef struct packed {
    num_t        num;
    logic [15:0] status;
    logic        writes, writes_low, writes_second;
    logic [2:0]  to;
    logic [63:0] result, second;
  } change_t;
  change_t changes[8];
  logic [2:0] change_in, change_out;
  always_ff @(posedge clk) begin
    if (state == F_DONE && passed) begin
      changes[change_in] <= '{part.num + 6'(part.ahead), new_status, writes, writes_low, writes_second,
          writes_at, result, result_second};
      change_in <= change_in + 3'd1;
    end
    for (int i = 0; i < 2; i++)
      if (ended[i] && change_in != change_out && ended_num[i] == changes[change_out].num) begin
        record_status <= changes[change_out].status;
        if (changes[change_out].writes_second) begin
          record_ac[changes[change_out].to|3'd1][63:32] <= changes[change_out].second[63:32];
          if (changes[change_out].writes_low)
            record_ac[changes[change_out].to|3'd1][31:0] <= changes[change_out].second[31:0];
        end
        if (changes[change_out].writes) begin
          record_ac[changes[change_out].to][63:32] <= changes[change_out].result[63:32];
          if (changes[change_out].writes_low)
            record_ac[changes[change_out].to][31:0] <= changes[change_out].result[31:0];
        end
        change_out <= change_out + 3'd1;
      end
    if (set_valid && set_at < 4'd12) record_ac[set_at[3:1]][32*set_at[0]+:32] <= set_data;
    if (set_valid && set_at == 4'd12) record_status <= set_data[15:0];
    if (reset) {change_in, change_out} <= '0;
  end
endmodule
