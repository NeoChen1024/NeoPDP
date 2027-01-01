//! The UDA50 against its two manuals: "UP" is the Storage System Unibus Port Description,
//! AA-L621A-TK, and "MSCP" the MSCP Basic Disk Functions Manual, AA-L619A-TK. The addresses, the
//! bits and the offsets are here in octal a second time, from the manuals.

use std::fs::File;
use std::os::unix::fs::FileExt;

use kb11_core_soft::Bus;
use kb11_machine::{DiskType, MEMORY, Machine, MscpCounts as Counts, MscpType};

const IP: u32 = 0o17_772_150;
const SA: u32 = 0o17_772_152;

// The opcodes (MSCP, table A-1), and the bit of an end message.
const ABORT: u16 = 0o1;
const GET_COMMAND_STATUS: u16 = 0o2;
const GET_UNIT_STATUS: u16 = 0o3;
const SET_CONTROLLER: u16 = 0o4;
const AVAILABLE: u16 = 0o10;
const ONLINE: u16 = 0o11;
const SET_UNIT: u16 = 0o12;
const ACCESS_PATHS: u16 = 0o13;
const ACCESS: u16 = 0o20;
const ERASE: u16 = 0o22;
const REPLACE: u16 = 0o24;
const COMPARE: u16 = 0o40;
const READ: u16 = 0o41;
const WRITE: u16 = 0o42;
const END: u16 = 0o200;

const OWN: u16 = 0o100000;
const FLAG: u16 = 0o40000;
const VECTOR: u16 = 0o154;
/// The word of step 1 for no interrupts: bit 15, and the rings of 4 commands and 2 responses.
const FIRST: u16 = 0o110400;

/// The communications area with its rings of 2 responses and 4 commands. Before each message are 4
/// bytes.
const RINGS: u16 = 0o2000;
const RESPONSES: u16 = 2;
const COMMANDS: u16 = 4;
const COMMAND_RING: u16 = RINGS + 4 * RESPONSES;
const RESPONSE: u16 = 0o3004;
const COMMAND: u16 = 0o4004;
const SPACE: u16 = 0o200;
const BUFFER: u16 = 0o10000;
const BLOCKS: u32 = 2_940_951;

fn image(name: &str) -> File {
    let path = std::env::temp_dir().join(format!("uda50-{}-{name}.dsk", std::process::id()));
    let mut options = File::options();
    let file = options.read(true).write(true).create_new(true);
    let file = file.open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    file
}

const RA92: Option<DiskType> = Some(DiskType::Mscp(MscpType::Ra92));

struct Test {
    m: Machine,
    response: u16,
    command: u16,
    image: File,
}

impl Test {
    /// A machine with an RA92 as unit 1. The program waits at priority 7.
    fn new(name: &str) -> Self {
        let mut m = Machine::new(MEMORY);
        let image = image(name);
        m.attach_disk(1, image.try_clone().unwrap(), false, RA92)
            .unwrap();
        m.bus.memory.words_mut()[..2].copy_from_slice(&[0o000001, 0o000776]);
        m.cpu.start(0, 0o340);
        Self {
            m,
            response: 0,
            command: 0,
            image,
        }
    }

    /// The four steps (UP, 9.2), with the word of step 1.
    fn start(&mut self, first: u16) {
        self.put(IP, 1);
        assert_eq!(self.get(SA), 0, "the next read after a write of IP");
        self.wait(200);
        assert_eq!(self.get(SA) & 0o174000, 0o4000);
        self.put(SA, first);
        self.wait(200);
        assert_eq!(self.get(SA), 0o10000 | first >> 8);
        self.put(SA, RINGS);
        self.wait(200);
        assert_eq!(self.get(SA), 0o20000 | first & 0o377);
        self.fill(RINGS - 8, 0o123456, 4 + 2 * (RESPONSES + COMMANDS) + 1);
        self.put(SA, 0);
        self.wait(200);
        assert_eq!(self.get(SA) & 0o174000, 0o40000);
        // The port clears the area. Without purge interrupts, the first two words are not in it.
        let area = self.words(RINGS - 8, 4 + 2 * 6 + 1);
        assert_eq!(area[..2], [0o123456; 2]);
        assert_eq!(area[2..16], [0; 14]);
        assert_eq!(area[16], 0o123456);
        for n in 0..RESPONSES {
            self.release(n);
        }
        (self.response, self.command) = (0, 0);
        self.put(SA, 1);
        assert_eq!(self.get(SA), 0);
    }

