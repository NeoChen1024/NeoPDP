//! The RK11 against the PDP-11 Peripherals Handbook of 1976, pages 4-435 to 4-443.
//! The addresses and the bits are here in octal a second time, from the handbook.

use std::fs::File;
use std::path::PathBuf;

use kb11_core_soft::Bus;
use kb11_machine::{MEMORY, Machine};

const RKDS: u32 = 0o17_777_400;
const RKER: u32 = 0o17_777_402;
const RKCS: u32 = 0o17_777_404;
const RKWC: u32 = 0o17_777_406;
const RKBA: u32 = 0o17_777_410;
const RKDA: u32 = 0o17_777_412;

const READY: u16 = 0o200;
const ENABLE: u16 = 0o100;
const RESET: u16 = 0o1;
const WRITE: u16 = 0o3;
const READ: u16 = 0o5;
const WRITE_CHECK: u16 = 0o7;
const SEEK: u16 = 0o11;
const READ_CHECK: u16 = 0o13;
const WRITE_LOCK: u16 = 0o17;

/// 203 cylinders, 2 surfaces, 12 sectors, 256 words.
const SIZE: usize = 2_494_464;

/// An image in which each word has a different value than its neighbours.
fn image() -> Vec<u8> {
    (0..SIZE as u32 / 2)
        .flat_map(|n| ((n ^ n >> 13) as u16).to_le_bytes())
        .collect()
}

struct Test {
    m: Machine,
    path: PathBuf,
}

impl Test {
    /// A machine with an image on the drives 0 and 2.
    fn new(name: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("rk11-{name}.dsk"));
        std::fs::write(&path, image()).unwrap();
        let mut m = Machine::new(MEMORY);
        for drive in [0, 2] {
            let file = File::options().read(true).write(true).open(&path).unwrap();
            m.attach_disk(drive, file, false, None).unwrap();
        }
        // WAIT; BR to it: the time goes on, and no interrupt comes.
        m.bus.memory.words_mut()[..2].copy_from_slice(&[0o000001, 0o000776]);
        m.cpu.start(0, 0o340);
        Self { m, path }
    }

    fn word(&self, n: usize) -> u16 {
        let bytes = std::fs::read(&self.path).unwrap();
        u16::from_le_bytes([bytes[2 * n], bytes[2 * n + 1]])
    }

    fn get(&mut self, register: u32) -> u16 {
        self.m.bus.read(register).unwrap()
    }

    fn put(&mut self, register: u32, word: u16) {
        self.m.bus.write(register, word).unwrap();
    }

    fn wait(&mut self) {
        let until = self.m.time() + 100_000;
        self.m.run(until);
    }

    /// Runs a function and returns RKCS after it.
    fn function(&mut self, cs: u16, da: u16, ba: u16, words: u32) -> u16 {
        self.put(RKDA, da);
        self.put(RKBA, ba);
        self.put(RKWC, (words as u16).wrapping_neg());
        self.put(RKCS, cs);
        assert_eq!(self.get(RKCS) & READY, 0);
        self.wait();
        self.get(RKCS)
    }
}

/// The word that the image has at a place, from the geometry in the handbook.
fn expected(cylinder: usize, surface: usize, sector: usize, word: usize) -> u16 {
    let n = ((cylinder * 2 + surface) * 12 + sector) * 256 + word;
    (n ^ n >> 13) as u16
}

#[test]
fn a_read_counts_the_words_and_the_sectors() {
    let mut t = Test::new("read");
    // Cylinder 5, surface 1, sector 13 (octal), 300 words: the next sector is
    // sector 0 of surface 0 of cylinder 6.
    let da = 5 << 5 | 1 << 4 | 0o13;
    assert_eq!(t.function(READ, da, 0o1000, 300), READY | 4);
    let memory = t.m.bus.memory.words();
    assert_eq!(memory[0o400], expected(5, 1, 11, 0));
    assert_eq!(memory[0o400 + 255], expected(5, 1, 11, 255));
    assert_eq!(memory[0o400 + 256], expected(6, 0, 0, 0));
    assert_eq!(memory[0o400 + 299], expected(6, 0, 0, 43));
    assert_eq!(memory[0o400 + 300], 0);
    assert_eq!((t.get(RKWC), t.get(RKBA)), (0, 0o1000 + 600));
    assert_eq!((t.get(RKDA), t.get(RKER)), (6 << 5 | 1, 0));
}

