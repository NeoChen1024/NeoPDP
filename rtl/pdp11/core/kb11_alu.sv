// The operations of an ALU, without a clock.
module kb11_alu
  import kb11_pkg::*;
(
    input  op_e         op,
    input  logic        is_byte,
    input  logic [15:0] a,        // the source
    input  logic [15:0] b,        // the destination
    input  logic [15:0] imm,
    input  flags_t      old,
    input  logic [15:0] eis_high,
    input  logic [15:0] eis_low,
    input  flags_t      eis_flags,
    output logic [15:0] result,
    output flags_t      flags,
    output logic        taken
);
  logic [15:0] x, y, value;
  logic [16:0] sum;
  logic carry_in, carry, borrows, over, sign, zero;
  always_comb begin
    // One adder: X + Y + a carry.
    x = b;
    y = '0;
    carry_in = 1'b0;
    unique case (op)
      OP_ADD:  y = a;
      OP_SUB:  {y, carry_in} = {~a, 1'b1};
      OP_CMP:  {x, y, carry_in} = {a, ~b, 1'b1};
      OP_INC:  carry_in = 1'b1;
      OP_DEC:  y = '1;
      OP_NEG:  {x, y, carry_in} = {16'd0, ~b, 1'b1};
      OP_ADC:  carry_in = old.c;
      OP_SBC:  {y, carry_in} = {16'hffff, !old.c};
      OP_SOB:  {x, y} = {a, 16'hffff};
      OP_JUMP: {x, y} = {a, imm};
      default: ;
    endcase
    sum = {1'b0, x} + {1'b0, y} + 17'(carry_in);
    // The carry into bit 8 is that out of a byte.
    carry = is_byte ? sum[8] ^ x[8] ^ y[8] : sum[16];
    over = is_byte ? x[7] == y[7] && sum[7] != x[7] : x[15] == y[15] && sum[15] != x[15];
    borrows = op inside {OP_SUB, OP_CMP, OP_NEG, OP_SBC};

    flags = '0;
    unique case (op)
      OP_MOV: value = is_byte ? {{8{a[7]}}, a[7:0]} : a;
      OP_BIT: value = a & b;
      OP_BIC: value = b & ~a;
      OP_BIS: value = b | a;
      OP_XOR: value = b ^ a;
      OP_CLR: value = '0;
      OP_COM: value = ~b;
      OP_TST: value = b;
      OP_ROR: value = is_byte ? {b[15:8], old.c, b[7:1]} : {old.c, b[15:1]};
      OP_ASR: value = is_byte ? {b[15:8], b[7], b[7:1]} : {b[15], b[15:1]};
      OP_ROL: value = {b[14:0], old.c};
      OP_ASL: value = {b[14:0], 1'b0};
      OP_SWAB: value = {b[7:0], b[15:8]};
      OP_SXT: value = {16{old.n}};
      OP_HIGH: value = eis_high;
      OP_LOW: value = eis_low;
      default: value = sum[15:0];
    endcase
    result = is_byte && op != OP_MOV ? {b[15:8], value[7:0]} : value;
    sign = is_byte || op == OP_SWAB ? value[7] : value[15];
    zero = value[7:0] == 8'd0 && (is_byte || op == OP_SWAB || value[15:8] == 8'd0);
    flags.n = sign;
    flags.z = zero;
    unique case (op)
      OP_ADD, OP_SUB, OP_CMP, OP_INC, OP_DEC, OP_NEG, OP_ADC, OP_SBC: begin
        flags.v = over;
        flags.c = carry ^ borrows;
      end
      OP_COM: flags.c = 1'b1;
      OP_ROR, OP_ASR: begin
        flags.c = b[0];
        flags.v = sign ^ b[0];
      end
      OP_ROL, OP_ASL: begin
        flags.c = is_byte ? b[7] : b[15];
        flags.v = sign ^ flags.c;
      end
      OP_HIGH, OP_LOW: flags = eis_flags;
      OP_FLAGS: flags = imm[4] ? old | imm[3:0] : old & ~imm[3:0];
      default: ;
    endcase

    // The conditions, in the order of the instruction codes.
    unique case (imm[3:1])
      3'd0: taken = !imm[0];                              // 0004: BR, not here
      3'd1: taken = old.z == imm[0];                      // BNE, BEQ
      3'd2: taken = (old.n ^ old.v) == imm[0];            // BGE, BLT
      3'd3: taken = (old.z || old.n ^ old.v) == imm[0];   // BGT, BLE
      3'd4: taken = old.n == imm[0];                      // BPL, BMI
      3'd5: taken = (old.c || old.z) == imm[0];           // BHI, BLOS
      3'd6: taken = old.v == imm[0];                      // BVC, BVS
      default: taken = old.c == imm[0];                   // BCC, BCS
    endcase
    if (op == OP_SOB) taken = a != 16'd1;
  end
endmodule
