//! UDA50, the controller of the MSCP disks ("UP": Storage System Unibus Port Description,
//! AA-L621A-TK; "MSCP": MSCP Basic Disk Functions Manual, AA-L619A-TK, version 1.2).
//!
//! The program gives commands to the controller in a ring of descriptors in the memory, and gets
//! an end message for each one in a second ring. The two registers serve only for the
//! initialization, for errors, and to tell that a command is in the ring.
//!
//! Not as the hardware:
//!
//! - A command takes no time: after a read of IP, the controller does all commands in the ring, in their
//!   order, and gives their end messages before the next instruction. So a program that looks into the
//!   response ring after this read needs no interrupt. The instruction with the read itself never sees
//!   a change of the memory.
//! - The interrupt for a response comes 20 ms later, and only if the program has not taken all
//!   responses then. A program without other work does not see this time. If the controller needs a
//!   place in the response ring, the interrupt comes at once.
//! - Each of the first steps of the initialization takes 0.1 ms.
//! - The port has no enhanced diagnostics (DI is 0 in step 1): no wrap mode, and no test of the
//!   polling and of the purge (UP, 9.2.1).
//! - There are no error log messages, and no "last fail" message. The flags for them have no effect.
//! - A disk has no bad blocks, and no blocks to replace them: the unit has no Replacement and
//!   Caching Table. So REPLACE is always an error.
//! - The modifier Force Error is an error. The compare pass of READ and WRITE always succeeds.
//! - The host access timeout never ends.

use std::fs::File;
use std::os::unix::fs::FileExt;

use crate::devregs::uda50::{IP, sa};
use crate::{Memory, load_words, read_image, store_words};

/// The units: the controller has four connectors for disks.
pub const UNITS: usize = 4;

const BLOCK: usize = 512;
/// The bytes of a message: the longest end message (MSCP, table A-7).
const TEXT: usize = 48;
/// The bytes of a transfer that are in the process at once.
const PIECE: usize = 1 << 16;
/// The credits of the first response. This is a choice: the largest number in the field (UP, 4.1.3).
const CREDITS: u16 = 15;
/// The controller timeout in seconds. This is a choice: no command needs more.
const TIMEOUT: u16 = 60;
/// Step 4: the version of the microcode, which is a choice.
const VERSION: u16 = 1;
/// The class and the model of the controller, and the class of a disk (MSCP, tables C-1 and C-2).
const CONTROLLER: u16 = 1 << 8 | 2;
const DISK: u16 = 2 << 8;

/// The bits of the high word of a descriptor (UP, 4.1.2).
const OWN: u16 = 0o100000;
const FLAG: u16 = 0o40000;
/// The bits 17 and 16 of an address.
const HIGH: u16 = 3;

/// The fatal errors of the port (UP, chapter 7), in decimal as there.
mod fatal {
    pub const PACKET_READ: u16 = 1;
    pub const PACKET_WRITE: u16 = 2;
    pub const RING_READ: u16 = 6;
    pub const RING_WRITE: u16 = 7;
    pub const CONNECTION: u16 = 14;
    pub const INTERRUPT_WRITE: u16 = 15;
}

/// The opcodes (MSCP, table A-1).
mod opcode {
    pub const ABORT: u8 = 0o1;
    pub const GET_COMMAND_STATUS: u8 = 0o2;
    pub const GET_UNIT_STATUS: u8 = 0o3;
    pub const SET_CONTROLLER: u8 = 0o4;
    pub const AVAILABLE: u8 = 0o10;
    pub const ONLINE: u8 = 0o11;
    pub const SET_UNIT: u8 = 0o12;
    pub const ACCESS_PATHS: u8 = 0o13;
    pub const ACCESS: u8 = 0o20;
    pub const ERASE: u8 = 0o22;
    pub const REPLACE: u8 = 0o24;
    pub const COMPARE: u8 = 0o40;
    pub const READ: u8 = 0o41;
    pub const WRITE: u8 = 0o42;
    /// The attention message AVAILABLE.
    pub const ATTENTION: u8 = 0o100;
    /// An end message.
    pub const END: u8 = 0o200;
}

