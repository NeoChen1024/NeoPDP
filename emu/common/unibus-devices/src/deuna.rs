//! DEUNA, the interface between the Unibus and an Ethernet ("UG": DEUNA User's Guide,
//! EK-DEUNA-UG-001, chapter 4).
//!
//! The program writes port commands into PCSR0. One of them takes a function from the port
//! control block (PCB) in the memory. The frames go through two rings of descriptors in the
//! memory. A frame here starts with its destination address and has no CRC.
//!
//! Not as the hardware:
//!
//! - A command and a frame take 0.1 ms each, and the self-test too.
//! - A frame that finds no buffer in the receive ring waits. Only if [`QUEUE`] frames wait,
//!   the next one is lost.
//! - There is no processor T11. The functions for its memory, and those of the maintenance
//!   messages (UG, 4.10), give a function error. The DEUNA sends no such message. After the
//!   command BOOT, it waits for a server until a reset.

use std::collections::VecDeque;

use crate::devregs::deuna::pcsr0::COMMAND;
use crate::devregs::deuna::pcsr0::{DNI, INTE, INTR, PCEI, RCBI, RSET, RXI, SERI, TXI};
use crate::devregs::deuna::pcsr1::PCTO;
use crate::devregs::deuna::{PCSR0, PCSR1, PCSR2, pcsr0_command as command, pcsr1_state as state};
use crate::{Memory, load_words, store_words};

/// An address of the Ethernet.
pub type Address = [u8; 6];

pub const BROADCAST: Address = [0xff; 6];

/// The addresses and the type of a frame.
const HEADER: usize = 14;
/// The CRC, which a receive buffer has too.
const CRC: usize = 4;
/// The shortest and the longest frame, without the CRC (UG, table 4-29).
pub const SHORTEST: usize = 60;
pub const LONGEST: usize = 1514;

/// The frames that can wait for a buffer.
const QUEUE: usize = 32;
/// The commands that can wait. The program is to wait for the end of each one.
const COMMANDS: usize = 16;
/// The multicast addresses (UG, 4.4.6).
const MULTICAST: usize = 10;

/// The function codes (UG, table 4-12).
mod function {
    pub const NOOP: u16 = 0o0;
    pub const READ_DEFAULT: u16 = 0o2;
    pub const NOOP_3: u16 = 0o3;
    pub const READ_ADDRESS: u16 = 0o4;
    pub const WRITE_ADDRESS: u16 = 0o5;
    pub const READ_MULTICAST: u16 = 0o6;
    pub const WRITE_MULTICAST: u16 = 0o7;
    pub const READ_RINGS: u16 = 0o10;
    pub const WRITE_RINGS: u16 = 0o11;
    pub const READ_COUNTERS: u16 = 0o12;
    pub const CLEAR_COUNTERS: u16 = 0o13;
    pub const READ_MODE: u16 = 0o14;
    pub const WRITE_MODE: u16 = 0o15;
    pub const READ_STATUS: u16 = 0o16;
    pub const CLEAR_STATUS: u16 = 0o17;
}

/// The mode (UG, table 4-22).
mod mode {
    pub const PROM: u16 = 0o100000;
    pub const ENAL: u16 = 0o40000;
    pub const DRDC: u16 = 0o20000;
    pub const TPAD: u16 = 0o10000;
    pub const DTCR: u16 = 0o10;
    pub const LOOP: u16 = 0o4;
    pub const HDPX: u16 = 0o1;
    /// Bits that must be 0.
    pub const ZERO: u16 = 0o2762;
}

/// The status (UG, table 4-23).
mod status {
    pub const ERRS: u16 = 0o100000;
    pub const TMOT: u16 = 0o4000;
    pub const RRNG: u16 = 0o1000;
    pub const TRNG: u16 = 0o400;
}

/// The third word of a descriptor (UG, tables 4-29 and 4-30).
mod flags {
    pub const OWN: u16 = 0o100000;
    pub const ERRS: u16 = 0o40000;
    /// In the transmit ring: the frame is also for this station.
    pub const MTCH: u16 = 0o20000;
    /// In the receive ring.
    pub const BAD_CRC: u16 = 0o4000;
    pub const STP: u16 = 0o1000;
    pub const ENP: u16 = 0o400;
    pub const ZERO: u16 = 0o374;
    pub const HIGH: u16 = 0o3;
}

