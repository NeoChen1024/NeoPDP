//! The TM11 against the PDP-11 Peripherals Handbook of 1976, pages 4-501 to 4-513. The
//! addresses and the bits are here in octal a second time, from the handbook.

use std::fs::File;
use std::io::Read;

use kb11_core_soft::Bus;
use kb11_machine::{MEMORY, Machine};

const MTS: u32 = 0o17_772_520;
const MTC: u32 = 0o17_772_522;
const MTBRC: u32 = 0o17_772_524;
const MTCMA: u32 = 0o17_772_526;
const MTD: u32 = 0o17_772_530;
const MTRD: u32 = 0o17_772_532;

// MTS
const ILLEGAL: u16 = 0o100000;
const END_OF_FILE: u16 = 0o40000;
const PARITY: u16 = 0o10000;
const LENGTH: u16 = 0o1000;
const BAD_TAPE: u16 = 0o400;
const NO_MEMORY: u16 = 0o200;
const SELECTED: u16 = 0o100;
const BEGINNING: u16 = 0o40;
const WRITE_LOCK: u16 = 0o4;
const REWINDS: u16 = 0o2;
const UNIT_READY: u16 = 0o1;

// MTC
const ERROR: u16 = 0o100000;
const DENSITY: u16 = 0o60000;
const CLEAR: u16 = 0o10000;
const READY: u16 = 0o200;
const ENABLE: u16 = 0o100;
const OFF_LINE: u16 = 0o1;
const READ: u16 = 0o3;
const WRITE: u16 = 0o5;
const WRITE_EOF: u16 = 0o7;
const FORWARD: u16 = 0o11;
const REVERSE: u16 = 0o13;
const WRITE_GAP: u16 = 0o15;
const REWIND: u16 = 0o17;

/// Records of 6, 3 and 2 bytes, a tape mark, a record of 4 bytes, and two marks.
const RECORDS: [&[u8]; 7] = [b"abcdef", b"ghi", b"jk", b"", b"lmno", b"", b""];

fn image(records: &[&[u8]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for r in records {
        let count = (r.len() as u32).to_le_bytes();
        bytes.extend(count);
        if !r.is_empty() {
            bytes.extend(*r);
            bytes.extend(std::iter::repeat_n(0, r.len() % 2));
            bytes.extend(count);
        }
    }
    bytes
}

struct Test {
    m: Machine,
    file: File,
}

impl Test {
    /// A machine with the tape on the units 0 and 2: unit 2 is protected.
    fn new(name: &str, image: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!("tm11-{}-{name}", std::process::id()));
        std::fs::write(&path, image).unwrap();
        let open = || File::options().read(true).write(true).open(&path).unwrap();
        let mut m = Machine::new(MEMORY);
        m.bus.tape.mount(0, open(), false).unwrap();
        m.bus.tape.mount(2, open(), true).unwrap();
        let file = open();
        std::fs::remove_file(&path).unwrap();
        // WAIT; BR to it: the time goes on, and no interrupt comes.
        m.bus.memory.words_mut()[..2].copy_from_slice(&[0o000001, 0o000776]);
        m.cpu.start(0, 0o340);
        Self { m, file }
    }

    fn get(&mut self, register: u32) -> u16 {
        self.m.bus.read(register).unwrap()
    }

    fn put(&mut self, register: u32, word: u16) {
        self.m.bus.write(register, word).unwrap();
    }

    fn wait(&mut self, time: u64) {
        let until = self.m.time() + time;
        self.m.run(until);
    }

    /// Runs a function with a counter and an address. Returns MTS after it.
    fn function(&mut self, command: u16, count: u16, address: u16) -> u16 {
        self.put(MTBRC, count.wrapping_neg());
        self.put(MTCMA, address);
        self.put(MTC, DENSITY | command);
        assert_eq!(self.get(MTC) & (READY | ERROR), 0);
        assert_eq!(self.get(MTS) & UNIT_READY, 0);
        self.wait(500);
        assert_eq!(self.get(MTC) & READY, READY);
        let status = self.get(MTS);
        assert_eq!(self.get(MTC) & ERROR != 0, status & 0o177600 != 0);
        status
    }

    fn counters(&mut self) -> (u16, u16) {
        (self.get(MTBRC), self.get(MTCMA))
    }

    fn bytes(&self, address: usize, count: usize) -> Vec<u8> {
        let words = self.m.bus.memory.words();
        let bytes = words[address / 2..].iter().flat_map(|w| w.to_le_bytes());
        bytes.take(count).collect()
    }

    fn image(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        std::io::Seek::rewind(&mut &self.file).unwrap();
        (&self.file).read_to_end(&mut bytes).unwrap();
        bytes
    }
}

