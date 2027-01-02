// Properties of the lines that go out of the caches of the PDP-11 core (rtl/pdp11/core/kb11_forget.sv),
// together with the start of the core, as rtl/pdp11/core/kb11_regs.sv connects them. For
// kb11_forget.sby. The PS is a free input, and the core stops when it wants.
import core_regmap_pkg::*;
module kb11_forget_formal (
    input logic clk,
    input logic reset
);
  (* anyseq *) logic command, forgets, last, stopped;
  (* anyseq *) logic [3:0] op;
  (* anyseq *) logic [2:0] level;
  (* anyseq *) logic [23:0] most;
  (* anyseq *) logic [21:5] line;
  (* anyseq *) logic [12:0] lines;
  logic ready, halted, reset_core, run, stop, forget;
  logic [2:0] code, request;
  logic [31:0] limit;
  logic [21:5] forget_at;
  logic [1:0] f_state;
  logic [12:0] f_left;
  pl_link #(.REQUEST(3)) link (.*, .requests(level), .busy(forget), .instruction(1'b0), .interrupt(1'b0));
  kb11_forget dut (.*, .start(forgets && halted));

  logic init = 1'b1;
  always_ff @(posedge clk) init <= 1'b0;
  always_comb if (init) assume (reset);
  always_comb
    if (!reset) begin
      // The registers give one write at a time, and only while `ready`.
      assume (!(command && forgets));
      if (command || forgets) assume (ready);
      if (last) assume (!halted && !run && !stopped);
    end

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
      // The memory does not change under the core.
      if (!halted) assert (!forget && !must);
      assert (f_state != 2'd3);
    end
  always_ff @(posedge clk)
    if (!reset) begin
      cover (run && $past(forget && forget_at == l, 2));
      cover ($past(forget, 3) && $past(forgets, 1) && !forget && $past(!halted));
    end
endmodule