/// The fourth word of a descriptor.
mod result {
    pub const BUFL: u16 = 0o100000;
    pub const UBTO: u16 = 0o40000;
    pub const NCHN: u16 = 0o20000;
}

/// Why a function or the work on a ring ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// A function error or a ring error.
    Wrong,
    /// Nothing answered on the Unibus.
    Timeout,
}

#[derive(Clone, Copy, Default)]
struct Ring {
    base: u32,
    /// The words of an entry.
    words: u16,
    entries: u16,
    /// The number of the current entry.
    current: u16,
}

impl Ring {
    fn address(&self) -> u32 {
        self.base + 2 * u32::from(self.words) * u32::from(self.current)
    }

    fn advance(&mut self) {
        self.current += 1;
        if self.current >= self.entries {
            self.current = 0;
        }
    }

    /// The current descriptor, if the DEUNA owns it.
    fn acquire(&self, memory: &mut impl Memory) -> Result<Option<Descriptor>, Fault> {
        if self.entries == 0 {
            return Ok(None);
        }
        let [length, low, flags] = read(memory, self.address())?;
        if flags & flags::OWN == 0 {
            return Ok(None);
        }
        if flags & flags::ZERO != 0 {
            return Err(Fault::Wrong);
        }
        Ok(Some(Descriptor {
            length: length.into(),
            address: u32::from(flags & flags::HIGH) << 16 | u32::from(low),
            flags,
        }))
    }

    /// Gives the current descriptor back to the program.
    fn release(&mut self, memory: &mut impl Memory, flags: u16, result: u16) -> Result<(), Fault> {
        write(memory, self.address() + 6, &[result])?;
        write(memory, self.address() + 4, &[flags & !flags::OWN])?;
        self.advance();
        Ok(())
    }
}

struct Descriptor {
    length: usize,
    address: u32,
    flags: u16,
}

/// The counters (UG, table 4-21), without those of collisions, which are 0.
#[derive(Default)]
struct Counters {
    /// The time of the last clear.
    since: u64,
    received: Traffic,
    crc_errors: u16,
    lost: u16,
    sent: Traffic,
    too_long: u16,
}

#[derive(Default)]
struct Traffic {
    packets: u32,
    multicast: u32,
    bytes: u32,
    multicast_bytes: u32,
}

impl Traffic {
    fn count(&mut self, frame: &[u8]) {
        let bytes = (frame.len() - HEADER) as u32;
        self.packets = self.packets.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes);
        if frame[0] & 1 != 0 {
            self.multicast = self.multicast.saturating_add(1);
            self.multicast_bytes = self.multicast_bytes.saturating_add(bytes);
        }
    }
}

/// A frame for the receive ring.
struct Received {
    frame: Vec<u8>,
    /// The frame came from the own transmitter: it has the status of a CRC error (UG,
    /// table 4-22, HDPX).
    own: bool,
}

pub struct Deuna {
    /// The units of the time in one second.
    second: u64,
    /// The interrupt bits of PCSR0.
    requests: u16,
    enable: bool,
    command: u16,
    timeout: bool,
    state: u16,
    /// PCSR2 and PCSR3.
    block: [u16; 2],
    /// The address of the port control block, after GET PCBB.
    pcb: u32,
    /// The commands that the DEUNA has not done, and the time of the first one.
    commands: VecDeque<u16>,
    command_at: Option<u64>,
    /// The end of the self-test.
    ready_at: Option<u64>,
    default_address: Address,
    address: Address,
    multicast: Vec<Address>,
    mode: u16,
    status: u16,
    transmit: Ring,
    receive: Ring,
    /// An error of a ring stops the work on the rings until the command START.
    suspended: bool,
    /// RCBI comes again only after a polling demand.
    lost_reported: bool,
    counters: Counters,
    waiting: VecDeque<Received>,
    receive_at: u64,
    /// The frames for the network.
    pub output: Vec<Vec<u8>>,
    /// The request for an interrupt.
    pub irq: bool,
}

