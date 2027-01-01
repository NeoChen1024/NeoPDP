//! The program around a machine (docs/common/engine.md): the loop, the operator
//! console, the control socket, the scripts, the records and the terminal lines.
//!
//! - [`Machine`] is what a machine gives to the engine. [`Engine`] owns it.
//! - [`command`]: the table of the commands, and the parser. [`script`]: script files.
//! - [`terminal`]: the terminal of the operator. [`control`]: the control socket and its
//!   clients. [`telnet`]: the listeners of the terminal lines. [`nat`] and
//!   [`ethernet`]: the network.
//! - [`config`]: the common parts of a configuration file. [`program`]: the threads of a
//!   run.

pub mod command;
pub mod config;
pub mod control;
pub mod ethernet;
mod input;
mod lines;
mod machine;
pub mod nat;
pub mod program;
mod reply;
mod requests;
mod run;
pub mod script;
mod scripts;
pub mod telnet;
pub mod terminal;
#[cfg(test)]
mod toy;

pub use command::{Call, Command, Kind};
pub use input::{Input, Stamped, new_image, relative, sha256, sha256_file};
pub use lines::{HOLD_HIGH, HOLD_LOW, Lines};
pub use machine::{Machine, Work};
pub use reply::{Out, Reply, Request, absolute};
pub use requests::{Inbox, Requests, requests};
pub use run::{Engine, Images, Options, Pace, instructions_in, virtual_time};
pub use scripts::{EXPECT_STEPS, ScriptRun};
pub use unibus_devices::dz11::Dz11;
