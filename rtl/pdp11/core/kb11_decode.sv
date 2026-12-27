// Divides an instruction into its places. An instruction with more than one place has them
// in this order: the pointer of the source, the source, the pointer of the destination, and
// the operation. `phase` is the first one that is not done.
//
// `stop` is for the instructions that the PS does: all that this file does not know, and the
// uses of the PC as a register that no compiler makes.
module kb11_decode
  import kb11_pkg::*;
(
    input  logic [15:0] word[3],
    input  logic [15:0] pc,
    input  logic [15:0] next,    // the address after the instruction
    input  logic        set,     // the register set and the mode of the PS
    input  logic [1:0]  mode,
    input  logic [1:0]  phase,
    output logic [1:0]  next_phase,
    output place_t      place
);
  typedef struct packed {
    logic        mem;
    logic        pointer;  // the address of the operand comes from the memory
    address_t    at;       // of the operand, or of the pointer
    logic        constant;
    logic [15:0] value;
    logic        bad;
  } operand_t;

  function automatic name_t name_of(input logic [2:0] r, input logic s, input logic [1:0] m);
    name_of = r == 3'd6 ? {3'b011, m} : {1'b0, 4'(r) + (s ? 4'd6 : 4'd0)};
  endfunction

  // `after` is the PC when the instruction uses the operand.
  function automatic operand_t operand(input logic [5:0] spec, input logic [15:0] number,
                                       input logic [15:0] after, input logic is_byte,
                                       input logic s, input logic [1:0] ps_mode);
    logic [2:0] m, r;
    logic signed [2:0] step;
    operand = '0;
    {m, r} = spec;
    step = is_byte && r < 3'd6 ? 3'sd1 : 3'sd2;
    operand.at.base = name_of(r, s, ps_mode);
    if (r == 3'd7) begin
      unique case (m)
        3'd0: {operand.constant, operand.value} = {1'b1, after};
        3'd2: {operand.constant, operand.value} = {1'b1, number};
        3'd3: {operand.mem, operand.at.number} = {1'b1, number};
        3'd6: {operand.mem, operand.at.number} = {1'b1, number + after};
        3'd7: {operand.mem, operand.pointer, operand.at.number} = {2'b11, number + after};
        default: operand.bad = 1'b1;
      endcase
    end else begin
      operand.mem = m != 3'd0;
      operand.pointer = m == 3'd3 || m == 3'd5 || m == 3'd7;
      operand.at.based = 1'b1;
      operand.at.on_stack = r == 3'd6 && (m == 3'd1 || m == 3'd2 || m == 3'd4);
      unique case (m)
        3'd2: {operand.at.change, operand.at.step} = {1'b1, step};
        3'd3: {operand.at.change, operand.at.step} = {1'b1, 3'sd2};
        3'd4: {operand.at.change, operand.at.step, operand.at.number} = {1'b1, -step, 16'(-step)};
        3'd5: {operand.at.change, operand.at.step, operand.at.number} = {1'b1, -3'sd2, -16'd2};
        3'd6, 3'd7: operand.at.number = number;
        default: ;
      endcase
    end
  endfunction

  logic [15:0] w;
  logic two, one, is_byte, has_s, reads_d, writes_d, reads_c, reads_nzv, sets_c;
  logic known;
  op_e op;
  operand_t s, d;
  logic fused;  // the load of the source is in the last place
  logic [3:0] need;
  assign w = word[0];

  // The operation of the instructions with one or two operands.
  always_comb begin
    two = w[14:12] != 3'd0 && w[14:12] != 3'd7;
    one = 1'b0;
    is_byte = w[15];
    has_s = two;
    op = OP_MOV;
    if (two) begin
      unique case (w[14:12])
        3'd1: op = OP_MOV;
        3'd2: op = OP_CMP;
        3'd3: op = OP_BIT;
        3'd4: op = OP_BIC;
        3'd5: op = OP_BIS;
        default: begin
          op = w[15] ? OP_SUB : OP_ADD;
          is_byte = 1'b0;
        end
      endcase
    end else if (w[15:9] == 7'o074) begin
      op = OP_XOR;
      one = 1'b1;
      is_byte = 1'b0;
    end else if (w[15:6] == 10'o0003) begin
      op = OP_SWAB;
      one = 1'b1;
    end else if (w[15:6] == 10'o0067) begin
      op = OP_SXT;
      one = 1'b1;
    end else if (w[14:9] == 6'o05 || w[14:8] == 7'o14) begin
      one = 1'b1;
      unique case (w[9:6])
        4'o10: op = OP_CLR;
        4'o11: op = OP_COM;
        4'o12: op = OP_INC;
        4'o13: op = OP_DEC;
        4'o14: op = OP_NEG;
        4'o15: op = OP_ADC;
        4'o16: op = OP_SBC;
        4'o17: op = OP_TST;
        4'o00: op = OP_ROR;
        4'o01: op = OP_ROL;
        4'o02: op = OP_ASR;
        default: op = OP_ASL;
      endcase
    end
    known = two || one;
    // CLR and SXT read their operand on a KB11. This read has no effect, because the PS does
    // each access that is not to the memory.
    reads_d = !(op inside {OP_MOV, OP_CLR, OP_SXT});
    writes_d = !(op inside {OP_CMP, OP_BIT, OP_TST});
    reads_c = op inside {OP_ADC, OP_SBC, OP_ROR, OP_ROL};
    reads_nzv = op == OP_SXT;
    sets_c = !(op inside {OP_MOV, OP_BIT, OP_BIC, OP_BIS, OP_XOR, OP_INC, OP_DEC, OP_SXT});
  end

  logic s_extra;
  assign s_extra = has_s && (w[11:10] == 2'b11 || w[8:6] == 3'd7 && w[11:10] == 2'b01);
  logic d_load;
  // The source is a register, and the pointer of the destination changes this register: the
  // source has the value before that.
  logic copy;
  name_t source;
  always_comb begin
    s = operand(w[11:6], word[1], pc + (w[11:9] == 3'd0 ? 16'd2 : 16'd4), is_byte, set, mode);
    d = operand(w[5:0], s_extra ? word[2] : word[1], next, is_byte, set, mode);
    d_load = d.mem && reads_d;
    fused = has_s && s.mem && !d_load && !d.pointer;
    source = name_of(w[8:6], set, mode);
    copy = (has_s && !s.mem && !s.constant || op == OP_XOR) && d.pointer && d.at.change &&
        d.at.base == source;
    need = {1'b1, d.mem && d.pointer, has_s && s.mem && !fused || copy, has_s && s.mem && s.pointer};
    if (!known) need = 4'b1000;
  end

  // JMP, JSR, RTS, SOB and the branches.
  logic is_jmp, is_jsr, is_rts, is_sob, is_branch, is_flags;
  logic direct;
  assign is_jmp = w[15:6] == 10'o0001;
  assign is_jsr = w[15:9] == 7'o004;
  assign is_rts = w[15:3] == 13'o00020;
  assign is_sob = w[15:9] == 7'o077;
  assign is_branch = w[14:11] == 4'd0 && (w[15] || w[10:8] != 3'd0);
  assign is_flags = w[15:5] == 11'b0000_0000_101;
  assign direct = w[2:0] == 3'd7 && (w[5:3] == 3'd3 || w[5:3] == 3'd6);

  always_comb begin
    logic [1:0] now;
    now = phase;
    for (int k = 3; k >= 0; k--) if (need[k] && 2'(k) >= phase) now = 2'(k);
    next_phase = now + 2'd1;
    place = '0;
    place.last = now == 2'd3;
    place.is_byte = is_byte;
    place.op = op;
    place.target = next + {{7{w[7]}}, w[7:0], 1'b0};
    unique case (now)
      2'd0: begin
        place.load = 1'b1;
        place.load_at = s.at;
        place.write = 1'b1;
        place.write_name = N_T0;
      end
      2'd1: begin
        place.load = 1'b1;
        place.load_at = s.at;
        if (s.pointer) begin
          place.load_at = '0;
          place.load_at.based = 1'b1;
          place.load_at.base = N_T0;
        end
        place.load_at.is_byte = is_byte;
        place.write = 1'b1;
        place.write_name = N_T0;
        if (copy) begin
          place.load = 1'b0;
          place.alu = 1'b1;
          place.op = OP_MOV;
          place.is_byte = 1'b0;
          place.a = FROM_NAME;
          place.a_name = source;
        end
      end
      2'd2: begin
        place.load = 1'b1;
        place.load_at = d.at;
        place.write = 1'b1;
        place.write_name = N_T1;
      end
      default: begin
        if (known) begin
          place.stop = has_s && s.bad || d.bad || writes_d && d.constant ||
              has_s && s.constant && d.constant;
          // The address of the last operand.
          place.load = d_load || fused;
          place.load_at = fused ? s.at : d.at;
          if (fused ? s.pointer : d.pointer) begin
            place.load_at = '0;
            place.load_at.based = 1'b1;
            place.load_at.base = fused ? N_T0 : N_T1;
          end
          place.load_at.is_byte = is_byte;
          place.store = d.mem && writes_d;
          place.rmw = d_load && writes_d;
          place.store_at = d.at;
          if (d.pointer) begin
            place.store_at = '0;
            place.store_at.based = 1'b1;
            place.store_at.base = N_T1;
          end
          place.store_at.is_byte = is_byte;
          // The operation. A MOV from the memory and a TST of the memory have none: the
          // load gives N and Z.
          place.alu = !(fused && op == OP_MOV || d_load && op == OP_TST);
          place.data = place.alu ? FROM_NONE : FROM_LOAD;
          place.imm = has_s && s.constant ? s.value : d.value;
          if (has_s) begin
            place.a = fused ? FROM_LOAD : s.mem ? FROM_NAME : s.constant ? FROM_IMM : FROM_NAME;
            place.a_name = s.mem || copy ? N_T0 : source;
          end else if (op == OP_XOR) begin
            place.a = FROM_NAME;
            place.a_name = copy ? N_T0 : source;
            if (w[8:6] == 3'd7) place.stop = 1'b1;
          end
          // A byte in a register keeps the high half, but MOVB extends the sign.
          if (d_load) place.b = FROM_LOAD;
          else if (d.constant) place.b = FROM_IMM;
          else if (!d.mem && (reads_d || is_byte && op != OP_MOV)) place.b = FROM_NAME;
          place.b_name = d.at.base;
          place.needs_c = reads_c;
          place.needs_nzv = reads_nzv;
          place.write = writes_d && !d.mem;
          place.write_name = d.at.base;
          place.write_nzv = 1'b1;
          place.write_c = sets_c;
        end else if (is_jmp || is_jsr) begin
          place.stop = d.bad || !d.mem || w[5:3] == 3'd2 && !direct || w[5:3] == 3'd4 ||
              w[2:0] == 3'd7 && w[5:3] == 3'd2 ||
              is_jsr && (w[8:6] == 3'd6 || w[8:6] != 3'd7 && !direct);
          place.op = OP_JUMP;
          place.is_byte = 1'b0;
          place.target = d.at.number;
          place.flow = direct ? FLOW_DIRECT : FLOW_JUMP;
          place.alu = !direct;
          place.load = d.pointer;
          place.load_at = d.at;
          place.a = d.pointer ? FROM_LOAD : FROM_NAME;
          place.a_name = d.at.base;
          place.imm = d.pointer ? 16'd0 : d.at.number;
          if (is_jsr) begin
            place.store = 1'b1;
            place.store_at.based = 1'b1;
            place.store_at.base = name_of(3'd6, set, mode);
            place.store_at.number = -16'd2;
            place.store_at.change = 1'b1;
            place.store_at.step = -3'sd2;
            place.store_at.on_stack = 1'b1;
            place.data = FROM_IMM;
            if (w[8:6] != 3'd7) begin
              place.data = FROM_NAME;
              place.data_name = name_of(w[8:6], set, mode);
              place.alu = 1'b1;
              place.op = OP_MOV;
              place.a = FROM_IMM;
              place.imm = next;
              place.write = 1'b1;
              place.write_name = place.data_name;
            end
          end
        end else if (is_rts) begin
          place.stop = w[2:0] == 3'd6;
          place.flow = FLOW_JUMP;
          place.op = OP_JUMP;
          place.is_byte = 1'b0;
          place.alu = 1'b1;
          place.a = w[2:0] == 3'd7 ? FROM_LOAD : FROM_NAME;
          place.a_name = name_of(w[2:0], set, mode);
          place.load = 1'b1;
          place.load_at.based = 1'b1;
          place.load_at.base = name_of(3'd6, set, mode);
          place.load_at.change = 1'b1;
          place.load_at.step = 3'sd2;
          place.write_load = w[2:0] != 3'd7;
          place.write_name = place.a_name;
        end else if (is_sob) begin
          place.stop = w[8:6] == 3'd7;
          place.flow = FLOW_CONDITION;
          place.target = next - {9'd0, w[5:0], 1'b0};
          place.op = OP_SOB;
          place.is_byte = 1'b0;
          place.alu = 1'b1;
          place.a = FROM_NAME;
          place.a_name = name_of(w[8:6], set, mode);
          place.write = 1'b1;
          place.write_name = place.a_name;
        end else if (is_branch) begin
          place.flow = w[15:8] == 8'd1 ? FLOW_DIRECT : FLOW_CONDITION;
          place.op = OP_BRANCH;
          place.is_byte = 1'b0;
          place.alu = place.flow == FLOW_CONDITION;
          place.imm = {12'd0, w[15], w[10:8]};
          // BHI and BLOS need C and Z, BCC and BCS need C.
          place.needs_c = w[15] && w[10:9] != 2'b00 && w[10:9] != 2'b10;
          place.needs_nzv = !(w[15] && w[10:9] == 2'b11);
        end else if (is_flags) begin
          place.op = OP_FLAGS;
          place.is_byte = 1'b0;
          place.alu = w[3:0] != 4'd0;
          place.imm = w;
          place.write_nzv = w[3:1] != 3'd0;
          place.needs_nzv = w[3:1] != 3'd0;
          place.write_c = w[0];
        end else begin
          place.stop = 1'b1;
        end
        if (place.stop) begin
          {place.load, place.store, place.alu, place.write, place.write_load} = '0;
          {place.write_nzv, place.write_c, place.flow} = '0;
        end
      end
    endcase
    // An instruction for the PS has only one place.
    if (known && (has_s && s.bad || d.bad)) begin
      place = '0;
      place.stop = 1'b1;
      place.last = 1'b1;
    end
  end
endmodule
