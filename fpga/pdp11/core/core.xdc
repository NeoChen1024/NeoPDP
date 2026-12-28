## Constraints of the core of the PDP-11 (rtl/pdp11/core/kb11_top.sv). build.tcl makes the
## clock. The design has no pins.

## Configuration bank voltage of the board: the lines of pynq_z2_master.xdc in
## the board repository (3rdparty/PYNQ-Z2).
set_property CFGBVS VCCO [current_design]
set_property CONFIG_VOLTAGE 3.3 [current_design]
