//! The PDP-11/70 (docs/pdp11/architecture.md): the processor of `kb11-core-soft`, the memory and
//! the devices on the Unibus.
//!
//! The time of the devices is a count: one instruction takes [`INSTRUCTION`]. The
//! same program with the same input at the same instructions thus always does the
//! same.
//!
//! In the comments, "PH" is the PDP-11 Peripherals Handbook of 1976, and "Handbook"
//! the PDP-11/70 Processor Handbook of 1977-78.

#[rustfmt::skip]
pub mod devregs;
mod dl11;
mod kw11l;
mod memory;
mod rk11;
mod unibus;

use std::fs::File;
use std::time::Duration;

pub use dl11::Dl11;
pub use kb11_core_soft::{Cpu, Fpp, Mapping, State};
pub use kw11l::Kw11l;
pub use memory::Memory;
pub use rk11::{DISK_BYTES, DRIVES, Rk11};
pub use unibus::{Cycle, Unibus};

/// The time that each instruction takes. This is a choice and not a
/// measurement of a KB11 (docs/pdp11/architecture.md, "Time").
pub const INSTRUCTION: Duration = Duration::from_micros(1);
/// The time of the machine: instructions, and the same units in a WAIT.
pub type Time = u64;

/// The largest memory: from this address on, the Unibus answers.
pub const MEMORY_MAX: usize = 0o17_000_000;
/// The usual memory: 1 MiB.
pub const MEMORY: usize = 0o4_000_000;

pub struct Machine {
    pub cpu: Cpu,
    pub bus: Unibus,
}

impl Machine {
    /// A machine with `memory` bytes of memory, stopped, after a power-on.
    pub fn new(memory: usize) -> Self {
        let memory = memory.min(MEMORY_MAX) & !0o77;
        Self {
            cpu: Cpu::new(memory as u32),
            bus: Unibus::new(memory),
        }
    }

    /// The START switch: INIT on the bus, then the processor starts at `pc`.
    pub fn start(&mut self, pc: u16) {
        kb11_core_soft::Bus::reset(&mut self.bus);
        self.bus.memory.set_map(false);
        let memory = self.bus.memory.words().len() * 2;
        let old = std::mem::replace(&mut self.cpu, Cpu::new(memory as u32));
        self.cpu.switches = old.switches;
        self.cpu.start(pc, 0);
    }

    /// Starts the system on an RK05: block 0 goes to address 0, R0 has the
    /// number of the drive and R1 the address of a register of the controller
    /// **[emulator]** (SIMH 87eb7d5e, PDP11/pdp11_rk.c, `boot_rom`).
    pub fn boot_disk(&mut self, drive: usize) -> Result<(), String> {
        let mut block = [0; 256];
        self.bus
            .disk
            .read_block(drive, 0, &mut block)
            .map_err(|e| format!("disk {drive}: {e}"))?;
        self.start(0);
        self.bus.memory.words_mut()[..256].copy_from_slice(&block);
        self.cpu.set_register(0, drive as u16);
        self.cpu.set_register(1, devregs::rk11::RKCS as u16);
        Ok(())
    }

    /// Attaches the image of an RK05: words of 16 bits, the low byte first.
    pub fn attach_disk(&mut self, drive: usize, file: File, protect: bool) -> Result<(), String> {
        self.bus.disk.attach(drive, file, protect)
    }

    /// An access of the operator: EXAM, or DEP with a word.
    pub fn access(&mut self, address: u32, write: Option<u16>) -> Option<u16> {
        self.cpu.access(&mut self.bus, address, write)
    }

    pub fn time(&self) -> Time {
        self.bus.now
    }

    /// One instruction, or the time to the next event of a device in a WAIT, but
    /// not after the time `until`.
    pub fn step(&mut self, until: Time) -> State {
        if self.cpu.state() == State::Wait {
            self.bus.advance_to_event(until);
        } else {
            self.bus.advance(1);
        }
        self.cpu.step(&mut self.bus)
    }

    /// Runs to the time `until`, or to a HALT.
    pub fn run(&mut self, until: Time) -> State {
        let mut state = self.cpu.state();
        while self.bus.now < until && state != State::Halt {
            state = self.step(until);
        }
        state
    }
}
