//! `kb11-core-soft` with a small memory, and its state as the core wants it.

use std::collections::VecDeque;

use kb11_core_pl::regmap::core::state::modes;
use kb11_core_soft::{Bus, Cpu, IO_PAGE, Mapping};
use kb11_machine::devregs::MARKS;
use kb11_machine::{Changed, Unibus};

use crate::bench::{self, Bench, Kind, Mark, Marks, R, Request, Store};
use crate::program::{self, PROGRAM, Random};
use crate::stops::{is_for_the_ps, only_memory, only_writes};

/// The bytes of the memory of a random program.
pub const MEMORY: u32 = 0o1_000_000;

const PS: u32 = 0o17_777_776;
const STACK_LIMIT: u32 = 0o17_777_774;
const MMR0: u32 = 0o17_777_572;
const MMR2: u32 = 0o17_777_576;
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
    /// The mark of a register that answers.
    fn mark(&mut self, _: &Request) -> Mark {
        Mark::Refuse
    }
}

/// The first address of the registers of [`Small`].
pub const DEVICE: u32 = 0o17_764_000;
const DEVICES: usize = 16;

/// The memory of a random program, and a device: register 0 counts its reads, a write to
/// register 1 makes an interrupt, and register 15 does not answer. The others are memory.
/// The marks are random, as far as they are right.
pub struct Small {
    pub words: Vec<u16>,
    registers: [u16; DEVICES],
    rng: Random,
    /// The level and the vector.
    pub request: Option<(u8, u16)>,
}

impl Small {
    pub fn new(words: Vec<u16>, seed: u64) -> Self {
        Self {
            words,
            registers: [0; DEVICES],
            rng: Random::new(!seed),
            request: None,
        }
    }

    fn device(address: u32) -> Option<usize> {
        let n = address.checked_sub(DEVICE)? as usize / 2;
        (n < DEVICES - 1).then_some(n)
    }
}

impl Words for Small {
    fn words(&self) -> &[u16] {
        &self.words
    }

    fn mark(&mut self, request: &Request) -> Mark {
        let first = DEVICE as u16 & 0o17777;
        let n = request.address.wrapping_sub(first) / 2;
        let effect = n == 0 && request.kind == Kind::Read || n == 1 && request.kind == Kind::Write;
        match self.rng.below(8) {
            _ if usize::from(n) >= DEVICES => Mark::Refuse,
            0 => Mark::Refuse,
            1 | 2 => Mark::Stops,
            _ if effect => Mark::Stops,
            _ => Mark::Quiet,
        }
    }
}

impl Bus for Small {
    fn read(&mut self, address: u32) -> Option<u16> {
        if let Some(n) = Self::device(address) {
            let word = self.registers[n];
            if n == 0 {
                self.registers[n] = word.wrapping_add(1);
            }
            return Some(word);
        }
        self.words.get(address as usize / 2).copied()
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        if let Some(n) = Self::device(address) {
            self.registers[n] = word;
            if n == 1 {
                self.request = Some((4 | (word >> 6 & 3) as u8, 4 * (word & 0o77)));
            }
            return Some(());
        }
        *self.words.get_mut(address as usize / 2)? = word;
        Some(())
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        let old = match Self::device(address) {
            Some(n) => self.registers[n],
            None => *self.words.get(address as usize / 2)?,
        };
        let mut bytes = old.to_le_bytes();
        bytes[address as usize & 1] = byte;
        self.write(address & !1, u16::from_le_bytes(bytes))
    }

    fn request(&self) -> u8 {
        self.request.map_or(0, |r| r.0)
    }

    fn acknowledge(&mut self, _level: u8) -> u16 {
        self.request.take().map_or(0, |r| r.1)
    }

    fn reset(&mut self) {}
}

impl Words for Unibus {
    fn words(&self) -> &[u16] {
        self.memory.words()
    }

