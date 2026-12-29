// The core of the PDP-11 with its memory, its registers and the lamps of its front panel, without the cells of the FPGA
// (docs/pdp11/core.md). tb/common/pl/tb_pl.cpp and rtl/pdp11/core/kb11_top.sv use it.
module kb11_pl
  import kb11_pkg::*;
#(
    parameter logic [31:0] BUILD    = 32'h0,
    parameter int          CLK_MHZ  = 100,
    parameter int          SET_BITS = 10
) (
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
    output logic        irq,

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

    // The brightness of the lamps, for the picture (panel_lamps.sv).
    input  logic       pix_clk,
    input  logic       pix_blank,
    input  logic [7:0] pix_a,
    output logic [7:0] pix_q
);
  logic rst_core, error;
  logic [31:0] base;
  logic set_valid, run, stopped, after_spl, changed;
  logic [6:0] set_at, get_at;
  logic [31:0] set_data, get_data, limit, count;
  stop_e cause;
  logic reg_valid, reg_write, reg_vector, reg_ask, reg_done, reg_error;
  logic [12:0] reg_at;
  logic [15:0] reg_data, reg_answer;
  logic [1:0] reg_bytes;
  logic [2:0] request;
  logic forget;
  logic [21:5] forget_at;
  logic read, read_ready, data_valid, write, write_ready, write_idle;
  logic [21:5] read_at;
  logic [63:0] data;
  logic [21:1] write_at;
  logic [15:0] write_data;
  logic [1:0] write_bytes, record;
  logic [15:0] record_ps, record_pc;
  view_t view;
  logic hold;
  logic [63:0] held;
  logic [2:0] address_select;
  logic [1:0] data_select;
  logic [15:0] display;
  logic [7:0] lamp_a, lamp_q;
  // Two ways for each set.
  kb11_regs #(.BUILD(BUILD), .CLK_MHZ(CLK_MHZ), .LINES_LOG2(SET_BITS + 1)) regs (.*);
  kb11_mem mem (.*);
  kb11_core #(.SET_BITS(SET_BITS)) core (
      .reset(rst_core),
      .record_interrupt(),
      .record_registers(),
      .record_fps(),
      .record_ac(),
      .*
  );

  /* verilator lint_off ASCRANGE */  // lamp 0 is the first one
  logic [0:panel_pkg::LAMPS-1] lamps, held_lamps;
  /* verilator lint_on ASCRANGE */
  always_comb for (int n = 0; n < panel_pkg::LAMPS; n++) held_lamps[n] = held[n];
  kb11_panel signals (.held(held_lamps), .*);
  panel_lamps brightness (.a(lamp_a), .q(lamp_q), .*);
endmodule