const GOOD: u16 = SELECTED | UNIT_READY;

// Pages 4-507 and 4-510: the counter and the address count bytes. A long record is an
// error, and a short one is not.
#[test]
fn a_read() {
    let mut t = Test::new("read", &image(&RECORDS));
    assert_eq!(t.get(MTS), GOOD | BEGINNING);
    assert_eq!(t.function(READ, 6, 0o1000), GOOD);
    assert_eq!(t.counters(), (0, 0o1006));
    assert_eq!(t.bytes(0o1000, 7), b"abcdef\0");
    // 3 bytes of a counter of 10. Bit 0 of the address reads as 0 (page 4-511).
    t.m.bus.memory.words_mut()[0o1000] = 0o52000 | 0o377;
    assert_eq!(t.function(READ, 10, 0o1776), GOOD);
    assert_eq!(t.counters(), (7u16.wrapping_neg(), 0o2000));
    assert_eq!(t.bytes(0o1776, 4), [b'g', b'h', b'i', 0o124]);
    assert_eq!(t.function(READ, 1, 0o1000), GOOD | LENGTH);
    assert_eq!((t.get(MTBRC), t.bytes(0o1000, 2)), (0, b"jb".to_vec()));
    // The mark, then the next file. A counter of 0 is 65536 bytes.
    assert_eq!(t.function(READ, 10, 0), GOOD | END_OF_FILE);
    assert_eq!(t.counters().0, 10u16.wrapping_neg());
    assert_eq!(t.function(READ, 0, 0o1000), GOOD);
    assert_eq!((t.get(MTBRC), t.bytes(0o1000, 4)), (4, b"lmno".to_vec()));
    for status in [END_OF_FILE, END_OF_FILE, BAD_TAPE, BAD_TAPE] {
        assert_eq!(t.function(READ, 10, 0), GOOD | status);
    }
}

// Pages 4-505 and 4-510: the counter counts records, and a tape mark ends the function.
// The beginning of the tape is not an error (page 4-508).
#[test]
fn spaces() {
    let mut t = Test::new("space", &image(&RECORDS));
    let minus = |n: u16| n.wrapping_neg();
    assert_eq!((t.function(FORWARD, 2, 0), t.get(MTBRC)), (GOOD, 0));
    assert_eq!(
        (t.function(FORWARD, 9, 0), t.get(MTBRC)),
        (GOOD | END_OF_FILE, minus(7))
    );
    assert_eq!(t.function(READ, 4, 0o1000), GOOD);
    assert_eq!(t.bytes(0o1000, 4), b"lmno");
    assert_eq!((t.function(REVERSE, 1, 0), t.get(MTBRC)), (GOOD, 0));
    assert_eq!(
        (t.function(REVERSE, 5, 0), t.get(MTBRC)),
        (GOOD | END_OF_FILE, minus(4))
    );
    assert_eq!((t.function(REVERSE, 2, 0), t.get(MTBRC)), (GOOD, 0));
    assert_eq!(t.function(REVERSE, 9, 0), GOOD | BEGINNING);
    assert_eq!(t.get(MTBRC), minus(8));
    assert_eq!(t.function(REVERSE, 1, 0), GOOD | BEGINNING);
}

