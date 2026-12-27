//! The DEC diagnostics of the 11/70 processor, from an XXDP+ disk (docs/pdp11.md).
//!
//! KB11_XXDP names the image of an XXDP+ RK05. Without it, the test prints
//! SKIPPED, and passes: that is not a pass of the diagnostic.
//!
//! KB11_DIAG=NAME runs one program, for example EKBBF0, and prints its messages.

use std::collections::VecDeque;

use kb11_core_soft::{Bus, Cpu, IO_PAGE, State};

/// 124 Ki words, the memory below the Unibus addresses of an 18-bit machine.
const MEMORY: usize = 0o760_000;
/// The start address of the diagnostics.
const START: u16 = 0o200;
/// The instructions that the console terminal needs for a character.
const CHARACTER: u32 = 100;

/// The memory, the console terminal (a DL11), and the registers of the Unibus
/// map and of the memory system, which are only storage here. The cache always
/// misses, and there is no parity error (11/70 Handbook, pages 7-7 to 7-11).
struct Machine {
    words: Vec<u16>,
    map: [u16; 0o100],
    cache_control: u16,
    cache_maintenance: u16,
    output: Vec<u8>,
    input: VecDeque<u8>,
    /// The instructions until the transmitter is ready.
    busy: u32,
    /// Interrupt enable, and an interrupt that waits.
    transmit: (bool, bool),
    receive: (bool, bool),
}

impl Machine {
    /// The time of one instruction.
    fn tick(&mut self) {
        if self.busy != 0 {
            self.busy -= 1;
            self.transmit.1 |= self.busy == 0 && self.transmit.0;
        }
    }
}

impl Bus for Machine {
    fn read(&mut self, address: u32) -> Option<u16> {
        match address.wrapping_sub(IO_PAGE) {
            offset @ 0o10200..0o10400 => Some(self.map[(offset as usize - 0o10200) / 2]),
            0o17740 | 0o17742 | 0o17744 | 0o17752 => Some(0),
            0o17746 => Some(self.cache_control),
            0o17750 => Some(self.cache_maintenance),
            0o17560 => {
                Some(u16::from(!self.input.is_empty()) << 7 | u16::from(self.receive.0) << 6)
            }
            0o17562 => Some(self.input.pop_front().unwrap_or(0).into()),
            0o17564 => Some(u16::from(self.busy == 0) << 7 | u16::from(self.transmit.0) << 6),
            0o17566 => Some(0),
            _ => self.words.get(address as usize / 2).copied(),
        }
    }
    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        match address.wrapping_sub(IO_PAGE) {
            offset @ 0o10200..0o10400 => self.map[(offset as usize - 0o10200) / 2] = word,
            0o17740 | 0o17742 | 0o17744 | 0o17752 => {}
            0o17746 => self.cache_control = word & 0o77,
            0o17750 => self.cache_maintenance = word & !1,
            0o17560 => self.receive.0 = word & 0o100 != 0,
            0o17562 => {}
            0o17564 => {
                let enable = word & 0o100 != 0;
                let ready = self.busy == 0 && !self.transmit.0;
                self.transmit = (enable, enable && (self.transmit.1 || ready));
            }
            0o17566 => {
                self.output.push(word as u8 & 0o177);
                self.busy = CHARACTER;
                self.transmit.1 = false;
            }
            _ => *self.words.get_mut(address as usize / 2)? = word,
        }
        Some(())
    }
    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        if address >= IO_PAGE {
            return if address & 1 == 0 {
                self.write(address, byte.into())
            } else {
                self.read(address & !1).map(|_| ())
            };
        }
        let word = self.words.get_mut(address as usize / 2)?;
        *word = if address & 1 != 0 {
            *word & 0o377 | u16::from(byte) << 8
        } else {
            *word & !0o377 | u16::from(byte)
        };
        Some(())
    }
    fn request(&self) -> u8 {
        if self.transmit.1 || self.receive.0 && self.receive.1 {
            4
        } else {
            0
        }
    }
    fn acknowledge(&mut self, _level: u8) -> u16 {
        if self.receive.0 && self.receive.1 {
            self.receive.1 = false;
            0o60
        } else {
            self.transmit.1 = false;
            0o64
        }
    }
    fn reset(&mut self) {
        self.busy = 0;
        self.transmit = (false, false);
        self.receive = (false, false);
    }
}

fn block(disk: &[u8], number: u16) -> Vec<u16> {
    let start = usize::from(number) * 512;
    disk[start..start + 512]
        .as_chunks()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect()
}

/// Three characters in RADIX-50.
fn radix50(text: &str) -> u16 {
    const SET: &str = " ABCDEFGHIJKLMNOPQRSTUVWXYZ$.%0123456789";
    text.chars().fold(0, |value, c| {
        value * 40 + SET.find(c).expect("not a RADIX-50 character") as u16
    })
}

/// The bytes of the file NAME.BIC of an XXDP+ RK05 (XXDP+ File Structure
/// Document, AC-S866A): the directory starts at block 3. Each block starts with
/// the number of the next one.
fn file(disk: &[u8], name: &str) -> Vec<u8> {
    let name = [radix50(&name[..3]), radix50(&name[3..]), radix50("BIC")];
    let mut next = 3;
    let first = loop {
        assert_ne!(next, 0, "the file is not on the disk");
        let words = block(disk, next);
        if let Some(entry) = words[1..]
            .as_chunks::<9>()
            .0
            .iter()
            .find(|e| e[..3] == name)
        {
            break entry[5];
        }
        next = words[0];
    };
    let mut bytes = Vec::new();
    let mut next = first;
    while next != 0 {
        let words = block(disk, next);
        bytes.extend(words[1..].iter().flat_map(|w| w.to_le_bytes()));
        next = words[0];
    }
    bytes
}