/// The memory extension bits "make up a two-bit counter that increments each time
/// the RKBA overflows".
#[test]
fn a_transfer_goes_over_64_kib() {
    let mut t = Test::new("extended");
    assert_eq!(
        t.function(READ | 1 << 4, 0, 0o177776, 2),
        READY | 4 | 2 << 4
    );
    let memory = t.m.bus.memory.words();
    assert_eq!(memory[0o377_776 / 2], expected(0, 0, 0, 0));
    assert_eq!(memory[0o400_000 / 2], expected(0, 0, 0, 1));
    assert_eq!(t.get(RKBA), 2);
}

#[test]
fn a_write_fills_the_sector_with_zeros() {
    let mut t = Test::new("write");
    t.m.bus.memory.words_mut()[0o400..0o403].copy_from_slice(&[1, 2, 3]);
    assert_eq!(t.function(WRITE, 3, 0o1000, 3), READY | 2);
    let words = [0, 1, 2, 3, 255, 256].map(|n| t.word(3 * 256 + n));
    assert_eq!(words, [1, 2, 3, 0, 0, expected(0, 0, 4, 0)]);
    assert_eq!(t.word(3 * 256 - 1), expected(0, 0, 2, 255));
}

#[test]
fn a_write_check_compares() {
    let mut t = Test::new("check");
    t.function(READ, 0, 0o1000, 512);
    assert_eq!(t.function(WRITE_CHECK, 0, 0o1000, 512), READY | 6);
    t.m.bus.memory.words_mut()[0o400 + 7] ^= 1;
    // A soft error: Error, but not Hard Error. The transfer goes on.
    assert_eq!(
        t.function(WRITE_CHECK, 0, 0o1000, 512),
        READY | 6 | 0o100000
    );
    assert_eq!((t.get(RKER), t.get(RKWC), t.get(RKDA)), (1, 0, 2));
    // With SSE, it stops at the end of the sector.
    t.function(WRITE_CHECK | 0o400, 0, 0o1000, 512);
    assert_eq!(t.get(RKWC), 256u16.wrapping_neg());
    // The start of a new function clears a soft error. READ CHECK has no
    // transfer to the memory.
    assert_eq!(t.function(READ_CHECK, 0, 0, 256), READY | 0o12);
    assert_eq!((t.get(RKER), t.get(RKBA), t.get(RKDA)), (0, 0, 1));
}

#[test]
fn hard_errors() {
    let hard = 0o140000;
    for (function, da, ba, error) in [
        (READ, 1 << 13, 0o1000, 0o200),           // no drive
        (READ, 0o14, 0o1000, 0o40),               // sector 12
        (READ, 203 << 5, 0o1000, 0o100),          // cylinder 203
        (READ, 202 << 5 | 0o33, 0o1000, 0o40000), // after the last sector
        (READ_CHECK | 0o2000, 0, 0o1000, 0o4000), // FMT
        (READ | 3 << 4, 0, 0o160000, 0o2000),     // the I/O page is no memory
    ] {
        let mut t = Test::new(&format!("error-{error:o}"));
        let cs = t.function(function, da, ba, 512);
        assert_eq!((t.get(RKER), cs & hard), (error, hard), "{error:o}");
        // Only a control reset clears it.
        t.put(RKCS, RESET);
        assert_eq!((t.get(RKER), t.get(RKCS), t.get(RKDA)), (0, READY, 0));
    }
}

#[test]
fn a_write_lock_protects_the_drive() {
    let mut t = Test::new("lock");
    t.function(WRITE_LOCK, 2 << 13, 0, 0);
    assert_eq!(t.get(RKDS) & 0o40, 0o40);
    t.function(WRITE, 2 << 13, 0o1000, 1);
    assert_eq!((t.get(RKER), t.word(0)), (0o20000, expected(0, 0, 0, 0)));
}

/// "The control will issue a Bus Request to vector address 220 if a function has
/// completed its activity"; the hardware poll reports the end of a seek.
#[test]
fn the_interrupts() {
    let mut t = Test::new("interrupt");
    t.function(READ | ENABLE, 0, 0o1000, 1);
    assert_eq!((t.m.bus.request(), t.m.bus.acknowledge(5)), (5, 0o220));
    assert_eq!(t.m.bus.request(), 0);
    assert_eq!(t.get(RKCS) & 0o20000, 0);
    // SEEK on drive 2: one interrupt for the start, one for the end.
    t.function(SEEK | ENABLE, 2 << 13 | 7 << 5, 0, 0);
    assert_eq!((t.m.bus.request(), t.get(RKCS) & 0o20000), (5, 0));
    t.m.bus.acknowledge(5);
    assert_eq!((t.m.bus.request(), t.get(RKCS) & 0o20000), (5, 0o20000));
    assert_eq!(t.get(RKDS) >> 13, 2);
    t.m.bus.acknowledge(5);
    assert_eq!(t.m.bus.request(), 0);
}