// Page 4-510: the counter has the bytes of the record. A write ends the tape.
#[test]
fn writes() {
    let mut t = Test::new("write", &image(&RECORDS));
    t.m.bus.memory.words_mut()[0o400..0o402].copy_from_slice(&[0o061101, 0o062103]);
    assert_eq!(t.function(FORWARD, 1, 0), GOOD);
    assert_eq!(t.function(WRITE, 3, 0o1000), GOOD);
    assert_eq!(t.counters(), (0, 0o1002));
    assert_eq!(t.function(WRITE_EOF, 0, 0), GOOD);
    assert_eq!(t.function(WRITE_GAP, 2, 0o1002), GOOD);
    assert_eq!(t.image(), image(&[b"abcdef", b"AbC", b"", b"Cd"]));
    // Unit 2 has the write lock (pages 4-505 and 4-508): the tape does not start.
    t.put(MTC, 0o1000);
    assert_eq!(t.get(MTS), GOOD | BEGINNING | WRITE_LOCK);
    for command in [WRITE, WRITE_EOF, WRITE_GAP] {
        t.put(MTC, 0o1000 | command);
        assert_eq!(t.get(MTC) & (READY | ERROR), READY | ERROR);
        assert_eq!(t.get(MTS) & 0o177600, ILLEGAL);
    }
    assert_eq!(t.function(0o1000 | READ, 6, 0o2000), GOOD | WRITE_LOCK);
    assert_eq!(t.bytes(0o2000, 6), b"abcdef");
}

// Page 4-505: a unit that is not there or off-line. Page 4-509: power clear.
#[test]
fn illegal_commands() {
    let mut t = Test::new("illegal", &image(&RECORDS));
    t.put(MTC, 0o3400 | READ);
    assert_eq!((t.get(MTS), t.get(MTC) & ERROR), (ILLEGAL, ERROR));
    // A command during a function. The function goes on.
    t.put(MTC, READ);
    assert_eq!(t.get(MTS), SELECTED | BEGINNING);
    t.put(MTC, REWIND);
    assert_ne!(t.get(MTS) & ILLEGAL, 0);
    t.wait(500);
    assert_eq!(t.get(MTS), GOOD | ILLEGAL);
    t.put(MTD, 0o777);
    t.put(MTRD, 0o177777);
    assert_eq!((t.get(MTD), t.get(MTRD) & 0o77777), (0o377, 0o40000));
    t.put(MTC, DENSITY | ENABLE | CLEAR);
    assert_eq!((t.get(MTC), t.get(MTS)), (READY, GOOD));
    assert_eq!((t.counters(), t.get(MTD)), ((0, 0), 0));
    // Off line: until the operator mounts a tape.
    t.put(MTC, OFF_LINE);
    t.wait(2000);
    assert_eq!(t.get(MTS), 0);
    t.put(MTC, READ);
    assert_eq!(t.get(MTS), ILLEGAL);
    t.m.bus.tape.unmount(2);
    t.put(MTC, 0o1000);
    assert_eq!(t.get(MTS) & SELECTED, 0);
}

// Page 4-507: a location that does not exist. The address is that of the failure (page
// 4-511), and it has 18 bits, through the map of the Unibus.
#[test]
fn the_addresses() {
    let mut t = Test::new("address", &image(&RECORDS));
    assert_eq!(t.function(0o60 | READ, 6, 0o157774), GOOD | NO_MEMORY);
    assert_eq!(t.counters(), (2u16.wrapping_neg(), 0o160000));
    // A write that gets no byte writes nothing.
    assert_eq!(t.function(0o60 | WRITE, 6, 0o160000), GOOD | NO_MEMORY);
    assert_eq!(t.image(), image(&RECORDS));
    // Bit 16 counts too.
    assert_eq!(t.function(READ, 6, 0o177776), GOOD);
    assert_eq!((t.get(MTC) & 0o60, t.get(MTCMA)), (0o20, 0));
    let words = t.m.bus.memory.words();
    assert_eq!(words[0o77777], u16::from_le_bytes(*b"gh"));
    assert_eq!(words[0o100000] & 0o377, b'i'.into());
    // The entry 0 of the map, and the map is on.
    let map = 0o17_770_200;
    t.put(map, 0o20000);
    t.m.bus.unibus_map(true);
    assert_eq!(t.function(READ, 6, 0o1000), GOOD);
    assert_eq!(t.bytes(0o21000, 2), b"jk");
}