    fn running(name: &str) -> Self {
        let mut t = Self::new(name);
        t.start(FIRST | (VECTOR / 4));
        let end = t.order(SET_CONTROLLER, 0, &[0, 0]);
        assert_eq!(end[5], 0);
        t
    }

    /// As `running`, with the unit 1 online.
    fn online(name: &str) -> Self {
        let mut t = Self::running(name);
        assert_eq!(t.order(ONLINE, 1, &[0; 12])[5], 0);
        t
    }

    /// The instruction that reads a register. After a read of IP, the port works before the next one.
    fn get(&mut self, register: u32) -> u16 {
        let word = self.m.bus.read(register).unwrap();
        self.m.bus.advance(1);
        word
    }

    fn put(&mut self, register: u32, word: u16) {
        self.m.bus.write(register, word).unwrap();
    }

    fn words(&self, at: u16, n: u16) -> Vec<u16> {
        self.m.bus.memory.words()[usize::from(at) / 2..][..n.into()].to_vec()
    }

    fn set_words(&mut self, at: u16, words: &[u16]) {
        self.m.bus.memory.words_mut()[usize::from(at) / 2..][..words.len()].copy_from_slice(words);
    }

    fn fill(&mut self, at: u16, word: u16, n: u16) {
        self.set_words(at, &vec![word; n.into()]);
    }

    fn wait(&mut self, time: u64) {
        let until = self.m.time() + time;
        self.m.run(until);
    }

    /// Gives a place for a response to the port.
    fn release(&mut self, n: u16) {
        self.set_words(RESPONSE + n * SPACE - 4, &[60, 0]);
        self.set_words(RINGS + 4 * n, &[RESPONSE + n * SPACE, OWN | FLAG]);
    }

    /// Puts a command into the ring.
    fn send(&mut self, opcode: u16, unit: u16, parameters: &[u16]) {
        let at = COMMAND + self.command * SPACE;
        self.fill(at - 4, 0, 32);
        self.set_words(at - 4, &[60, 0, 0o1234, 0o5670 + self.command, unit]);
        self.set_words(at + 8, &[opcode]);
        self.set_words(at + 10, parameters);
        self.set_words(COMMAND_RING + 4 * self.command, &[at, OWN]);
        self.command = (self.command + 1) % COMMANDS;
    }

    /// The next response, if the port gave it, with the two words before it.
    fn answer(&mut self) -> Option<Vec<u16>> {
        let n = self.response;
        let [_, high] = self.words(RINGS + 4 * n, 2)[..] else {
            unreachable!()
        };
        if high & OWN != 0 {
            return None;
        }
        assert_eq!(high, FLAG);
        let words = self.words(RESPONSE + n * SPACE - 4, 26);
        assert_eq!(words[0], 48);
        self.release(n);
        self.response = (n + 1) % RESPONSES;
        Some(words)
    }

    /// Does one command: the modifiers, and then the words from offset 12 on. The result is the end message.
    fn order(&mut self, opcode: u16, unit: u16, parameters: &[u16]) -> Vec<u16> {
        self.send(opcode, unit, parameters);
        let sent = self.command.wrapping_sub(1) % COMMANDS;
        assert_eq!(self.get(IP), 0);
        let ring = self.words(COMMAND_RING + 4 * sent, 2);
        assert_eq!(ring[1], FLAG, "the port gives the command back");
        let words = self.answer().unwrap()[2..].to_vec();
        assert_eq!(words[..4], [0o1234, 0o5670 + sent, unit, 0]);
        if words[4] != END {
            assert_eq!(words[4], opcode | END);
        }
        words
    }

    /// A command for blocks. The result is the status and the byte count.
    fn transfer(&mut self, opcode: u16, count: u32, buffer: u32, block: u32) -> (u16, u32) {
        let two = |n: u32| [n as u16, (n >> 16) as u16];
        let (count, buffer, block) = (two(count), two(buffer), two(block));
        let words = [
            [0, count[0]],
            [count[1], buffer[0]],
            [buffer[1], 0],
            [0; 2],
            [0; 2],
        ];
        let mut words = words.concat();
        words.truncate(9);
        words.extend(block);
        let end = self.order(opcode, 1, &words);
        (end[5], u32::from(end[7]) << 16 | u32::from(end[6]))
    }

