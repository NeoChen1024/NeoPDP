//! `kb11-core-soft` with a small memory, and its state as the core wants it.

use kb11_core_soft::{Bus, Cpu, IO_PAGE, Mapping};
use kb11_machine::Unibus;

use crate::bench::{self, Bench, R, Store};
use crate::program::{PROGRAM, Random};
use crate::stops::is_for_the_ps;

/// The bytes of the memory of a random program.
pub const MEMORY: u32 = 0o1_000_000;

const STACK_LIMIT: u32 = 0o17_777_774;
const MMR0: u32 = 0o17_777_572;
const MMR3: u32 = 0o17_772_516;
/// The first registers of the pages of each mode: the descriptors, then the addresses 40 later.
const PAGES: [Option<u32>; 4] = [
    Some(0o17_772_300),
    Some(0o17_772_200),
    None,
    Some(0o17_777_600),
];

/// A bus with a memory that the core has too.
pub trait Words: Bus {
    fn words(&self) -> &[u16];
}

/// The memory of a random program, without devices.
pub struct Small(pub Vec<u16>);

impl Words for Small {
    fn words(&self) -> &[u16] {
        &self.0
    }
}

impl Bus for Small {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.0.get(address as usize / 2).copied()
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        *self.0.get_mut(address as usize / 2)? = word;
        Some(())
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        let word = self.0.get_mut(address as usize / 2)?;
        let mut bytes = word.to_le_bytes();
        bytes[address as usize & 1] = byte;
        *word = u16::from_le_bytes(bytes);
        Some(())
    }

    fn request(&self) -> u8 {
        0
    }

    fn acknowledge(&mut self, _level: u8) -> u16 {
        0
    }

    fn reset(&mut self) {}
}

impl Words for Unibus {
    fn words(&self) -> &[u16] {
        self.memory.words()
    }
}

/// The bus of a machine, with a record of what the instructions do with it.
pub struct Watched<'a, B> {
    pub bus: &'a mut B,
    pub stores: Vec<Store>,
    /// There was an access to an address without memory or to a register, or a trap.
    pub outside: bool,
    /// The last address of the I/O page.
    pub device: Option<u32>,
    /// The instructions that the core did have no interrupt between them.
    pub quiet: bool,
}

impl<B: Words> Watched<'_, B> {
    /// Returns true for an address of the memory.
    fn look(&mut self, address: u32) -> bool {
        let inside = (address as usize) < 2 * self.bus.words().len();
        self.outside |= !inside;
        if address >= IO_PAGE {
            self.device = Some(address);
        }
        inside
    }
}

impl<B: Words> Bus for Watched<'_, B> {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.look(address);
        self.bus.read(address)
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        if self.look(address) {
            self.stores.push((address, word, 3));
        }
        self.bus.write(address, word)
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        if self.look(address) {
            let odd = address & 1;
            let word = u16::from(byte) << (8 * odd);
            self.stores.push((address & !1, word, 1 << odd));
        }
        self.bus.write_byte(address, byte)
    }

    fn request(&self) -> u8 {
        if self.quiet { 0 } else { self.bus.request() }
    }

    fn acknowledge(&mut self, level: u8) -> u16 {
        self.bus.acknowledge(level)
    }

    fn reset(&mut self) {
        self.bus.reset();
    }

    fn unibus_map(&mut self, on: bool) {
        self.bus.unibus_map(on);
    }

    fn special(&mut self) {
        self.outside = true;
    }
}

pub struct Machine<'a, B> {
    pub cpu: &'a mut Cpu,
    pub memory: Watched<'a, B>,
    /// The physical addresses of the copies of the program.
    copies: Vec<u32>,
}

impl<'a, B: Words> Machine<'a, B> {
    pub fn new(cpu: &'a mut Cpu, bus: &'a mut B) -> Self {
        Self {
            cpu,
            memory: Watched {
                bus,
                stores: Vec::new(),
                outside: false,
                device: None,
                quiet: true,
            },
            copies: Vec::new(),
        }
    }

    pub fn register(&mut self, address: u32) -> u16 {
        self.cpu
            .access(&mut self.memory, address, None)
            .unwrap_or(0)
    }

    pub fn set_register(&mut self, address: u32, word: u16) {
        self.cpu.access(&mut self.memory, address, Some(word));
    }

    /// If the core can go on from here. The rest is work of the PS.
    pub fn core_can(&mut self) -> bool {
        let ps = self.cpu.ps();
        !self.cpu.waits() && ps & 0o20 == 0 && ps >> 14 != 2 && self.register(MMR0) & 0o400 == 0
    }

    /// The descriptor of page `n`, in the order of the core.
    pub fn descriptor(&mut self, n: u32) -> Option<u16> {
        let first = PAGES[n as usize >> 4]?;
        Some(self.register(first + 2 * (n & 0o17)))
    }

    /// The next step does an instruction that the core left. Returns its word if there is a
    /// reason: the core does not have it, or it has an error, a trap or an access to a register.
    pub fn step_for_core(&mut self) -> Option<u16> {
        let pc = self.cpu.registers()[7];
        self.memory.outside = false;
        self.memory.device = None;
        let at = (self.code_page(pc) + u32::from(pc & 0o17777)) as usize / 2;
        let word = self.memory.bus.words().get(at).copied();
        // An access to a page with a trap sets bit 12.
        let status = self.register(MMR0);
        if status & 0o10000 != 0 {
            self.set_register(MMR0, status & !0o10000);
        }
        let status = status & 0o160000;
        self.cpu.step(&mut self.memory);
        let reason = word.is_none_or(is_for_the_ps)
            || self.memory.outside
            || !self.core_can()
            || self.register(MMR0) & 0o170000 != status;
        reason.then_some(word.unwrap_or(0))
    }