/// The offsets in a message (MSCP, tables A-6 and A-7).
mod at {
    pub const UNIT: usize = 4;
    pub const OPCODE: usize = 8;
    /// The modifiers of a command, and the status of an end message.
    pub const STATUS: usize = 10;
    pub const COUNT: usize = 12;
    pub const BUFFER: usize = 16;
    pub const BLOCK: usize = 28;
    pub const REFERENCE: usize = 12;
    pub const VERSION: usize = 12;
    pub const CONTROLLER_FLAGS: usize = 14;
    pub const TIMEOUT: usize = 16;
    pub const CONTROLLER_MODEL: usize = 26;
    pub const MULTI_UNIT: usize = 12;
    pub const UNIT_FLAGS: usize = 14;
    pub const UNIT_NUMBER: usize = 20;
    pub const UNIT_MODEL: usize = 26;
    pub const MEDIA: usize = 28;
    pub const SHADOW: usize = 32;
    pub const TRACK: usize = 36;
    pub const GROUP: usize = 38;
    pub const CYLINDER: usize = 40;
    pub const SIZE: usize = 36;
}

/// The modifiers of commands, and the flags (MSCP, tables A-2, A-4 and A-5).
const FORCE_ERROR: u16 = 0o10000;
const NEXT_UNIT: u16 = 1;
const SET_PROTECT: u16 = 4;
/// Attention messages, and the three kinds of error log messages.
const ATTENTION: u16 = 0o200;
const HOST_FLAGS: u16 = 0o360;
const COMPARES: u16 = 3;
const PROTECT_SOFTWARE: u16 = 0o10000;
const PROTECT_HARDWARE: u16 = 0o20000;

/// The status codes with their sub-codes (MSCP, tables B-1 to B-3).
mod status {
    pub const SUCCESS: u16 = 0;
    pub const ALREADY_ONLINE: u16 = 0o400;
    pub const INVALID: u16 = 1;
    pub const OFFLINE: u16 = 3;
    pub const AVAILABLE: u16 = 4;
    pub const PROTECTED_SOFTWARE: u16 = 0o10006;
    pub const PROTECTED_HARDWARE: u16 = 0o20006;
    pub const COMPARE: u16 = 7;
    pub const DATA: u16 = 0o350;
    pub const ODD_ADDRESS: u16 = 0o51;
    pub const ODD_COUNT: u16 = 0o111;
    pub const NO_MEMORY: u16 = 0o151;
    pub const DRIVE: u16 = 0o353;

    /// The field at this offset is not valid.
    pub const fn invalid(at: usize) -> u16 {
        (at as u16) << 8 | INVALID
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveType {
    Rd53,
    Ra92,
}

/// What a drive tells about itself.
struct Shape {
    /// The model in the unit identifier **[emulator]** (SIMH 87eb7d5e, PDP11/pdp11_rq.c).
    model: u16,
    media: u32,
    blocks: u32,
    sectors: u16,
    tracks: u16,
}

/// The identifier of a medium: five letters of 5 bits, and a number (MSCP, 4.17).
const fn media(letters: [u8; 5], number: u32) -> u32 {
    let (mut id, mut n) = (0, 0);
    while n < letters.len() {
        // A is 1, and a space is 0.
        id = id << 5 | (letters[n] & 0o37) as u32;
        n += 1;
    }
    id << 7 | number
}

impl DriveType {
    pub const ALL: [Self; 2] = [Self::Rd53, Self::Ra92];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Rd53 => "rd53",
            Self::Ra92 => "ra92",
        }
    }

    const fn shape(self) -> Shape {
        match self {
            // As /etc/disktab of 2.11BSD. A real RD53 is on another MSCP controller.
            Self::Rd53 => Shape {
                model: 9,
                media: media(*b"DURD ", 53),
                blocks: 138_672,
                sectors: 17,
                tracks: 8,
            },
            // RA90/RA92 Disk Drive Service Manual, EK-ORA90-SV-003, table 1-1: 3099 cylinders
            // for the user.
            Self::Ra92 => Shape {
                model: 29,
                media: media(*b"DURA ", 92),
                blocks: 3099 * 13 * 73,
                sectors: 73,
                tracks: 13,
            },
        }
    }