    fn block(&self, n: u32) -> Vec<u16> {
        let mut bytes = [0; 512];
        self.image
            .read_exact_at(&mut bytes, u64::from(n) * 512)
            .unwrap();
        bytes
            .as_chunks()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect()
    }
}

#[test]
fn the_controller() {
    let mut t = Test::new("controller");
    t.start(FIRST);
    t.send(SET_CONTROLLER, 0, &[0, 0, 0o200]);
    t.get(IP);
    t.wait(200);
    let end = t.answer().unwrap();
    // The first response gives the credits (UP, 4.1.4). The driver of 2.11BSD needs 2 for a command.
    assert_eq!((end[1] & !0o17, end[1] & 0o17 >= 2), (0, true));
    let end = &end[2..];
    assert_eq!(end[4..6], [SET_CONTROLLER | END, 0]);
    // The flags of the host, a timeout of at most 255 s, and the class 1 with the model 2
    // (MSCP, 6.16, tables C-1 and C-2).
    assert_eq!(end[7], 0o200);
    assert!((1..256).contains(&end[8]));
    assert_eq!(end[13], 0o402);
    // Another version of MSCP is an error at the offset 12.
    let end = t.order(SET_CONTROLLER, 0, &[0, 1]);
    assert_eq!(end[4..6], [END, 12 << 8 | 1]);
    // Each later response has one credit.
    t.send(GET_COMMAND_STATUS, 1, &[0, 1, 2]);
    t.get(IP);
    t.wait(200);
    let end = t.answer().unwrap();
    assert_eq!(end[1], 1);
    assert_eq!(end[2..][5..10], [0, 1, 2, 0, 0]);
    assert_eq!(t.order(ABORT, 1, &[0, 3, 4])[5..8], [0, 3, 4]);
}

// The unit states (MSCP, 4.3), and what a unit tells (MSCP, 6.12 and 6.13).
#[test]
fn the_units() {
    let mut t = Test::running("units");
    // The unit 0 is not there: only its number is valid.
    let end = t.order(GET_UNIT_STATUS, 0, &[0]);
    assert_eq!((end[5], end[13], end[16]), (3, 0, 0));
    assert_eq!(t.order(ONLINE, 0, &[0; 12])[5], 3);
    assert_eq!(t.order(ONLINE, 60_000, &[0; 12])[5], 3);
    let end = t.order(GET_UNIT_STATUS, 1, &[0]);
    assert_eq!((end[5], end[13] >> 8, end[16]), (4, 2, 1));
    // "DU", "RA" and 92 as the RA80 of MSCP, table C-3: 022544,010120 with the number 80.
    assert_eq!(end[14..16], [0o10120 - 80 + 92, 0o22544]);
    // The sectors, the tracks and one group in a cylinder.
    assert_eq!(end[18..21], [73, 13, 1]);
    assert_eq!(t.transfer(READ, 512, BUFFER.into(), 0), (4, 0));
    let end = t.order(ONLINE, 1, &[0; 12]);
    assert_eq!(end[5], 0);
    assert_eq!(end[14..16], [0o10120 - 80 + 92, 0o22544]);
    assert_eq!(u32::from(end[19]) << 16 | u32::from(end[18]), BLOCKS);
    assert_eq!(t.order(ONLINE, 1, &[0; 12])[5], 0o400, "already online");
    assert_eq!(t.order(ACCESS_PATHS, 1, &[0])[5], 0);
    assert_eq!(t.order(GET_UNIT_STATUS, 1, &[0])[5], 0);
    // The next unit from 0 on is 1, and from 2 on there is none: then the answer is for 0.
    t.send(GET_UNIT_STATUS, 0, &[1]);
    t.send(GET_UNIT_STATUS, 2, &[1]);
    t.get(IP);
    t.wait(400);
    assert_eq!(t.answer().unwrap()[2..][2], 1);
    assert_eq!(t.answer().unwrap()[2..][2], 0);
    assert_eq!(t.order(AVAILABLE, 1, &[0])[5], 0);
    assert_eq!(t.order(GET_UNIT_STATUS, 1, &[0])[5], 4);
    // An initialization takes the units offline.
    assert_eq!(t.order(ONLINE, 1, &[0; 12])[5], 0);
    t.start(FIRST);
    assert_eq!(t.order(GET_UNIT_STATUS, 1, &[0])[5], 4);
}