// Page 4-509: the end of a function, an error, the end of a rewind, and IE without GO.
#[test]
fn interrupts() {
    let mut t = Test::new("interrupt", &image(&RECORDS));
    // The vector 224 and the level 5 (page 4-513).
    let taken = |t: &mut Test| t.m.bus.request() == 5 && t.m.bus.acknowledge(5) == 0o224;
    t.put(MTC, ENABLE);
    assert!(taken(&mut t) && t.m.bus.request() == 0);
    t.put(MTC, ENABLE);
    assert_eq!(t.m.bus.request(), 0, "IE was on");
    t.function(ENABLE | READ, 6, 0o1000);
    assert!(taken(&mut t));
    t.function(READ, 3, 0o1000);
    assert_eq!(t.m.bus.request(), 0);
    // A rewind gives two: the control unit is ready, and the tape is at its beginning.
    t.put(MTC, ENABLE | REWIND);
    t.wait(500);
    assert_eq!(t.get(MTS), SELECTED | REWINDS);
    assert!(taken(&mut t) && t.get(MTC) & READY != 0);
    // Another unit works in that time, and a command for this one waits.
    t.put(MTC, 0o1000);
    assert_eq!(t.get(MTS), GOOD | BEGINNING | WRITE_LOCK);
    t.put(MTBRC, 0);
    t.put(MTC, ENABLE | READ);
    t.wait(300);
    assert_eq!((t.get(MTC) & READY, t.m.bus.request()), (0, 0));
    t.wait(350);
    assert!(taken(&mut t), "the rewind");
    t.wait(500);
    assert!(taken(&mut t), "the read");
    assert_eq!((t.get(MTBRC), t.get(MTS)), (6, GOOD));
    // An illegal command, and then IE goes off with the request.
    t.put(MTC, ENABLE | 0o3400 | READ);
    assert!(taken(&mut t));
    t.put(MTC, ENABLE | 0o3400 | READ);
    t.put(MTC, 0);
    assert_eq!(t.m.bus.request(), 0);
    // A command during a function is an error at once. A new function drops the request
    // that waits, and so does INIT.
    t.put(MTC, ENABLE | READ);
    t.put(MTC, ENABLE | READ);
    assert!(taken(&mut t) && t.get(MTC) & READY == 0);
    t.wait(500);
    assert_eq!(t.m.bus.request(), 5);
    t.put(MTC, ENABLE | READ);
    assert_eq!(t.m.bus.request(), 0);
    t.wait(500);
    t.m.bus.reset();
    assert_eq!(t.m.bus.request(), 0);
    // INIT stops a function.
    t.put(MTC, ENABLE | READ);
    t.m.bus.reset();
    t.wait(500);
    assert_eq!((t.m.bus.request(), t.get(MTC)), (0, READY));
}

// Page 4-512: 10 kHz, and one half of the time on.
#[test]
fn the_timer() {
    let mut t = Test::new("timer", &[]);
    let mut on = Vec::new();
    for _ in 0..1000 {
        on.push(t.get(MTRD) >> 15 != 0);
        t.wait(1);
    }
    assert_eq!(on.iter().filter(|&&x| x).count(), 500);
    assert_eq!(on.windows(2).filter(|w| w[0] != w[1]).count(), 19);
}

// The second record goes to address 0, however long it is.
#[test]
fn a_boot() {
    let program = [7; 600];
    let mut t = Test::new("boot", &image(&[b"label", &program, b""]));
    t.m.boot_tape(2).unwrap();
    assert_eq!(t.bytes(0, 601), [&program[..], &[0]].concat());
    let r = t.m.cpu.registers();
    assert_eq!((r[0], r[1], r[7]), (2, 0o172522, 0));
    assert!(t.m.boot_tape(1).is_err(), "no tape");
    let mut t = Test::new("empty", &image(&[b"label", b""]));
    assert!(t.m.boot_tape(0).unwrap_err().contains("MTS 04"));
    let mut t = Test::new("wrong", &[1, 2, 3, 4]);
    assert_eq!(t.function(READ, 1, 0), GOOD | BEGINNING | PARITY);
}
