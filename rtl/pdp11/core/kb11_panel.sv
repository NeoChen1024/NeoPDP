// The signals of the core and of the PS for the lamps of the front panel, in the order of
// spec/pdp11/panel.toml. rtl/common/panel/ shows them.
/* verilator lint_off ASCRANGE */  // lamp 0 is the first one
module kb11_panel
  import panel_pkg::*;
  import kb11_pkg::*;
(
    input  logic             clk,
    input  view_t            view,
    // The PS gives all lamps of a processor that is halted or waits.
    input  logic             hold,
    input  logic [0:LAMPS-1] held,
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

  logic [0:LAMPS-1] live;
  always_comb begin
    // There is no parity, and an address error is there only for the PS. PAUSE is a state in an
    // instruction.
    live = '0;
    live[FIRST_CPU+:COUNT_CPU] = {1'b1, 1'b0, io_page};
    live[FIRST_MODE+:COUNT_MODE] = {view.mode[1], view.mode == 2'd1, view.mode == 2'd0};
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
  end
  always_ff @(posedge clk) lamps <= hold ? held : live;
endmodule
