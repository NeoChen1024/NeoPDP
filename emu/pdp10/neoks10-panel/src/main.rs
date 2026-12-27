//! The front panel of a running `neoks10` (docs/common/front-panel.md, "The host
//! program").

use std::process::ExitCode;

fn main() -> ExitCode {
    front_panel_window::main(&ks10_panel::table::LAYOUT, "NeoKS10")
}
