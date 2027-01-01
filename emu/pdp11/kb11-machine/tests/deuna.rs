//! The DEUNA against its User's Guide, EK-DEUNA-UG-001 ("UG"), chapter 4. The addresses and
//! the bits are here in octal a second time, from the guide.

use kb11_core_soft::Bus;
use kb11_machine::{MEMORY, Machine};

const PCSR0: u32 = 0o17_774_510;
const PCSR1: u32 = 0o17_774_512;
const PCSR2: u32 = 0o17_774_514;
const PCSR3: u32 = 0o17_774_516;

// PCSR0 (UG, table 4-6)
const SERI: u16 = 0o100000;
const PCEI: u16 = 0o40000;
const RXI: u16 = 0o20000;
const TXI: u16 = 0o10000;
const DNI: u16 = 0o4000;
const RCBI: u16 = 0o2000;
const INTR: u16 = 0o200;
const INTE: u16 = 0o100;
const RSET: u16 = 0o40;
const GET_PCBB: u16 = 1;
const GET_CMD: u16 = 2;
const SELF_TEST: u16 = 3;
const START: u16 = 4;
const BOOT: u16 = 5;
const PDMD: u16 = 8;
const STOP: u16 = 15;

// The third and the fourth word of a descriptor (UG, tables 4-29 and 4-30)
const OWN: u16 = 0o100000;
const ERRS: u16 = 0o40000;
const MTCH: u16 = 0o20000;
const CRC: u16 = 0o4000;
const STP: u16 = 0o1000;
const ENP: u16 = 0o400;
const BUFL: u16 = 0o100000;
const UBTO: u16 = 0o40000;
const NCHN: u16 = 0o20000;

// The mode (UG, table 4-22)
const PROM: u16 = 0o100000;
const ENAL: u16 = 0o40000;
const DRDC: u16 = 0o20000;
const TPAD: u16 = 0o10000;
const DTCR: u16 = 0o10;
const LOOP: u16 = 0o4;
const HDPX: u16 = 0o1;

const ADDRESS: [u8; 6] = [0o10, 0, 0o53, 1, 2, 3];
const OTHER: [u8; 6] = [2, 0, 0, 0, 0, 9];
const BROADCAST: [u8; 6] = [0xff; 6];

/// The port control block, a block of data, the rings of 4 and 3 entries of 5 words, and
/// the buffers.
const PCB: u16 = 0o2000;
const BLOCK: u16 = 0o2100;
const TRANSMIT: u16 = 0o3000;
const RECEIVE: u16 = 0o3200;
const BUFFER: u16 = 0o10000;

struct Test {
    m: Machine,
    /// The frames on the cable.
    cable: std::sync::mpsc::Receiver<Vec<u8>>,
}

impl Test {
    fn new() -> Self {
        let mut m = Machine::new(MEMORY);
        m.bus.add_ethernet(ADDRESS);
        let (cable, frames) = std::sync::mpsc::channel();
        m.bus.network = Some(Box::new(move |frame| cable.send(frame).unwrap()));
        // WAIT; BR to it, at priority 7: the time goes on, and no interrupt comes.
        m.bus.memory.words_mut()[..2].copy_from_slice(&[0o000001, 0o000776]);
        m.cpu.start(0, 0o340);
        let mut t = Self { m, cable: frames };
        t.wait(10);
        t.put(PCSR0, 0o177400);
        t.put(PCSR2, PCB);
        t.put(PCSR3, 0);
        assert_eq!(t.command(GET_PCBB), DNI);
        t
    }

