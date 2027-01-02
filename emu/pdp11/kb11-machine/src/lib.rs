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
mod idle;
mod kw11l;
mod memory;
mod observe;
mod rk11;
mod tm11;
mod unibus;
pub mod xxdp;

use std::fs::File;
use std::time::Duration;

use devregs::tm11::{MTBRC, MTC, MTS, mtc, mtc_function as function, mts};
use devregs::{rh11, uda50};
use unibus_devices::devregs::rh11::{cs1, cs1_cmd, of};
pub use unibus_devices::rh11::DriveType;
use unibus_devices::rh11::Words;
pub use unibus_devices::uda50::{Counts as MscpCounts, DriveType as MscpType};

pub use dl11::Dl11;
pub use kb11_core_soft::{Bus, Cpu, Fpp, Mapping, State};
pub use kw11l::{Kw11l, LINE};
pub use memory::{Memory, Region};
pub use observe::{Observed, Observer};
pub use rk11::{DRIVES, Rk11};
pub use tm11::Tm11;
pub use unibus::{Cycle, Unibus, entry};
pub use unibus_devices::cells::{Cell, Changed};

/// The time that each instruction takes. This is a choice and not a
/// measurement of a KB11 (docs/pdp11/architecture.md, "Time").
pub const INSTRUCTION: Duration = Duration::from_micros(1);
/// The time of the machine: instructions, and the same units in a WAIT.
pub type Time = u64;

/// The largest memory: from this address on, the Unibus answers.
pub const MEMORY_MAX: usize = 0o17_000_000;
/// The memory of the tests: 1 MiB.
pub const MEMORY: usize = 0o4_000_000;

/// The type of a disk unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskType {
    /// On the RK11.
    Rk05,
    /// On the RH70.
    Massbus(DriveType),
    /// On the UDA50.
    Mscp(MscpType),
}

impl DiskType {
    pub const ALL: [Self; 5] = [
        Self::Rk05,
        Self::Massbus(DriveType::Rp06),
        Self::Massbus(DriveType::Rp07),
        Self::Mscp(MscpType::Ra92),
        Self::Mscp(MscpType::Rd53),
    ];

    /// The types that the size of an image can select, from the smallest to the largest. An image
    /// with the size of an RD53 can be the start of an RP06.
    const BY_SIZE: &[Self] = Self::ALL.split_at(4).0;

    pub const fn name(self) -> &'static str {
        match self {
            Self::Rk05 => "rk05",
            Self::Massbus(kind) => kind.name(),
            Self::Mscp(kind) => kind.name(),
        }
    }

    /// The size of a full image. A shorter one has words of 0 after its end.
    pub fn image_bytes(self) -> u64 {
        match self {
            Self::Rk05 => rk11::DISK_BYTES,
            Self::Massbus(kind) => kind.image_bytes(Words::Bits16),
            Self::Mscp(kind) => kind.image_bytes(),
        }
    }
}

pub struct Machine {
    pub cpu: Cpu,
    pub bus: Unibus,
    idle: idle::Idle,
}

impl Machine {
    /// A machine with `memory` bytes of memory, stopped, after a power-on.
    pub fn new(memory: usize) -> Self {
        let memory = memory.min(MEMORY_MAX) & !0o77;
        Self {
            cpu: Cpu::new(memory as u32),
            bus: Unibus::new(memory),
            idle: idle::Idle::default(),
        }
    }

    /// The START switch: INIT on the bus, then the processor starts at `pc`.
    pub fn start(&mut self, pc: u16) {
        kb11_core_soft::Bus::reset(&mut self.bus);
        self.bus.memory.set_map(false);
        let memory = self.bus.memory.bytes();
        let old = std::mem::replace(&mut self.cpu, Cpu::new(memory as u32));
        self.cpu.switches = old.switches;
        self.cpu.start(pc, 0);
    }

    /// Starts the system on the disk of a unit.
    pub fn boot_disk(&mut self, unit: usize) -> Result<(), String> {
        let massbus = self.bus.massbus.drives.get(unit);
        if massbus.is_some_and(|d| d.as_ref().is_some_and(|d| d.file.is_some())) {
            self.boot_massbus(unit)
        } else if self.bus.mscp.has(unit) {
            let block = self.bus.mscp.boot_block(unit);
            self.boot_block(unit, block, uda50::IP)
        } else {
            let mut block = [0; 512];
            let result = self.bus.disk.read_block(unit, 0, &mut block);
            self.boot_block(
                unit,
                result.map(|()| block).map_err(|e| e.to_string()),
                devregs::rk11::RKCS,
            )
        }
    }

    /// Reads block 0 of a Massbus disk to address 0 through the registers, as a boot ROM
    /// does. R0 has the number of the drive and R1 the address of the controller
    /// **[emulator]** (SIMH 87eb7d5e, PDP11/pdp11_rp.c, `boot_rom`).
    fn boot_massbus(&mut self, unit: usize) -> Result<(), String> {
        self.start(0);
        let bus = &mut self.bus;
        for (register, word) in [
            (rh11::CS2, unit as u16),
            (rh11::CS1, cs1_cmd::PRESET),
            (rh11::OF, of::FMT16),
            (rh11::WC, 256_u16.wrapping_neg()),
            (rh11::CS1, cs1_cmd::READ),
        ] {
            kb11_core_soft::Bus::write(bus, register, word);
        }
        bus.massbus.event(Time::MAX, &mut bus.memory);
        if kb11_core_soft::Bus::read(bus, rh11::CS1).is_none_or(|w| w & cs1::TRE != 0) {
            return Err(format!("disk {unit}: block 0 cannot be read"));
        }
        self.cpu.set_register(0, unit as u16);
        self.cpu.set_register(1, rh11::CS1 as u16);
        Ok(())
    }

