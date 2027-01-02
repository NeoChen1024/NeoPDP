// The last words that a core gave, in a ring, and the number of the clocks in which it ran.
module pl_trace #(
    parameter int LOG2 = 9  // the base-2 logarithm of the words
) (
    input  logic            clk,
    input  logic            rst,
    input  logic            valid,
    input  logic [31:0]     word,
    output logic [LOG2-1:0] next,    // the place of the next word
    input  logic [LOG2-1:0] at,      // the PS reads this place
    output logic [31:0]     q,       // one clock later
    input  logic            running,
    input  logic            keep,    // for the read of the two halves of `clocks`
    output logic [31:0]     clocks,
    output logic [31:0]     clocks_hi
);
  logic [63:0] count;
  logic last_valid;
  logic [31:0] last;
  (* ram_style = "block" *) logic [31:0] ring[1<<LOG2];
  assign clocks = count[31:0];
  always_ff @(posedge clk) begin
    if (running) count <= count + 64'd1;
    if (keep) clocks_hi <= count[63:32];
    last_valid <= valid;
    last <= word;
    if (last_valid) begin
      ring[next] <= last;
      next <= next + 1'b1;
    end
    q <= ring[at];
    if (rst) {count, next, last_valid} <= '0;
  end
endmodule
