// The signals of the core and of the PS for the lamps of the front panel, in the order of
// spec/pdp11/panel.toml. rtl/common/panel/ shows them.
/* verilator lint_off ASCRANGE */  // lamp 0 is the first one
module kb11_panel
  import panel_pkg::*;
  import kb11_pkg::*;
(
    input  logic             clk,
    input  view_t            view,
    // The PS gives the lamps of a processor that is halted or waits. Bit n is lamp n.
    input  logic             hold,
    input  logic [84:0]      held,
    // The PS always gives the lamps of the devices and the number.
    input  logic [30:0]      devices,
    input  logic [22:0]      mips,
    input  logic [2:0]       address_select,
    input  logic [1:0]       data_select,
    input  logic [15:0]      display,
    output logic [0:LAMPS-1] lamps
);
  // The addresses of the I/O page have 22 bits, as on the bus. A reference has the address of a word.
  logic io_page;
  logic [21:0] physical;
  assign io_page = view.pa[17:13] == '1 && (!view.wide || view.pa[21:18] == '1);
  assign physical = {view.pa[21:18] | {4{io_page}}, view.pa[17:1], 1'b0};

  // The lamps USER, SUPER and KERN for a mode.
  function automatic logic [2:0] one_of(input logic [1:0] mode);
    one_of = {mode[1], mode == 2'd1, mode == 2'd0};
  endfunction

  // The first lamps are those that the PS can hold.
  localparam int HELD = FIRST_DISK_RP;
  logic [0:LAMPS-1] live;
  always_comb begin
    // There is no parity, and an address error is there only for the PS. PAUSE is a state in an
    // instruction.
    live = '0;
    live[FIRST_CPU+:COUNT_CPU] = {1'b1, 1'b0, io_page};
    live[FIRST_MODE+:COUNT_MODE] = one_of(view.status.mode);
    live[FIRST_D_SPACE] = view.d_space;
    live[FIRST_ADDRESSING+:COUNT_ADDRESSING] = {!view.relocate, view.relocate && !view.wide, view.relocate && view.wide};
    // CONS PHY and PROG PHY, or one of the six positions with a virtual address.
    live[FIRST_ADDRESS+:COUNT_ADDRESS] = address_select[1:0] == 2'd3 ? physical : {6'd0, view.va};
    // DATA PATHS and BUS REG, the microprogram that does not exist, and DISPLAY REGISTER.
    unique case (data_select)
      2'd3:    live[FIRST_DATA+:COUNT_DATA] = display;
      2'd2:    live[FIRST_DATA+:COUNT_DATA] = '0;
      default: live[FIRST_DATA+:COUNT_DATA] = view.word;
    endcase
    live[FIRST_ADDRESS_SELECT+int'(address_select)] = 1'b1;
    live[FIRST_DATA_SELECT+int'(data_select)] = 1'b1;
    live[FIRST_STATUS+:COUNT_STATUS] = {view.status.set, view.status.level, view.status.trace, view.flags};
    live[FIRST_PREVIOUS+:COUNT_PREVIOUS] = one_of(view.status.previous);
    live[FIRST_SPLIT+:COUNT_SPLIT] = {view.spaces[0], view.spaces[1], view.spaces[2]};
    // The levels 7 to 4. There is no request with the level 0.
    for (int n = 0; n < COUNT_REQUEST; n++) live[FIRST_REQUEST+n] = view.request == 3'(7 - n);
    live[FIRST_FP11] = view.fp;
    // The PS does the wait of a WAIT.
    live[FIRST_WAIT] = 1'b0;
    // The lamps 4 to 32: the window has this number of places or more.
    for (int n = 0; n < COUNT_WINDOW; n++) live[FIRST_WINDOW+n] = view.window >= 6'(4 * (n + 1));
    live[FIRST_RETIRED+:COUNT_RETIRED] = {view.retired != '0, view.retired == '1};
    live[FIRST_UNITS+:COUNT_UNITS] = view.units;
    live[FIRST_MISS+:COUNT_MISS] = {view.i_miss, view.d_miss};
    if (hold) begin
      live = '0;
      for (int n = 0; n < HELD; n++) live[n] = held[n];
    end
    live[FIRST_DISK_RP+:31] = devices;
    live[FIRST_MIPS+:COUNT_MIPS] = mips;
  end
  always_ff @(posedge clk) lamps <= live;
endmodule