    /// The physical address of the page of an instruction, for a message.
    pub fn code_page(&mut self, pc: u16) -> u32 {
        match PAGES[usize::from(self.cpu.ps() >> 14)] {
            Some(first) if self.cpu.mapping() != Mapping::Bits16 => {
                64 * u32::from(self.register(first + 0o40 + 2 * u32::from(pc >> 13)))
            }
            _ => u32::from(pc & 0o160000),
        }
    }

    /// The pages with a write, a bit for each.
    pub fn written(&mut self) -> u64 {
        (0..64)
            .filter(|&n| self.descriptor(n).is_some_and(|d| d & 0o100 != 0))
            .fold(0, |all, n| all | 1 << n)
    }

    pub fn give(&mut self, bench: &mut Bench) -> R<()> {
        let written = self.written();
        bench.set(bench::WRITTEN, written as u32)?;
        bench.set(bench::WRITTEN + 1, (written >> 32) as u32)?;
        for (k, r) in (bench::REGISTERS..).zip(self.cpu.all_registers()) {
            bench.set(k, r.into())?;
        }
        bench.set(bench::PS, self.cpu.ps().into())?;
        bench.set(bench::PC, self.cpu.registers()[7].into())?;
        let mapping = self.cpu.mapping();
        let spaces = u32::from(self.register(MMR3) & 7);
        bench.set(
            bench::MMR,
            u32::from(mapping == Mapping::Bits22) << 4
                | u32::from(mapping != Mapping::Bits16) << 3
                | spaces,
        )?;
        bench.set(bench::MEMORY_TOP, self.memory.bus.words().len() as u32 / 32)?;
        let limit = self.register(STACK_LIMIT).saturating_add(0o400);
        bench.set(bench::STACK, limit.into())?;
        for n in 0..64 {
            let page = match self.descriptor(n) {
                Some(d) => {
                    let base = PAGES[n as usize >> 4].map_or(0, |p| p + 0o40 + 2 * (n & 0o17));
                    let access = d & 7;
                    u32::from(matches!(access, 2 | 5 | 6)) << 25
                        | u32::from(access == 6) << 24
                        | u32::from(d >> 3 & 1) << 23
                        | u32::from(d >> 8 & 0o177) << 16
                        | u32::from(self.register(base))
                }
                // Nothing permits an access in the mode 2.
                None if n & 8 != 0 => 0,
                None => {
                    let base = if n & 7 == 7 {
                        0o177600
                    } else {
                        (n & 7) * 0o200
                    };
                    3 << 24 | 0o177 << 16 | base
                }
            };
            bench.set(bench::PAGES + n, page)?;
        }
        Ok(())
    }
}

impl Machine<'_, Small> {
    /// Random pages. All modes have the program in the pages 0 and 1, but in one of some
    /// copies of it.
    pub fn relocate(&mut self, rng: &mut Random) {
        let bytes = u32::from(PROGRAM);
        let program: Vec<u16> = self.memory.bus.0[..bytes as usize / 2].to_vec();
        let wide = rng.one_in(2);
        let copies: Vec<u32> = (0..1 + rng.below(3))
            .map(|k| bytes + 2 * bytes * k as u32 + 64 * rng.below(0o200) as u32)
            .collect();
        for (k, &at) in copies.iter().enumerate() {
            let copy = &mut self.memory.bus.0[at as usize / 2..][..program.len()];
            copy.copy_from_slice(&program);
            // The copies have other numbers in MOV #N,Rn, so that a fetch from the wrong
            // one gives another result.
            for n in 1..copy.len() {
                if program[n - 1] & 0o177770 == 0o012700 {
                    copy[n] = program[n].wrapping_add(2 * k as u16);
                }
            }
            // Their vectors have other flags in the PS.
            for ps in copy[..0o200].iter_mut().skip(1).step_by(2) {
                *ps ^= k as u16;
            }
        }
        for first in PAGES.into_iter().flatten() {
            for n in 0..16 {
                let copy = copies[rng.below(copies.len() as u64) as usize];
                let (base, descriptor) = if n % 8 < 2 {
                    let length = if rng.one_in(4) { 0o130 } else { 0o177 };
                    let access =
                        [6, 6, 6, 6, 6, 6, 2, 0][rng.below(1 + 7 * u64::from(n % 8)) as usize];
                    ((copy + 0o20000 * (n % 8)) / 64, length << 8 | access)
                } else {
                    let access = [6, 6, 6, 6, 2, 0, 4, 5, 1][rng.below(9) as usize];
                    let down = u16::from(rng.one_in(4)) << 3;
                    let length = rng.below(0o200) as u16;
                    (rng.below(0o10000) as u32, length << 8 | down | access)
                };
                self.set_register(first + 0o40 + 2 * n, base as u16);
                self.set_register(first + 2 * n, descriptor);
            }
        }
        self.copies = copies;
        self.set_register(MMR3, u16::from(wide) << 4 | rng.below(8) as u16);
        self.set_register(MMR0, if rng.one_in(4) { 0o1001 } else { 1 });
    }

    /// Some pages of the program go to another copy, as if the system starts another process.
    pub fn remap(&mut self, rng: &mut Random) {
        if self.copies.is_empty() {
            return;
        }
        for first in PAGES.into_iter().flatten() {
            for n in [0, 1, 8, 9] {
                let copy = self.copies[rng.below(self.copies.len() as u64) as usize];
                let base = (copy + 0o20000 * (n % 8)) / 64;
                self.set_register(first + 0o40 + 2 * n, base as u16);
            }
        }
    }
}
