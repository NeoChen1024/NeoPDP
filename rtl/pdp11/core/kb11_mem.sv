// The memory of the core of the PDP-11 in the DDR memory of the PS (docs/pdp11/core.md, "The
// core and the PS"): the lines of the caches as bursts of 4 words of 64 bits, and a queue of the stores.
module kb11_mem (
    input logic clk,
    input logic rst,
    input logic rst_core,  // the core starts again: a line on its way is for nobody
    input logic [31:0] base,

    // The core (kb11_core.sv).
    input  logic        read,
    input  logic [21:5] read_at,
    output logic        read_ready,
    output logic        data_valid,
    output logic [63:0] data,
    input  logic        write,
    input  logic [21:1] write_at,
    input  logic [15:0] write_data,
    input  logic [ 1:0] write_bytes,
    output logic        write_ready,
    output logic        write_idle,

    output logic        arvalid,
    input  logic        arready,
    output logic [31:0] araddr,
    input  logic        rvalid,
    input  logic [63:0] rdata,
    input  logic [ 1:0] rresp,
    input  logic        rlast,
    output logic        awvalid,
    input  logic        awready,
    output logic [31:0] awaddr,
    output logic        wvalid,
    input  logic        wready,
    output logic [63:0] wdata,
    output logic [ 7:0] wstrb,
    input  logic        bvalid,
    input  logic [ 1:0] bresp,
    output logic        error       // for one clock: the port gave an error
);
  // ------------------------------------------------------------------ the lines
  enum logic [1:0] {
    NONE,
    ASK,
    DATA
  } line;
  logic lost;  // `rst_core` came: the words go away
  assign read_ready = line == NONE && !data_valid;
  assign arvalid = line == ASK;
  always_ff @(posedge clk) begin
    data_valid <= line == DATA && rvalid && !lost && !rst_core;
    data <= rdata;
    unique case (line)
      NONE:
      if (read && read_ready && !rst_core) begin
        line <= ASK;
        araddr <= {base[31:22], read_at, 5'd0};
        lost <= 1'b0;
      end
      ASK: if (arready) line <= DATA;
      default: if (rvalid && rlast) line <= NONE;
    endcase
    if (rst_core && line != NONE) lost <= 1'b1;
    if (rst) begin
      line <= NONE;
      data_valid <= 1'b0;
    end
  end

  // ----------------------------------------------------------------- the stores
  // The port takes the address and the word of a store at different times. The stores have one
  // ID, so they change the memory in their order.
  typedef struct packed {
    logic [21:1] at;
    logic [15:0] word;
    logic [1:0]  bytes;
  } store_t;
  (* ram_style = "distributed" *) logic [$bits(store_t)-1:0] queue[16];
  store_t out;
  logic [3:0] first, next;
  logic [4:0] count;
  logic have, sent_address, sent_word, leaves, loads;
  logic [5:0] open;  // the stores without an answer
  assign write_ready = !count[4];
  assign write_idle = count == '0 && !have && open == '0;
  assign awvalid = have && !sent_address;
  assign wvalid = have && !sent_word;
  assign awaddr = {base[31:22], out.at[21:3], 3'd0};
  assign wdata = {4{out.word}};
  assign wstrb = 8'(out.bytes) << {out.at[2:1], 1'b0};
  assign leaves = have && (sent_address || awready) && (sent_word || wready);
  assign loads = (!have || leaves) && count != '0 && !open[5];
  always_ff @(posedge clk) begin
    if (write && write_ready) begin
      queue[next] <= {write_at, write_data, write_bytes};
      next <= next + 4'd1;
    end
    if (loads) begin
      out <= queue[first];
      first <= first + 4'd1;
    end
    have <= loads || have && !leaves;
    sent_address <= !leaves && (sent_address || awvalid && awready);
    sent_word <= !leaves && (sent_word || wvalid && wready);
    count <= count + 5'(write && write_ready) - 5'(loads);
    open <= open + 6'(leaves) - 6'(bvalid);
    error <= bvalid && bresp != '0 || rvalid && rresp != '0;
    if (rst) begin
      {first, next, count, open} <= '0;
      {have, sent_address, sent_word, error} <= '0;
    end
  end
endmodule