    fn mark(&mut self, request: &Request) -> Mark {
        let address = IO_PAGE | u32::from(request.address);
        let Some(n) = Changed::entry(address) else {
            return Mark::Refuse;
        };
        let cell = self.cell(n);
        let marks = &MARKS[n];
        match request.kind {
            Kind::Read if marks.early_read => Mark::Stops,
            Kind::Read if marks.quiet_read => Mark::Quiet,
            Kind::Write if cell.posts && cell.post_stops => Mark::Stops,
            Kind::Write if cell.posts => Mark::Quiet,
            _ => Mark::Refuse,
        }
    }
}

/// The bus of a machine, with a record of what the instructions do with it.
pub struct Watched<'a, B> {
    pub bus: &'a mut B,
    pub stores: Vec<Store>,
    /// The accesses of the last instruction to registers that the core does not have, with the
    /// word that a read gives. The core must ask for the same ones.
    pub accesses: VecDeque<(Request, Option<u16>)>,
    /// The instruction ended with an error, or it used an address after the memory. The Unibus
    /// map can bring this address back to the memory, and the core leaves this to the PS.
    error: bool,
    /// It wrote a byte of a register of a page. The core leaves this to the PS.
    page_byte: bool,
    /// It used a register of the memory management. This has no trap, also if the page has one,
    /// but the core leaves each access to such a page to the PS.
    unit: bool,
    /// The pages whose registers a program wrote, a bit for each, in the order of the core.
    pub pages: u64,
    /// The last address of the I/O page.
    pub device: Option<u32>,
    /// The instructions of the core have no interrupt between them, if it tells none.
    quiet: bool,
    vector: Option<u16>,
    /// The references of the last instruction or interrupt: the even physical address, and true for a write.
    pub references: Vec<(u32, bool)>,
}

/// The processor of a page register: the core has the PS and these.
fn is_page_register(address: u32) -> bool {
    matches!(address >> 6, 0o177_722 | 0o177_723 | 0o177_776)
}

impl<B> Watched<'_, B> {
    /// The core gives MMR0 to MMR2 to most instructions itself. If the core asks for `next` or for
    /// nothing, the reads of them that come before it are right, because the record of the
    /// instruction has their words.
    pub fn skip_own(&mut self, next: Option<&Request>) {
        let own = |a: &(Request, Option<u16>)| {
            let mmr = (MMR0 as u16 & 0o17776)..=(MMR2 as u16 & 0o17776);
            a.0.kind == Kind::Read && mmr.contains(&a.0.address)
        };
        let asks =
            |a: &(Request, _)| next.is_some_and(|n| n.address == a.0.address && n.kind == a.0.kind);
        while self.accesses.front().is_some_and(|a| own(a) && !asks(a)) {
            self.accesses.pop_front();
        }
    }
}

impl<B: Words> Watched<'_, B> {
    /// Returns true for an address of the memory.
    fn look(&self, address: u32) -> bool {
        (address as usize) < 2 * self.bus.words().len()
    }

    /// `address` can be odd for one byte.
    fn log(&mut self, kind: Kind, address: u32, word: u16, bytes: u8, answer: Option<u16>) {
        self.device = Some(address);
        self.unit |= is_page_register(address) || matches!(address & !1, MMR0..=MMR2 | MMR3);
        let to_mmr0 =
            kind == Kind::Write && address & !1 == MMR0 && bytes == 3 && bench::plain(word);
        if address & !1 == PS || is_page_register(address) || to_mmr0 {
            if kind == Kind::Write && is_page_register(address) {
                let modes = PAGES.iter().zip([0, 16, 32, 48]);
                for (first, mode) in modes.filter_map(|(p, n)| Some(((*p)?, n))) {
                    if (first..first + 0o100).contains(&address) {
                        self.pages |= 1 << (mode + (address - first) / 2 % 16);
                    }
                }
                self.page_byte |= bytes != 3;
            }
            return;
        }
        let request = Request {
            kind,
            address: address as u16 & 0o17776,
            word,
            bytes,
        };
        self.accesses.push_back((request, answer));
    }
}