fn read<const N: usize>(memory: &mut impl Memory, address: u32) -> Result<[u16; N], Fault> {
    load_words(memory, address).ok_or(Fault::Timeout)
}

fn write(memory: &mut impl Memory, address: u32, words: &[u16]) -> Result<(), Fault> {
    store_words(memory, address, words).ok_or(Fault::Timeout)
}

/// The CRC of each byte.
const CRC_OF_BYTE: [u32; 256] = {
    let mut table = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let (mut c, mut bit) = (byte as u32, 0);
        while bit < 8 {
            c = c >> 1 ^ if c & 1 != 0 { 0xedb8_8320 } else { 0 };
            bit += 1;
        }
        table[byte] = c;
        byte += 1;
    }
    table
};

/// The CRC of IEEE 802.3 in the order of the wire.
fn crc(frame: &[u8]) -> [u8; CRC] {
    let c = frame.iter().fold(!0u32, |c, &b| {
        c >> 8 ^ CRC_OF_BYTE[usize::from(c as u8 ^ b)]
    });
    (!c).to_le_bytes()
}

fn words_of(address: Address) -> [u16; 3] {
    let [a, b, c, d, e, f] = address;
    [[a, b], [c, d], [e, f]].map(u16::from_le_bytes)
}

fn address_of(words: [u16; 3]) -> Address {
    let mut a = [0; 6];
    a.as_chunks_mut()
        .0
        .copy_from_slice(&words.map(u16::to_le_bytes));
    a
}

impl Deuna {
    /// `address` is that of the ROM. `second` is the number of the units of time in one
    /// second.
    pub fn new(address: Address, second: u64) -> Self {
        Self {
            second,
            requests: 0,
            enable: false,
            command: 0,
            timeout: false,
            state: state::RESET,
            block: [0; 2],
            pcb: 0,
            commands: VecDeque::new(),
            command_at: None,
            // After the power is on, the self-test runs.
            ready_at: Some(0),
            default_address: address,
            address,
            multicast: Vec::new(),
            mode: 0,
            status: 0,
            transmit: Ring::default(),
            receive: Ring::default(),
            suspended: false,
            lost_reported: false,
            counters: Counters::default(),
            waiting: VecDeque::new(),
            receive_at: 0,
            output: Vec::new(),
            irq: false,
        }
    }

    /// The address at which the station now takes frames.
    pub fn address(&self) -> Address {
        self.address
    }

    /// The time of a command or of a frame.
    fn step(&self) -> u64 {
        self.second / 10_000
    }

    /// The bit RSET, and INIT (UG, table 4-37). PCSR2 and PCSR3 stay (UG, figure 4-30).
    pub fn reset(&mut self, now: u64) {
        let mut new = Self::new(self.default_address, self.second);
        new.block = self.block;
        new.ready_at = Some(now + self.step());
        new.counters.since = now;
        new.output = std::mem::take(&mut self.output);
        *self = new;
    }

    /// Sets interrupt bits.
    fn request(&mut self, bits: u16) {
        self.requests |= bits;
        self.irq |= self.enable;
    }

    pub fn acknowledge(&mut self) {
        self.irq = false;
    }

    // ---- The registers -------------------------------------------------------------------

    pub fn read(&self, offset: u32) -> u16 {
        let on = |on: bool, bit: u16| if on { bit } else { 0 };
        match offset {
            PCSR0 => {
                let summary = on(self.requests != 0, INTR);
                self.requests | summary | on(self.enable, INTE) | self.command
            }
            PCSR1 => on(self.timeout, PCTO) | self.state,
            PCSR2 => self.block[0],
            _ => self.block[1],
        }
    }

    pub fn write(&mut self, offset: u32, word: u16, mask: u16, now: u64) {
        let merge = |old: u16| old & !mask | word & mask;
        match offset {
            PCSR0 => self.write_control(word, mask, now),
            PCSR1 => {}
            PCSR2 => self.block[0] = merge(self.block[0]) & !1,
            _ => self.block[1] = merge(self.block[1]) & 3,
        }
    }

