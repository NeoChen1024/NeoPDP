// MUL, DIV, ASH and ASHC. One instruction is here at a time: its operands come from the ALUs
// in one or two parts, and one or two parts take the result.
//
// The result is there 3 clocks after the start, and that of DIV after 11 clocks. `hold` ends
// 2 clocks before, because a part needs this time from its queue to its ALU.
module kb11_eis
  import kb11_pkg::*;
(
    input  logic        clk,
    input  logic        clear,
    input  logic        claim,       // an instruction comes
    output logic        busy,
    output logic        hold,        // the parts that take the result cannot start
    input  logic        put_pair,
    input  logic [31:0] new_pair,
    input  logic        start,
    input  op_e         start_op,
    input  logic [15:0] start_source,
    input  logic [15:0] start_register,
    // kb11_fpu.sv uses these registers too: the pair for an operand, and `high` and the flags for a
    // result. An instruction with a result ends with `take_high`, and one without it with `fp_end`.
    output logic [31:0] pair,
    input  logic        fp_put,
    input  logic [15:0] fp_word,
    input  flags_t      fp_flags,
    input  logic        fp_end,
    input  logic        high_comes,  // a part that takes `high` left R. That for `low` comes later
    input  logic        take_high,
    input  logic        take_low,
    output logic [15:0] high,
    output logic [15:0] low,
    output flags_t      flags
);
  logic [31:0] value;
  logic [15:0] source;
  op_e op;
  logic [3:0] step;  // 0: nothing to do
  // The two parts are in the queues of different ALUs, so they can go in any order.
  logic high_waits, low_taken;

  // ASH and ASHC. The amount is a number of 6 bits with a sign. A shift to the left by L is a
  // shift of {0, value, 32 zeros} to the right by 32 - L, and a shift to the right by R is
  // one of {signs, value, 0} by R. Both amounts are 1 + ~amount[4:0]. So bit 32 of the result
  // is the last bit that went out to the left, and bit 0 the last one to the right. What comes
  // in at the top does not reach the result of a shift to the left.
  logic left, left_q, changed, changed_q;
  logic [64:0] wide;
  logic [40:0] part, part_q;
  logic [2:0] rest;
  logic [32:0] shifted;
  logic [31:0] top;
  assign left = !source[5];
  assign wide = left ? {1'b0, value, 32'd0} : {{32{value[31]}}, value, 1'b0};
  assign shifted = 33'(part_q >> rest);
  always_comb begin
    logic [63:0] w;
    w = wide[64:1];
    if (!source[4]) w = {{16{value[31]}}, w[63:16]};
    if (!source[3]) w = {{8{value[31]}}, w[63:8]};
    part = w[40:0];
    // V: the sign changed at any time. These are the bits that were the sign.
    for (int k = 0; k < 32; k++) top[31-k] = 5'(k) <= source[4:0];
    changed = left && (value & top) != '0 && (value | ~top) != '1;
  end

  // MUL.
  logic signed [31:0] product;

  // DIV: the magnitudes, two bits in each clock.
  logic [16:0] divisor;
  logic [31:0] rest_quotient;  // the remainder, and the quotient behind it
  logic over;
  logic quotient_sign, fits;
  logic [15:0] quotient;
  function automatic logic [31:0] one_bit(input logic [31:0] w);
    logic [16:0] difference;
    difference = w[31:15] - divisor;
    one_bit = {difference[16] ? w[30:15] : difference[15:0], w[14:0], !difference[16]};
  endfunction
  assign quotient_sign = pair[31] ^ source[15];
  assign quotient = quotient_sign ? -rest_quotient[15:0] : rest_quotient[15:0];
  assign fits = !over && (!rest_quotient[15] || quotient_sign && rest_quotient[14:0] == '0);

  always_ff @(posedge clk) begin
    if (put_pair) pair <= new_pair;
    if (take_high) high_waits <= 1'b0;
    if (take_low) low_taken <= 1'b1;
    if (high_comes) high_waits <= 1'b1;
    if (claim) begin
      {busy, hold} <= '1;
      {high_waits, low_taken} <= '0;
    end
    if (step != '0) step <= step + 4'd1;
    if (start) begin
      step <= 4'd1;
      op <= start_op;
      source <= start_source;
      value <= start_op == OP_ASHC ? pair : {start_register, 16'd0};
      if (start_op != OP_DIV) hold <= 1'b0;
    end
    left_q <= left;
    changed_q <= changed;
    part_q <= part;
    rest <= ~source[2:0];
    product <= $signed(value[31:16]) * $signed(source);
    if (step == 4'd1) begin
      divisor <= {1'b0, source[15] ? -source : source};
      rest_quotient <= pair[31] ? -pair : pair;
    end else begin
      if (step == 4'd2) over <= rest_quotient[31:16] >= divisor[15:0];
      rest_quotient <= one_bit(one_bit(rest_quotient));
    end
    if (op == OP_DIV) begin
      if (step == 4'd8) hold <= 1'b0;
      if (step == 4'd10) begin
        step <= '0;
        {high, low} <= pair;
        flags <= '{n: 1'b0, z: source == '0, v: 1'b1, c: source == '0};
        if (fits) begin
          high <= quotient;
          low <= pair[31] ? -rest_quotient[31:16] : rest_quotient[31:16];
          flags <= '{n: quotient[15], z: quotient == '0, v: 1'b0, c: 1'b0};
        end
      end
    end else if (step == 4'd2) begin
      step <= '0;
      if (op == OP_MUL) begin
        {high, low} <= product;
        flags <= '{n: product[31], z: product == '0, v: 1'b0,
            c: product[31:15] != '0 && product[31:15] != '1};
      end else begin
        {high, low} <= left_q ? shifted[31:0] : shifted[32:1];
        flags.n <= left_q ? shifted[31] : shifted[32];
        flags.z <= (left_q ? shifted[31:16] : shifted[32:17]) == '0 &&
            (op == OP_ASH || (left_q ? shifted[15:0] : shifted[16:1]) == '0);
        flags.v <= changed_q;
        flags.c <= left_q ? shifted[32] : op == OP_ASH ? shifted[16] : shifted[0];
      end
    end
    if (take_low && (take_high || !high_waits) || take_high && (op == OP_ASH || low_taken)) busy <= 1'b0;
    if (fp_put) begin
      {high, flags} <= {fp_word, fp_flags};
      hold <= 1'b0;
      op <= OP_ASH;  // so `take_high` alone ends it
    end
    if (fp_end) busy <= 1'b0;
    if (clear) begin
      {busy, hold} <= '0;
      step <= '0;
    end
  end
endmodule