impl<B: Words> Bus for Watched<'_, B> {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.references.push((address & !1, false));
        self.fetch(address)
    }

    /// This is no reference for a debugger.
    fn fetch(&mut self, address: u32) -> Option<u16> {
        let answer = self.bus.read(address);
        if address >= IO_PAGE {
            self.log(Kind::Read, address, 0, 0, answer);
        } else if !self.look(address) {
            self.error = true;
        }
        answer
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        self.references.push((address & !1, true));
        let answer = self.bus.write(address, word);
        if self.look(address) {
            self.stores.push((address, word, 3));
        } else if address >= IO_PAGE {
            self.log(Kind::Write, address, word, 3, answer.map(|()| 0));
        } else {
            self.error = true;
        }
        answer
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        self.references.push((address & !1, true));
        let answer = self.bus.write_byte(address, byte);
        let odd = address & 1;
        let word = u16::from(byte) << (8 * odd);
        if self.look(address) {
            self.stores.push((address & !1, word, 1 << odd));
        } else if address >= IO_PAGE {
            self.log(Kind::Write, address, word, 1 << odd, answer.map(|()| 0));
        } else {
            self.error = true;
        }
        answer
    }

    fn request(&self) -> u8 {
        // One interrupt at a time.
        if self.quiet || self.vector.is_some() {
            0
        } else {
            self.bus.request()
        }
    }

    fn acknowledge(&mut self, level: u8) -> u16 {
        let vector = self.bus.acknowledge(level);
        self.vector = Some(vector);
        vector
    }

    fn reset(&mut self) {
        self.bus.reset();
    }

    fn unibus_map(&mut self, on: bool) {
        self.bus.unibus_map(on);
    }

    fn internal_read(&mut self, address: u32, word: u16) {
        self.references.push((address & !1, false));
        self.log(Kind::Read, address, 0, 0, Some(word));
    }

    fn internal_write(&mut self, address: u32, word: u16, mask: u16) {
        self.references.push((address & !1, true));
        let bytes = u8::from(mask & 0o377 != 0) | u8::from(mask >> 8 != 0) << 1;
        self.log(Kind::Write, address, word & mask, bytes, Some(0));
    }

    fn error(&mut self) {
        self.error = true;
    }
}

pub struct Machine<'a, B> {
    pub cpu: &'a mut Cpu,
    pub memory: Watched<'a, B>,
    /// The core has the same ones.
    pub marks: Marks,
    /// The core must not do the last instruction or interrupt, because of [`Machine::marks`].
    pub due: bool,
    /// The physical addresses of the copies of the program.
    copies: Vec<u32>,
    /// The last step used a page with a trap.
    trapped: bool,
    /// Its instruction.
    pc: u16,
}

