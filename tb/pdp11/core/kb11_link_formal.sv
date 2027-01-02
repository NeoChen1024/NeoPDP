// Properties of the start and the stop of the core (rtl/pdp11/core/kb11_link.sv), for
// kb11_link.sby. The PS is a free input. The core is a model with the rules of its port: it takes a
// run while it is stopped, and stops when it wants.
import core_regmap_pkg::*;
module kb11_link_formal (
    input logic clk,
    input logic reset
);
  (* anyseq *) logic command, forgets, last, ends, settles;
  (* anyseq *) logic [3:0] op;
  (* anyseq *) logic [2:0] level;
  (* anyseq *) logic [23:0] most;
  (* anyseq *) logic [21:5] line;
  (* anyseq *) logic [12:0] lines;
  (* anyseq *) logic [1:0] why;
  logic ready, halted, reset_core, run, stop, forget, stopped;
  logic [2:0] code, request;
  logic [31:0] limit;
  logic [21:5] forget_at;
  logic instruction, interrupt;
  logic [1:0] f_state;
  logic [12:0] f_left;
  kb11_link dut (.*);

  logic init = 1'b1;
  always_ff @(posedge clk) init <= 1'b0;
  always_comb if (init) assume (reset);

  // ------------------------------------------------- the core
  // After its reset it needs some time. `stopped` goes off in the clock after the start: kb11_core.sv
  // has an assertion for the simulation of the real core.
  enum logic [1:0] {SETTLES, WAITS, WORKS} core;
  assign stopped = core == WAITS;
  always_ff @(posedge clk) begin
    case (core)
      SETTLES: if (settles) core <= WAITS;
      WAITS: if (run) core <= WORKS;
      default: if (ends) begin
        core <= WAITS;
        {instruction, interrupt} <= why;
      end
    endcase
    if (reset || reset_core) core <= SETTLES;
  end

  // ------------------------------------------------- the rules of the others
  always_comb
    if (!reset) begin
      // The registers give one write at a time, and only while `ready`.
      assume (!(command && forgets));
      if (command || forgets) assume (ready);
      // Only a run has an access with a stop (an assertion in kb11_link.sv, for the real core).
      if (last) assume (core == WORKS && !halted);
    end

  // ------------------------------------------------- the start and the end of a run
  logic starts;
  assign starts = command && op == CMD_OP_RUN && halted;
  logic waits_for_stop;  // a stop was asked for in this run
  always_ff @(posedge clk)
    if (reset || halted) waits_for_stop <= 1'b0;
    else if (last || command && op == CMD_OP_STOP) waits_for_stop <= 1'b1;
  logic is_in_run;  // between a RUN and the end of the core
  always_ff @(posedge clk)
    if (reset || reset_core) is_in_run <= 1'b0;
    else if (starts) is_in_run <= 1'b1;
    else if (core == WORKS && ends) is_in_run <= 1'b0;
  always_ff @(posedge clk)
    if (!init && !reset && !$past(reset)) begin
      assert (f_state != 2'd3 && core != 2'd3);
      // The core works only between the two, so a stop is never seen before the run.
      if (run) assert (is_in_run && core != WORKS);
      else if (halted) assert (!is_in_run && core != WORKS);
      else assert (core == (is_in_run ? WORKS : WAITS));
      if (!halted) assert (!forget && ready == !reset_core);
    end
  always_ff @(posedge clk)
    if (!init && !reset && !$past(reset)) begin
      // A RESET ends each run, also if the core does not end it. No command comes in its clock.
      if ($past(command && op == CMD_OP_RESET)) assert (reset_core && !ready);
      if ($past(reset_core)) assert (halted && !reset_core && core == SETTLES);
      // The PS sees the end one clock after the core.
      if ($past(!halted && !is_in_run)) assert (halted);
      if (halted) assert (code != STATUS_STATE_RUNS && !run);
      else assert (code == STATUS_STATE_RUNS);
      // The reason is that of the core.
      if (halted && $past(!halted)) assert (code == (instruction ? STATUS_STATE_INSTRUCTION :
          interrupt ? STATUS_STATE_INTERRUPT : STATUS_STATE_END));
      // Nothing of a run changes in it, and the memory does not change under the core.
      if ($past(!halted)) assert ($stable(limit) && $stable(request));
      if ($past(starts)) assert (limit == 32'($past(most)) && request == $past(level) && run);
      // A stop is there until the end, and does not come from nowhere.
      if (!halted) assert (stop == waits_for_stop);
      if ($past(halted)) assert (!stop);
    end
  // ------------------------------------------------- the lines of a FORGET
  (* anyconst *) logic [21:5] l;
  logic must;  // the line must go out of the caches
  always_ff @(posedge clk)
    if (reset) must <= 1'b0;
    else if (forgets && halted && 17'(l - line) < 17'(lines)) must <= 1'b1;
    else if (forget && forget_at == l) must <= 1'b0;
  always_comb
    if (!init && !reset) begin
      // No line goes out two times, or without a request. So FORGET needs one clock for each line.
      assert (must == (forget && 17'(l - forget_at) < 17'(f_left)));
      if (run) assert (!must);
    end

  always_ff @(posedge clk)
    if (!reset && !reset_core) begin
      cover (halted && $past(!halted) && $past(stop, 3) && code == STATUS_STATE_END);
      cover (halted && $past(!halted) && code == STATUS_STATE_INTERRUPT);
      cover (run && $past(forget, 2));
      // A STOP in the last clock of a run, and a RUN after it.
      cover (run && !stop && $past(starts && stop));
      cover (halted && $past(reset_core && core == WORKS && !ends));
    end
endmodule
