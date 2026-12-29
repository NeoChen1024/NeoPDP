// Divides an instruction into its places. An instruction with more than one place has them
// in this order: the pointer of the source, the source, the pointer of the destination, and
// the operation. `need` has the places that are not done, and the first one of them comes.
//
// MUL, DIV, ASH and ASHC have other places after the source: the register pair, the start,
// and one or two words of the result. A trap has the two words of the vector and the two
// pushes. The pushes need the new PS, so they wait for the vector.
//
// `stop` is for the instructions that the PS does: all that this file does not know, and the
// uses of the PC as a register that no compiler makes.
module kb11_decode
  import kb11_pkg::*;
(
    input  logic [15:0] word[3],
    input  logic [15:0] pc,
    input  logic [15:0] next,    // the address after the instruction
    input  status_t     status,
    input  flags_t      flags,   // for a trap: then no instruction is in the core
    input  logic        relocate,
    input  logic [2:0]  spaces,  // MMR3: a D space for the kernel, the supervisor, the user
    input  logic        interrupt,  // the word is IOT, but the trap uses `vector_in`
    input  logic [15:0] vector_in,
    input  logic [15:0] new_ps,  // of a trap, from its place 2 on
    input  need_t       need,
    input  logic        fp_double,  // the modes of the FPS
    input  logic        fp_long,
    output logic        waits,   // this place needs `new_ps`, and the end of all instructions before
    output logic        ends,    // a trap or a return: no instruction comes after it
    output logic [15:0] store_data,  // the word of a store with FROM_IMM
    output place_t      place
);
  logic [15:0] w;
  logic set;
  logic [1:0] mode;
  logic [2:0] map;
  assign {set, mode} = {status.set, status.mode};
  assign map = pages_of(mode, 1'b1, relocate, spaces);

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
  // `sum` is the address of a word relative to that PC.
  function automatic operand_t operand(input logic [5:0] spec, input logic [15:0] number,
                                       input logic [15:0] after, input logic [15:0] sum, input logic is_byte,
                                       input logic s, input logic [1:0] ps_mode,
                                       input logic [2:0] pages);
    logic [2:0] m, r;
    logic signed [4:0] step;
    operand = '0;
    {m, r} = spec;
    step = is_byte && r < 3'd6 ? 5'sd1 : 5'sd2;
    operand.at.base = name_of(r, s, ps_mode);
    operand.at.map = pages;
    if (r == 3'd7) begin
      unique case (m)
        3'd0: {operand.constant, operand.value} = {1'b1, after};
        3'd2: {operand.constant, operand.value} = {1'b1, number};
        3'd3: {operand.mem, operand.at.number} = {1'b1, number};
        3'd6: {operand.mem, operand.at.number} = {1'b1, sum};
        3'd7: {operand.mem, operand.pointer, operand.at.number} = {2'b11, sum};
        default: operand.bad = 1'b1;
      endcase
    end else begin
      operand.mem = m != 3'd0;
      operand.pointer = m == 3'd3 || m == 3'd5 || m == 3'd7;
      operand.at.based = 1'b1;
      operand.at.on_stack = ps_mode == 2'd0 && r == 3'd6 && (m == 3'd1 || m == 3'd2 || m == 3'd4);
      unique case (m)
        3'd2: {operand.at.change, operand.at.step} = {1'b1, step};
        3'd3: {operand.at.change, operand.at.step} = {1'b1, 5'sd2};
        3'd4: {operand.at.change, operand.at.step, operand.at.number} = {1'b1, -step, 16'(-step)};
        3'd5: {operand.at.change, operand.at.step, operand.at.number} = {1'b1, -5'sd2, -16'd2};
        3'd6, 3'd7: operand.at.number = number;
        default: ;
      endcase
    end
  endfunction

  // MFPI and MFPD are MOV X,-(SP), and MTPI and MTPD are MOV (SP)+,X, with X in the pages of
  // the previous mode. For X = SP, it is the SP of that mode.
  logic is_mfp, is_mtp, is_eis;
  logic [5:0] s_spec, d_spec;
  logic [2:0] map_x;
  logic [1:0] s_mode, d_mode;
  always_comb begin
    is_mfp = w[14:6] == 9'o065;
    is_mtp = w[14:6] == 9'o066;
    is_eis = w[15:11] == 5'b01110;
    s_spec = is_mfp || is_eis ? w[5:0] : is_mtp ? 6'o26 : w[11:6];
    d_spec = is_mfp ? 6'o46 : w[5:0];
    // MFPI of a user from the user reads the D space.
    map_x = pages_of(status.previous, w[15] || is_mfp && {mode, status.previous} == 4'b1111,
                     relocate, spaces);
    s_mode = is_mfp && w[5:0] == 6'o06 ? status.previous : mode;
    d_mode = is_mtp && w[5:0] == 6'o06 ? status.previous : mode;
  end

  logic two, one, is_byte, has_s, reads_d, writes_d, reads_c, reads_nzv, sets_c;
  logic known;
  logic adds_pc;  // ADD x,PC
  op_e op;
  operand_t s, d;
  logic fused;  // the load of the source is in the last place
  assign w = word[0];

  // The operation of the instructions with one or two operands.
  always_comb begin
    two = w[14:12] != 3'd0 && w[14:12] != 3'd7;
    one = 1'b0;
    is_byte = w[15];
    has_s = two;
    op = OP_MOV;
    if (is_mfp || is_mtp) begin
      one = 1'b1;
      has_s = 1'b1;
      is_byte = 1'b0;
    end else if (is_eis) begin
      has_s = 1'b1;
      is_byte = 1'b0;
    end else if (two) begin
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
    adds_pc = w[15:12] == 4'o06 && w[5:0] == 6'o07;
    // CLR and SXT read their operand on a KB11, but not here. No known program needs this read
    // of a register of a device.
    reads_d = !(op inside {OP_MOV, OP_CLR, OP_SXT});
    writes_d = !(op inside {OP_CMP, OP_BIT, OP_TST});
    reads_c = op inside {OP_ADC, OP_SBC, OP_ROR, OP_ROL};
    reads_nzv = op == OP_SXT;
    sets_c = !(op inside {OP_MOV, OP_BIT, OP_BIC, OP_BIS, OP_XOR, OP_INC, OP_DEC, OP_SXT});
  end

  logic s_extra, d_extra;
  function automatic logic extra(input logic [5:0] spec);
    extra = spec[5:4] == 2'b11 || spec[2:0] == 3'd7 && spec[5:4] == 2'b01;
  endfunction
  assign s_extra = two && extra(w[11:6]);
  assign d_extra = extra(w[5:0]);
  logic d_load;
  // The source is a register, and the pointer of the destination changes this register: the
  // source has the value before that.
  logic copy;
  logic long;  // DIV and ASHC: they have three operands
  name_t source, pair_high, pair_low;
  // The addresses relative to the PC do not wait for the decoder. The first one adds three
  // numbers with one chain of carries: the PC is even, and only the bit 2 has the 4.
  logic [15:0] after_first, sum_first, sum_only, sum_last, sum_x, sum_y;
  assign after_first = pc + 16'd2;
  assign sum_x = word[1] ^ pc ^ 16'd4;
  assign sum_y = {(word[1] & pc) | ((word[1] | pc) & 16'd4)} << 1;
  assign sum_first = sum_x + sum_y;
  assign sum_only = word[1] + next;
  assign sum_last = word[2] + next;
  always_comb begin
    s = operand(s_spec, word[1], after_first, sum_first, is_byte, set, s_mode, map);
    // MOV, CMP, BIT, BIC, BIS, ADD and SUB with the source @#X or X.
    s.at.first = w[14:12] inside {[3'd1 : 3'd6]} && s_spec inside {6'o37, 6'o67};
    s.at.absolute = s_spec == 6'o37;
    d = operand(d_spec, s_extra ? word[2] : word[1], next, s_extra ? sum_last : sum_only, is_byte, set, d_mode, map);
    // The destination #n is the last word of the instruction itself, in the I space. RT-11 has counters
    // there: INC #n.
    if (d_spec == 6'o27 && known && writes_d && !is_eis) begin
      d = '0;
      d.mem = 1'b1;
      d.at.number = s_extra ? pc + 16'd4 : after_first;
      d.at.map = {map[2:1], 1'b0};
    end
    // BIT (PC),@X(R5): a compiler uses the word of the X as the number too.
    if (s_spec == 6'o17 && two && d_extra) begin
      s = '0;
      {s.constant, s.value} = {1'b1, word[1]};
    end
    if (is_mfp && (w[2:0] == 3'd7 && !(w[5:4] == 2'b11 || w[5:3] == 3'd3))) s.bad = 1'b1;
    if (is_mtp && (w[2:0] == 3'd7 && !(w[5:4] == 2'b11 || w[5:3] == 3'd3))) d.bad = 1'b1;
    if (is_mtp) d.at.on_stack = 1'b0;
    d_load = d.mem && reads_d && !is_eis;
    long = is_eis && w[9];
    fused = has_s && s.mem && (is_eis ? !long : !d_load && !d.pointer);
    source = name_of(s_spec[2:0], set, s_mode);
    pair_high = name_of(w[8:6], set, mode);
    pair_low = name_of({w[8:7], 1'b1}, set, mode);
    if (op == OP_XOR) source = pair_high;
    copy = (has_s && !s.mem && !s.constant || op == OP_XOR) && d.pointer && d.at.change &&
        d.at.base == source && !is_eis;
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
  // EMT, TRAP, BPT and IOT; RTI and RTT; SPL.
  logic is_trap, is_return, is_spl;
  logic [15:0] vector;
  status_t new_status;
  logic [2:0] new_map;
  logic new_bad;  // the PS does a trap with the T bit or with the mode that does not exist
  assign is_trap = w[15:9] == 7'o104 || w == 16'o3 || w == 16'o4;
  assign is_return = w == 16'o2 || w == 16'o6;
  assign is_spl = w[15:3] == 13'o00023;
  assign vector = interrupt ? vector_in : w[15] ? (w[8] ? 16'o34 : 16'o30) : w[2] ? 16'o20 : 16'o14;
  assign new_status = status_of(new_ps);
  assign new_map = pages_of(new_status.mode, 1'b1, relocate, spaces);
  assign new_bad = new_status.trace || new_status.mode == 2'd2;
  assign waits = is_trap && need[1:0] == 2'b00 && need[2];
  assign ends = is_trap || is_return;

  // An address at the SP.
  function automatic address_t at_stack(input logic [1:0] m, input logic [2:0] pages,
                                        input logic signed [3:0] number, input logic signed [4:0] step);
    at_stack = '0;
    at_stack.based = 1'b1;
    at_stack.base = name_of(3'd6, 1'b0, m);
    at_stack.number = 16'(number);
    at_stack.change = step != '0;
    at_stack.step = step;
    at_stack.on_stack = m == 2'd0;
    at_stack.map = pages;
  endfunction
  function automatic address_t at_name(input name_t n, input logic [2:0] pages);
    at_name = '0;
    at_name.based = 1'b1;
    at_name.base = n;
    at_name.map = pages;
  endfunction

  // The floating point.
  logic is_fp;
  fp_shape_t shape;
  logic [3:0] fp_left;     // the words that are not done
  logic [1:0] fp_at;       // the word of this place
  logic fp_last;           // it is the last one
  logic [2:0] fp_before;   // the words without this one
  address_t fp_address;
  assign is_fp = w[15:12] == 4'hf;
  assign shape = fp_shape(w, fp_double, fp_long);
  assign fp_left = need[4:1];
  assign fp_before = shape.words - 3'd1;
  assign fp_last = (fp_left & (fp_left - 4'd1)) == '0;
  assign fp_at = fp_left[0] ? 2'd0 : fp_left[1] ? 2'd1 : fp_left[2] ? 2'd2 : 2'd3;
  // The stage K adds 2 to the word after the instruction for each word of the operand.
  always_comb begin
    logic back;
    back = d_spec[5:3] == 3'd4;
    fp_address = d.at;
    if (shape.pointer) begin
      fp_address = at_name(N_T0, map);
      fp_address.number = {13'd0, fp_at, 1'b0};
    end else if (w[2:0] != 3'd7 && w[5:3] != 3'd6) begin
      fp_address.number = (back ? -16'(shape.step) : 16'd0) + {13'd0, fp_at, 1'b0};
      fp_address.change = fp_address.change && fp_last;
      fp_address.step = back ? -5'({1'b0, shape.step}) : {1'b0, shape.step};
    end
    fp_address.is_byte = 1'b0;
    fp_address.memory = 1'b1;
  end

  always_comb begin
    logic [2:0] now;
    now = 3'd3;
    for (int k = 6; k >= 0; k--) if (need[k]) now = 3'(k);
    place = '0;
    place.last = (need & (need - 7'd1)) == '0;
    store_data = is_fp ? 16'd0 : next;
    place.is_byte = is_byte;
    place.op = op;
    place.target = next + {{7{w[7]}}, w[7:0], 1'b0};
    if (is_fp) begin
      place.is_byte = 1'b0;
      place.op = OP_MOV;
      place.target = w;
      {place.fp_double, place.fp_long} = {fp_double, fp_long};
      place.fp_pair = shape.pair;
      place.fp_constant = shape.constant;
      // CLRF gives its words at once, and has no result.
      place.fp_claims = shape.pair || shape.result || shape.store && shape.memory && w[11:8] != 4'h1;
      place.imm = word[1];
      if (!shape.known) begin
        place.stop = 1'b1;
      end else if (now == 3'd0) begin
        place.load = 1'b1;
        place.load_at = d.at;
        place.load_at.is_byte = 1'b0;
        place.load_at.memory = 1'b1;
        place.write = 1'b1;
        place.write_name = N_T0;
      end else if (now == 3'd6) begin
        place.alu = 1'b1;
        place.op = OP_HIGH;
        place.write = w[11:6] != '0 && !shape.memory;
        place.write_name = name_of(w[2:0], set, mode);
        // STFPS does not change the flags.
        place.write_nzv = w[11:6] != 6'o02;
        place.write_c = place.write_nzv;
      end else if (now == 3'd5) begin
        place.fp = 1'b1;
        place.eis = shape.result;
        place.fp_ahead = {2'd0, shape.result};
      end else if (shape.pair) begin
        place.eis = 1'b1;
        place.alu = 1'b1;
        place.op = OP_PAIR;
        place.a = FROM_NAME;
        place.a_name = name_of(w[2:0], set, mode);
      end else if (!shape.store) begin
        place.load = 1'b1;
        place.load_at = fp_address;
        place.fp = fp_last;
        place.fp_loads = 1'b1;
        place.fp_back = fp_before[1:0];
      end else begin
        place.store = 1'b1;
        place.store_at = fp_address;
        if (place.fp_claims) begin
          place.alu = 1'b1;
          place.a = FROM_IMM;
          place.fp_word = 1'b1;
          place.imm = {14'd0, fp_at};
          place.fp = fp_left[0];
          place.eis = fp_left[0];
          place.fp_ahead = fp_before + 3'(shape.result);
        end else begin
          place.data = FROM_IMM;
          place.fp = fp_last;
        end
      end
    end else if (is_trap || is_return) begin
      place.is_byte = 1'b0;
      if (now < 3'd2) begin
        place.load = 1'b1;
        {place.new_ps, place.new_pc} = {now[0], !now[0]};
        if (is_return) begin
          place.load_at = at_stack(mode, map, now[0] ? 4'sd2 : 4'sd0, now[0] ? 5'sd4 : 5'sd0);
        end else begin
          place.load_at.number = {vector[15:2], now[0], 1'b0};
          place.load_at.map = pages_of(2'd0, 1'b1, relocate, spaces);
        end
      end else begin
        // The pushes: the PS, then the PC. The SP changes once.
        place.store = !new_bad;
        place.data = FROM_IMM;
        place.store_at = at_stack(new_status.mode, new_map, now[0] ? -4'sd4 : -4'sd2,
                                  now[0] ? -5'sd4 : 5'sd0);
        place.store_at.memory = 1'b1;
        if (!now[0]) store_data = status_word(status, flags);
        place.stop = new_bad;
      end
      if (place.last) place.special = is_trap ? DO_TRAP : DO_RETURN;
    end else unique case (now)
      3'd0: begin
        place.load = 1'b1;
        place.load_at = s.at;
        place.write = 1'b1;
        place.write_name = N_T0;
      end
      3'd1: begin
        place.load = 1'b1;
        place.load_at = s.pointer ? at_name(N_T0, map) : s.at;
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
      3'd2: begin
        place.load = 1'b1;
        place.load_at = d.at;
        // MTPI changes the flags before it reads the pointer. This matters if it is the PS.
        place.load_at.memory = is_mtp;
        place.write = 1'b1;
        place.write_name = N_T1;
      end
      3'd4, 3'd5, 3'd6: begin
        place.alu = 1'b1;
        if (now == 3'd4) begin
          place.eis = !long;
          place.op = w[10] ? (w[9] ? OP_ASHC : OP_ASH) : w[9] ? OP_DIV : OP_MUL;
          place.load = fused;
          place.load_at = s.pointer ? at_name(N_T0, map) : s.at;
          place.a = fused ? FROM_LOAD : s.constant ? FROM_IMM : FROM_NAME;
          place.a_name = s.mem ? N_T0 : source;
          place.imm = s.value;
          // The start of DIV and ASHC comes after the pair.
          place.b = FROM_NAME;
          place.b_name = long ? N_T1 : pair_high;
        end else begin
          // The first word of the result has the flags.
          place.op = now == 3'd5 ? OP_HIGH : OP_LOW;
          place.write = 1'b1;
          place.write_name = now == 3'd5 ? pair_high : pair_low;
          place.write_nzv = now == 3'd5 || w[10:9] == 2'b00 && w[6];
          place.write_c = place.write_nzv;
        end
      end
      default: begin
        if (known) begin
          // ADD x,PC is a jump to the sum. RT-11 has tables of distances for it.
          if (adds_pc) place.flow = FLOW_JUMP;
          place.stop = has_s && s.bad || d.bad || writes_d && d.constant && !adds_pc ||
              has_s && s.constant && d.constant;
          // The address of the last operand.
          place.load = d_load || fused;
          place.load_at = fused ? s.at : d.at;
          if (fused ? s.pointer : d.pointer) place.load_at = at_name(fused ? N_T0 : N_T1, map);
          if (is_mfp) place.load_at.map = map_x;
          place.load_at.is_byte = is_byte;
          place.store = d.mem && writes_d;
          place.rmw = d_load && writes_d;
          place.store_at = d.pointer ? at_name(N_T1, map) : d.at;
          if (is_mtp) place.store_at.map = map_x;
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
          place.write = writes_d && !d.mem && !adds_pc;
          place.write_name = d.at.base;
          place.write_nzv = 1'b1;
          place.write_c = sets_c;
        end else if (is_eis) begin
          // The pair for DIV and ASHC.
          place.eis = 1'b1;
          place.alu = 1'b1;
          place.op = OP_PAIR;
          place.a = FROM_NAME;
          place.a_name = pair_high;
          place.b = FROM_NAME;
          place.b_name = pair_low;
          place.write = 1'b1;
          place.write_name = N_T1;
        end else if (is_spl) begin
          // No effect outside of the kernel mode.
          place.special = mode == 2'd0 ? DO_LEVEL : DO_NOTHING;
          place.target = w;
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
            if (w[8:6] == 3'd7) place.link = LINK_PUSH_PC;
            if (w[8:6] == 3'd5) place.link = LINK_PUSH_R5;
            place.store = 1'b1;
            place.store_at = at_stack(mode, map, -4'sd2, -5'sd2);
            place.store_at.memory = 1'b1;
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
          if (w[2:0] == 3'd7) place.link = LINK_POP_PC;
          if (w[2:0] == 3'd5) place.link = LINK_POP_R5;
          place.op = OP_JUMP;
          place.is_byte = 1'b0;
          place.alu = 1'b1;
          place.a = w[2:0] == 3'd7 ? FROM_LOAD : FROM_NAME;
          place.a_name = name_of(w[2:0], set, mode);
          place.load = 1'b1;
          place.load_at = at_stack(mode, map, 4'sd0, 5'sd2);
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
          // BR needs no flag. A mark here would start the places after a write of the PS again.
          place.needs_nzv = place.alu && !(w[15] && w[10:9] == 2'b11);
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
          {place.write_nzv, place.write_c, place.flow, place.special} = '0;
        end
      end
    endcase
    place.previous = is_mfp || is_mtp;
    // An instruction for the PS has only one place.
    if (known && (has_s && s.bad || d.bad) || is_eis && (s.bad || w[8:7] == 2'b11)) begin
      place = '0;
      place.stop = 1'b1;
      place.last = 1'b1;
    end
  end
endmodule
