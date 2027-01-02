//! The software processor of the PDP-11/70 (the KB11), docs/pdp11/architecture.md.
//!
//! The processor owns its registers and the registers at the top of the I/O
//! page. The memory and the devices are behind the trait [`Bus`].
//!
//! Sources, in the comments: "TM" is the KB11-C Processor Manual
//! (EK-KB11C-TM-001), "Handbook" the PDP-11/70 Processor Handbook of 1977-78, and
//! "Table B" appendix B of the PDP-11 Architecture Handbook of 1983.

mod cpu;
pub mod disasm;
mod exec;
mod fpp;
#[rustfmt::skip]
pub mod instructions;
mod mmu;
pub mod view;

pub use cpu::{Bus, CoreState, Cpu, IO_PAGE, State};
pub use fpp::Fpp;
pub use mmu::{Mapping, Window};