#[test]
fn transfers() {
    let mut t = Test::online("transfers");
    let data: Vec<u16> = (0..0o1000).map(|n| n * 7 + 1).collect();
    t.set_words(BUFFER, &data);
    assert_eq!(
        t.transfer(WRITE, 1024, BUFFER.into(), BLOCKS - 2),
        (0, 1024)
    );
    assert_eq!(t.block(BLOCKS - 2), data[..0o400]);
    assert_eq!(t.block(BLOCKS - 1), data[0o400..]);
    // A write of a part of a block fills the rest with 0.
    assert_eq!(t.transfer(WRITE, 6, BUFFER.into(), BLOCKS - 2), (0, 6));
    assert_eq!(t.block(BLOCKS - 2)[..5], [1, 8, 15, 0, 0]);
    t.fill(BUFFER, 0o52525, 0o400);
    assert_eq!(t.transfer(READ, 10, BUFFER.into(), BLOCKS - 1), (0, 10));
    let new = t.words(BUFFER, 6);
    assert_eq!(new, [&data[0o400..0o405], &[0o52525]].concat());
    // A block that nothing wrote.
    assert_eq!(t.transfer(READ, 512, BUFFER.into(), 77), (0, 512));
    assert_eq!(t.words(BUFFER, 0o400), [0; 0o400]);
    assert_eq!(t.transfer(COMPARE, 512, BUFFER.into(), 77), (0, 512));
    t.set_words(BUFFER + 1022, &[5]);
    assert_eq!(t.transfer(COMPARE, 2048, BUFFER.into(), 77), (7, 512));
    assert_eq!(t.transfer(ACCESS, 2048, 0, BLOCKS - 4), (0, 2048));
    assert_eq!(t.transfer(ERASE, 512, 0, BLOCKS - 1), (0, 512));
    assert_eq!(t.block(BLOCKS - 1), [0; 0o400]);
    assert_eq!(t.transfer(READ, 0, BUFFER.into(), 0), (0, 0));
}

/// A transfer with more bytes than the controller takes at once, through the Unibus map.
#[test]
fn a_long_transfer_through_the_map() {
    let mut t = Test::online("long");
    let bytes = 0o340000_u32;
    let data: Vec<u8> = (0..bytes).map(|n| (n / 37 + n) as u8).collect();
    t.image.write_all_at(&data, 512 * 1000).unwrap();
    // The entries 1 to 30: the address 20000 is at 1000000 in the memory.
    for entry in 0..31_u32 {
        let base = if entry == 0 {
            0
        } else {
            0o1_000_000 + (entry - 1) * 0o20000
        };
        let at = 0o17_770_200 + 4 * entry;
        t.put(at, base as u16);
        t.put(at + 2, (base >> 16) as u16);
    }
    t.m.bus.unibus_map(true);
    assert_eq!(t.transfer(READ, bytes, 0o20000, 1000), (0, bytes));
    let all = t.m.bus.memory.copy();
    assert!(all[0o1_000_000..][..data.len()] == data);
    assert_eq!(t.transfer(WRITE, bytes, 0o20000, 5000), (0, bytes));
    let mut back = vec![0; data.len()];
    t.image.read_exact_at(&mut back, 512 * 5000).unwrap();
    assert!(back == data);
}

// The status codes (MSCP, tables B-1 to B-3). The sub-code of an invalid command is the offset.
#[test]
fn errors() {
    let mut t = Test::online("errors");
    let buffer = u32::from(BUFFER);
    assert_eq!(t.transfer(READ, 512, buffer, BLOCKS), (28 << 8 | 1, 0));
    assert_eq!(t.transfer(READ, 1024, buffer, BLOCKS - 1), (12 << 8 | 1, 0));
    assert_eq!(t.transfer(READ, !1, buffer, 0), (12 << 8 | 1, 0));
    assert_eq!(t.transfer(READ, 512, buffer + 1, 0), (0o51, 0));
    assert_eq!(t.transfer(WRITE, 511, buffer, 0), (0o111, 0));
    // There is no memory from 4000000 on: the map has an entry for it.
    t.put(0o17_770_204, 0o177000);
    t.put(0o17_770_206, 0o17);
    t.put(0o17_770_200, 0);
    t.put(0o17_770_202, 0);
    t.m.bus.unibus_map(true);
    assert_eq!(t.transfer(READ, 2048, 0o20000, 0), (0o151, 512));
    assert_eq!(t.transfer(WRITE, 2048, 0o20000, 0), (0o151, 512));
    // The first address of the I/O page is the end of the memory on the Unibus.
    assert_eq!(t.transfer(READ, 512, 0o760000, 0), (0o151, 0));
    let end = t.order(0o77, 1, &[0]);
    assert_eq!(end[4..6], [END, 8 << 8 | 1]);
    let end = t.order(WRITE, 1, &[0o10000]);
    assert_eq!(end[4..6], [END, 10 << 8 | 1], "the modifier Force Error");
    assert_eq!(t.order(REPLACE, 1, &[0; 11])[5], 12 << 8 | 1);
    // A message that is too short for its parameters.
    t.send(READ, 1, &[0; 11]);
    let at = COMMAND + (t.command + COMMANDS - 1) % COMMANDS * SPACE;
    t.set_words(at - 4, &[20]);
    t.get(IP);
    t.wait(200);
    assert_eq!(t.answer().unwrap()[2..][4..6], [END, 1]);
}

