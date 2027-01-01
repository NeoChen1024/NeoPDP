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
    input  logic              after_spl,
    input  logic              changed,
    input  logic              reg_valid,
    input  logic              reg_write,
    input  logic              reg_vector,
    input  logic [12:0]       reg_at,
    input  logic [15:0]       reg_data,
    input  logic [ 1:0]       reg_bytes,
    input  logic              reg_ask,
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

  // ------------------------------------------------- the state of the core
  enum logic [1:0] {
    HALTED,
    STARTS,  // after RUN: the core can have work
    RUNS
  } state;
  logic do_run, halted, asks, waits, forgets, reply_done;
  assign halted = state == HALTED;
  assign run = state == STARTS;
  assign waits = state == RUNS && asks && !reply_done;
  always_ff @(posedge clk) begin
    if (do_run) state <= STARTS;
    else if (state == STARTS && stopped) state <= RUNS;
    else if (state == RUNS && stopped) state <= HALTED;
    if (rst || rst_core) state <= HALTED;
  end
  logic [2:0] code;
  always_comb begin
    code = STATUS_STATE_RUNS;
    if (waits) code = STATUS_STATE_ACCESS;
    else if (halted)
      case (cause)
        kb11_pkg::STOP_INSTRUCTION: code = STATUS_STATE_INSTRUCTION;
        kb11_pkg::STOP_INTERRUPT: code = STATUS_STATE_INTERRUPT;
        default: code = STATUS_STATE_LIMIT;
      endcase
  end
  logic bus_error;
  always_ff @(posedge clk) bus_error <= !rst && (bus_error || error);

  // ------------------------------------------- the accesses to the devices
  logic cell_set, cell_done, cell_asks, posted, posted_more, posted_next;
  logic [11:0] cell_at, posted_at;
  logic [17:0] cell_data;
  logic [15:0] cell_word, posted_word, reply_word;
  logic [1:0] posted_bytes;
  logic reply_error;
  unibus_cells cells (
      .clk(clk),
      .reset(rst || rst_core),
      .valid(reg_valid && !reg_vector),
      .write(reg_write),
      .at(reg_at[12:1]),
      .data(reg_data),
      .bytes(reg_bytes),
      .ask(reg_ask),
      .done(cell_done),
      .word(cell_word),
      .asks(cell_asks),
      .set(cell_set),
      .set_at(cell_at),
      .set_marks(cell_data[17:16]),
      .set_word(cell_data[15:0]),
      .posted(posted),
      .posted_more(posted_more),
      .posted_at(posted_at),
      .posted_word(posted_word),
      .posted_bytes(posted_bytes),
      .posted_next(posted_next)
  );
  assign asks = cell_asks || reg_valid && reg_vector;
  assign reg_done = cell_done || reply_done;
  assign reg_error = reply_done && reply_error;
  assign reg_answer = reply_done ? reply_word : cell_word;

  // ----------------------------------------------------------------- writes
  enum logic [1:0] {
    W_ADDR,
    W_DATA,
    W_RESP
  } ws;
  logic [19:0] wa;
  logic we, irq_en;
  logic w_state, w_cells;
  logic [12:0] lines;
  assign s_awready = ws == W_ADDR;
  assign s_wready = ws == W_DATA && !forgets;
  assign s_bvalid = ws == W_RESP;
  assign we = s_wready && s_wvalid;
  assign w_state = we && 32'(wa) >= STATE_OFFSET && 32'(wa) < STATE_OFFSET + 4 * STATE_DEPTH;
  assign w_cells = we && 32'(wa) >= CELLS_OFFSET && 32'(wa) < CELLS_OFFSET + 4 * CELLS_DEPTH;
  assign do_run = we && 32'(wa) == CTRL_OFFSET && s_wdata[CTRL_RUN_LSB] && halted;
  assign forgets = lines != '0;
  assign forget = forgets;
  always_ff @(posedge clk) begin
    reply_done <= 1'b0;
    rst_core <= rst;
    set_valid <= w_state && (state != RUNS || waits);
    set_at <= wa[8:2];
    set_data <= s_wdata;
    cell_set <= w_cells;
    cell_at <= wa[13:2];
    cell_data <= s_wdata[17:0];
    if (forgets) begin
      forget_at <= forget_at + 17'd1;
      lines <= lines - 13'd1;
    end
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
        CTRL_OFFSET: begin
          if (s_wdata[CTRL_RESET_LSB]) rst_core <= 1'b1;
          if (s_wdata[CTRL_STOP_LSB] && !halted) stop <= 1'b1;
          if (do_run) {limit, request} <= {8'd0, s_wdata[CTRL_LIMIT_LSB+:24], s_wdata[CTRL_LEVEL_LSB+:3]};
        end
        LIMIT_OFFSET: if (halted || waits) limit <= 32'(s_wdata[23:0]);
        REPLY_OFFSET:
        if (waits) begin
          reply_done <= 1'b1;
          reply_error <= s_wdata[REPLY_ERROR_LSB];
          reply_word <= s_wdata[REPLY_WORD_LSB+:16];
          request <= s_wdata[REPLY_LEVEL_LSB+:3];
        end
        FORGET_OFFSET:
        if (halted || waits) begin
          forget_at <= s_wdata[FORGET_LINE_LSB+:17];
          lines <= s_wdata[FORGET_LINES_LSB+:13];
        end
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
    if (do_run) hold <= 1'b0;
    // A STOP that came too late is not for the next run.
    if (halted) stop <= 1'b0;
    irq <= irq_en && code != STATUS_STATE_RUNS;
    if (rst) begin
      ws <= W_ADDR;
      {irq_en, irq, set_valid, cell_set, reply_done} <= '0;
      {limit, base, lines, request} <= '0;
      for (int b = 0; b < kb11_pkg::BREAKS; b++) breaks[b] <= '0;
      for (int w = 0; w < kb11_pkg::WATCHES; w++) watches[w] <= '0;
      hold <= 1'b1;
      {held, devices, mips, address_select, data_select, display} <= '0;
    end
  end

  // ------------------------------------------------- the counters, the trace
  logic [63:0] clocks, wait_clocks;
  logic [31:0] clocks_hi, wait_clocks_hi;
  logic [TRACE_LOG2-1:0] pos;
  logic last_valid;
  logic [31:0] last;
  (* ram_style = "block" *) logic [31:0] trace[1<<TRACE_LOG2];
  logic [31:0] trace_q;
  logic [19:0] ra;  // of a read
  always_ff @(posedge clk) begin
    if (state == RUNS) clocks <= clocks + 64'd1;
    if (waits) wait_clocks <= wait_clocks + 64'd1;
    last_valid <= record != '0;
    last <= {record_ps, record_pc};
    if (last_valid) begin
      trace[pos] <= last;
      pos <= pos + 1'b1;
    end
    trace_q <= trace[ra[2+:TRACE_LOG2]];
    if (rst) {clocks, wait_clocks, pos, last_valid} <= '0;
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
      own = {
        count[23:16], bus_error, posted, changed, after_spl, reg_at[12:1], 1'b0, reg_bytes, reg_vector ? STATUS_KIND_VECTOR : {1'b0, reg_write}, code
      };
      LIMIT_OFFSET: own = limit;
      DATA_OFFSET: own = {count[15:0], reg_data};
      POSTED_OFFSET: own = {posted, posted_more, posted_bytes, posted_at, posted_word};
      GUEST_BASE_OFFSET: own = base;
      IRQ_EN_OFFSET: own = 32'(irq_en);
      TRACE_POS_OFFSET: own = 32'(pos);
      CLOCKS_LO_OFFSET: own = clocks[31:0];
      CLOCKS_HI_OFFSET: own = clocks_hi;
      WAIT_CLOCKS_LO_OFFSET: own = wait_clocks[31:0];
      WAIT_CLOCKS_HI_OFFSET: own = wait_clocks_hi;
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
        if (32'(ra) == WAIT_CLOCKS_LO_OFFSET) wait_clocks_hi <= wait_clocks[63:32];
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
