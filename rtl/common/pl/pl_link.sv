// The start and the stop of a core in the PL (docs/pdp11/core.md, "The core and the PS"), apart from
// the registers of the PS. tb/common/pl/pl_link.sby proves its properties.
//
// The PS gives a command only while `ready`. Between RUN and the end of the run, nothing here changes
// but `stop`: the core gets its limit and the requests for an interrupt one time for each run.
//
// The commands and the states are those of the register map of the machine.
/* verilator lint_off IMPORTSTAR */
import core_regmap_pkg::*;
/* verilator lint_on IMPORTSTAR */

module pl_link #(
    parameter int REQUEST = 3  // the bits of `request`
) (
    input  logic                     clk,
    input  logic                     reset,
    // A command of the PS: a write of CMD.
    input  logic                     command,
    input  logic [CMD_OP_WIDTH-1:0]  op,
    input  logic [REQUEST-1:0]       requests,
    input  logic [CMD_LIMIT_WIDTH-1:0] most,
    input  logic                     busy,        // the caches still lose lines of a FORGET
    output logic                     ready,
    output logic                     halted,      // the PS can change the state, the cells and the memory
    output logic [STATUS_STATE_WIDTH-1:0] code,
    // The core. It takes `run` while it has `stopped`.
    output logic                     reset_core,
    output logic                     run,
    output logic [31:0]              limit,
    output logic [REQUEST-1:0]       request,
    output logic                     stop,
    input  logic                     stopped,
    input  logic                     instruction, // the reason of the stop: the PS does the instruction
    input  logic                     interrupt,   // or an interrupt, else it is between two instructions
    input  logic                     last         // an access asks for the stop after this instruction
`ifdef FORMAL
    ,
    // For the invariants of tb/common/pl/pl_link_formal.sv.
    output logic [1:0]               f_state
`endif
);
  enum logic [1:0] {
    HALTED,
    STARTS,  // after RUN: the core can have work
    RUNS
  } state;
  logic do_run;
  assign halted = state == HALTED;
  assign run = state == STARTS;
  // A start waits for the end of the FORGET before it, and for the clock of a RESET.
  assign ready = !busy && !reset_core;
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
      request <= requests;
    end else if (state == STARTS && stopped) state <= RUNS;
    else if (state == RUNS && stopped) state <= HALTED;
    if (command && op == CMD_OP_STOP || last) stop <= 1'b1;
    // A STOP that came too late is not for the next run.
    if (halted) stop <= 1'b0;
    if (reset || reset_core) state <= HALTED;
    if (reset) begin
      stop <= 1'b0;
      {limit, request} <= '0;
    end
  end
  // A rule of the core that the proof takes as given: only a run has accesses.
  always_ff @(posedge clk) if (!reset && last) assert (state == RUNS && !stopped);
`ifdef FORMAL
  assign f_state = state;
`endif
endmodule