#[test]
fn write_protection() {
    let mut t = Test::online("protect");
    let buffer = u32::from(BUFFER);
    // The flag Write Protect of the software is only for the modifier Enable Set Write Protect.
    assert_eq!(t.order(SET_UNIT, 1, &[0, 0, 0o10000])[7], 0);
    assert_eq!(t.transfer(WRITE, 512, buffer, 0), (0, 512));
    assert_eq!(t.order(SET_UNIT, 1, &[4, 0, 0o10000])[7], 0o10000);
    assert_eq!(t.transfer(WRITE, 512, buffer, 0), (0o10006, 0));
    assert_eq!(t.order(SET_UNIT, 1, &[4, 0, 0])[7], 0);
    assert_eq!(t.transfer(ERASE, 512, 0, 0), (0, 512));
    let copy = t.image.try_clone().unwrap();
    t.m.attach_disk(1, copy, true, RA92).unwrap();
    assert_eq!(t.transfer(READ, 512, buffer, 0), (4, 0), "a new disk");
    assert_eq!(t.order(ONLINE, 1, &[0; 12])[7], 0o20000);
    assert_eq!(t.transfer(WRITE, 512, buffer, 0), (0o20006, 0));
    assert_eq!(t.transfer(READ, 512, buffer, 0), (0, 512));
}

// The message AVAILABLE (MSCP, 6.21): only for a host that wants attention messages.
#[test]
fn a_new_disk() {
    let mut t = Test::running("new");
    let kind = Some(DiskType::Mscp(MscpType::Rd53));
    t.m.attach_disk(3, image("other"), false, kind).unwrap();
    t.m.wake();
    t.wait(1000);
    assert_eq!(t.answer(), None);
    assert_eq!(t.order(SET_CONTROLLER, 0, &[0, 0, 0o200])[5], 0);
    t.m.attach_disk(3, image("third"), false, kind).unwrap();
    t.m.wake();
    t.wait(200);
    let message = t.answer().unwrap();
    assert_eq!(message[1], 0, "no credit");
    assert_eq!(message[2..][..6], [0, 0, 3, 0, 0o100, 0]);
    assert_eq!(message[2..][13] >> 8, 2);
    // "DU", "RD" and 53: D is three letters after A, which is at bit 12.
    let low = 0o10120 - 80 + 53 + (3 << 12);
    assert_eq!(message[2..][14..16], [low, 0o22544]);
    t.wait(1000);
    assert_eq!(t.answer(), None);
    let end = t.order(ONLINE, 3, &[0; 12]);
    assert_eq!(u32::from(end[19]) << 16 | u32::from(end[18]), 138_672);
    let four = t.m.attach_disk(4, image("four"), false, RA92);
    assert!(four.is_err(), "the controller has four units");
}