    fn write_control(&mut self, word: u16, mask: u16, now: u64) {
        // A 1 clears an interrupt bit.
        self.requests &= !(word & mask & 0o177400);
        self.irq &= self.requests != 0;
        if mask & 1 == 0 {
            return;
        }
        if word & RSET != 0 {
            self.reset(now);
            return;
        }
        // A write that changes INTE does not change the command (UG, 4.3.1).
        let enable = word & INTE != 0;
        if enable != self.enable {
            self.enable = enable;
            self.irq = enable && self.requests != 0;
            return;
        }
        self.command = word & COMMAND;
        let answers = matches!(self.state, state::READY | state::RUNNING);
        if answers && self.command != command::NOOP && self.commands.len() < COMMANDS {
            self.commands.push_back(self.command);
            self.command_at.get_or_insert(now + self.step());
        }
    }

    // ---- The time ------------------------------------------------------------------------

    pub fn next(&self) -> u64 {
        let receive = (!self.waiting.is_empty()).then_some(self.receive_at);
        let times = [self.ready_at, self.command_at, receive];
        times.into_iter().flatten().min().unwrap_or(u64::MAX)
    }

    pub fn event(&mut self, now: u64, memory: &mut impl Memory) {
        if self.ready_at.is_some_and(|t| now >= t) {
            self.ready_at = None;
            self.state = state::READY;
            self.request(DNI);
        }
        if self.command_at.is_some_and(|t| now >= t) {
            let command = self.commands.pop_front();
            self.command_at = None;
            if let Some(command) = command {
                self.execute(command, now, memory);
            }
            if !self.commands.is_empty() {
                self.command_at = Some(now + self.step());
            }
        }
        if now >= self.receive_at && !self.waiting.is_empty() {
            self.receive_next(now, memory);
        }
    }

    // ---- The commands --------------------------------------------------------------------

    /// UG, table 4-6.
    fn execute(&mut self, command: u16, now: u64, memory: &mut impl Memory) {
        match command {
            command::GET_PCBB => {
                self.pcb = u32::from(self.block[1]) << 16 | u32::from(self.block[0]);
            }
            command::GET_CMD => {
                let result = self.function(now, memory);
                self.timeout = result == Err(Fault::Timeout);
                if result.is_err() {
                    self.request(PCEI);
                    return;
                }
            }
            command::SELF_TEST => return self.reset(now),
            command::START if self.state == state::READY => {
                self.state = state::RUNNING;
                self.suspended = false;
                self.transmit.current = 0;
                self.receive.current = 0;
            }
            command::STOP if self.state == state::RUNNING => {
                self.state = state::READY;
                self.waiting.clear();
            }
            command::BOOT => {
                self.state = state::PRIMARY_LOAD;
                self.waiting.clear();
                self.commands.clear();
                return;
            }
            command::PDMD => {
                self.lost_reported = false;
                self.request(DNI);
                if self.state == state::RUNNING && !self.suspended {
                    let result = self.send_all(now, memory);
                    self.ring_result(result, status::TRNG);
                }
                return;
            }
            // Two codes that are not used, and give no DNI.
            6 | 7 => return,
            _ => {}
        }
        self.request(DNI);
    }