    /// The size of a full image. A shorter one has words of 0 after its end.
    pub const fn image_bytes(self) -> u64 {
        self.shape().blocks as u64 * BLOCK as u64
    }
}

struct Unit {
    kind: DriveType,
    file: File,
    read_only: bool,
    online: bool,
    /// The flags that the program can set.
    flags: u16,
    /// The program does not know yet that the unit is available.
    news: bool,
}

/// A message without the four bytes before it.
struct Message([u8; TEXT]);

impl Message {
    fn word(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.0[at], self.0[at + 1]])
    }

    fn long(&self, at: usize) -> u32 {
        u32::from(self.word(at + 2)) << 16 | u32::from(self.word(at))
    }

    fn set(&mut self, at: usize, word: u16) {
        self.0[at..][..2].copy_from_slice(&word.to_le_bytes());
    }

    fn set_long(&mut self, at: usize, long: u32) {
        self.set(at, long as u16);
        self.set(at + 2, (long >> 16) as u16);
    }
}

/// A ring of descriptors. The port does its work in this order: it takes the current descriptor
/// if it owns it, and gives it back.
#[derive(Clone, Copy, Default)]
struct Ring {
    base: u32,
    entries: u16,
    current: u16,
}

impl Ring {
    fn place(&self, entry: u16) -> u32 {
        self.base + 4 * u32::from(entry)
    }

    /// True if the port owns the descriptor before the current one. The host fills the descriptors in
    /// their order, so then the port owns all.
    fn is_back(&self, memory: &mut impl Memory) -> Result<bool, u16> {
        let before = (self.current + self.entries - 1) % self.entries;
        let [high] = load_words(memory, self.place(before) + 2).ok_or(fatal::RING_READ)?;
        Ok(high & OWN != 0)
    }

    /// The current descriptor if the port owns it: the address of the message and the high word.
    fn take(&self, memory: &mut impl Memory) -> Result<Option<(u32, u16)>, u16> {
        let [low, high] = load_words(memory, self.place(self.current)).ok_or(fatal::RING_READ)?;
        let address = u32::from(high & HIGH) << 16 | u32::from(low & !1);
        Ok((high & OWN != 0).then_some((address, high)))
    }

    /// Gives the current descriptor back to the host. True if the host asked for an interrupt at a
    /// transition of the ring, and this is one: before it, the port owned all descriptors.
    fn give(&mut self, memory: &mut impl Memory, high: u16) -> Result<bool, u16> {
        let all = high & FLAG != 0 && self.is_back(memory)?;
        let place = self.place(self.current) + 2;
        store_words(memory, place, &[high & !OWN | FLAG]).ok_or(fatal::RING_WRITE)?;
        self.current = (self.current + 1) % self.entries;
        Ok(all)
    }
}

/// What the controller does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The work before step 1.
    Starts,
    /// The step that SA shows. With a word, the host answered, and the controller works.
    Step(u8, Option<u16>),
    Runs,
    /// SA has a fatal error.
    Stopped,
}

/// What the controller did, for the lamps of a front panel. An INIT does not change it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// All work: a step of the initialization, a command, an attention message.
    pub all: u32,
    pub reads: u32,
    pub writes: u32,
    /// The interrupts that the processor took.
    pub interrupts: u32,
    /// The commands that each unit did.
    pub units: [u32; UNITS],
}

impl Counts {
    fn add(count: &mut u32) {
        *count = count.wrapping_add(1);
    }
}

pub struct Uda50 {
    /// The units of the time in one second.
    second: u64,
    state: State,
    sa: u16,
    /// The time of the next work.
    work_at: Option<u64>,
    /// The time of the interrupt for the responses.
    interrupt_at: Option<u64>,
    /// The word of the host in step 1.
    first: u16,
    /// The host wants purge interrupts, so the communications area has two words more.
    purges: bool,
    commands: Ring,
    responses: Ring,
    /// The first response gives the credits.
    answered: bool,
    /// The controller flags of the host.
    flags: u16,
    units: [Option<Unit>; UNITS],
    /// Room for a transfer. It has no meaning between two of them.
    data: Vec<u8>,
    /// The request for an interrupt. The program chose the [`Uda50::vector`].
    pub irq: bool,
    pub counts: Counts,
}

