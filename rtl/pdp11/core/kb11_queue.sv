// The parts that wait for one unit. In each clock, the queue selects the oldest part that has
// all its sources.
//
// A part leaves its place only when the unit says that its operands were good. If one was not
// (the guess of a hit was wrong), the part waits for a new wake of this operand.
module kb11_queue
  import kb11_pkg::*;
#(
    parameter int N = 6,  // places
    parameter int S = 1,  // sources of a part
    parameter int W = 1   // the other bits of a part
) (
    input  logic                  clk,
    input  logic                  clear,
    input  wake_t                 wake[BANKS],
    output logic                  full,
    // A new part. `put_at` is its place, for data that the user keeps for each place.
    input  logic                  put,
    input  tag_t                  put_tag[S],
    input  logic  [S-1:0]         put_ready,
    input  logic  [W-1:0]         put_data,
    output logic  [N-1:0]         put_at,
    // These parts cannot start.
    input  logic  [N-1:0]         hold,
    // The selected part.
    output logic                  start,
    output logic  [N-1:0]         start_at,
    output tag_t                  start_tag[S],
    output logic  [W-1:0]         start_data,
    // The unit tells which operands were good.
    input  logic                  done,
    input  logic  [N-1:0]         done_at,
    input  logic  [S-1:0]         done_good,
    // The part goes back into the queue, also if its operands were good.
    input  logic                  done_again
);
  logic [N-1:0] valid, issued, older[N], request, free;
  logic [S-1:0] ready[N], now[N];
  tag_t tag[N][S];
  logic [W-1:0] data[N];

  function automatic logic woken(input tag_t t, input wake_t w[BANKS]);
    woken = 1'b0;
    for (int b = 0; b < BANKS; b++)
      if (t.bank == 3'(b) && w[b].valid && w[b].num == t.num) woken = 1'b1;
  endfunction

  assign full = &valid;
  assign free = ~valid;
  assign start = start_at != '0;
  always_comb begin
    for (int k = 0; k < N; k++) begin
      for (int s = 0; s < S; s++) now[k][s] = ready[k][s] || woken(tag[k][s], wake);
      request[k] = valid[k] && !issued[k] && !hold[k] && now[k] == '1;
    end
    for (int k = 0; k < N; k++) start_at[k] = request[k] && (request & older[k]) == '0;
    put_at = '0;
    for (int k = N - 1; k >= 0; k--) if (free[k]) put_at = N'(1) << k;
    start_data = '0;
    for (int s = 0; s < S; s++) start_tag[s] = '0;
    for (int k = 0; k < N; k++) begin
      if (start_at[k]) start_data |= data[k];
      for (int s = 0; s < S; s++) if (start_at[k]) start_tag[s] |= tag[k][s];
    end
  end

  logic leaves;
  assign leaves = done && done_good == '1 && !done_again;
  always_ff @(posedge clk) begin
    for (int k = 0; k < N; k++) begin
      ready[k] <= now[k];
      if (start_at[k]) begin
        issued[k] <= 1'b1;
        ready[k]  <= '0;
      end
      older[k] <= older[k] & ~(leaves ? done_at : '0);
      if (done && done_at[k]) begin
        issued[k] <= 1'b0;
        ready[k]  <= now[k] | done_good;
        if (leaves) valid[k] <= 1'b0;
      end
      if (put && put_at[k]) begin
        valid[k]  <= 1'b1;
        issued[k] <= 1'b0;
        ready[k]  <= put_ready;
        tag[k]    <= put_tag;
        data[k]   <= put_data;
        older[k]  <= valid & ~(leaves ? done_at : '0);
      end
    end
    if (clear) valid <= '0;
  end
endmodule
