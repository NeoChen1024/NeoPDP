//! A look at a program on the PDP-11/70, for the debugger of `neokb11` and for the reports of the other programs
//! (docs/pdp11/debugger.md). It only reads: the guest does not see it.

pub mod lines;
pub mod names;
pub mod symbols;
pub mod view;

mod calls;
mod depth;

pub use calls::Call;
pub use names::{Names, Place};
pub use view::{Abort, Mode, Page, Space, View, status_text};