/// Loads a program in the format of the absolute loader.
fn load(words: &mut [u16], file: &[u8]) {
    let mut rest = file;
    loop {
        while rest[0] == 0 {
            rest = &rest[1..];
        }
        assert_eq!(rest[..2], [1, 0], "not the start of a block");
        let count = usize::from(u16::from_le_bytes([rest[2], rest[3]]));
        let address = usize::from(u16::from_le_bytes([rest[4], rest[5]]));
        let sum = rest[..=count].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        assert_eq!(sum, 0, "checksum");
        if count == 6 {
            return;
        }
        for (n, byte) in rest[6..count].iter().enumerate() {
            let (word, high) = ((address + n) / 2, (address + n) % 2 != 0);
            let old = words[word];
            words[word] = if high {
                old & 0o377 | u16::from(*byte) << 8
            } else {
                old & !0o377 | u16::from(*byte)
            };
        }
        rest = &rest[count + 1..];
    }
}

/// Runs a diagnostic until it printed `text` `count` times, or it stopped, or
/// for `steps` instructions. Returns its messages and the reason.
fn run(disk: &[u8], name: &str, text: &str, count: usize, steps: u64) -> (String, String) {
    let mut bus = Machine {
        words: vec![0; MEMORY / 2],
        map: [0; 0o100],
        cache_control: 0,
        cache_maintenance: 0,
        output: Vec::new(),
        input: VecDeque::new(),
        busy: 0,
        transmit: (false, false),
        receive: (false, false),
    };
    load(&mut bus.words, &file(disk, name));
    let mut cpu = Cpu::new(MEMORY as u32);
    cpu.start(START, 0o340);
    let mut seen = 0;
    for step in 0..steps {
        bus.tick();
        if cpu.step(&mut bus) == State::Halt {
            let reason = format!(
                "HALT before {:06o} after {step} instructions",
                cpu.registers()[7]
            );
            return (String::from_utf8_lossy(&bus.output).into_owned(), reason);
        }
        if bus.output.len() > seen {
            seen = bus.output.len();
            if bus.output.ends_with(b"CHANGE SWITCH 7 TO CONTINUE") {
                cpu.switches ^= 0o200;
            }
            if bus.output.ends_with(b"TYPE A CHARACTER TO CONTINUE") {
                bus.input.push_back(b' ');
                bus.receive.1 = true;
            }
            let output = String::from_utf8_lossy(&bus.output);
            if output.matches(text).count() == count {
                return (output.into_owned(), String::new());
            }
        }
    }
    let reason = format!(
        "no end after {steps} instructions, PC {:06o}",
        cpu.registers()[7]
    );
    (String::from_utf8_lossy(&bus.output).into_owned(), reason)
}

/// The programs that ring the bell at the end of each pass, and stop at a HALT
/// if they find an error: SXT, SOB, XOR, MARK, and RTI with RTT.
const BELL: [&str; 5] = ["CKBAB0", "CKBBB0", "CKBCC0", "CKBDC0", "CKBEC0"];

/// The errors of EKBB that this processor has on purpose, both in test 14: the
/// condition codes of 100000 000000 / 1, and the registers after an overflow
/// with a negative dividend (`Cpu::div`).
const EKBB_ERRORS: [&str; 2] = [
    "012110  000016  000002  000014",
    "012202  000001  177776  000001  177777  000014",
];

/// Runs a program and removes the characters that only fill time.
fn messages(disk: &[u8], name: &str, text: &str, count: usize) -> String {
    let (output, reason) = run(disk, name, text, count, 200_000_000);
    let output = output.replace(['\r', '\0', '\x7f'], "");
    assert_eq!(reason, "", "{name}:\n{output}");
    output
}

#[test]
fn the_processor_diagnostics_pass() {
    let Some(path) = std::env::var_os("KB11_XXDP") else {
        println!("SKIPPED: KB11_XXDP does not name an XXDP+ RK05");
        return;
    };
    let disk = std::fs::read(path).expect("the XXDP+ disk");
    if let Ok(name) = std::env::var("KB11_DIAG") {
        let (output, reason) = run(&disk, &name, "END PASS", 2, 200_000_000);
        println!("{}\n{reason}", output.replace('\r', ""));
        return;
    }

    let output = messages(&disk, "EKBAD0", "END PASS", 2);
    let rest = output
        .replace("END PASS", "")
        .replace("CEKBAD0 11/70 CPU #1", "");
    assert_eq!(
        rest.split_whitespace().collect::<String>(),
        "AA",
        "EKBA:\n{output}"
    );
    println!("EKBA: 2 passes");

    // The summary of a pass has the number of the errors.
    let output = messages(&disk, "EKBBF0", "TOTAL ERRORS SINCE LAST REPORT      2", 1);
    for error in EKBB_ERRORS {
        assert!(output.contains(error), "EKBB:\n{output}");
    }
    println!("EKBB: 1 pass, with the 2 known errors");

    for name in BELL {
        messages(&disk, name, "\x07", 3);
        println!("{}: 3 passes", &name[..4]);
    }
    // ASH also prints its title and a star in each pass.
    let output = messages(&disk, "CKBIB0", "\x07", 3);
    let rest = output
        .replace("DCKBI-B ASH INSTRUCTION TEST", "")
        .replace(['*', '\x07'], "");
    assert_eq!(rest.trim(), "", "CKBI:\n{output}");
    println!("CKBI: 3 passes");
}
