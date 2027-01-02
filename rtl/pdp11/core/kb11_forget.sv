// The lines of the memory that go out of the caches of the PDP-11 core, one in each clock (the register
// FORGET). tb/pdp11/core/kb11_forget.sby proves that each one goes out one time.
module kb11_forget (
    input  logic        clk,
    input  logic        reset,
    input  logic        start,      // the lines from `line` on, not while `forget`
    input  logic [21:5] line,
    input  logic [12:0] lines,
    output logic        forget,
    output logic [21:5] forget_at
`ifdef FORMAL
    ,
    output logic [12:0] f_left
`endif
);
  logic [12:0] left;
  assign forget = left != '0;
  always_ff @(posedge clk) begin
    if (start) begin
      forget_at <= line;
      left <= lines;
    end else if (forget) begin
      forget_at <= forget_at + 17'd1;
      left <= left - 13'd1;
    end
    if (reset) left <= '0;
  end
`ifdef FORMAL
  assign f_left = left;
`endif
endmodule