impl Uda50 {
    /// `second` is the number of the units of time in one second.
    pub fn new(second: u64) -> Self {
        Self {
            second,
            state: State::Starts,
            sa: 0,
            work_at: Some(0),
            interrupt_at: None,
            first: 0,
            purges: false,
            commands: Ring::default(),
            responses: Ring::default(),
            answered: false,
            flags: 0,
            units: [const { None }; UNITS],
            data: Vec::new(),
            irq: false,
            counts: Counts::default(),
        }
    }

    /// The time of a step of the initialization, and of a second look for a place in the response ring.
    fn step(&self) -> u64 {
        self.second / 10_000
    }

    /// The time in which a program can take a response without an interrupt. This is a choice: longer
    /// than the usual time to the next command. Then that one can replace the interrupt.
    fn patience(&self) -> u64 {
        self.second / 50
    }

    /// INIT, and a write of IP: the initialization starts again, and the units go offline.
    pub fn reset(&mut self, now: u64) {
        let units = std::mem::take(&mut self.units);
        let data = std::mem::take(&mut self.data);
        *self = Self {
            work_at: Some(now + self.step()),
            units,
            data,
            counts: self.counts,
            ..Self::new(self.second)
        };
        self.disconnect();
    }

    /// The host has no connection to the units.
    fn disconnect(&mut self) {
        for unit in self.units.iter_mut().flatten() {
            unit.online = false;
            unit.news = false;
        }
    }

    pub fn attach(
        &mut self,
        unit: usize,
        kind: DriveType,
        file: File,
        read_only: bool,
        now: u64,
    ) -> Result<(), String> {
        let place = self
            .units
            .get_mut(unit)
            .ok_or("the units of the UDA50 are 0 to 3")?;
        // The program hears of a disk that comes while it runs (MSCP, 6.21).
        let news = self.state == State::Runs && self.flags & ATTENTION != 0;
        *place = Some(Unit {
            kind,
            file,
            read_only,
            online: false,
            flags: 0,
            news,
        });
        if news {
            self.work(now);
        }
        Ok(())
    }

    pub fn detach(&mut self, unit: usize) {
        if let Some(unit) = self.units.get_mut(unit) {
            *unit = None;
        }
    }

    pub fn has(&self, unit: usize) -> bool {
        self.units.get(unit).is_some_and(Option::is_some)
    }

    /// The first block of a disk, for a start of the system.
    pub fn boot_block(&self, unit: usize) -> Result<[u8; BLOCK], String> {
        let unit = self.units.get(unit).and_then(Option::as_ref);
        let mut block = [0; BLOCK];
        read_image(&unit.ok_or("no disk")?.file, 0, &mut block).map_err(|e| e.to_string())?;
        Ok(block)
    }

    pub fn vector(&self) -> u16 {
        (self.first & sa::VECTOR) * 4
    }

    pub fn acknowledge(&mut self) {
        self.irq = false;
        Counts::add(&mut self.counts.interrupts);
    }

    // ---- The registers -------------------------------------------------------------------

    /// The word of a read, which [`Uda50::read`] also gives.
    pub fn peek(&self, offset: u32) -> u16 {
        if offset == IP { 0 } else { self.sa }
    }

    /// A read of IP tells the controller that commands are in the ring.
    pub fn read(&mut self, offset: u32, now: u64) -> u16 {
        if offset == IP && self.state == State::Runs {
            self.work_at = Some(now + 1);
        }
        self.peek(offset)
    }

    pub fn write(&mut self, offset: u32, word: u16, now: u64) {
        if offset == IP {
            self.reset(now);
            Counts::add(&mut self.counts.all);
            return;
        }
        let State::Step(step, None) = self.state else {
            return;
        };
        match step {
            1 if word & sa::ONE == 0 => {}
            // Step 4 needs only some microseconds (UP, 9.2.1): a program can read IP directly after
            // this write.
            4 if word & sa::GO != 0 => {
                self.state = State::Runs;
                self.sa = 0;
            }
            4 => {}
            _ => {
                self.state = State::Step(step, Some(word));
                self.work(now);
            }
        }
    }

