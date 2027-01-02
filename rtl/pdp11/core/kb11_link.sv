// The start and the stop of the core (docs/pdp11/core.md, "The core and the PS"), apart from the
// registers of the PS. tb/pdp11/core/kb11_link.sby proves its properties.
//
// The PS gives a command only while `ready`. Between RUN and the end of the run, nothing here changes
// but `stop`: the core gets its limit and the level of the interrupts one time for each run.
/* verilator lint_off IMPORTSTAR */
import core_regmap_pkg::*;
/* verilator lint_on IMPORTSTAR */

module kb11_link (
    input  logic                     clk,
    input  logic                     reset,
    // The commands of the PS: a write of CMD, and one of FORGET.
    input  logic                     command,
    input  logic [CMD_OP_WIDTH-1:0]  op,
    input  logic [2:0]               level,
    input  logic [23:0]              most,
    input  logic                     forgets,     // the lines from `line` on
    input  logic [21:5]              line,
    input  logic [12:0]              lines,
    output logic                     ready,
    output logic                     halted,      // the PS can change the state, the cells and the memory
    output logic [STATUS_STATE_WIDTH-1:0] code,
    // The core.
    output logic                     reset_core,
    output logic                     run,
    output logic [31:0]              limit,
    output logic [2:0]               request,
    output logic                     stop,
    output logic                     forget,
    output logic [21:5]              forget_at,
    input  logic                     stopped,
    input  logic                     instruction, // the reason of the stop: the PS does the instruction
    input  logic                     interrupt,   // or an interrupt, else it is after an instruction
    input  logic                     last         // an access asks for the stop after this instruction
`ifdef FORMAL
    ,
    // For the invariants of tb/pdp11/core/kb11_link_formal.sv.
    output logic [1:0]               f_state,
    output logic [12:0]              f_left
`endif
);
  enum logic [1:0] {
    HALTED,
    STARTS,  // after RUN: the core can have work
    RUNS
  } state;
  logic do_run;
  logic [12:0] left;
  assign halted = state == HALTED;
  assign run = state == STARTS;
  assign forget = left != '0;
  // A start waits for the end of the FORGET before it, and for the clock of a RESET.
  assign ready = !forget && !reset_core;
  assign do_run = command && op == CMD_OP_RUN && halted;
  always_comb begin
    if (!halted) code = STATUS_STATE_RUNS;
    else if (instruction) code = STATUS_STATE_INSTRUCTION;
    else if (interrupt) code = STATUS_STATE_INTERRUPT;
    else code = STATUS_STATE_END;
  end
  always_ff @(posedge clk) begin
    reset_core <= reset || command && op == CMD_OP_RESET;
    if (do_run) begin
      state <= STARTS;
      limit <= 32'(most);
      request <= level;
    end else if (state == STARTS && stopped) state <= RUNS;
    else if (state == RUNS && stopped) state <= HALTED;
    if (command && op == CMD_OP_STOP || last) stop <= 1'b1;
    // A STOP that came too late is not for the next run.
    if (halted) stop <= 1'b0;
    if (forgets && halted) begin
      forget_at <= line;
      left <= lines;
    end else if (forget) begin
      forget_at <= forget_at + 17'd1;
      left <= left - 13'd1;
    end
    if (reset || reset_core) state <= HALTED;
    if (reset) begin
      stop <= 1'b0;
      {limit, request, left} <= '0;
    end
  end
  // A rule of the core that the proof takes as given: only a run has accesses.
  always_ff @(posedge clk) if (!reset && last) assert (state == RUNS && !stopped);
`ifdef FORMAL
  assign f_state = state;
  assign f_left = left;
`endif
endmodule
