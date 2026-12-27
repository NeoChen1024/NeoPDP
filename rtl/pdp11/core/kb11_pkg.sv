// The types of the PDP-11 core (docs/pdp11/core.md).
package kb11_pkg;
  // Each unit writes its own bank of results: the two ALUs, the loads, and the address
  // registers that the load unit and the store unit change.
  localparam int BANKS = 5;
  localparam int B_ALU = 0, B_LOAD = 2, B_LOAD_BASE = 3, B_STORE_BASE = 4;
  localparam int WINDOW = 32;
  localparam int STORES = 8;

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

  typedef struct packed {logic n, z, v, c;} flags_t;

  typedef enum logic [4:0] {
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
    OP_JUMP     // to A + `imm`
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
    logic signed [2:0]  step;
    logic               is_byte;
    logic               on_stack;  // a write here needs the check of the stack limit
  } address_t;

  typedef enum logic [1:0] {
    FLOW_NONE,
    FLOW_DIRECT,     // always to `target`
    FLOW_CONDITION,  // to `target`, or not
    FLOW_JUMP        // the ALU finds the address
  } flow_e;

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
  } place_t;

  // A page, ready for use: the base in units of 64 bytes, and what the page permits. The PS
  // calculates it from the PAR and the PDR.
  typedef struct packed {
    logic        readable;
    logic        writable;
    logic        down;
    logic [6:0]  length;
    logic [15:0] base;
  } page_t;

  function automatic logic page_error(input page_t p, input logic [6:0] block,
                                      input logic read, input logic write);
    page_error = read && !p.readable || write && !p.writable ||
        (p.down ? block < p.length : block > p.length);
  endfunction

  typedef enum logic [2:0] {
    STOP_NONE,
    STOP_INSTRUCTION,  // the PS does the instruction at the PC
    STOP_LIMIT
  } stop_e;

  function automatic logic is_name(input tag_t t, input name_t n);
    is_name = t.done && t.num[4:0] == n;
  endfunction
endpackage