    fn work(&mut self, now: u64) {
        self.work_at.get_or_insert(now + self.step());
    }

    // ---- The time ------------------------------------------------------------------------

    pub fn next(&self) -> u64 {
        let times = [self.work_at, self.interrupt_at];
        times.into_iter().flatten().min().unwrap_or(u64::MAX)
    }

    pub fn event(&mut self, now: u64, memory: &mut impl Memory) {
        if self.interrupt_at.is_some_and(|t| now >= t) {
            self.interrupt_at = None;
            let result = self.remind(memory);
            self.check(result);
        }
        if self.work_at.is_none_or(|t| now < t) {
            return;
        }
        self.work_at = None;
        let result = match self.state {
            State::Starts => {
                self.show(1, sa::S1);
                Ok(())
            }
            State::Step(step, Some(word)) => self.initialize(step, word, memory),
            State::Runs => self.poll(now, memory),
            State::Step(_, None) | State::Stopped => Ok(()),
        };
        self.check(result);
    }

    /// A fatal error stops the controller.
    fn check(&mut self, result: Result<(), u16>) {
        if let Err(code) = result {
            self.state = State::Stopped;
            (self.work_at, self.interrupt_at) = (None, None);
            self.sa = sa::ER | code;
            self.disconnect();
        }
    }

    fn show(&mut self, step: u8, word: u16) {
        self.state = State::Step(step, None);
        self.sa = word;
    }

    /// The end of one of the first three steps, with the word of the host (UP, 9.2).
    fn initialize(&mut self, step: u8, word: u16, memory: &mut impl Memory) -> Result<(), u16> {
        Counts::add(&mut self.counts.all);
        match step {
            1 => {
                self.first = word;
                self.show(2, sa::S2 | word >> 8);
            }
            2 => {
                self.purges = word & sa::PI != 0;
                self.responses.base = u32::from(word & !1);
                self.show(3, sa::S3 | self.first & (sa::IE | sa::VECTOR));
            }
            _ => {
                let base = u32::from(word & HIGH) << 16 | self.responses.base;
                let entries = |field: u16, lsb: u32| 1 << ((self.first & field) >> lsb);
                let ring = |base, entries| Ring {
                    base,
                    entries,
                    current: 0,
                };
                self.responses = ring(base, entries(sa::RESPONSES, sa::RESPONSES_LSB));
                let commands = base + 4 * u32::from(self.responses.entries);
                self.commands = ring(commands, entries(sa::COMMANDS, sa::COMMANDS_LSB));
                let header = if self.purges { 4 } else { 2 };
                let words = header + 2 * (self.responses.entries + self.commands.entries);
                let area = base.wrapping_sub(2 * u32::from(header));
                store_words(memory, area, &vec![0; words.into()]).ok_or(fatal::RING_WRITE)?;
                self.show(4, sa::S4 | (CONTROLLER & 0o17) << 4 | VERSION);
            }
        }
        self.irq |= self.first & sa::IE != 0 && self.vector() != 0;
        Ok(())
    }

    /// Does all commands, and sends all attention messages.
    fn poll(&mut self, now: u64, memory: &mut impl Memory) -> Result<(), u16> {
        self.work_at = None;
        while self.message(now, memory)? {}
        Ok(())
    }

