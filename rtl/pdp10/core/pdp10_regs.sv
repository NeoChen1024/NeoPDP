// The registers of the pipelined core on M_AXI_GP0 (spec/pdp10/regmap.toml, block
// core; docs/pdp10/core.md, "PS integration"), and the accesses of the core to the devices.
//
// A write waits only for the end of the FORGET before it, which is at most 2048 clocks.

// Yosys reads an import only at the level of the file.
/* verilator lint_off IMPORTSTAR */
import core_regmap_pkg::*;
/* verilator lint_on IMPORTSTAR */

module pdp10_regs #(
    parameter logic [31:0] BUILD      = 32'h0,
    parameter int          CLK_MHZ    = 100,
    parameter int          CACHE_LOG2 = 14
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
    input  logic bus_error,

    // The core with its bridge (pdp10_cpu.sv).
    output logic        rst_core,
    output logic        run,
    output logic        start,
    input  logic        stopped,
    input  logic        stop_instr,
    input  logic        stop_irq,
    output logic [31:0] limit,
    output logic [ 6:0] bus,
    input  logic [31:0] done,
    input  logic [ 8:0] dirty,
    output logic        st_we,
    output logic [ 7:0] st_a,
    output pdp10_pkg::word_t       st_d,
    input  pdp10_pkg::word_t       st_q,
    input  logic [30:0] pc_word,
    output logic [31:0] base,
    output logic [11:0] mem_pages,
    output logic        clr,
    output pdp10_pkg::phys_t       clr_a,
    output logic [10:0] clr_n,
    input  logic        io_req,
    input  logic        io_write,
    input  logic        io_byte,
    input  logic [21:0] io_a,
    input  pdp10_pkg::word_t       io_d,
    output logic        io_done,
    output logic        io_bad,
    output pdp10_pkg::word_t       io_word,
    input  logic        rec_valid,
    input  pdp10_pkg::record_t     rec,

    // The front panel: the lamps of the PS, and the brightness of lamp
    // `lamp_a`, one clock later.
    output logic [31:0] panel,
    output logic [22:0] mips,
    output logic [ 7:0] lamp_a,
    input  logic [ 7:0] lamp_q