    /// The function in the port control block (UG, 4.4).
    fn function(&mut self, now: u64, memory: &mut impl Memory) -> Result<(), Fault> {
        let (pcb, right) = (self.pcb, |good: bool| {
            good.then_some(()).ok_or(Fault::Wrong)
        });
        let [code, word2, word4, word6] = read(memory, pcb)?;
        let block = u32::from(word4 & 3) << 16 | u32::from(word2);
        match code {
            function::NOOP | function::NOOP_3 => {}
            function::READ_DEFAULT => write(memory, pcb + 2, &words_of(self.default_address))?,
            function::READ_ADDRESS => write(memory, pcb + 2, &words_of(self.address))?,
            function::WRITE_ADDRESS => {
                right(word2 & 1 == 0)?;
                self.address = address_of([word2, word4, word6]);
            }
            function::READ_MULTICAST | function::WRITE_MULTICAST => {
                let count = usize::from(word4 >> 8);
                right(word2 & 1 == 0 && word4 & 0o374 == 0 && count <= MULTICAST)?;
                if code == function::READ_MULTICAST {
                    right(count != 0)?;
                    let list = self.multicast.iter().take(count).copied();
                    let words: Vec<u16> = list.flat_map(words_of).collect();
                    write(memory, block, &words)?;
                } else {
                    let mut list = Vec::new();
                    for n in 0..count as u32 {
                        let words = read(memory, block + 6 * n)?;
                        right(words[0] & 1 != 0)?;
                        list.push(address_of(words));
                    }
                    self.multicast = list;
                }
            }
            function::READ_RINGS | function::WRITE_RINGS => {
                right(word2 & 1 == 0 && word4 & 0o374 == 0)?;
                if code == function::READ_RINGS {
                    let words = [self.transmit, self.receive].map(|r| {
                        let high = r.words << 8 | (r.base >> 16) as u16;
                        [r.base as u16, high, r.entries]
                    });
                    write(memory, block, words.as_flattened())?;
                } else {
                    // Not in the state RUNNING (UG, table 4-34).
                    right(self.state != state::RUNNING)?;
                    let w: [u16; 6] = read(memory, block)?;
                    right((w[0] | w[3]) & 1 == 0 && (w[1] | w[4]) & 0o374 == 0 && w[5] != 1)?;
                    let ring = |low: u16, high: u16, entries: u16| Ring {
                        base: u32::from(high & 3) << 16 | u32::from(low),
                        words: high >> 8,
                        entries,
                        current: 0,
                    };
                    self.transmit = ring(w[0], w[1], w[2]);
                    self.receive = ring(w[3], w[4], w[5]);
                }
            }
            function::READ_COUNTERS | function::CLEAR_COUNTERS => {
                right((word2 | word6) & 1 == 0 && word4 & !3 == 0)?;
                let words = self.counter_list(word6, now);
                let count = words.len().min(word6.into());
                write(memory, block, &words[..count])?;
                if code == function::CLEAR_COUNTERS {
                    self.counters = Counters {
                        since: now,
                        ..Counters::default()
                    };
                }
            }
            function::READ_MODE => write(memory, pcb + 2, &[self.mode])?,
            function::WRITE_MODE => {
                right(word2 & mode::ZERO == 0)?;
                self.mode = word2;
            }
            function::READ_STATUS | function::CLEAR_STATUS => {
                let errors = if self.status != 0 { status::ERRS } else { 0 };
                let lists = (self.multicast.len() << 8 | MULTICAST) as u16;
                let most = self.counter_list(0, now).len() as u16;
                write(memory, pcb + 2, &[errors | self.status, lists, most])?;
                if code == function::CLEAR_STATUS {
                    self.status = 0;
                }
            }
            // Also a code with a bit of the high byte, which must be 0.
            _ => return Err(Fault::Wrong),
        }
        Ok(())
    }

    /// UG, table 4-21.
    fn counter_list(&self, room: u16, now: u64) -> [u16; 32] {
        let c = &self.counters;
        let two = |n: u32| [n as u16, (n >> 16) as u16];
        let bit = |n: u16, bit: u16| if n != 0 { bit } else { 0 };
        let seconds = (now - c.since) / self.second;
        let mut words = [0; 32];
        let mut put = |byte: usize, values: &[u16]| {
            words[byte / 2..][..values.len()].copy_from_slice(values);
        };
        put(0o0, &[room.min(32), seconds.try_into().unwrap_or(u16::MAX)]);
        for (byte, traffic) in [(0o4, &c.received), (0o34, &c.sent)] {
            put(byte, &two(traffic.packets));
            put(byte + 4, &two(traffic.multicast));
        }
        put(0o14, &[bit(c.crc_errors, 1), c.crc_errors]);
        put(0o20, &two(c.received.bytes));
        put(0o24, &two(c.received.multicast_bytes));
        put(0o32, &[c.lost]);
        put(0o60, &two(c.sent.bytes));
        put(0o64, &two(c.sent.multicast_bytes));
        put(0o70, &[bit(c.too_long, 0o20), c.too_long]);
        words
    }

