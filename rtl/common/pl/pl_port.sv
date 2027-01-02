// The port of the registers of a core on M_AXI_GP0, apart from the registers themselves.
//
// It answers each request. It takes one read and one write at a time, and a burst adds 4 to the
// address for each beat. All accesses have 32 bits.
module pl_port (
    input logic clk,
    input logic rst,

    input  logic [19:0] s_awaddr,
    input  logic [11:0] s_awid,
    input  logic        s_awvalid,
    output logic        s_awready,
    input  logic [31:0] s_wdata,
    input  logic        s_wlast,
    input  logic        s_wvalid,
    output logic        s_wready,
    output logic [11:0] s_bid,
    output logic        s_bvalid,
    input  logic        s_bready,
    input  logic [19:0] s_araddr,
    input  logic [11:0] s_arid,
    input  logic [ 3:0] s_arlen,
    input  logic        s_arvalid,
    output logic        s_arready,
    output logic [31:0] s_rdata,
    output logic [11:0] s_rid,
    output logic        s_rlast,
    output logic        s_rvalid,
    input  logic        s_rready,

    // A write of `s_wdata` to the address `wa`, for one clock. It waits for `ready`.
    input  logic        ready,
    output logic        we,
    output logic [19:0] wa,
    // A read of the address `ra`. At `fetch`, for one clock, `own` is the word of a register. If the
    // word is in a memory, `slow` is 1, and `word` has it one clock later, or after the clocks with `busy`.
    output logic [19:0] ra,
    output logic        fetch,
    input  logic [31:0] own,
    input  logic        slow,
    input  logic        busy,
    input  logic [31:0] word
`ifdef FORMAL
    ,
    output logic [3:0]  f_left
`endif
);
  enum logic [1:0] {
    W_ADDR,
    W_DATA,
    W_RESP
  } ws;
  assign s_awready = ws == W_ADDR;
  assign s_wready = ws == W_DATA && ready;
  assign s_bvalid = ws == W_RESP;
  assign we = s_wready && s_wvalid;
  always_ff @(posedge clk) begin
    unique case (ws)
      W_ADDR:
      if (s_awvalid) begin
        wa <= {s_awaddr[19:2], 2'b00};
        s_bid <= s_awid;
        ws <= W_DATA;
      end
      W_DATA:
      if (we) begin
        wa <= wa + 20'd4;
        if (s_wlast) ws <= W_RESP;
      end
      default: if (s_bvalid && s_bready) ws <= W_ADDR;
    endcase
    if (rst) ws <= W_ADDR;
  end

  enum logic [1:0] {
    R_ADDR,
    R_FETCH,
    R_WAIT,
    R_DATA
  } rs;
  logic [3:0] left;
  assign s_arready = rs == R_ADDR;
  assign s_rvalid = rs == R_DATA;
  assign s_rlast = left == 0;
  assign fetch = rs == R_FETCH;
  always_ff @(posedge clk) begin
    unique case (rs)
      R_ADDR:
      if (s_arvalid) begin
        ra <= {s_araddr[19:2], 2'b00};
        left <= s_arlen;
        s_rid <= s_arid;
        rs <= R_FETCH;
      end
      R_FETCH: begin
        s_rdata <= own;
        rs <= slow ? R_WAIT : R_DATA;
      end
      R_WAIT:
      if (!busy) begin
        s_rdata <= word;
        rs <= R_DATA;
      end
      default:
      if (s_rready) begin
        left <= left - 4'd1;
        ra <= ra + 20'd4;
        rs <= s_rlast ? R_ADDR : R_FETCH;
      end
    endcase
    if (rst) rs <= R_ADDR;
  end
`ifdef FORMAL
  assign f_left = left;
`endif
endmodule