    /// Does one command, or sends one attention message. False: there is no more work now.
    fn message(&mut self, now: u64, memory: &mut impl Memory) -> Result<bool, u16> {
        let news = |unit: &Option<Unit>| unit.as_ref().is_some_and(|u| u.news);
        let unit = self.units.iter().position(news);
        let command = match unit {
            Some(_) => None,
            None => self.commands.take(memory)?,
        };
        if unit.is_none() && command.is_none() {
            return Ok(false);
        }
        // The controller keeps no response, so it waits for a place. The program must take a
        // response first, so its interrupt does not wait.
        let Some((place, high)) = self.responses.take(memory)? else {
            if self.interrupt_at.take().is_some() {
                self.remind(memory)?;
            }
            self.work(now);
            return Ok(false);
        };
        Counts::add(&mut self.counts.all);
        let (message, credits) = match command {
            Some((address, high)) => {
                let (text, length) = fetch(memory, address)?;
                if self.commands.give(memory, high)? {
                    self.interrupt(memory, 4)?;
                }
                let first = !std::mem::replace(&mut self.answered, true);
                let credits = if first { CREDITS } else { 1 };
                (self.execute(&text, length, memory), credits)
            }
            None => (self.attention(unit.unwrap_or(0)), 0),
        };
        let mut bytes = [0; 4 + TEXT];
        bytes[..2].copy_from_slice(&(TEXT as u16).to_le_bytes());
        // The type of the message and its connection are 0.
        bytes[2..4].copy_from_slice(&credits.to_le_bytes());
        bytes[4..].copy_from_slice(&message.0);
        let words = bytes.len() / 2;
        if memory.store(place.wrapping_sub(4), 2, &bytes, words) != words {
            return Err(fatal::PACKET_WRITE);
        }
        if self.responses.give(memory, high)? {
            self.interrupt_at = Some(now + self.patience());
        }
        Ok(true)
    }

    /// The time for the interrupt of the responses.
    fn remind(&mut self, memory: &mut impl Memory) -> Result<(), u16> {
        match self.responses.is_back(memory)? {
            true => Ok(()),
            false => self.interrupt(memory, 2),
        }
    }

    /// The interrupt for a transition of a ring: a word before the rings tells which one.
    fn interrupt(&mut self, memory: &mut impl Memory, before: u32) -> Result<(), u16> {
        if self.vector() == 0 {
            return Ok(());
        }
        let place = self.responses.base.wrapping_sub(before);
        store_words(memory, place, &[1]).ok_or(fatal::INTERRUPT_WRITE)?;
        self.irq = true;
        Ok(())
    }

    // ---- The messages --------------------------------------------------------------------

    fn attention(&mut self, number: usize) -> Message {
        let mut m = Message([0; TEXT]);
        m.set(at::UNIT, number as u16);
        m.0[at::OPCODE] = opcode::ATTENTION;
        if let Some(unit) = &mut self.units[number] {
            unit.news = false;
            unit.describe(number, &mut m);
        }
        m
    }

    /// Does a command of `length` bytes. The result is its end message.
    fn execute(&mut self, c: &Message, length: usize, memory: &mut impl Memory) -> Message {
        let mut end = Message([0; TEXT]);
        end.0[..at::UNIT + 2].copy_from_slice(&c.0[..at::UNIT + 2]);
        let code = c.0[at::OPCODE];
        let shortest = match code {
            opcode::ABORT | opcode::GET_COMMAND_STATUS => at::REFERENCE + 4,
            opcode::SET_CONTROLLER | opcode::ONLINE | opcode::SET_UNIT => at::UNIT_FLAGS + 2,
            opcode::ACCESS..=opcode::WRITE => at::BLOCK + 4,
            _ => at::STATUS + 2,
        };
        // An error of the protocol has its own end message (MSCP, 6.19).
        let wrong = if length < shortest {
            Some(status::INVALID)
        } else {
            self.protocol(c)
        };
        if let Some(status) = wrong {
            end.0[at::OPCODE] = opcode::END;
            end.set(at::STATUS, status);
            return end;
        }
        end.0[at::OPCODE] = code | opcode::END;
        let number = usize::from(c.word(at::UNIT));
        let status = match code {
            opcode::ABORT | opcode::GET_COMMAND_STATUS => {
                // All commands before this one have ended.
                end.set_long(at::REFERENCE, c.long(at::REFERENCE));
                status::SUCCESS
            }
            opcode::SET_CONTROLLER => {
                self.flags = c.word(at::CONTROLLER_FLAGS) & HOST_FLAGS;
                end.set(at::CONTROLLER_FLAGS, self.flags);
                end.set(at::TIMEOUT, TIMEOUT);
                end.set(at::CONTROLLER_MODEL, CONTROLLER);
                status::SUCCESS
            }
            opcode::GET_UNIT_STATUS => self.unit_status(c, number, &mut end),
            _ => match self.units.get_mut(number).and_then(Option::as_mut) {
                None => status::OFFLINE,
                Some(unit) => {
                    let counts = &mut self.counts;
                    Counts::add(&mut counts.units[number]);
                    match code {
                        opcode::READ => Counts::add(&mut counts.reads),
                        opcode::WRITE => Counts::add(&mut counts.writes),
                        _ => {}
                    }
                    unit.execute(number, c, &mut end, &mut self.data, memory)
                }
            },
        };
        end.set(at::STATUS, status);
        end
    }