impl<'a, B: Words> Machine<'a, B> {
    pub fn new(cpu: &'a mut Cpu, bus: &'a mut B) -> Self {
        Self {
            cpu,
            memory: Watched {
                bus,
                stores: Vec::new(),
                accesses: VecDeque::new(),
                error: false,
                page_byte: false,
                unit: false,
                pages: 0,
                device: None,
                quiet: true,
                vector: None,
                references: Vec::new(),
            },
            marks: Marks::default(),
            due: false,
            copies: Vec::new(),
            trapped: false,
            pc: 0,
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
    pub fn core_can(&self) -> bool {
        // `kb11-core-soft` does an interrupt of a device and one of the program in one step, and the core does not. The test
        // of the driver (kb11-core-pl) has these.
        self.cpu.core_can() && self.cpu.program_level() == 0
    }

    /// The descriptor of page `n`, in the order of the core.
    pub fn descriptor(&mut self, n: u32) -> Option<u16> {
        let first = PAGES[n as usize >> 4]?;
        Some(self.register(first + 2 * (n & 0o17)))
    }

    /// Does one instruction, without an interrupt before it.
    pub fn step(&mut self) {
        self.memory.accesses.clear();
        (self.memory.error, self.memory.page_byte) = (false, false);
        self.memory.unit = false;
        self.memory.device = None;
        self.cpu.trap_page();
        self.pc = self.cpu.registers()[7];
        let word = self.word();
        self.memory.references.clear();
        self.cpu.step(&mut self.memory);
        self.trapped = self.cpu.trap_page();
        let broken = self.marks.breaks.contains(&Some(self.pc));
        self.due = broken || self.watched(word);
    }

    /// The last instruction, or an interrupt without a `word`, has a reference to a watched word.
    fn watched(&mut self, word: Option<u16>) -> bool {
        if word.is_some_and(only_writes) {
            // The core does not read the operand of CLR and SXT.
            let written = self.memory.references.iter().find(|r| r.1).map(|r| r.0);
            let read = |r: &(u32, bool)| Some(r.0) == written && !r.1;
            let read = self.memory.references.iter().rposition(read);
            read.map(|n| self.memory.references.remove(n));
        }
        let references = &self.memory.references;
        references
            .iter()
            .any(|&(at, write)| self.marks.watched(at, write))
    }

    /// The core can leave this instruction to the PS for a watched word, and the PS then finds no hit: the instruction
    /// changes its own number. The core reads that word as data, and for `kb11-core-soft` it is a fetch.
    pub fn changes_watched_number(&self, word: Option<u16>) -> bool {
        let references = &self.memory.references;
        word.is_some_and(|w| w & 0o77 == 0o27)
            && references
                .iter()
                .any(|&(at, write)| write && self.marks.watched(at, false))
    }

    /// Does the traps and interrupts that wait, and then one instruction.
    pub fn step_alone(&mut self) {
        (self.memory.quiet, self.memory.vector) = (false, None);
        self.step();
        self.memory.quiet = true;
    }

    /// An interrupt must come before the next instruction.
    pub fn interrupt_is_due(&self) -> bool {
        let priority = (self.cpu.ps() >> 5 & 7) as u8;
        self.memory.bus.request() > priority && !self.cpu.core_state().hold
    }

    /// Takes one interrupt.
    pub fn interrupt(&mut self) {
        self.memory.accesses.clear();
        (self.memory.error, self.memory.device) = (false, None);
        (self.memory.quiet, self.memory.vector) = (false, None);
        self.cpu.trap_page();
        self.memory.references.clear();
        self.cpu.service(&mut self.memory);
        self.trapped = self.cpu.trap_page();
        self.memory.quiet = true;
    }

    /// The instruction at the PC. There is none in the I/O page.
    pub fn word(&mut self) -> Option<u16> {
        let pc = self.cpu.registers()[7];
        let at = self.code_page(pc) + u32::from(pc & 0o17777);
        let io_page = match self.cpu.mapping() {
            Mapping::Bits16 => at >= 0o160_000,
            Mapping::Bits18 => at & 0o777_777 >= 0o760_000,
            Mapping::Bits22 => at >= 0o17_760_000,
        };
        let word = self.memory.bus.words().get(at as usize / 2).copied();
        word.filter(|_| !io_page)
    }

    /// If the core had a reason to leave the last step to the PS. `word` is None for an
    /// interrupt. The reason is an instruction that the core does not have, an error, a trap
    /// that waits, or an access to a register that the core does only to the memory.
    pub fn for_the_ps(&mut self, word: Option<u16>) -> bool {
        let memory = word.is_none_or(only_memory);
        // An exception of the floating point, with the trap or without it.
        if self.cpu.fpp.status & 0o100000 != 0
            && self.cpu.fpp.address == self.pc
            && word.is_some_and(|w| w >= 0o170000)
        {
            return true;
        }
        // A push of the floating point on the kernel stack with a word at 177776. The core looks at
        // each word for the red zone, and the processor only at the first one.
        if word.is_some_and(|w| w >= 0o170000 && matches!(w & 0o77, 0o16 | 0o26 | 0o46))
            && self.cpu.ps() >> 14 == 0
            && self.cpu.registers()[6].wrapping_add(8) < 16
        {
            return true;
        }
        // LDFPS that turns the maintenance mode on.
        if word.is_some_and(|w| w & !0o77 == 0o170100) && self.cpu.fpp.status & 0o20 != 0 {
            return true;
        }
        word.is_some_and(is_for_the_ps)
            || self.memory.error
            || self.memory.page_byte
            || self.memory.unit
                && (0..64).any(|n| {
                    self.descriptor(n)
                        .is_some_and(|d| matches!(d & 7, 1 | 4 | 5))
                })
            || memory && self.memory.device.is_some()
            || !self.core_can()
            || self.trapped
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

    /// The PDR and the PAR of page `n`, in the order of the core.
    pub fn page(&mut self, n: u32) -> u32 {
        let (rule, base) = match self.descriptor(n) {
            Some(d) => {
                let base = PAGES[n as usize >> 4].map_or(0, |p| p + 0o40 + 2 * (n & 0o17));
                (d & !0o100, self.register(base))
            }
            // Nothing permits an access in the mode 2.
            None if n & 8 != 0 => (0, 0),
            None if n & 7 == 7 => (0o77406, 0o177600),
            None => (0o77406, (n & 7) as u16 * 0o200),
        };
        u32::from(rule) << 16 | u32::from(base)
    }

    /// Gives the state to the core.
    pub fn give(&mut self, bench: &mut Bench) -> R<()> {
        bench.clear_new_pages()?;
        let written = self.written();
        bench.set(bench::WRITTEN, written as u32)?;
        bench.set(bench::WRITTEN + 1, (written >> 32) as u32)?;
        let two = |low: u16, high: u16| u32::from(high) << 16 | u32::from(low);
        let all = self.cpu.all_registers();
        for (k, r) in (bench::REGISTERS..).zip(all.as_chunks::<2>().0) {
            bench.set(k, two(r[0], r[1]))?;
        }
        bench.set(
            bench::PS_AND_PC,
            two(self.cpu.ps(), self.cpu.registers()[7]),
        )?;
        bench.set_floating(self.cpu.fpp.status, &self.cpu.fpp.ac)?;
        for n in 0..64 {
            let page = self.page(n);
            bench.set(bench::PAGES + n, page)?;
        }
        let modes = self.modes();
        bench.set(bench::MODES, modes)?;
        let top = self.memory.bus.words().len() as u32 / 32;
        let limit = self.register(STACK_LIMIT).saturating_add(0o400);
        bench.set(bench::LIMITS, u32::from(limit) << 16 | top)
    }

    /// The word [`bench::MODES`].
    pub fn modes(&mut self) -> u32 {
        let mmr3 = u32::from(self.register(MMR3));
        let mmr0 = self.register(MMR0);
        modes::WIDE.of(mmr3 >> 4 & 1)
            | modes::RELOCATE.of(u32::from(mmr0 & 1))
            | modes::PAGE_TRAPS.of(u32::from(mmr0 >> 9 & 1))
            | modes::MMR0_PLAIN.of(u32::from(bench::plain(mmr0)))
            | modes::AFTER_SPL.of(u32::from(self.cpu.core_state().hold))
            | modes::SPACES.of(mmr3 & 7)
    }
}

impl Machine<'_, Small> {
    /// Random pages. All modes have the program in the pages 0 and 1, but in one of some
    /// copies of it.
    pub fn relocate(&mut self, rng: &mut Random) {
        let bytes = u32::from(PROGRAM);
        let program: Vec<u16> = self.memory.bus.words[..bytes as usize / 2].to_vec();
        let wide = rng.one_in(2);
        let copies: Vec<u32> = (0..1 + rng.below(3))
            .map(|k| bytes + 2 * bytes * k as u32 + 64 * rng.below(0o200) as u32)
            .collect();
        for (k, &at) in copies.iter().enumerate() {
            let copy = &mut self.memory.bus.words[at as usize / 2..][..program.len()];
            copy.copy_from_slice(&program);
            // The copies have other numbers in MOV #N,Rn, so that a fetch from the wrong
            // one gives another result.
            for n in 1..copy.len() {
                if program[n - 1] & 0o177770 == 0o012700 {
                    copy[n] = program[n].wrapping_add(2 * k as u16);
                }
            }
            let bases = &mut copy[usize::from(program::BASES / 2)..];
            for (n, base) in bases[..usize::from(2 * program::COPIES)]
                .iter_mut()
                .enumerate()
            {
                let page = n as u32 / u32::from(program::COPIES);
                *base = ((copies[n % copies.len()] + 0o20000 * page) / 64) as u16;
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
                } else if n % 8 == 7 && rng.one_in(2) {
                    // The I/O page.
                    (0o17_760_000 / 64, 0o77406)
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
