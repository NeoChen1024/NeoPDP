//! The front panel of a running `neokb11` (docs/pdp11/architecture.md, "Front panel").

use std::process::ExitCode;

fn main() -> ExitCode {
    front_panel_window::main(&kb11_panel::table::LAYOUT, "NeoKB11")
}