    /// An error of the protocol in a command that is long enough.
    fn protocol(&self, c: &Message) -> Option<u16> {
        match c.0[at::OPCODE] {
            opcode::SET_CONTROLLER if c.word(at::VERSION) != 0 => {
                Some(status::invalid(at::VERSION))
            }
            opcode::WRITE | opcode::ERASE if c.word(at::STATUS) & FORCE_ERROR != 0 => {
                Some(status::invalid(at::STATUS))
            }
            opcode::ABORT..=opcode::SET_CONTROLLER
            | opcode::AVAILABLE..=opcode::ACCESS_PATHS
            | opcode::ACCESS
            | opcode::ERASE
            | opcode::REPLACE
            | opcode::COMPARE..=opcode::WRITE => None,
            _ => Some(status::invalid(at::OPCODE)),
        }
    }

    fn unit_status(&self, c: &Message, mut number: usize, end: &mut Message) -> u16 {
        if c.word(at::STATUS) & NEXT_UNIT != 0 {
            number = (number..UNITS).find(|&n| self.has(n)).unwrap_or(0);
            end.set(at::UNIT, number as u16);
        }
        end.set(at::SHADOW, number as u16);
        let Some(unit) = self.units.get(number).and_then(Option::as_ref) else {
            return status::OFFLINE;
        };
        unit.describe(number, end);
        let shape = unit.kind.shape();
        end.set(at::TRACK, shape.sectors);
        end.set(at::GROUP, shape.tracks);
        end.set(at::CYLINDER, 1);
        unit.status()
    }
}

/// The command at `address`, and its length in bytes.
fn fetch(memory: &mut impl Memory, address: u32) -> Result<(Message, usize), u16> {
    let [length, info] = load_words(memory, address.wrapping_sub(4)).ok_or(fatal::PACKET_READ)?;
    if info >> 8 != 0 {
        return Err(fatal::CONNECTION);
    }
    let length = usize::from(length).min(TEXT);
    let mut text = Message([0; TEXT]);
    let words = length.div_ceil(2);
    if memory.load(address, 2, &mut text.0, words) != words {
        return Err(fatal::PACKET_READ);
    }
    Ok((text, length))
}

impl Unit {
    fn status(&self) -> u16 {
        if self.online {
            status::SUCCESS
        } else {
            status::AVAILABLE
        }
    }

    /// The fields that several messages have.
    fn describe(&self, number: usize, m: &mut Message) {
        let shape = self.kind.shape();
        let hardware = if self.read_only { PROTECT_HARDWARE } else { 0 };
        m.set(at::MULTI_UNIT, number as u16);
        m.set(at::UNIT_FLAGS, self.flags | hardware);
        m.set(at::UNIT_NUMBER, number as u16);
        m.set(at::UNIT_MODEL, DISK | shape.model);
        m.set_long(at::MEDIA, shape.media);
    }