`ifdef FORMAL
    ,
    // For the invariants of tb/pdp10/core/pdp10_regs_formal.sv.
    output logic [1:0] f_state,
    output logic f_forgets,
    output logic [19:0] f_wa,
    output logic [19:0] f_ra,
    output logic [3:0] f_left
`endif
);
  localparam int TRACE_LOG2 = $clog2(TRACE_DEPTH);

  // ------------------------------------------------- the port
  logic we, ready, fetch, slow;
  logic [19:0] wa, ra;
  logic [31:0] own, word;
  pl_port port (
`ifdef FORMAL
      .f_left(f_left),
`endif
      .busy(st_we),
      .*
  );

  // ------------------------------------------------- the start and the stop of the core
  logic halted, starts, stop, cell_stop, forgets;
  logic [STATUS_STATE_WIDTH-1:0] code;
  pl_link #(
      .REQUEST(CMD_REQUESTS_WIDTH)
  ) link (
`ifdef FORMAL
      .f_state(f_state),
`endif
      .clk(clk),
      .reset(rst),
      .command(we && 32'(wa) == CMD_OFFSET),
      .op(s_wdata[CMD_OP_LSB+:CMD_OP_WIDTH]),
      .requests(s_wdata[CMD_REQUESTS_LSB+:CMD_REQUESTS_WIDTH]),
      .most(s_wdata[CMD_LIMIT_LSB+:CMD_LIMIT_WIDTH]),
      .busy(forgets),
      .ready(ready),
      .halted(halted),
      .code(code),
      .reset_core(rst_core),
      .run(starts),
      .limit(limit),
      .request(bus),
      .stop(stop),
      .stopped(stopped),
      .instruction(stop_instr),
      .interrupt(stop_irq),
      .last(cell_stop)
  );
  assign start = starts && stopped;
  assign run = !stop;
  // FORGET waits until the bridge has no work, which can be there after a RESET, and the next
  // write waits for it. So a start comes after it.
  always_ff @(posedge clk) begin
    clr <= forgets && stopped;
    if (stopped) forgets <= 1'b0;
    if (we && 32'(wa) == FORGET_OFFSET) begin
      forgets <= halted;
      clr_a <= {s_wdata[FORGET_LINE_LSB+:FORGET_LINE_WIDTH], 3'd0};
      clr_n <= s_wdata[FORGET_LINES_LSB+:FORGET_LINES_WIDTH];
    end
    if (rst) {forgets, clr} <= '0;
  end

  // ------------------------------------------- the accesses to the devices
  logic cell_valid, cell_done, cell_error, cell_set, posted, posted_more, posted_next;
  logic [12:0] cell_at, set_at, posted_at;
  logic [17:0] cell_data, posted_word;
  logic [1:0] cell_bytes, posted_bytes;
  logic [15:0] cell_word;
  logic [19:0] set_data;
  pdp10_cells places (
      .clk(clk),
      .rst(rst || rst_core),
      .io_req(io_req),
      .io_write(io_write),
      .io_byte(io_byte),
      .io_a(io_a),
      .io_d(io_d),
      .io_done(io_done),
      .io_bad(io_bad),
      .io_word(io_word),
      .valid(cell_valid),
      .at(cell_at),
      .data(cell_data),
      .bytes(cell_bytes),
      .done(cell_done),
      .error(cell_error),
      .word(cell_word)
  );
  unibus_cells #(
      .PLACES(CELLS_DEPTH),
      .WIDTH(18)
  ) cells (
      .clk(clk),
      .reset(rst || rst_core),
      .halted(halted),
      .valid(cell_valid),
      .write(io_write),
      .at(cell_at),
      .data(cell_data),
      .bytes(cell_bytes),
      .done(cell_done),
      .error(cell_error),
      .word(cell_word),
      .stop(cell_stop),
      .set(cell_set),
      .set_at(set_at),
      .set_marks(set_data[19:16]),
      .set_word(set_data[15:0]),
      .posted(posted),
      .posted_more(posted_more),
      .posted_at(posted_at),
      .posted_word(posted_word),
      .posted_bytes(posted_bytes),
      .posted_next(posted_next)
  );

  // ----------------------------------------------------------------- writes
  logic irq_en, w_state, w_cells;
  logic [3:0] hi;
  assign w_state = we && 32'(wa) >= STATE_OFFSET && 32'(wa) < STATE_OFFSET + 4 * STATE_DEPTH && !wa[2];
  assign w_cells = we && 32'(wa) >= CELLS_OFFSET && 32'(wa) < CELLS_OFFSET + 4 * CELLS_DEPTH;
  // A write of the state takes the port for one clock.
  logic [7:0] st_wa;
  assign st_a = st_we ? st_wa : ra[10:3];
  always_ff @(posedge clk) begin
    st_we <= w_state && halted;
    st_wa <= wa[10:3];
    cell_set <= w_cells && halted;
    set_at <= wa[14:2];
    set_data <= s_wdata[19:0];
    if (we)
      case (32'(wa))
        WORD_HI_OFFSET: hi <= s_wdata[3:0];
        GUEST_BASE_OFFSET: if (halted) base <= s_wdata;
        GUEST_PAGES_OFFSET: if (halted) mem_pages <= s_wdata[11:0];
        IRQ_EN_OFFSET: irq_en <= s_wdata[0];
        PANEL_OFFSET: panel <= s_wdata & PANEL_MASK;
        PANEL_MIPS_OFFSET: mips <= s_wdata[PANEL_MIPS_LAMPS_LSB+:23];
        default: ;
      endcase
    if (w_state) {st_d, hi} <= {hi, s_wdata, 4'd0};
    irq <= irq_en && code != STATUS_STATE_RUNS;
    if (rst) begin
      {irq_en, irq, st_we, cell_set} <= '0;
      {base, mem_pages, hi, panel, mips} <= '0;
    end
  end

  // ------------------------------------------------------------------ reads
  logic [TRACE_LOG2-1:0] pos;
  logic [31:0] trace_q, clocks, clocks_hi;
  pl_trace #(
      .LOG2(TRACE_LOG2)
  ) trace (
      .clk(clk),
      .rst(rst),
      .valid(rec_valid && rec.last),
      .word({rec.ev, rec.flags, rec.next}),
      .next(pos),
      .at(ra[2+:TRACE_LOG2]),
      .q(trace_q),
      .running(!halted && !starts),
      .keep(fetch && 32'(ra) == CLOCKS_LO_OFFSET),
      .clocks(clocks),
      .clocks_hi(clocks_hi)
  );
  logic r_state, r_trace, r_lamps;
  assign r_state = 32'(ra) >= STATE_OFFSET && 32'(ra) < STATE_OFFSET + 4 * STATE_DEPTH;
  assign r_trace = 32'(ra) >= TRACE_OFFSET && 32'(ra) < TRACE_OFFSET + 4 * TRACE_DEPTH;
  assign r_lamps = 32'(ra) >= PANEL_LAMPS_OFFSET && 32'(ra) < PANEL_LAMPS_OFFSET + 4 * PANEL_LAMPS_DEPTH;
  assign lamp_a = ra[9:2];
  assign slow = r_state || r_trace || r_lamps;
  assign word = r_trace ? trace_q : r_lamps ? 32'(lamp_q) : ra[2] ? 32'(st_q[35:32]) : st_q[31:0];
  always_comb begin
    case (32'(ra))
      ID_OFFSET: own = ID_VALUE;
      VERSION_OFFSET: own = VERSION_VALUE;
      BUILD_OFFSET: own = BUILD;
      CAPS_OFFSET: own = 32'(CLK_MHZ) << CAPS_CLK_MHZ_LSB | 32'(CACHE_LOG2) << CAPS_CACHE_LOG2_LSB | 32'(TRACE_LOG2) << CAPS_TRACE_LOG2_LSB;
      STATUS_OFFSET:
      own = done << STATUS_DONE_LSB | 32'(dirty[7:0]) << STATUS_BLOCKS_LSB | 32'(dirty[8]) << STATUS_SYS_LSB |
          32'(bus_error) << STATUS_BUS_ERROR_LSB | 32'(posted) << STATUS_POSTED_LSB | 32'(code);
      POSTED_OFFSET:
      own = 32'(posted) << POSTED_VALID_LSB | 32'(posted_more) << POSTED_MORE_LSB | 32'(posted_bytes) << POSTED_BYTES_LSB | 32'(posted_at);
      POSTED_WORD_OFFSET: own = 32'(posted_word);
      PC_FLAGS_OFFSET: own = {1'b0, pc_word};
      GUEST_BASE_OFFSET: own = base;
      GUEST_PAGES_OFFSET: own = 32'(mem_pages);
      IRQ_EN_OFFSET: own = 32'(irq_en);
      TRACE_POS_OFFSET: own = 32'(pos);
      CLOCKS_LO_OFFSET: own = clocks;
      CLOCKS_HI_OFFSET: own = clocks_hi;
      PANEL_OFFSET: own = panel;
      PANEL_MIPS_OFFSET: own = 32'(mips);
      default: own = '0;
    endcase
  end
  // The read of POSTED_WORD takes the access out, one clock after the word.
  always_ff @(posedge clk) posted_next <= !rst && fetch && 32'(ra) == POSTED_WORD_OFFSET && posted;
`ifdef FORMAL
  assign f_forgets = forgets;
  assign f_wa = wa;
  assign f_ra = ra;
`endif
endmodule