    /// The rings, the mode and the state RUNNING. The program has all descriptors.
    fn running(mode: u16) -> Self {
        let mut t = Self::new();
        t.set_words(BLOCK, &[TRANSMIT, 5 << 8, 4, RECEIVE, 5 << 8, 3]);
        assert_eq!(t.function(&[0o11, BLOCK, 0, 0]), DNI);
        assert_eq!(t.function(&[0o15, mode, 0, 0]), DNI);
        assert_eq!(t.command(START), DNI);
        assert_eq!(t.get(PCSR1), 3);
        t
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

    /// The interrupt bits, and clears them with a byte command (UG, 4.3.1).
    fn interrupts(&mut self) -> u16 {
        let word = self.get(PCSR0);
        assert_eq!(word & INTR != 0, word & 0o177400 != 0);
        let high = (word >> 8) as u8;
        self.m.bus.write_byte(PCSR0 + 1, high).unwrap();
        word & 0o177400
    }

    /// Does a port command, and returns the interrupt bits.
    fn command(&mut self, code: u16) -> u16 {
        self.put(PCSR0, code);
        assert_eq!(self.get(PCSR0), code, "no answer at once");
        self.wait(200);
        self.interrupts()
    }

    fn function(&mut self, block: &[u16]) -> u16 {
        self.set_words(PCB, block);
        self.command(GET_CMD)
    }

    fn set_words(&mut self, address: u16, words: &[u16]) {
        let at = usize::from(address) / 2;
        self.m.bus.memory.words_mut()[at..][..words.len()].copy_from_slice(words);
    }

    fn words(&self, address: u16, count: usize) -> Vec<u16> {
        self.m.bus.memory.words()[usize::from(address) / 2..][..count].to_vec()
    }

    fn bytes(&self, address: u16, count: usize) -> Vec<u8> {
        let words = self.words(address, count.div_ceil(2));
        let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        bytes.truncate(count);
        bytes
    }

    fn set_bytes(&mut self, address: u16, bytes: &[u8]) {
        for (a, &b) in (u32::from(address)..).zip(bytes) {
            self.m.bus.write_byte(a, b).unwrap();
        }
    }

    /// Gives the descriptor `n` of a ring to the DEUNA.
    fn give(&mut self, ring: u16, n: u16, length: usize, address: u16, flags: u16) {
        self.set_words(ring + 10 * n, &[length as u16, address, OWN | flags, 0, 7]);
    }

    /// The third and the fourth word of a descriptor.
    fn result(&self, ring: u16, n: u16) -> (u16, u16) {
        let words = self.words(ring + 10 * n, 5);
        assert_eq!(words[4], 7, "the word of the program");
        (words[2], words[3])
    }

    fn output(&mut self) -> Vec<Vec<u8>> {
        self.cable.try_iter().collect()
    }

    /// A frame from the network. Returns the interrupt bits after it.
    fn arrive(&mut self, frame: &[u8]) -> u16 {
        self.m.bus.ethernet_input(frame.to_vec());
        self.wait(200);
        self.interrupts()
    }
}

/// A frame with `length` bytes, from the station OTHER.
fn frame(to: [u8; 6], length: usize) -> Vec<u8> {
    let data = (0..length - 12).map(|k| (k * 7) as u8);
    to.into_iter().chain(OTHER).chain(data).collect()
}

/// The CRC of IEEE 802.3 by its polynomial, the first bit of the wire first.
fn with_crc(frame: &[u8]) -> Vec<u8> {
    let mut register = !0u32;
    for bit in frame.iter().flat_map(|b| (0..8).map(move |k| b >> k & 1)) {
        let out = (register >> 31) as u8 ^ bit;
        register = register << 1 ^ if out != 0 { 0x04c1_1db7 } else { 0 };
    }
    let crc = (!register).to_be_bytes().map(u8::reverse_bits);
    [frame, &crc].concat()
}

// UG, table 4-6, example 4-1 and figure 4-30.
#[test]
fn the_registers() {
    let mut m = Machine::new(MEMORY);
    assert_eq!((m.bus.read(PCSR0), m.bus.write(PCSR3, 0)), (None, None));
    m.bus.add_ethernet(ADDRESS);
    let mut t = Test::new();
    // After a reset, the self-test ends with DNI, and the state is READY.
    t.put(PCSR2, 0o123457);
    t.put(PCSR3, 0o177777);
    t.put(PCSR0, INTE);
    t.put(PCSR0, RSET);
    assert_eq!((t.get(PCSR0), t.get(PCSR1)), (0, 0));
    t.wait(200);
    assert_eq!((t.get(PCSR0), t.get(PCSR1)), (DNI | INTR, 2));
    assert_eq!((t.get(PCSR2), t.get(PCSR3)), (0o123456, 3));
    // A 1 in the high byte clears a bit, and the low byte stays.
    m.bus.reset();
    t.m.bus.write_byte(PCSR0 + 1, 0o367).unwrap();
    assert_eq!(t.get(PCSR0), DNI | INTR);
    t.m.bus.write_byte(PCSR0 + 1, 0o10).unwrap();
    assert_eq!(t.get(PCSR0), 0);
    // The command field does not change with INTE.
    t.put(PCSR2, PCB);
    t.put(PCSR3, 0);
    assert_eq!((t.command(GET_PCBB), t.command(GET_CMD)), (DNI, DNI));
    t.put(PCSR0, 0o100);
    assert_eq!(t.get(PCSR0), 0o102);
    t.wait(200);
    assert_eq!(t.get(PCSR0), 0o102, "no command");
    t.put(PCSR0, 0o101);
    assert_eq!(t.get(PCSR0), 0o101);
    t.wait(200);
    assert_eq!(t.get(PCSR0), DNI | INTR | 0o101);
    // INIT does the same as RSET. PCSR1 is read only.
    t.m.bus.reset();
    t.put(PCSR1, 0o177777);
    assert_eq!((t.get(PCSR0), t.get(PCSR1)), (0, 0));
    t.wait(200);
    assert_eq!((t.get(PCSR0), t.get(PCSR1)), (DNI | INTR, 2));
}

// UG, table 4-6: the codes, and table 4-36: the states.
#[test]
fn the_commands() {
    let mut t = Test::new();
    for (code, bits, state) in [
        (0, 0, 2),
        (6, 0, 2),
        (7, 0, 2),
        (9, DNI, 2),
        (14, DNI, 2),
        (PDMD, DNI, 2),
        (STOP, DNI, 2),
        (START, DNI, 3),
        (START, DNI, 3),
        (STOP, DNI, 2),
        (SELF_TEST, DNI, 0),
    ] {
        t.put(PCSR0, code);
        t.wait(110);
        assert_eq!(t.get(PCSR1), state, "{code}");
        t.wait(200);
        assert_eq!(t.interrupts(), bits, "{code}");
    }
    // Two commands without a wait. Then a primary load takes no command.
    t.put(PCSR0, START);
    t.put(PCSR0, STOP);
    t.wait(110);
    assert_eq!((t.interrupts(), t.get(PCSR1)), (DNI, 3));
    t.wait(110);
    assert_eq!((t.interrupts(), t.get(PCSR1)), (DNI, 2));
    assert_eq!((t.command(BOOT), t.get(PCSR1)), (0, 1));
    assert_eq!((t.command(START), t.get(PCSR1)), (0, 1));
}

// UG, 4.3.1 and 2.4.3.1: one vector, 120.
#[test]
fn interrupts() {
    let mut t = Test::running(0);
    let taken = |t: &mut Test| t.m.bus.request() == 5 && t.m.bus.acknowledge(5) == 0o120;
    t.put(PCSR0, GET_PCBB);
    t.wait(200);
    assert_eq!(t.m.bus.request(), 0);
    // INTE with a bit that is on.
    t.put(PCSR0, INTE);
    assert!(taken(&mut t) && t.m.bus.request() == 0);
    // Another bit, before the program clears the first one.
    t.give(RECEIVE, 0, 100, BUFFER, 0);
    t.m.bus.ethernet_input(frame(ADDRESS, 60));
    t.wait(200);
    assert_eq!(t.get(PCSR0) & 0o177400, DNI | RXI);
    assert!(taken(&mut t));
    // The program clears all bits: no request stays.
    t.put(PCSR0, INTE | PDMD);
    t.wait(200);
    assert_eq!(t.m.bus.request(), 5);
    t.m.bus.write_byte(PCSR0 + 1, 0o50).unwrap();
    assert_eq!((t.get(PCSR0) & INTR, t.m.bus.request()), (0, 0));
    t.put(PCSR0, INTE | PDMD);
    t.wait(200);
    t.put(PCSR0, 0);
    assert_eq!(t.m.bus.request(), 0);
    // INTE with no bit that is on.
    assert_eq!(t.interrupts(), DNI);
    t.put(PCSR0, INTE);
    assert_eq!(t.m.bus.request(), 0);
}

// UG, tables 4-15 and 4-16.
#[test]
fn the_physical_address() {
    let mut t = Test::new();
    let address = [0o10, 0o000453, 0o001402];
    for code in [2, 4] {
        assert_eq!(t.function(&[code, 0, 0, 0]), DNI);
        assert_eq!(t.words(PCB, 4), [&[code], &address[..]].concat());
    }
    let new = [0o000252, 0o002004, 0o004003];
    assert_eq!(t.function(&[&[5], &new[..]].concat()), DNI);
    for (code, want) in [(4, new), (2, address)] {
        assert_eq!(t.function(&[code, 0, 0, 0]), DNI);
        assert_eq!(t.words(PCB + 2, 3), want);
    }
    assert_eq!(t.function(&[5, 1, 0, 0]), PCEI, "an address of a group");
    assert_eq!(t.function(&[0o402, 0, 0, 0]), PCEI);
    // The functions of the T11, those for the maintenance, and no function.
    for code in [1, 0o20, 0o21, 0o22, 0o23, 0o24, 0o25, 0o26, 0o377] {
        assert_eq!(t.function(&[code, 0, 0, 0]), PCEI, "{code:o}");
    }
    assert_eq!(t.get(PCSR1), 2, "not a timeout");
    assert_eq!((t.function(&[0]), t.function(&[3])), (DNI, DNI));
    // Nothing answers in the I/O page.
    t.put(PCSR2, 0o160000);
    t.put(PCSR3, 3);
    assert_eq!(t.command(GET_PCBB), DNI);
    assert_eq!((t.command(GET_CMD), t.get(PCSR1)), (PCEI, 0o202));
    t.put(PCSR2, PCB);
    t.put(PCSR3, 0);
    assert_eq!(t.command(GET_PCBB), DNI);
    assert_eq!((t.function(&[0]), t.get(PCSR1)), (DNI, 2));
}

// UG, tables 4-17, 4-18, 4-19 and 4-22.
#[test]
fn the_lists() {
    let mut t = Test::new();
    // Two addresses of groups.
    let list = [0o1253, 1, 2, 0o1, 3, 4];
    t.set_words(BLOCK, &list);
    assert_eq!(t.function(&[7, BLOCK, 2 << 8, 0]), DNI);
    t.set_words(BLOCK, &[0; 9]);
    assert_eq!(t.function(&[6, BLOCK, 1 << 8, 0]), DNI);
    assert_eq!(t.words(BLOCK, 4), [0o1253, 1, 2, 0]);
    assert_eq!(t.function(&[6, BLOCK, 10 << 8, 0]), DNI);
    assert_eq!(t.words(BLOCK, 7), [&list[..], &[0]].concat());
    for (code, count, bits) in [(6, 0, PCEI), (6, 11, PCEI), (7, 11, PCEI)] {
        assert_eq!(t.function(&[code, BLOCK, count << 8, 0]), bits);
    }
    assert_eq!(t.function(&[6, BLOCK + 1, 1 << 8, 0]), PCEI);
    assert_eq!(t.function(&[6, BLOCK, 1 << 8 | 4, 0]), PCEI);
    t.set_words(BLOCK, &[2, 0, 0]);
    assert_eq!(t.function(&[7, BLOCK, 1 << 8, 0]), PCEI, "not a group");
    assert_eq!(t.function(&[0o16, 0, 0, 0]), DNI);
    assert_eq!(t.words(PCB + 4, 2), [2 << 8 | 10, 32], "the list stays");
    assert_eq!(t.function(&[7, BLOCK, 0, 0]), DNI);
    assert_eq!(t.function(&[0o16, 0, 0, 0]), DNI);
    assert_eq!(t.words(PCB + 4, 1), [10]);
    // The rings.
    let rings = [0o1000, 5 << 8 | 1, 6, 0o2000, 7 << 8 | 2, 9];
    t.set_words(BLOCK, &rings);
    assert_eq!(t.function(&[0o11, BLOCK, 0, 0]), DNI);
    t.set_words(BLOCK, &[0; 6]);
    assert_eq!(t.function(&[0o10, BLOCK, 0, 0]), DNI);
    assert_eq!(t.words(BLOCK, 6), rings);
    for (word, bad) in [
        (0, 0o1001),
        (1, 5 << 8 | 4),
        (3, 0o2001),
        (4, 5 << 8 | 0o200),
        (5, 1),
    ] {
        let mut rings = rings;
        rings[word] = bad;
        t.set_words(BLOCK, &rings);
        assert_eq!(t.function(&[0o11, BLOCK, 0, 0]), PCEI, "{word}");
    }
    t.set_words(BLOCK, &rings);
    assert_eq!(t.function(&[0o11, BLOCK + 1, 0, 0]), PCEI);
    assert_eq!(t.command(START), DNI);
    assert_eq!(t.function(&[0o11, BLOCK, 0, 0]), PCEI, "RUNNING");
    // The mode.
    assert_eq!(t.function(&[0o15, 0o175015, 0, 0]), DNI);
    assert_eq!(t.function(&[0o14, 0, 0, 0]), DNI);
    assert_eq!(t.words(PCB + 2, 1), [0o175015]);
    for bit in [0o2, 0o20, 0o400, 0o2000] {
        assert_eq!(t.function(&[0o15, bit, 0, 0]), PCEI, "{bit:o}");
    }
}

// UG, 4.9.4.2, and tables 4-29 and 4-33.
#[test]
fn a_transmission() {
    let mut t = Test::running(TPAD | HDPX);
    // From an odd address, with an odd length. The DEUNA puts its address and zeros in.
    let short = frame(OTHER, 21);
    t.set_bytes(BUFFER, &[0; 100]);
    t.set_bytes(BUFFER + 1, &short);
    t.give(TRANSMIT, 0, 21, BUFFER + 1, STP | ENP);
    // For all stations, and for this one.
    let long = frame(BROADCAST, 1514);
    t.set_bytes(0o20000, &long);
    t.give(TRANSMIT, 1, 1514, 0o20000, STP | ENP);
    t.wait(1000);
    assert!(t.output().is_empty(), "no polling demand");
    assert_eq!(t.command(PDMD), DNI | TXI);
    let out = t.output();
    assert_eq!(out.len(), 2);
    let mut want = short;
    want[6..12].copy_from_slice(&ADDRESS);
    want.resize(60, 0);
    assert_eq!(out[0], want);
    assert_eq!((out[1].len(), &out[1][12..]), (1514, &long[12..]));
    assert_eq!(t.result(TRANSMIT, 0), (STP | ENP, 0));
    assert_eq!(t.result(TRANSMIT, 1), (STP | ENP | MTCH, 0));
    assert_eq!(t.command(PDMD), DNI, "nothing to send");
    // The ring goes on where it was, and START begins at its base again.
    t.give(TRANSMIT, 0, 60, BUFFER, STP | ENP);
    assert_eq!((t.command(PDMD), t.output().len()), (DNI, 0));
    assert_eq!((t.command(START), t.command(PDMD)), (DNI, DNI), "it runs");
    assert_eq!(t.command(STOP), DNI);
    t.give(TRANSMIT, 2, 60, BUFFER, STP | ENP);
    assert_eq!((t.command(PDMD), t.output().len()), (DNI, 0), "READY");
    assert_eq!(t.command(START), DNI);
    assert_eq!((t.command(PDMD), t.output().len()), (DNI | TXI, 1));
}

#[test]
fn a_transmission_in_parts() {
    let mut t = Test::running(TPAD);
    let data = frame(OTHER, 60);
    t.set_bytes(BUFFER, &data[..10]);
    t.set_bytes(BUFFER + 0o101, &data[10..33]);
    t.set_bytes(BUFFER + 0o200, &data[33..]);
    t.give(TRANSMIT, 0, 10, BUFFER, STP);
    t.give(TRANSMIT, 1, 23, BUFFER + 0o101, 0);
    t.give(TRANSMIT, 2, 27, BUFFER + 0o200, ENP);
    assert_eq!(t.command(PDMD), DNI | TXI);
    let out = t.output();
    assert_eq!((out.len(), &out[0][12..]), (1, &data[12..]));
    for (n, flags) in [STP, 0, ENP].into_iter().enumerate() {
        assert_eq!(t.result(TRANSMIT, n as u16), (flags, 0));
    }
    // The next descriptor is that of the program: around the end of the ring.
    t.give(TRANSMIT, 3, 20, BUFFER, STP);
    assert_eq!(t.command(PDMD), DNI | TXI);
    assert_eq!(t.result(TRANSMIT, 3), (STP | ERRS, BUFL));
    // The next one starts a frame, which goes. Then one without a start.
    t.give(TRANSMIT, 0, 20, BUFFER, STP);
    t.give(TRANSMIT, 1, 20, BUFFER, STP | ENP);
    t.give(TRANSMIT, 2, 20, BUFFER, ENP);
    assert_eq!((t.command(PDMD), t.output().len()), (DNI | TXI, 1));
    assert_eq!(t.result(TRANSMIT, 0), (STP | ERRS, BUFL));
    assert_eq!(t.result(TRANSMIT, 1), (STP | ENP, 0));
    assert_eq!(t.result(TRANSMIT, 2), (ENP | ERRS, BUFL));
}

// UG, table 4-29: the lengths in each mode.
#[test]
fn the_length_of_a_frame() {
    for (mode, shortest, longest) in [(TPAD, 14, 1514), (0, 60, 1514), (DTCR, 64, 1518)] {
        let mut t = Test::running(mode);
        for (n, length) in [shortest - 1, shortest, longest, longest + 1]
            .into_iter()
            .enumerate()
        {
            t.give(TRANSMIT, n as u16, length, BUFFER, STP | ENP);
        }
        assert_eq!(t.command(PDMD), DNI | TXI);
        let results: Vec<_> = (0..4).map(|n| t.result(TRANSMIT, n)).collect();
        let (good, bad) = ((STP | ENP, 0), (STP | ENP | ERRS, BUFL));
        assert_eq!(results, [bad, good, good, bad], "{mode:o}");
        // The CRC of the program is not in the frame here.
        let lengths: Vec<_> = t.output().iter().map(Vec::len).collect();
        assert_eq!(lengths, [60, 1514], "{mode:o}");
    }
    // Two parts that are too long.
    let mut t = Test::running(0);
    t.give(TRANSMIT, 0, 1000, BUFFER, STP);
    t.give(TRANSMIT, 1, 1000, BUFFER, ENP);
    assert_eq!(t.command(PDMD), DNI | TXI);
    assert_eq!(t.result(TRANSMIT, 0), (STP, 0));
    assert_eq!(t.result(TRANSMIT, 1), (ENP | ERRS, BUFL));
    // The counter of the frames that did not go (UG, table 4-21).
    assert_eq!(t.function(&[0o12, BLOCK, 0, 64]), DNI);
    assert_eq!(t.words(BLOCK + 0o70, 2), [0o20, 1]);
    // A buffer in the I/O page.
    t.give(TRANSMIT, 2, 60, 0o160000, STP | ENP | 3);
    assert_eq!(t.command(PDMD), DNI | TXI);
    assert_eq!(t.result(TRANSMIT, 2), (STP | ENP | ERRS | 3, UBTO));
}

// UG, 4.9.4.1 and table 4-30. The buffer has the CRC too.
#[test]
fn a_reception() {
    let mut t = Test::running(0);
    let one = frame(ADDRESS, 61);
    t.set_words(BUFFER, &[0o125252; 40]);
    t.give(RECEIVE, 0, 1518, BUFFER, 0);
    assert_eq!(t.arrive(&one), RXI);
    assert_eq!(t.result(RECEIVE, 0), (STP | ENP, 65));
    assert_eq!(t.bytes(BUFFER, 65), with_crc(&one));
    assert_eq!(t.words(BUFFER + 66, 1), [0o125252]);
    // A frame from the NAT can be short.
    t.give(RECEIVE, 1, 64, BUFFER, 0);
    assert_eq!(t.arrive(&one[..42]), RXI);
    assert_eq!(t.result(RECEIVE, 1), (STP | ENP, 64));
    let mut long = one[..42].to_vec();
    long.resize(60, 0);
    assert_eq!(t.bytes(BUFFER, 64), with_crc(&long));
    // No buffer: the frames wait in their order.
    let two = frame(BROADCAST, 1514);
    assert_eq!((t.arrive(&one), t.arrive(&two)), (0, 0));
    t.give(RECEIVE, 2, 1518, BUFFER, 0);
    t.wait(1000);
    assert_eq!(t.result(RECEIVE, 2), (STP | ENP, 65));
    t.give(RECEIVE, 0, 1518, BUFFER, 0);
    t.wait(1000);
    assert_eq!(
        (t.interrupts(), t.result(RECEIVE, 0)),
        (RXI, (STP | ENP, 1518))
    );
    assert_eq!(t.bytes(BUFFER, 1518), with_crc(&two));
    // The frames that are not possible.
    t.give(RECEIVE, 1, 1518, BUFFER, 0);
    assert_eq!(
        (t.arrive(&frame(ADDRESS, 1515)), t.arrive(&one[..13])),
        (0, 0)
    );
    // Three frames wait, and keep their order.
    assert_eq!(t.arrive(&one), RXI);
    for length in [60, 61, 62] {
        assert_eq!(t.arrive(&frame(ADDRESS, length)), 0);
    }
    t.wait(1000);
    for n in 0..3 {
        t.give(RECEIVE, n, 1518, BUFFER, 0);
    }
    t.wait(2000);
    assert_eq!(t.interrupts(), RXI);
    assert_eq!([2, 0, 1].map(|n| t.result(RECEIVE, n).1), [64, 65, 66]);
    // STOP drops a frame that waits.
    assert_eq!(t.arrive(&one), 0);
    assert_eq!((t.command(STOP), t.command(START)), (DNI, DNI));
    t.give(RECEIVE, 0, 1518, BUFFER, 0);
    t.wait(2000);
    assert_eq!(t.interrupts(), 0);
}

#[test]
fn a_reception_in_parts() {
    let mut t = Test::running(0);
    let data = with_crc(&frame(ADDRESS, 60));
    for (n, length) in [20, 30, 14].into_iter().enumerate() {
        t.give(RECEIVE, n as u16, length, BUFFER + 0o100 * n as u16, 0);
    }
    assert_eq!(t.arrive(&data[..60]), RXI);
    assert_eq!(t.result(RECEIVE, 0), (STP, 0));
    assert_eq!(t.result(RECEIVE, 1), (0, 0));
    assert_eq!(t.result(RECEIVE, 2), (ENP, 64));
    let parts = [(0, 20), (0o100, 30), (0o200, 14)];
    let parts = parts.map(|(at, n)| t.bytes(BUFFER + at, n));
    assert_eq!(parts.concat(), data);
    // The program has the next buffer.
    t.give(RECEIVE, 0, 20, BUFFER, 0);
    assert_eq!(t.arrive(&data[..60]), RXI);
    assert_eq!(t.result(RECEIVE, 0), (STP | ENP | ERRS, BUFL | 20));
    assert_eq!(t.function(&[0o12, BLOCK, 0, 64]), DNI);
    assert_eq!(t.words(BLOCK + 0o32, 1), [1]);
    // A buffer in the I/O page.
    t.give(RECEIVE, 1, 64, 0o160000, 3);
    assert_eq!(t.arrive(&data[..60]), RXI);
    let (flags, result) = t.result(RECEIVE, 1);
    assert_eq!((flags, result & 0o170000), (STP | ENP | ERRS | 3, UBTO));
    // Without chaining.
    assert_eq!(t.function(&[0o15, DRDC, 0, 0]), DNI);
    t.give(RECEIVE, 2, 20, BUFFER, 0);
    t.give(RECEIVE, 0, 20, BUFFER, 0);
    assert_eq!(t.arrive(&data[..60]), RXI);
    assert_eq!(t.result(RECEIVE, 2), (STP | ENP, NCHN | 20));
    assert_eq!(t.result(RECEIVE, 0).0, OWN);
}

// UG, 1.4.4 and table 4-22.
#[test]
fn the_address_of_a_frame() {
    let group = [0o253, 0, 0, 1, 2, 3];
    let mut t = Test::running(0);
    let takes = |t: &mut Test, mode: u16, to: [u8; 6]| {
        assert_eq!(
            (t.command(STOP), t.function(&[0o15, mode, 0, 0])),
            (DNI, DNI)
        );
        assert_eq!(t.command(START), DNI);
        t.give(RECEIVE, 0, 1518, BUFFER, 0);
        let bits = t.arrive(&frame(to, 60));
        assert!(bits == 0 || bits == RXI);
        bits != 0
    };
    assert!(takes(&mut t, 0, ADDRESS) && takes(&mut t, 0, BROADCAST));
    assert!(!takes(&mut t, 0, OTHER) && !takes(&mut t, 0, group));
    assert!(takes(&mut t, PROM, OTHER) && takes(&mut t, PROM, group));
    assert!(!takes(&mut t, ENAL, OTHER) && takes(&mut t, ENAL, group));
    assert!(!takes(&mut t, LOOP, ADDRESS), "not on the wire");
    t.set_words(BLOCK, &[0o253, 1 << 8, 3 << 8 | 2]);
    assert_eq!(t.function(&[7, BLOCK, 1 << 8, 0]), DNI);
    assert!(takes(&mut t, 0, group) && !takes(&mut t, 0, [0o253, 0, 0, 1, 2, 4]));
    let words = [2, 0, 9 << 8];
    assert_eq!(t.function(&[&[5], &words[..]].concat()), DNI);
    assert!(takes(&mut t, 0, OTHER) && !takes(&mut t, 0, ADDRESS));
    // Only the state RUNNING takes a frame.
    assert_eq!(t.command(STOP), DNI);
    t.give(RECEIVE, 0, 1518, BUFFER, 0);
    assert_eq!((t.arrive(&frame(OTHER, 60)), t.command(START)), (0, DNI));
    t.wait(2000);
    assert_eq!(t.interrupts(), 0);
}

// UG, table 4-22: the own frames.
#[test]
fn the_own_frames() {
    let mut own = frame(ADDRESS, 60);
    for (mode, wire, matched, flags) in [
        (0, 1, true, Some(STP | ENP | ERRS | CRC)),
        (HDPX, 1, true, None),
        (LOOP, 0, true, Some(STP | ENP)),
        (LOOP | HDPX, 0, true, Some(STP | ENP)),
    ] {
        let mut t = Test::running(mode);
        t.set_bytes(BUFFER, &own);
        t.give(TRANSMIT, 0, 60, BUFFER, STP | ENP);
        t.give(RECEIVE, 0, 100, BUFFER + 0o1000, 0);
        t.command(PDMD);
        assert_eq!(t.output().len(), wire, "{mode:o}");
        assert_eq!(t.result(TRANSMIT, 0).0 & MTCH != 0, matched, "{mode:o}");
        let want = flags.map_or((OWN, 0), |f| (f, 64));
        assert_eq!(t.result(RECEIVE, 0), want, "{mode:o}");
        // The counters: the frame with the CRC error is not a good one.
        assert_eq!(t.function(&[0o12, BLOCK, 0, 64]), DNI);
        let bad = u16::from(mode == 0);
        assert_eq!(t.words(BLOCK + 0o14, 2), [bad, bad], "{mode:o}");
    }
    // In the loop, a frame for another station comes only in the promiscuous mode.
    own[..6].copy_from_slice(&OTHER);
    for (mode, flags) in [(LOOP, OWN), (LOOP | PROM, STP | ENP)] {
        let mut t = Test::running(mode);
        t.set_bytes(BUFFER, &own);
        t.give(TRANSMIT, 0, 60, BUFFER, STP | ENP);
        t.give(RECEIVE, 0, 100, BUFFER + 0o1000, 0);
        t.command(PDMD);
        assert_eq!(t.result(TRANSMIT, 0), (STP | ENP, 0));
        assert_eq!((t.output().len(), t.result(RECEIVE, 0).0), (0, flags));
    }
}

// UG, tables 4-20 and 4-21.
#[test]
fn the_counters() {
    let mut t = Test::running(HDPX);
    for n in 0..3 {
        t.give(RECEIVE, n, 1518, BUFFER, 0);
    }
    t.arrive(&frame(ADDRESS, 60));
    t.arrive(&frame(BROADCAST, 100));
    t.set_bytes(BUFFER, &frame(BROADCAST, 200));
    t.give(TRANSMIT, 0, 200, BUFFER, STP | ENP);
    t.set_bytes(0o20000, &frame(OTHER, 70));
    t.give(TRANSMIT, 1, 70, 0o20000, STP | ENP);
    t.command(PDMD);
    t.wait(3_000_000);
    let mut want = [0; 32];
    want[..2].copy_from_slice(&[32, 3]);
    // At the bytes 4, 10, 20, 24, 34, 40, 60 and 64: each has 32 bits.
    for (byte, value) in [
        (0o4, 2),
        (0o10, 1),
        (0o20, 46 + 86),
        (0o24, 86),
        (0o34, 2),
        (0o40, 1),
        (0o60, 186 + 56),
        (0o64, 186),
    ] {
        want[byte / 2] = value;
    }
    t.set_words(BLOCK, &[0o7777; 40]);
    assert_eq!(t.function(&[0o12, BLOCK, 0, 100]), DNI);
    assert_eq!(t.words(BLOCK, 33), [&want[..], &[0o7777]].concat());
    // The number of words, and the clear.
    t.set_words(BLOCK, &[0o7777; 4]);
    assert_eq!(t.function(&[0o13, BLOCK, 0, 2]), DNI);
    assert_eq!(t.words(BLOCK, 3), [2, 3, 0o7777]);
    assert_eq!(t.function(&[0o12, BLOCK, 0, 4]), DNI);
    assert_eq!(t.words(BLOCK, 4), [4, 0, 0, 0]);
    t.wait(1_000_000);
    t.put(PCSR0, RSET);
    t.wait(200);
    assert_eq!((t.interrupts(), t.command(GET_PCBB)), (DNI, DNI));
    assert_eq!(t.function(&[0o12, BLOCK, 0, 4]), DNI);
    assert_eq!(t.words(BLOCK, 4), [4, 0, 0, 0], "after a reset");
    for bad in [[BLOCK + 1, 0, 4], [BLOCK, 4, 4], [BLOCK, 0, 3]] {
        assert_eq!(t.function(&[&[0o12], &bad[..]].concat()), PCEI);
    }
}

// UG, table 4-6: RCBI comes one time, until a polling demand.
#[test]
fn frames_without_a_buffer() {
    let mut t = Test::running(0);
    let one = frame(ADDRESS, 60);
    for _ in 0..32 {
        assert_eq!(t.arrive(&one), 0);
    }
    assert_eq!((t.arrive(&one), t.arrive(&one)), (RCBI, 0));
    assert_eq!((t.command(PDMD), t.arrive(&one)), (DNI, RCBI));
    assert_eq!(t.function(&[0o12, BLOCK, 0, 64]), DNI);
    assert_eq!(t.words(BLOCK + 0o32, 1), [3]);
}

// UG, table 4-23 and 4.9.8: an error of a ring stops the service until STOP and START.
#[test]
fn errors_of_the_rings() {
    let one = frame(ADDRESS, 60);
    for (ring, n, words, bits) in [
        (TRANSMIT, 0, [60, BUFFER, OWN | 4], 0o400),
        (RECEIVE, 0, [64, BUFFER, OWN | 0o200], 0o1000),
        (RECEIVE, 0, [63, BUFFER, OWN], 0o1000),
        (RECEIVE, 0, [64, BUFFER + 1, OWN], 0o1000),
    ] {
        let mut t = Test::running(0);
        t.set_words(ring + 10 * n, &words);
        let interrupts = if ring == TRANSMIT {
            t.command(PDMD) & !DNI
        } else {
            t.arrive(&one)
        };
        assert_eq!(interrupts, SERI);
        assert_eq!(t.function(&[0o16, 0, 0, 0]), DNI);
        assert_eq!(t.words(PCB + 2, 1), [0o100000 | bits]);
        t.give(ring, 0, 64, BUFFER, STP | ENP);
        t.give(RECEIVE, 0, 64, BUFFER, 0);
        assert_eq!((t.command(PDMD), t.arrive(&one)), (DNI, 0));
        assert_eq!((t.command(STOP), t.command(START)), (DNI, DNI));
        assert_eq!(t.arrive(&one), RXI);
        // The status stays until its clear.
        for (code, want) in [(0o17, 0o100000 | bits), (0o16, 0)] {
            assert_eq!(t.function(&[code, 0, 0, 0]), DNI);
            assert_eq!(t.words(PCB + 2, 1), [want]);
        }
    }
    // A ring in the I/O page, with a timeout.
    let mut t = Test::new();
    t.set_words(BLOCK, &[0o160000, 5 << 8 | 3, 4, 0o160000, 5 << 8 | 3, 3]);
    assert_eq!(t.function(&[0o11, BLOCK, 0, 0]), DNI);
    assert_eq!(t.command(START), DNI);
    assert_eq!(t.arrive(&one), SERI);
    assert_eq!(t.function(&[0o16, 0, 0, 0]), DNI);
    assert_eq!(t.words(PCB + 2, 1), [0o105000]);
}

// The addresses go through the map of the Unibus.
#[test]
fn the_unibus_map() {
    let mut t = Test::new();
    // The entry 0 of the map gives 20000.
    t.m.bus.write(0o17_770_200, 0o20000).unwrap();
    t.m.bus.unibus_map(true);
    t.set_words(PCB, &[0]);
    t.set_words(PCB + 0o20000, &[2, 0, 0, 0]);
    assert_eq!(t.command(GET_CMD), DNI);
    assert_eq!(t.words(PCB + 0o20002, 1), [0o10]);
}