    // ---- The rings -----------------------------------------------------------------------

    /// The end of the work on a ring. An error stops the datagram service (UG, 4.9.8).
    fn ring_result(&mut self, result: Result<(), Fault>, ring: u16) {
        if let Err(fault) = result {
            self.suspended = true;
            self.status |= ring;
            if fault == Fault::Timeout {
                self.status |= status::TMOT;
            }
            self.request(SERI);
        }
    }

    /// The addresses of this station.
    fn matches(&self, address: &[u8]) -> bool {
        address == self.address
            || address == BROADCAST
            || address[0] & 1 != 0
                && (self.mode & mode::ENAL != 0 || self.multicast.iter().any(|m| m == address))
    }

    /// Sends the frames of the transmit ring, up to a descriptor of the program (UG,
    /// 4.9.4.2).
    fn send_all(&mut self, now: u64, memory: &mut impl Memory) -> Result<(), Fault> {
        let mut sent = false;
        let mut frame: Option<Vec<u8>> = None;
        // Each descriptor at most one time, whatever the program writes.
        for _ in 0..self.transmit.entries {
            let Some(d) = self.transmit.acquire(memory)? else {
                break;
            };
            sent = true;
            let start = d.flags & flags::STP != 0;
            let mut data = match frame.take() {
                Some(data) => data,
                None if start => Vec::new(),
                // No start of a frame: skip to the next one.
                None => {
                    self.transmit
                        .release(memory, d.flags | flags::ERRS, result::BUFL)?;
                    continue;
                }
            };
            let mut error = 0;
            // The buffer can start at an odd address.
            let odd = d.address as usize & 1;
            let words = (odd + d.length).div_ceil(2);
            let mut bytes = vec![0; 2 * words];
            if memory.load(d.address & !1, 2, &mut bytes, words) != words {
                error = result::UBTO;
            }
            data.extend(&bytes[odd..][..d.length]);
            let (own_crc, pads) = (self.mode & mode::DTCR != 0, self.mode & mode::TPAD != 0);
            let shortest = match (pads, own_crc) {
                (true, _) => HEADER,
                (false, true) => SHORTEST + CRC,
                (false, false) => SHORTEST,
            };
            let longest = if own_crc { LONGEST + CRC } else { LONGEST };
            let end = d.flags & flags::ENP != 0;
            if data.len() > longest {
                error |= result::BUFL;
                self.counters.too_long = self.counters.too_long.saturating_add(1);
            } else if end && data.len() < shortest {
                error |= result::BUFL;
            }
            if error == 0 && !end {
                // The next descriptor must have the rest.
                let mut next = self.transmit;
                next.advance();
                if next
                    .acquire(memory)?
                    .is_some_and(|n| n.flags & flags::STP == 0)
                {
                    self.transmit.release(memory, d.flags, 0)?;
                    frame = Some(data);
                    continue;
                }
                error = result::BUFL;
            }
            if error != 0 {
                self.transmit
                    .release(memory, d.flags | flags::ERRS, error)?;
                continue;
            }
            if own_crc {
                data.truncate(data.len().saturating_sub(CRC));
            }
            data.resize(data.len().max(SHORTEST), 0);
            let own = self.send(data, now);
            let matched = if own { flags::MTCH } else { 0 };
            self.transmit.release(memory, d.flags | matched, 0)?;
        }
        if sent {
            self.request(TXI);
        }
        Ok(())
    }

    /// Sends a frame. The result says if it was also for this station.
    fn send(&mut self, mut frame: Vec<u8>, now: u64) -> bool {
        frame[6..12].copy_from_slice(&self.address);
        self.counters.sent.count(&frame);
        let own = self.matches(&frame[..6]);
        if self.mode & mode::LOOP != 0 {
            if own || self.mode & mode::PROM != 0 {
                self.queue(Received { frame, own: false }, now);
            }
            return own;
        }
        self.output.push(frame.clone());
        if own && self.mode & mode::HDPX == 0 {
            self.queue(Received { frame, own }, now);
        }
        own
    }