    /// Starts the system on a tape, as a boot ROM does: the first record is a label, and the
    /// second one goes to address 0. The system then has the registers of [`Self::boot_disk`]
    /// for the tape **[emulator]** (SIMH 87eb7d5e, PDP11/pdp11_tm.c, `boot2_rom`).
    pub fn boot_tape(&mut self, unit: usize) -> Result<(), String> {
        self.start(0);
        let bus = &mut self.bus;
        const BAD: u16 = mts::ILC | mts::EOF | mts::PAE | mts::BTE | mts::NXM;
        // 800 bits per inch, 9 tracks.
        let command = mtc::DEN | (unit as u16) << mtc::UNIT_LSB | mtc::GO;
        for (count, function) in [(1, function::SPACE_FORWARD), (0, function::READ)] {
            let count = u16::wrapping_neg(count);
            kb11_core_soft::Bus::write(bus, MTBRC, count);
            let command = command | function << mtc::FUNCTION_LSB;
            kb11_core_soft::Bus::write(bus, MTC, command);
            bus.tape.event(Time::MAX, &mut bus.memory);
            let status = kb11_core_soft::Bus::read(bus, MTS).unwrap_or(0);
            if status & BAD != 0 {
                return Err(format!("tape {unit}: no boot record (MTS {status:06o})"));
            }
        }
        self.cpu.set_register(0, unit as u16);
        self.cpu.set_register(1, MTC as u16);
        Ok(())
    }

    /// Starts the system with block 0 of a disk at address 0. R0 has the number of the drive, and
    /// R1 the address of a register of the controller **[emulator]** (SIMH 87eb7d5e,
    /// PDP11/pdp11_rk.c and PDP11/pdp11_rq.c, `boot_rom`).
    fn boot_block(
        &mut self,
        unit: usize,
        block: Result<[u8; 512], String>,
        register: u32,
    ) -> Result<(), String> {
        let block = block.map_err(|e| format!("disk {unit}: {e}"))?;
        self.start(0);
        unibus_devices::Memory::store(&mut self.bus.memory, 0, 2, &block, block.len() / 2);
        self.cpu.set_register(0, unit as u16);
        self.cpu.set_register(1, register as u16);
        Ok(())
    }

    /// Attaches the image of a disk: words of 16 bits, the low byte first. Without a type,
    /// the size of the image decides. A unit has one disk.
    pub fn attach_disk(
        &mut self,
        unit: usize,
        file: File,
        protect: bool,
        kind: Option<DiskType>,
    ) -> Result<(), String> {
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        let fits = |t: &DiskType| size <= t.image_bytes();
        let kind = kind.or_else(|| DiskType::BY_SIZE.iter().copied().find(fits));
        let Some(kind) = kind.filter(fits) else {
            return Err(format!("{size} bytes are too many for the disk"));
        };
        if unit >= DRIVES {
            return Err("the units are 0 to 7".into());
        }
        self.detach_disk(unit);
        match kind {
            DiskType::Rk05 => self.bus.disk.attach(unit, file, protect),
            DiskType::Massbus(kind) => {
                self.bus.massbus.attach(unit, kind, file, protect);
                self.bus.massbus.line_up();
                Ok(())
            }
            DiskType::Mscp(kind) => {
                let now = self.time();
                self.bus.mscp.attach(unit, kind, file, protect, now)
            }
        }
    }

    pub fn detach_disk(&mut self, unit: usize) {
        self.bus.disk.detach(unit);
        self.bus.massbus.detach(unit);
        self.bus.massbus.line_up();
        self.bus.mscp.detach(unit);
    }

    /// An access of the operator: EXAM, or DEP with a word.
    pub fn access(&mut self, address: u32, write: Option<u16>) -> Option<u16> {
        self.cpu.access(&mut self.bus, address, write)
    }

    /// The state of a device changes from outside of a program: look at the devices at the
    /// next step.
    pub fn wake(&mut self) {
        self.bus.wake();
        self.look_soon();
    }

    /// The line clock gets its ticks from [`Machine::line_tick`], and not from the time of
    /// the machine.
    pub fn set_outside_clock(&mut self) {
        self.bus.clock.outside = true;
        self.wake();
    }

    /// The instructions in a millisecond of the line clock, before the first instruction.
    pub fn set_rate(&mut self, per_ms: u64) {
        self.bus.clock.per_ms = per_ms;
        self.wake();
    }

    pub fn rate(&self) -> u64 {
        self.bus.clock.per_ms
    }

    /// One tick of the line clock. False if the program has not served the last one: then
    /// this tick has no effect.
    pub fn line_tick(&mut self) -> bool {
        if self.bus.clock.request() {
            return false;
        }
        self.bus.line_tick();
        self.look_after_event();
        true
    }

    pub fn time(&self) -> Time {
        self.bus.now
    }

    /// One instruction, or the time to the next event of a device in a WAIT, but
    /// not after the time `until`.
    #[inline]
    pub fn step(&mut self, until: Time) -> State {
        let before = self.cpu.state();
        self.advance(until);
        let state = self.cpu.step(&mut self.bus);
        self.idle.waits = before == State::Wait && state == State::Wait;
        state
    }

    /// The time of the next step.
    #[inline]
    fn advance(&mut self, until: Time) {
        if self.idle.waits && self.cpu.state() == State::Wait {
            self.bus.advance_to_event(until);
        } else {
            self.bus.advance(1);
        }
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
