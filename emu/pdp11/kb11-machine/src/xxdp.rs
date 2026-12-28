//! The programs of an XXDP+ disk and their operator, for the tests with the DEC diagnostics.

use crate::Machine;

/// The start address of the diagnostics.
pub const START: u16 = 0o200;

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

/// The bytes of a file (XXDP+ File Structure Document, AC-S866A). On an RK05, the
/// directory starts at block 3. On an RL01, block 1 has the number of its first
/// block in word 1. Each block starts with the number of the next one.
pub fn file(disk: &[u8], name: &str) -> Vec<u8> {
    let name = [radix50(&name[..3]), radix50(&name[3..])];
    let types = [radix50("BIC"), radix50("BIN")];
    let mut next = match block(disk, 1)[..2] {
        [0, directory] => directory,
        _ => 3,
    };
    let first = loop {
        assert_ne!(next, 0, "the file is not on the disk");
        let words = block(disk, next);
        if let Some(entry) = words[1..]
            .as_chunks::<9>()
            .0
            .iter()
            .find(|e| e[..2] == name && types.contains(&e[2]))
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
pub fn load(words: &mut [u16], file: &[u8]) {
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

/// The trap of the maintenance mode, which this processor does not have. With FMM on,
/// the FP11-C stops an instruction when its microprogram gets to the address in the
/// micro-break register (FP11-C Maintenance Manual, page 3-29). The floating point
/// diagnostics use it to test data paths. Without the trap, they wait for it in a
/// loop, or they lose their stack. Here the first instruction after an LDFPS that
/// turns FMM on gets to the address.
#[derive(Default)]
pub struct MicroBreak {
    armed: bool,
}

impl MicroBreak {
    /// `step` does one instruction, without relocation.
    pub fn step<T>(&mut self, m: &mut Machine, step: impl FnOnce(&mut Machine) -> T) -> T {
        const SETI: u16 = 0o170002;
        let (before, pc) = (m.cpu.fpp.clone(), m.cpu.registers()[7]);
        let result = step(m);
        let word = m.bus.memory.words()[usize::from(pc) / 2];
        self.done(word, m.cpu.fpp.status);
        if self.armed && (word >= 0o170400 || word == SETI) {
            self.armed = false;
            m.cpu.fpp = before;
            m.cpu.fpp.status |= 0o100000;
            (m.cpu.fpp.code, m.cpu.fpp.address, m.cpu.fpp.trap) = (0o16, pc, true);
        }
        result
    }

    /// The instruction `word` came to its end, and the FPS is `status`.
    pub fn done(&mut self, word: u16, status: u16) {
        const FMM: u16 = 0o20;
        const LDFPS: u16 = 0o170100;
        if word & !0o77 == LDFPS {
            self.armed = status & FMM != 0;
        }
    }

    /// The trap can come: each instruction needs [`MicroBreak::step`].
    pub fn is_armed(&self) -> bool {
        self.armed
    }
}

/// No program that passes prints as much.
const OUTPUT: usize = 20_000;
/// The time without output after which a program waits for an answer.
const QUIET: u64 = 300_000;

/// The terminal has 7 bits for a character.
pub fn text_of(output: &[u8]) -> String {
    output.iter().map(|c| char::from(c & 0o177)).collect()
}

/// The operator of a program: it reads the messages, and answers when the program waits.
pub struct Operator<'a> {
    end: &'a str,
    count: usize,
    answers: std::slice::Iter<'a, &'a str>,
    seen: usize,
}

impl<'a> Operator<'a> {
    /// The program is at its end when it printed `end` `count` times. `answers` are for its
    /// own questions.
    pub fn new(end: &'a str, count: usize, answers: &'a [&'a str]) -> Self {
        let answers = answers.iter();
        Self {
            end,
            count,
            answers,
            seen: 0,
        }
    }

    /// Looks at the new messages. Returns true at the end of the program.
    pub fn look(&mut self, m: &mut Machine) -> Result<bool, &'static str> {
        let output = &m.bus.console.output;
        if output.len() > self.seen {
            while self.seen < output.len() && self.count != 0 {
                self.seen += 1;
                let last = &output[self.seen.saturating_sub(self.end.len())..self.seen];
                self.count -= usize::from(text_of(last) == self.end);
            }
            if self.seen > OUTPUT {
                return Err("too many messages");
            }
        } else if m.time() > m.bus.console.output_at + QUIET && m.bus.console.input_done() {
            let output = text_of(&m.bus.console.output);
            let output = output.trim_end_matches(|c: char| c.is_ascii_control());
            m.bus.console.output_at = m.time();
            if output.ends_with("CHANGE SWITCH 7 TO CONTINUE") {
                m.cpu.switches ^= 0o200;
            } else if output.ends_with("TYPE A CHARACTER TO CONTINUE") {
                m.bus.type_text(b" ");
            } else if let Some(line) = self.answers.next() {
                m.bus.type_text(line.as_bytes());
                m.bus.type_text(b"\r");
            }
        }
        Ok(self.count == 0)
    }
}