// The interrupts of the steps and of the rings (UP, 4.2.3 and 9.2.1).
#[test]
fn interrupts() {
    let mut t = Test::new("interrupts");
    let taken = |t: &mut Test| {
        let level = t.m.bus.request();
        if level != 0 {
            assert_eq!(level, 5);
            assert_eq!(t.m.bus.acknowledge(5), VECTOR);
            assert_eq!(t.m.bus.request(), 0);
        }
        level != 0
    };
    t.put(IP, 0);
    t.wait(200);
    assert!(!taken(&mut t), "the start of step 1");
    for (n, word) in [FIRST | 0o200 | (VECTOR / 4), RINGS, 0]
        .into_iter()
        .enumerate()
    {
        t.put(SA, word);
        assert!(!taken(&mut t));
        t.wait(200);
        assert!(taken(&mut t), "the end of step {}", n + 1);
    }
    t.release(0);
    t.release(1);
    t.put(SA, 1);
    t.wait(200);
    assert!(!taken(&mut t), "the end of step 4");
    // The ring of the responses gets its first one: an interrupt, and the word before the ring. The
    // program has 20 ms to take the response without it.
    t.send(SET_CONTROLLER, 0, &[0, 0]);
    t.send(GET_COMMAND_STATUS, 1, &[0]);
    t.get(IP);
    t.wait(19_900);
    assert!(!taken(&mut t));
    assert_eq!(indicators(&t), [false; 2]);
    t.wait(200);
    assert!(taken(&mut t));
    assert_eq!(indicators(&t), [false, true]);
    t.set_words(RINGS - 2, &[0]);
    t.wait(50_000);
    assert!(!taken(&mut t));
    assert!(t.answer().is_some() && t.answer().is_some());
    // The program takes the responses: no interrupt.
    for _ in 0..2 {
        t.send(GET_COMMAND_STATUS, 1, &[0]);
    }
    t.get(IP);
    assert!(t.answer().is_some() && t.answer().is_some());
    t.wait(50_000);
    assert!(!taken(&mut t));
    assert_eq!(indicators(&t), [false; 2]);
    // It takes only the first one.
    for _ in 0..2 {
        t.send(GET_COMMAND_STATUS, 1, &[0]);
    }
    t.get(IP);
    assert!(t.answer().is_some());
    t.wait(20_100);
    assert!(taken(&mut t) && t.answer().is_some());
    t.set_words(RINGS - 2, &[0]);
    // The time for a later response starts again.
    t.order(GET_COMMAND_STATUS, 1, &[0]);
    t.wait(15_000);
    t.send(GET_COMMAND_STATUS, 1, &[0]);
    t.get(IP);
    t.wait(15_000);
    assert!(!taken(&mut t));
    t.wait(5_100);
    assert!(taken(&mut t) && t.answer().is_some());
    t.set_words(RINGS - 2, &[0]);
    // Without the flag in the descriptor, no interrupt comes.
    t.set_words(RINGS + 4 * t.response + 2, &[OWN]);
    t.send(GET_COMMAND_STATUS, 1, &[0]);
    t.get(IP);
    t.wait(50_000);
    assert!(!taken(&mut t) && t.answer().is_some());
    // Three commands for two places: the port needs a place, so the interrupt comes at once.
    for _ in 0..3 {
        t.send(GET_COMMAND_STATUS, 1, &[0]);
    }
    t.get(IP);
    assert!(taken(&mut t));
    assert_eq!(indicators(&t), [false, true]);
    t.set_words(RINGS - 2, &[0]);
    assert!(t.answer().is_some() && t.answer().is_some());
    t.wait(200);
    assert!(t.answer().is_some());
    t.wait(50_000);
    assert!(!taken(&mut t));
    // A full ring of commands with the flag: the port takes the first one.
    for _ in 0..COMMANDS {
        t.send(GET_COMMAND_STATUS, 1, &[0]);
    }
    for n in 0..COMMANDS {
        t.set_words(COMMAND_RING + 4 * n + 2, &[OWN | FLAG]);
    }
    t.get(IP);
    assert!(taken(&mut t));
    assert_eq!(indicators(&t), [true, true]);
    t.set_words(RINGS - 4, &[0, 0]);
    // There are two places for responses. The port waits for more, and needs no read of IP then.
    t.wait(1000);
    assert!(t.answer().is_some() && t.answer().is_some());
    assert_eq!(t.answer(), None);
    t.wait(200);
    assert!(t.answer().is_some() && t.answer().is_some());
    t.wait(50_000);
    assert!(!taken(&mut t));
    assert_eq!(indicators(&t), [false; 2], "only one transition from full");
    assert_eq!(t.m.bus.mscp.counts.interrupts, 8, "those that the CPU took");
}