    /// A frame from the network. It can be shorter than [`SHORTEST`].
    pub fn arrive(&mut self, mut frame: Vec<u8>, now: u64) {
        let on = self.state == state::RUNNING && self.mode & mode::LOOP == 0;
        if !on || !(HEADER..=LONGEST).contains(&frame.len()) {
            return;
        }
        if self.mode & mode::PROM != 0 || self.matches(&frame[..6]) {
            frame.resize(frame.len().max(SHORTEST), 0);
            self.queue(Received { frame, own: false }, now);
        }
    }

    fn queue(&mut self, received: Received, now: u64) {
        if self.waiting.len() >= QUEUE {
            self.counters.lost = self.counters.lost.saturating_add(1);
            if !std::mem::replace(&mut self.lost_reported, true) {
                self.request(RCBI);
            }
            return;
        }
        if self.waiting.is_empty() {
            self.receive_at = now + self.step();
        }
        self.waiting.push_back(received);
    }

    /// Puts the first frame that waits into the receive ring (UG, 4.9.4.1).
    fn receive_next(&mut self, now: u64, memory: &mut impl Memory) {
        self.receive_at = now + self.step();
        let Some(received) = self.waiting.pop_front() else {
            return;
        };
        if self.suspended {
            return;
        }
        let result = match self.receive.acquire(memory) {
            // No buffer: look again later.
            Ok(None) => {
                self.waiting.push_front(received);
                self.receive_at = now + 10 * self.step();
                return;
            }
            Ok(Some(first)) => self.store(first, &received, memory),
            Err(fault) => Err(fault),
        };
        if result.is_ok() {
            if received.own {
                self.counters.crc_errors = self.counters.crc_errors.saturating_add(1);
            } else {
                self.counters.received.count(&received.frame);
            }
            self.request(RXI);
        }
        self.ring_result(result, status::RRNG);
    }

    fn store(
        &mut self,
        first: Descriptor,
        received: &Received,
        memory: &mut impl Memory,
    ) -> Result<(), Fault> {
        let mut data = received.frame.clone();
        data.extend(crc(&received.frame));
        let (mut rest, mut d) = (&data[..], first);
        let mut start = flags::STP;
        loop {
            if (d.length as u32 | d.address) & 1 != 0 {
                return Err(Fault::Wrong);
            }
            let (part, more) = rest.split_at(rest.len().min(d.length));
            let mut bytes = part.to_vec();
            bytes.resize(part.len().next_multiple_of(2), 0);
            let words = bytes.len() / 2;
            let mut error = 0;
            if memory.store(d.address, 2, &bytes, words) != words {
                error = result::UBTO;
            }
            rest = more;
            let chains = self.mode & mode::DRDC == 0;
            let mut next = None;
            if error == 0 && !rest.is_empty() && chains {
                let mut ring = self.receive;
                ring.advance();
                next = ring.acquire(memory)?;
                if next.is_none() {
                    error = result::BUFL;
                }
            }
            let high = d.flags & flags::HIGH | start;
            if let Some(n) = next {
                self.receive.release(memory, high, 0)?;
                (d, start) = (n, 0);
                continue;
            }
            if error & result::BUFL != 0 {
                self.counters.lost = self.counters.lost.saturating_add(1);
            }
            let mut end = high | flags::ENP;
            if received.own {
                end |= flags::BAD_CRC;
            }
            if error != 0 || received.own {
                end |= flags::ERRS;
            }
            if !chains {
                error |= result::NCHN;
            }
            let length = (data.len() - rest.len()) as u16;
            return self.receive.release(memory, end, error | length);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The check value of CRC-32.
    #[test]
    fn the_crc() {
        assert_eq!(crc(b"123456789"), 0xcbf4_3926u32.to_le_bytes());
    }

    #[test]
    fn addresses() {
        let a = [1, 2, 3, 4, 5, 6];
        assert_eq!(words_of(a), [0x201, 0x403, 0x605]);
        assert_eq!(address_of(words_of(a)), a);
    }
}
