// The registers of the core of the PDP-11 on M_AXI_GP0 (spec/pdp11/regmap.toml;
// docs/pdp11/core.md, "The core and the PS"), and the accesses of the core to the devices.
//
// The slave answers each request. It takes one read and one write at a time, and a burst adds 4
// to the address for each beat. A write waits only for the end of the FORGET before it, which
// is one clock for each line.

/* verilator lint_off IMPORTSTAR */
import core_regmap_pkg::*;
/* verilator lint_on IMPORTSTAR */

module kb11_regs #(
    parameter logic [31:0] BUILD      = 32'h0,
    parameter int          CLK_MHZ    = 100,
    parameter int          LINES_LOG2 = 10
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

    output logic irq,
    input  logic error,  // of the memory port

    // The core (kb11_core.sv has the meaning of these).
    output logic              rst_core,
    output logic [31:0]       base,
    output logic              set_valid,
    output logic [ 6:0]       set_at,
    output logic [31:0]       set_data,
    output logic [ 6:0]       get_at,
    input  logic [31:0]       get_data,
    output logic              run,
    output logic [31:0]       limit,
    output logic              stop,
    output kb11_pkg::break_t  breaks[kb11_pkg::BREAKS],
    output kb11_pkg::watch_t  watches[kb11_pkg::WATCHES],
    input  logic              stopped,
    input  kb11_pkg::stop_e   cause,
    input  logic [31:0]       count,
    input  logic              reg_valid,
    input  logic              reg_write,
    input  logic [12:0]       reg_at,
    input  logic [15:0]       reg_data,
    input  logic [ 1:0]       reg_bytes,
    output logic              reg_done,
    output logic              reg_error,
    output logic [15:0]       reg_answer,
    output logic [ 2:0]       request,
    output logic              forget,
    output logic [21:5]       forget_at,
    input  logic [ 1:0]       record,
    input  logic [15:0]       record_ps,
    input  logic [15:0]       record_pc,

    // The front panel: the lamps that the PS gives, its switches, and the brightness of lamp
    // `lamp_a`, one clock later.
    output logic              hold,
    output logic [84:0]       held,  // bit n is lamp n
    output logic [24:0]       devices,
    output logic [22:0]       mips,
    output logic [ 2:0]       address_select,
    output logic [ 1:0]       data_select,
    output logic [15:0]       display,
    output logic [ 7:0]       lamp_a,
    input  logic [ 7:0]       lamp_q
);
  localparam int TRACE_LOG2 = $clog2(TRACE_DEPTH);

  // ------------------------------------------------- the start and the stop of the core
  logic we, w_ready, halted, cell_stop;
  logic [19:0] wa;
  logic [2:0] code;
  kb11_link link (
      .clk(clk),
      .reset(rst),
      .command(we && 32'(wa) == CMD_OFFSET),
      .op(s_wdata[CMD_OP_LSB+:CMD_OP_WIDTH]),
      .level(s_wdata[CMD_IRQ_LEVEL_LSB+:CMD_IRQ_LEVEL_WIDTH]),
      .most(s_wdata[CMD_LIMIT_LSB+:CMD_LIMIT_WIDTH]),
      .forgets(we && 32'(wa) == FORGET_OFFSET),
      .line(s_wdata[FORGET_LINE_LSB+:FORGET_LINE_WIDTH]),
      .lines(s_wdata[FORGET_LINES_LSB+:FORGET_LINES_WIDTH]),
      .ready(w_ready),
      .halted(halted),
      .code(code),
      .reset_core(rst_core),
      .run(run),
      .limit(limit),
      .request(request),
      .stop(stop),
      .forget(forget),
      .forget_at(forget_at),
      .stopped(stopped),
      .instruction(cause == kb11_pkg::STOP_INSTRUCTION),
      .interrupt(cause == kb11_pkg::STOP_INTERRUPT),
      .last(cell_stop)
  );
  logic bus_error;
  always_ff @(posedge clk) bus_error <= !rst && (bus_error || error);

  // ------------------------------------------- the accesses to the devices
  logic cell_set, posted, posted_more, posted_next;
  logic [11:0] cell_at, posted_at;
  logic [19:0] cell_data;
  logic [15:0] posted_word;
  logic [1:0] posted_bytes;
  unibus_cells cells (
      .clk(clk),
      .reset(rst || rst_core),
      .halted(halted),
      .valid(reg_valid),
      .write(reg_write),
      .at(reg_at[12:1]),
      .data(reg_data),
      .bytes(reg_bytes),
      .done(reg_done),
      .error(reg_error),
      .word(reg_answer),
      .stop(cell_stop),
      .set(cell_set),
      .set_at(cell_at),
      .set_marks(cell_data[19:16]),
      .set_word(cell_data[15:0]),
      .posted(posted),
      .posted_more(posted_more),
      .posted_at(posted_at),
      .posted_word(posted_word),
      .posted_bytes(posted_bytes),
      .posted_next(posted_next)
  );

  // ----------------------------------------------------------------- writes
  enum logic [1:0] {
    W_ADDR,
    W_DATA,
    W_RESP
  } ws;
  logic irq_en, w_state, w_cells;
  assign s_awready = ws == W_ADDR;
  assign s_wready = ws == W_DATA && w_ready;
  assign s_bvalid = ws == W_RESP;
  assign we = s_wready && s_wvalid;
  assign w_state = we && 32'(wa) >= STATE_OFFSET && 32'(wa) < STATE_OFFSET + 4 * STATE_DEPTH;
  assign w_cells = we && 32'(wa) >= CELLS_OFFSET && 32'(wa) < CELLS_OFFSET + 4 * CELLS_DEPTH;
  always_ff @(posedge clk) begin
    set_valid <= w_state && halted;
    set_at <= wa[8:2];
    set_data <= s_wdata;
    cell_set <= w_cells && halted;
    cell_at <= wa[13:2];
    cell_data <= s_wdata[19:0];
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
      default: if (s_bready) ws <= W_ADDR;
    endcase
    if (we)
      case (32'(wa))
        GUEST_BASE_OFFSET: if (halted) base <= s_wdata;
        BREAK0_OFFSET: if (halted) breaks[0] <= s_wdata[15:0];
        BREAK1_OFFSET: if (halted) breaks[1] <= s_wdata[15:0];
        BREAK2_OFFSET: if (halted) breaks[2] <= s_wdata[15:0];
        BREAK3_OFFSET: if (halted) breaks[3] <= s_wdata[15:0];
        WATCH0_OFFSET: if (halted) watches[0] <= s_wdata[22:0];
        WATCH1_OFFSET: if (halted) watches[1] <= s_wdata[22:0];
        IRQ_EN_OFFSET: irq_en <= s_wdata[0];
        PANEL_OFFSET: begin
          hold <= s_wdata[PANEL_HOLD_LSB];
          address_select <= s_wdata[PANEL_ADDRESS_SELECT_LSB+:3];
          data_select <= s_wdata[PANEL_DATA_SELECT_LSB+:2];
          display <= s_wdata[PANEL_DISPLAY_LSB+:16];
        end
        PANEL_HOLD_LO_OFFSET: held[31:0] <= s_wdata;
        PANEL_HOLD_HI_OFFSET: held[63:32] <= s_wdata;
        PANEL_HOLD_MORE_OFFSET: held[84:64] <= s_wdata[PANEL_HOLD_MORE_LAMPS_LSB+:21];
        PANEL_DEVICES_OFFSET: devices <= s_wdata[24:0];
        PANEL_MIPS_OFFSET: mips <= s_wdata[PANEL_MIPS_LAMPS_LSB+:23];
        default: ;
      endcase
    if (run) hold <= 1'b0;
    irq <= irq_en && code != STATUS_STATE_RUNS;
    if (rst) begin
      ws <= W_ADDR;
      {irq_en, irq, set_valid, cell_set} <= '0;
      base <= '0;
      for (int b = 0; b < kb11_pkg::BREAKS; b++) breaks[b] <= '0;
      for (int w = 0; w < kb11_pkg::WATCHES; w++) watches[w] <= '0;
      hold <= 1'b1;
      {held, devices, mips, address_select, data_select, display} <= '0;
    end
  end

  // ------------------------------------------------- the counters, the trace
  logic [63:0] clocks;
  logic [31:0] clocks_hi;
  logic [TRACE_LOG2-1:0] pos;
  logic last_valid;
  logic [31:0] last;
  (* ram_style = "block" *) logic [31:0] trace[1<<TRACE_LOG2];
  logic [31:0] trace_q;
  logic [19:0] ra;  // of a read
  always_ff @(posedge clk) begin
    if (!halted && !run) clocks <= clocks + 64'd1;
    last_valid <= record != '0;
    last <= {record_ps, record_pc};
    if (last_valid) begin
      trace[pos] <= last;
      pos <= pos + 1'b1;
    end
    trace_q <= trace[ra[2+:TRACE_LOG2]];
    if (rst) {clocks, pos, last_valid} <= '0;
  end

  // ------------------------------------------------------------------ reads
  enum logic [1:0] {
    R_ADDR,
    R_FETCH,  // one register before the word
    R_WAIT,
    R_DATA
  } rs;
  logic [ 3:0] left;
  logic [31:0] own;
  logic r_state, r_trace, r_lamps;
  assign r_state = 32'(ra) >= STATE_OFFSET && 32'(ra) < STATE_OFFSET + 4 * STATE_DEPTH;
  assign r_trace = 32'(ra) >= TRACE_OFFSET && 32'(ra) < TRACE_OFFSET + 4 * TRACE_DEPTH;
  assign r_lamps = 32'(ra) >= PANEL_LAMPS_OFFSET && 32'(ra) < PANEL_LAMPS_OFFSET + 4 * PANEL_LAMPS_DEPTH;
  assign lamp_a = ra[9:2];
  assign s_arready = rs == R_ADDR;
  assign s_rvalid = rs == R_DATA;
  assign s_rlast = left == 0;
  assign get_at = ra[8:2];
  always_comb
    case (32'(ra))
      ID_OFFSET: own = ID_VALUE;
      VERSION_OFFSET: own = VERSION_VALUE;
      BUILD_OFFSET: own = BUILD;
      CAPS_OFFSET: own = 32'(CLK_MHZ) << CAPS_CLK_MHZ_LSB | 32'(LINES_LOG2) << CAPS_LINES_LOG2_LSB;
      STATUS_OFFSET:
      own = count << STATUS_DONE_LSB | 32'(bus_error) << STATUS_BUS_ERROR_LSB | 32'(posted) << STATUS_POSTED_LSB | 32'(code);
      POSTED_OFFSET: own = {posted, posted_more, posted_bytes, posted_at, posted_word};
      GUEST_BASE_OFFSET: own = base;
      IRQ_EN_OFFSET: own = 32'(irq_en);
      TRACE_POS_OFFSET: own = 32'(pos);
      CLOCKS_LO_OFFSET: own = clocks[31:0];
      CLOCKS_HI_OFFSET: own = clocks_hi;
      BREAK0_OFFSET: own = 32'(breaks[0]);
      BREAK1_OFFSET: own = 32'(breaks[1]);
      BREAK2_OFFSET: own = 32'(breaks[2]);
      BREAK3_OFFSET: own = 32'(breaks[3]);
      WATCH0_OFFSET: own = 32'(watches[0]);
      WATCH1_OFFSET: own = 32'(watches[1]);
      PANEL_OFFSET:
      own = 32'(display) << PANEL_DISPLAY_LSB | 32'(data_select) << PANEL_DATA_SELECT_LSB |
          32'(address_select) << PANEL_ADDRESS_SELECT_LSB | 32'(hold);
      PANEL_HOLD_LO_OFFSET: own = held[31:0];
      PANEL_HOLD_HI_OFFSET: own = held[63:32];
      PANEL_HOLD_MORE_OFFSET: own = 32'(held[84:64]);
      PANEL_DEVICES_OFFSET: own = 32'(devices);
      PANEL_MIPS_OFFSET: own = 32'(mips);
      default: own = '0;
    endcase
  always_ff @(posedge clk) begin
    posted_next <= 1'b0;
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
        if (32'(ra) == CLOCKS_LO_OFFSET) clocks_hi <= clocks[63:32];
        if (32'(ra) == POSTED_OFFSET) posted_next <= posted;
        rs <= r_state || r_trace || r_lamps ? R_WAIT : R_DATA;
      end
      R_WAIT: begin
        s_rdata <= r_lamps ? 32'(lamp_q) : r_trace ? trace_q : get_data;
        rs <= R_DATA;
      end
      default:
      if (s_rready) begin
        left <= left - 4'd1;
        ra <= ra + 20'd4;
        rs <= s_rlast ? R_ADDR : R_FETCH;
      end
    endcase
    if (rst) begin
      rs <= R_ADDR;
      posted_next <= 1'b0;
    end
  end
endmodule
