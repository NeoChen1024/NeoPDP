// The types of the PDP-11 core (docs/pdp11/core.md).
package kb11_pkg;
  // Each unit writes its own bank of results: the two ALUs, the loads, and the address
  // registers that the load unit and the store unit change.
  localparam int BANKS = 5;
  localparam int B_ALU = 0, B_LOAD = 2, B_LOAD_BASE = 3, B_STORE_BASE = 4;
  localparam int WINDOW = 32;
  localparam int STORES = 16;
  typedef logic [$clog2(STORES)-1:0] ring_t;  // a store that waits

  // The names: R0 to R5 of the two sets, the SP of each mode, the flags N, Z and V as one
  // name, the flag C, and two values inside of an instruction.
  typedef logic [4:0] name_t;
  localparam int NAMES = 20;
  localparam name_t N_NZV = 5'd16, N_C = 5'd17, N_T0 = 5'd18, N_T1 = 5'd19;

  // The number of a place in the window, which is also its place in a bank. The window is a
  // half of the numbers: a word stays in its bank until no instruction can need it. The
  // numbers go on after a repair, so that a late result cannot go to a new place.
  typedef logic [5:0] num_t;

  // Where an operand is: in the registers of the machine (then `num` has the name), or in a
  // bank.
  typedef struct packed {
    logic       done;
    logic [2:0] bank;
    num_t       num;
  } tag_t;
  typedef struct packed {
    logic valid;
    num_t num;
  } wake_t;

  // The upper bits of the number of a page: a mode, and its D space. The mode 2 does not exist:
  // its first pages are in use without the memory management, and the others permit nothing.
  function automatic logic [2:0] pages_of(input logic [1:0] m, input logic data, input logic on,
                                          input logic [2:0] spaces);
    logic own;
    unique case (m)
      2'd0: own = spaces[2];
      2'd1: own = spaces[1];
      2'd3: own = spaces[0];
      default: own = 1'b1;
    endcase
    pages_of = on ? {m, (data || m == 2'd2) && own} : 3'b100;
  endfunction

  typedef struct packed {logic n, z, v, c;} flags_t;

  // The processor status word, without the flags and the bits that do not exist.
  typedef struct packed {
    logic [1:0] mode;
    logic [1:0] previous;
    logic       set;
    logic [2:0] level;
    logic       trace;
  } status_t;
  function automatic logic [15:0] status_word(input status_t s, input flags_t f);
    status_word = {s.mode, s.previous, s.set, 3'd0, s.level, s.trace, f};
  endfunction
  function automatic status_t status_of(input logic [15:0] w);
    status_of = '{w[15:14], w[13:12], w[11], w[7:5], w[4]};
  endfunction

  // What the front panel shows of the core: its state, the last reference of the memory and its
  // word, and the work in this clock.
  typedef struct packed {
    status_t     status;
    flags_t      flags;
    logic        relocate;
    logic        wide;      // addresses of 22 bits
    logic [2:0]  spaces;    // the kernel, the supervisor and the user have a D space
    logic [2:0]  request;   // the level of the devices
    logic        d_space;   // of the reference
    logic [21:0] pa;
    logic [15:0] va;
    logic [15:0] word;
    logic        fp;        // there is an instruction of the floating point
    num_t        window;    // the places in use
    logic [1:0]  retired;   // the instructions that end, one bit for each
    logic [7:0]  units;     // the two ALUs, a load, a store, the two of MUL, the FPU, a device register
    logic        i_miss;
    logic        d_miss;
  } view_t;

  typedef enum logic [5:0] {
    OP_MOV,
    OP_CMP,
    OP_BIT,
    OP_BIC,
    OP_BIS,
    OP_ADD,
    OP_SUB,
    OP_XOR,
    OP_CLR,
    OP_COM,
    OP_INC,
    OP_DEC,
    OP_NEG,
    OP_ADC,
    OP_SBC,
    OP_TST,
    OP_ROR,
    OP_ROL,
    OP_ASR,
    OP_ASL,
    OP_SWAB,
    OP_SXT,
    OP_FLAGS,   // CCC and SCC: `imm` has the instruction
    OP_SOB,     // A - 1, and a branch
    OP_BRANCH,  // `imm` has the condition
    OP_JUMP,    // to A + `imm`
    // MUL, DIV, ASH and ASHC (kb11_eis.sv): the register pair, the start with the source in
    // A, and the two words of the result.
    OP_PAIR,
    OP_MUL,
    OP_DIV,
    OP_ASH,
    OP_ASHC,
    OP_HIGH,
    OP_LOW
  } op_e;

  typedef enum logic [1:0] {
    FROM_NONE,
    FROM_NAME,
    FROM_LOAD,  // the load of the same place
    FROM_IMM
  } from_e;

  // An address: base + number. The base changes by `step`.
  typedef struct packed {
    logic               based;
    name_t              base;
    logic [15:0]        number;
    logic               change;
    logic signed [4:0]  step;
    logic               is_byte;
    logic               on_stack;  // a write here needs the check of the stack limit
    logic [2:0]         map;       // the upper bits of the number of the page
    logic               memory;    // the PS does an access to a register here
    logic               first;     // a load: the address is a number, and nothing but the words of the
                                   // instruction comes before it
    logic               absolute;  // the mode is @#X: MMR1 has the change of the PC
  } address_t;

  // What the end of an instruction does to the state of the processor.
  typedef enum logic [1:0] {
    DO_NOTHING,
    DO_LEVEL,  // SPL: `imm` has the level
    DO_TRAP,   // the PS and the PC come from the two marked loads
    DO_RETURN  // the same, for RTI and RTT
  } special_e;

  typedef enum logic [1:0] {
    FLOW_NONE,
    FLOW_DIRECT,     // always to `target`
    FLOW_CONDITION,  // to `target`, or not
    FLOW_JUMP        // the ALU finds the address
  } flow_e;

  // The places that an instruction needs, a bit for each, in their order (kb11_decode.sv):
  // 0 the pointer of the source, 1 the source, 2 the pointer of the destination, 3 the
  // operation, and for MUL, DIV, ASH and ASHC 3 the register pair, 4 the start, 5 and 6 the two
  // words of the result. The front end finds this from the first word.
  typedef logic [6:0] need_t;
  localparam need_t ONE_PLACE = 7'b0001000, FOR_TRAP = 7'b0001111, FOR_RETURN = 7'b0000011;
  // For a floating point instruction, the stage K finds the places (`fp_need`). No instruction leaves K
  // together with one that has the place 4.
  localparam need_t FP_NEED = 7'b0010000;
  function automatic need_t need_of(input logic [15:0] w);
    logic mfp, mtp, eis, two, one, writes, s_mem, s_pointer, d_mem, d_pointer, d_load, fused, copy;
    logic [5:0] s, d;
    logic [3:0] op;
    mfp = w[14:6] == 9'o065;
    mtp = w[14:6] == 9'o066;
    eis = w[15:11] == 5'b01110;
    two = w[14:12] != 3'd0 && w[14:12] != 3'd7;
    // XOR, SWAB, SXT and the instructions with one operand.
    one = w[15:9] == 7'o074 || w[15:6] == 10'o0003 || w[15:6] == 10'o0067 || w[14:9] == 6'o05 ||
        w[14:8] == 7'o14;
    s = mfp || eis ? w[5:0] : mtp ? 6'o26 : w[11:6];
    d = mfp ? 6'o46 : w[5:0];
    s_mem = s[2:0] == 3'd7 ? s[5:3] inside {3'd3, 3'd6, 3'd7} : s[5:3] != 3'd0;
    // Not CMP, BIT and TST. They only read the word of an operand #n, and the others write it.
    op = w[9:6];
    writes = !(two && w[14:12] inside {3'd2, 3'd3} || w[14:9] == 6'o05 && op == 4'o17);
    d_mem = d[2:0] == 3'd7 ? d[5:3] inside {3'd3, 3'd6, 3'd7} || d[5:3] == 3'd2 && writes : d[5:3] != 3'd0;
    s_pointer = s[2:0] == 3'd7 ? s[5:3] == 3'd7 : s[5:3] inside {3'd3, 3'd5, 3'd7};
    d_pointer = d[2:0] == 3'd7 ? d[5:3] == 3'd7 : d[5:3] inside {3'd3, 3'd5, 3'd7};
    // MOV, CLR and SXT do not read the destination.
    d_load = d_mem && !(mfp || mtp || two && w[14:12] == 3'd1 || w[14:9] == 6'o05 && op == 4'o10 ||
                        w[15:6] == 10'o0067);
    fused = s_mem && !d_load && !d_pointer;
    // The source is a register that the pointer of the destination changes.
    copy = (two && s[5:3] == 3'd0 || w[15:9] == 7'o074) && d[5:3] inside {3'd3, 3'd5} && d[2:0] != 3'd7 &&
        w[8:6] == d[2:0];
    if (w[15:12] == 4'hf) begin
      need_of = FP_NEED;
    end else if (eis) begin
      need_of = '0;
      need_of[0] = s_pointer;
      // DIV and ASHC need the pair, and load the source before it.
      need_of[1] = s_mem && w[9];
      need_of[3] = w[9];
      need_of[4] = 1'b1;
      // MUL with an odd register keeps the low word only, and ASH has one word.
      need_of[5] = !(w[10:9] == 2'b00 && w[6]);
      need_of[6] = w[10:9] != 2'b10;
    end else if (w[15:9] == 7'o104 || w == 16'o3 || w == 16'o4) begin
      need_of = FOR_TRAP;
    end else if (w == 16'o2 || w == 16'o6) begin
      need_of = FOR_RETURN;
    end else begin
      need_of = ONE_PLACE;
      need_of[0] = (two || mfp || mtp) && s_pointer;
      need_of[1] = (two || mfp || mtp) && s_mem && !fused || copy;
      need_of[2] = (two || one || mfp || mtp) && d_pointer;
    end
  endfunction

  // JSR and RTS with the PC or R5 as the link register: a stack of return addresses for each.
  typedef enum logic [2:0] {
    LINK_NONE,
    LINK_PUSH_PC,
    LINK_PUSH_R5,
    LINK_POP_PC,
    LINK_POP_R5
  } link_e;

  // The path to an instruction: the targets of the last taken branches (`path`), the same
  // without the last branch (`older`), and the tops of the two stacks. The next address of
  // a wrong guess starts from the state before the branch.
  localparam int TRAIL = 64;
  localparam int RETURNS = 32;  // the places of each stack of return addresses
  typedef logic [$clog2(RETURNS)-1:0] top_t;
  typedef struct packed {
    logic [11:0] path;
    logic [11:0] older;
    logic [TRAIL-1:0] trail;  // 2 bits of the target of each taken branch, for the tagged counters
    top_t        top_pc;
    top_t        top_r5;
  } path_t;
  function automatic logic [11:0] path_on(input logic [11:0] path, input logic [15:0] target);
    path_on = {path[9:0], 2'b00} ^ target[12:1];
  endfunction
  function automatic path_t path_after(input path_t p, input logic taken, input logic [15:0] target,
                                       input link_e link);
    path_after = p;
    if (taken) begin
      path_after.older = p.path;
      path_after.path = path_on(p.path, target);
      path_after.trail = {p.trail[TRAIL-3:0], target[2:1] ^ target[4:3]};
      unique case (link)
        LINK_PUSH_PC: path_after.top_pc = p.top_pc + 1'b1;
        LINK_PUSH_R5: path_after.top_r5 = p.top_r5 + 1'b1;
        LINK_POP_PC:  path_after.top_pc = p.top_pc - 1'b1;
        LINK_POP_R5:  path_after.top_r5 = p.top_r5 - 1'b1;
        default: ;
      endcase
    end
  endfunction

  // One place of the window: at most one load, one operation and one store.
  typedef struct packed {
    logic        last;         // the last place of its instruction
    logic        stop;         // the PS does the instruction
    logic        load;
    address_t    load_at;
    logic        store;
    logic        rmw;          // the store has the address of the load
    address_t    store_at;
    from_e       data;         // FROM_NONE: the result of the ALU. FROM_IMM: the next address
    name_t       data_name;
    logic        alu;
    op_e         op;
    logic        is_byte;
    from_e       a, b;
    name_t       a_name, b_name;
    logic        needs_nzv, needs_c;
    logic [15:0] imm;
    logic        write;        // the result of the ALU, or of the load if there is no ALU
    logic        write_load;   // ... or if there is one that has no result
    name_t       write_name;
    logic        write_nzv, write_c;
    flow_e       flow;
    logic [15:0] target;
    link_e       link;
    special_e    special;
    logic        new_pc;       // the load gives the PC or the PS of a trap or a return
    logic        new_ps;
    logic        previous;     // the place depends on the previous mode
    logic        eis;          // the first part of MUL, DIV, ASH or ASHC in kb11_eis.sv, or of
                               // a floating point instruction that uses the registers there
    logic        fp;           // the work of kb11_fpu.sv. `target` has the instruction
    logic        fp_gives;     // kb11_fpu.sv gives the data of the store
    logic [1:0]  fp_at;        // the word of the operand that the load or the store has
    logic        fp_double, fp_long;  // the modes of the instruction
    logic        fp_loads;     // the operand is in this load and in the `fp_back` places before
    logic [1:0]  fp_back;      // ... or the result goes to this store and to the ones before
    logic        fp_ahead;     // a place of the instruction comes after this one
    logic        fp_pair;      // the operand is the register in kb11_eis.sv
    logic        fp_constant;  // the operand is `imm`
    logic        fp_claims;    // the instruction has a unit of kb11_eis.sv
  } place_t;

  // What stage K gives to R for a place.
  typedef struct packed {
    place_t      place;
    logic [15:0] store_data, follow, guess;
    logic [1:0]  counter;
    path_t       path;
    logic        names_ps;
    logic        likely;  // the guess for a branch with a condition
  } step_t;

  // An instruction in the queue of kb11_fpu.sv.
  typedef struct packed {
    num_t        num;
    logic [11:0] word;
    logic        loads;
    logic        gives;  // the result goes to the stores up to `store`
    ring_t       store;
    logic [1:0]  back;
    logic        ahead;
    logic        pair, constant, claims;
    logic        unit;   // the unit of kb11_eis.sv that it has
    logic        waits;  // the place has no other work: it ends with that of kb11_fpu.sv
    logic [15:0] imm;
  } fp_part_t;

  // The operand of a floating point instruction. The number of the words in the memory needs the
  // modes of the FPS, so the stage K finds the places, and not the front end.
  typedef struct packed {
    logic       known;    // the logic has the instruction
    logic       memory;
    logic       pointer;  // the address of the operand comes from the memory
    logic       store;
    logic [2:0] words;    // in the memory
    logic [3:0] step;     // of the register, in the modes 2 and 4
    logic       pair;     // the source is a register of the processor
    logic       constant;
    logic       result;   // a register or the flags of the processor change
  } fp_shape_t;
  function automatic fp_shape_t fp_shape(input logic [15:0] w, input logic is_double, input logic is_long);
    logic [3:0] f;
    logic [1:0] g;
    logic [2:0] m, r;
    logic none, whole;
    {f, g, m, r} = w[11:0];
    fp_shape = '0;
    none = f == 4'h0 && g == 2'd0;
    whole = f inside {4'ha, 4'hb, 4'hd, 4'he} || f == 4'h0;
    fp_shape.constant = w[5:0] == 6'o27 && !none;
    fp_shape.memory = m != 3'd0 && !fp_shape.constant && !none;
    fp_shape.pointer = fp_shape.memory && (r == 3'd7 ? m == 3'd7 : m inside {3'd3, 3'd5, 3'd7});
    fp_shape.store = f inside {4'h8, 4'ha, 4'hb, 4'hc} || f == 4'h0 && g == 2'd2 || f == 4'h1 && g == 2'd0;
    unique case (f)
      4'h0, 4'ha, 4'hd: fp_shape.words = 3'd1;
      4'hb, 4'he: fp_shape.words = is_long ? 3'd2 : 3'd1;
      4'hc, 4'hf: fp_shape.words = is_double ? 3'd2 : 3'd4;
      default: fp_shape.words = is_double ? 3'd4 : 3'd2;
    endcase
    fp_shape.step = {fp_shape.words, 1'b0};
    // TSTF needs only the first word.
    if (f == 4'h1 && g == 2'd1) fp_shape.words = 3'd1;
    fp_shape.pair = whole && !none && !fp_shape.store && m == 3'd0;
    fp_shape.result = none ? w[1:0] == 2'd0 : f == 4'ha || f == 4'hb || f == 4'h0 && fp_shape.store && m == 3'd0;
    if (none) fp_shape.known = w[5:0] inside {6'o00, 6'o01, 6'o02, 6'o11, 6'o12};
    else begin
      fp_shape.known = !(f == 4'h0 && g == 2'd3) && !(f == 4'h1 && g[1] && m != 3'd0) &&
          !(m == 3'd0 && (whole ? r == 3'd7 : r >= 3'd6)) &&
          !(r == 3'd7 && m inside {3'd1, 3'd4, 3'd5}) && !(fp_shape.constant && fp_shape.store);
    end
  endfunction
  // The places: 0 the pointer, 1 to 4 the words in the memory. Without an operand in the memory,
  // 1 is a register of the processor and 5 the operation. 6 is the result for the processor.
  function automatic need_t fp_need(input fp_shape_t s);
    fp_need = 7'b0100000;
    if (s.known) begin
      fp_need[6] = s.result;
      if (s.memory) fp_need[5:0] = {1'b0, s.words == 3'd4, s.words == 3'd4, s.words != 3'd1, 1'b1, s.pointer};
      else fp_need[1] = s.pair;
    end
  endfunction

  // A page: the PAR, which is the base in units of 64 bytes, and the PDR without A and W.
  // A page with an access that causes a trap permits nothing here: the PS does it.
  typedef struct packed {
    logic       readable;
    logic       writable;
    logic [2:0] access;
    logic       down;
    logic [6:0] length;
  } rule_t;
  typedef struct packed {
    rule_t       rule;
    logic [15:0] base;
  } page_t;
  function automatic rule_t rule_of(input logic [15:0] pdr);
    rule_of = '{pdr[2:0] inside {3'd2, 3'd5, 3'd6}, pdr[2:0] == 3'd6, pdr[2:0], pdr[3], pdr[14:8]};
  endfunction

  // The registers in the I/O page that the logic has. The others are on the PS.
  localparam logic [12:0] PS_AT = 13'o17776;
  localparam logic [12:0] MMR0_AT = 13'o17572, MMR1_AT = 13'o17574, MMR2_AT = 13'o17576;
  function automatic logic is_page_register(input logic [12:0] a);
    is_page_register = a[12:6] == 7'o122 || a[12:6] == 7'o123 || a[12:6] == 7'o176;
  endfunction
  function automatic logic [5:0] page_of_register(input logic [12:0] a);
    page_of_register = {a[12:6] == 7'o122 ? 2'd1 : a[12:6] == 7'o123 ? 2'd0 : 2'd3, a[4:1]};
  endfunction
  // A fixed address in the last page, which has the registers in all systems.
  function automatic logic is_fixed_register(input address_t a);
    is_fixed_register = !a.based && a.number[15:13] == 3'd7;
  endfunction
  // MMR0 to MMR3: an access to them does not set the W bit of its page.
  function automatic logic is_mmr(input logic [12:0] a);
    is_mmr = a[12:1] inside {MMR0_AT[12:1], MMR1_AT[12:1], MMR2_AT[12:1]} || a[12:1] == 12'(13'o12516 >> 1);
  endfunction

  function automatic logic page_error(input page_t p, input logic [6:0] block,
                                      input logic read, input logic write);
    page_error = read && !p.rule.readable || write && !p.rule.writable ||
        (p.rule.down ? block < p.rule.length : block > p.rule.length);
  endfunction

  typedef enum logic [2:0] {
    STOP_NONE,
    STOP_INSTRUCTION,  // the PS does the instruction at the PC
    STOP_LIMIT,
    STOP_INTERRUPT     // the PS does the interrupt that comes before this instruction
  } stop_e;

  // The places for a debugger (docs/pdp11/core.md, "The stops of a debugger"). The core stops before an
  // instruction at one of these PCs, or with one of these references. The PS then does it.
  localparam int BREAKS = 4;
  localparam int WATCHES = 2;
  typedef struct packed {
    logic [15:1] pc;
    logic        on;
  } break_t;
  typedef struct packed {
    logic        write;
    logic [21:1] address;
    logic        read;
  } watch_t;
  // A register has its address with 18 bits if the program does not use 22 bits, so for the I/O page only these
  // are compared. A word of the memory with the same 18 bits then also stops the core, which is no error.
  function automatic logic is_watched(input watch_t w, input logic [21:0] pa, input logic r, input logic s);
    is_watched = (w.read && r || w.write && s) && pa[17:1] == w.address[17:1] &&
        (pa[21:18] == w.address[21:18] || w.address[17:13] == '1);
  endfunction

  function automatic logic is_name(input tag_t t, input name_t n);
    is_name = t.done && t.num[4:0] == n;
  endfunction
endpackage