// The numbers for the lamps of the front panel. The initialization has a write of IP and three steps.
#[test]
fn counts() {
    let mut t = Test::online("counts");
    for (opcode, block) in [(WRITE, 5), (READ, 5), (READ, 6)] {
        assert_eq!(
            t.transfer(opcode, 512, BUFFER.into(), block),
            (0, 512),
            "{opcode:o}"
        );
    }
    // There is no unit 2.
    t.order(READ, 2, &[0; 12]);
    let mut counts = Counts {
        all: 4 + 2 + 3 + 1,
        reads: 2,
        writes: 1,
        interrupts: 0,
        units: [0, 4, 0, 0],
    };
    assert_eq!(t.m.bus.mscp.counts, counts);
    t.put(IP, 1);
    counts.all += 1;
    assert_eq!(t.m.bus.mscp.counts, counts);
}

/// Which of the two words before the rings tell of an interrupt: for the commands, and for the responses.
fn indicators(t: &Test) -> [bool; 2] {
    [0, 1].map(|n| t.words(RINGS - 4, 2)[n] != 0)
}

// The fatal errors (UP, chapter 7): the controller stops until an initialization.
#[test]
fn fatal_errors() {
    let mut t = Test::online("fatal");
    // A command with another connection.
    t.send(GET_COMMAND_STATUS, 1, &[0]);
    let at = COMMAND + (t.command + COMMANDS - 1) % COMMANDS * SPACE;
    t.set_words(at - 2, &[0o400]);
    t.get(IP);
    t.wait(200);
    assert_eq!(t.get(SA), 0o100000 | 14);
    t.get(IP);
    t.put(SA, 1);
    t.wait(1000);
    assert_eq!((t.get(SA), t.answer()), (0o100000 | 14, None));
    t.start(FIRST);
    assert_eq!(
        t.order(GET_UNIT_STATUS, 1, &[0])[5],
        4,
        "the unit is offline"
    );
    // A command in the I/O page: nothing answers.
    t.send(GET_COMMAND_STATUS, 1, &[0]);
    let n = (t.command + COMMANDS - 1) % COMMANDS;
    t.set_words(COMMAND_RING + 4 * n, &[0o160004, OWN | 3]);
    t.get(IP);
    t.wait(200);
    assert_eq!(t.get(SA), 0o100000 | 1);
    // A response there.
    t.start(FIRST);
    t.set_words(RINGS, &[0o160000, OWN | 3]);
    t.send(GET_COMMAND_STATUS, 1, &[0]);
    t.get(IP);
    t.wait(200);
    assert_eq!(t.get(SA), 0o100000 | 2);
    // The rings there.
    t.put(IP, 0);
    for word in [0o100000, 0o160000, 3] {
        t.wait(200);
        t.put(SA, word);
    }
    t.wait(200);
    assert_eq!(t.get(SA), 0o100000 | 7);
    // A bus INIT starts the controller again. In step 1, bit 15 must be 1.
    t.m.bus.reset();
    assert_eq!(t.get(SA), 0);
    t.wait(200);
    t.put(SA, 0);
    t.wait(200);
    assert_eq!(t.get(SA) & 0o174000, 0o4000);
}

/// The start of a system as a boot ROM does it: block 0 is at 0, with the unit and the address of IP.
#[test]
fn a_start_from_the_disk() {
    let mut t = Test::new("boot");
    t.image.write_all_at(&[0o240, 0, 0o1, 0o2], 0).unwrap();
    t.m.boot_disk(1).unwrap();
    assert_eq!(t.words(0, 3), [0o240, 0o1001, 0]);
    let r = t.m.cpu.registers();
    assert_eq!((r[0], r[1], r[7]), (1, 0o172150, 0));
    assert!(t.m.boot_disk(0).is_err());
}

/// The size of an image selects the type, but never an RD53.
#[test]
fn the_type_of_an_image() {
    let mut m = Machine::new(MEMORY);
    for (size, mscp) in [(138_672 * 512, false), (u64::from(BLOCKS) * 512, true)] {
        let file = image("size");
        file.set_len(size).unwrap();
        m.attach_disk(0, file, false, None).unwrap();
        assert_eq!(m.bus.mscp.has(0), mscp);
        assert_eq!(m.bus.massbus.drives[0].is_some(), !mscp);
    }
    let file = image("large");
    file.set_len(u64::from(BLOCKS) * 512 + 1).unwrap();
    assert!(m.attach_disk(0, file, false, None).is_err());
    m.detach_disk(0);
    assert!(!m.bus.mscp.has(0));
}
