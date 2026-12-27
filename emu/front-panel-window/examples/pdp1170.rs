//! The window with the layout of tests/panel/pdp1170/. No emulator has this
//! panel, so the frames come from a command (`--command`).

use std::process::ExitCode;

#[rustfmt::skip]
#[path = "../../../tests/panel/pdp1170/table.rs"]
mod table;

fn main() -> ExitCode {
    front_panel_window::main(&table::LAYOUT, "PDP1170")
}
