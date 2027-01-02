// The I/O instructions of the KS10 on the registers of its two Unibus adapters
// (docs/pdp10/core.md, "The registers of the devices"): the number of the word of CELLS, and the
// bytes. rtl/common/unibus/unibus_cells.sv does the rest.
//
// An address without a cell gives `io_bad` at once: the core stops before the instruction.
module pdp10_cells (
    input  logic                  clk,
    input  logic                  rst,
    // The instruction (pdp10_core.sv). The request stays until `io_done`.
    input  logic                  io_req,
    input  logic                  io_write,
    input  logic                  io_byte,
    input  logic [21:0]           io_a,
    input  pdp10_pkg::word_t      io_d,
    output logic                  io_done,
    output logic                  io_bad,
    output pdp10_pkg::word_t      io_word,
    // unibus_cells.sv
    output logic                  valid,
    output logic [12:0]           at,
    output logic [17:0]           data,
    output logic [ 1:0]           bytes,
    input  logic                  done,
    input  logic                  error,
    input  logic [15:0]           word
);
  // The adapters 1 and 3, and the top 8 KiB of their Unibus.
  logic bus, own, known, none;
  assign bus = io_a[21:20] == 2'd0 && io_a[18] && io_a[17:13] == '1;
  // 763000 to 763777: the registers of the adapter have an address for each word.
  assign own = io_a[12:9] == 4'o3;
  assign known = bus && !(own && (io_byte || io_a[8:7] != 2'd0));
  assign at = {io_a[19], io_a[12:9], own ? {1'b0, io_a[6:0]} : io_a[8:1]};
  // An odd address is the high byte.
  logic high;
  assign high = io_byte && io_a[0];
  assign bytes = {!io_byte || high, !high};
  assign data = high ? {2'd0, io_d[7:0], 8'd0} : io_d[17:0];
  assign valid = io_req && known;
  always_ff @(posedge clk) none <= !rst && io_req && !known && !none;
  assign io_done = done || none;
  assign io_bad = none || error;
  always_comb begin
    io_word = 36'(word);
    if (io_byte) io_word = high ? 36'(word[15:8]) : 36'(word[7:0]);
    // The AC of a write stays as it is.
    if (io_write) io_word = io_d;
  end
endmodule