    /// Does a command for this unit. The result is its status.
    fn execute(
        &mut self,
        number: usize,
        c: &Message,
        end: &mut Message,
        data: &mut Vec<u8>,
        memory: &mut impl Memory,
    ) -> u16 {
        let code = c.0[at::OPCODE];
        match code {
            opcode::AVAILABLE => {
                self.online = false;
                status::SUCCESS
            }
            opcode::ACCESS_PATHS => self.status(),
            opcode::ONLINE | opcode::SET_UNIT => {
                let again = code == opcode::ONLINE && self.online;
                if code == opcode::ONLINE && !self.online {
                    self.online = true;
                    self.flags = 0;
                }
                if self.online && !again {
                    let set = match c.word(at::STATUS) & SET_PROTECT {
                        0 => COMPARES,
                        _ => COMPARES | PROTECT_SOFTWARE,
                    };
                    self.flags = self.flags & !set | c.word(at::UNIT_FLAGS) & set;
                }
                self.describe(number, end);
                if code == opcode::SET_UNIT {
                    end.set(at::SHADOW, number as u16);
                }
                end.set_long(at::SIZE, self.kind.shape().blocks);
                match again {
                    true => status::ALREADY_ONLINE,
                    false => self.status(),
                }
            }
            _ if !self.online => status::AVAILABLE,
            // There is no replacement block with this number.
            opcode::REPLACE => status::invalid(at::COUNT),
            _ => {
                let (done, status) = self.transfer(c, data, memory);
                end.set_long(at::COUNT, done);
                status
            }
        }
    }

    /// A command that works on blocks. The result is the number of the bytes before the first
    /// error, and the status.
    fn transfer(&self, c: &Message, data: &mut Vec<u8>, memory: &mut impl Memory) -> (u32, u16) {
        let code = c.0[at::OPCODE];
        let (count, first) = (c.long(at::COUNT), c.long(at::BLOCK));
        let buffer = c.long(at::BUFFER) & (u32::from(HIGH) << 16 | 0o177777);
        let blocks = self.kind.shape().blocks;
        let writes = matches!(code, opcode::WRITE | opcode::ERASE);
        let moves = !matches!(code, opcode::ACCESS | opcode::ERASE);
        let wrong = if first >= blocks {
            status::invalid(at::BLOCK)
        } else if count > (blocks - first).saturating_mul(BLOCK as u32) {
            status::invalid(at::COUNT)
        } else if writes && self.read_only {
            status::PROTECTED_HARDWARE
        } else if writes && self.flags & PROTECT_SOFTWARE != 0 {
            status::PROTECTED_SOFTWARE
        } else if moves && buffer & 1 != 0 {
            status::ODD_ADDRESS
        } else if moves && count & 1 != 0 {
            status::ODD_COUNT
        } else {
            status::SUCCESS
        };
        if wrong != status::SUCCESS {
            return (0, wrong);
        }
        let mut done = 0;
        while done < count {
            let bytes = (count - done).min(PIECE as u32) as usize;
            let all = bytes.next_multiple_of(BLOCK);
            let place = u64::from(first) * BLOCK as u64 + u64::from(done);
            // The image in the first half, and the words of the memory to compare in the second.
            data.clear();
            data.resize(2 * all, 0);
            let (image, other) = data.split_at_mut(all);
            if !writes && read_image(&self.file, place, image).is_err() {
                return (done, status::DATA);
            }
            let address = buffer + done;
            let words = bytes / 2;
            let (good, status) = match code {
                opcode::READ => (
                    2 * memory.store(address, 2, image, words),
                    status::NO_MEMORY,
                ),
                opcode::WRITE => (2 * memory.load(address, 2, image, words), status::NO_MEMORY),
                opcode::COMPARE => {
                    let moved = 2 * memory.load(address, 2, other, words);
                    let same = image[..moved]
                        .iter()
                        .zip(&*other)
                        .take_while(|(a, b)| a == b);
                    match same.count() {
                        n if n < moved => (n, status::COMPARE),
                        n => (n, status::NO_MEMORY),
                    }
                }
                _ => (bytes, status::SUCCESS),
            };
            // An error is at a block.
            let (good, write) = match good < bytes {
                true => (good / BLOCK * BLOCK, good / BLOCK * BLOCK),
                false => (bytes, all),
            };
            if writes && self.file.write_all_at(&image[..write], place).is_err() {
                return (done, status::DRIVE);
            }
            done += good as u32;
            if good < bytes {
                return (done, status);
            }
        }
        (done, status::SUCCESS)
    }
}
