//! The testbench of the core (tb/pdp11/core/tb_core.cpp) as a child process.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

pub type R<T> = Result<T, String>;

/// The state after an instruction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub pc: u16,
    pub ps: u16,
    /// As `Cpu::all_registers`.
    pub registers: [u16; 16],
}

/// A write of the memory: the address of the word, the word, and a bit for each of its bytes.
pub type Store = (u32, u16, u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The PS does the instruction at the PC.
    Instruction,
    Limit,
    /// The core did not stop, and had a reset.
    Time,
}

pub struct Run {
    pub records: Vec<Record>,
    pub stores: Vec<Store>,
    pub cause: Cause,
    pub clocks: u64,
}

/// The numbers of the state (the port `set_at` of the core).
pub const REGISTERS: u32 = 0;
pub const PS: u32 = 16;
pub const PC: u32 = 17;
/// Bit 0 of MMR0, and the bits of MMR3.
pub const MMR: u32 = 18;
pub const MEMORY_TOP: u32 = 20;
pub const STACK: u32 = 21;
pub const WRITTEN: u32 = 32;
pub const PAGES: u32 = 64;
const STATES: usize = 128;
/// The words of the memory of the testbench, at the start all 0.
const WORDS: usize = 1 << 21;

pub struct Bench {
    child: Child,
    input: BufWriter<ChildStdin>,
    output: BufReader<ChildStdout>,
    line: String,
    /// The state that the core has, as far as it is known.
    known: [Option<u32>; STATES],
    /// The memory of the testbench.
    memory: Vec<u16>,
}

fn text(e: std::io::Error) -> String {
    format!("the testbench: {e}")
}

fn number(s: Option<&str>) -> R<u64> {
    let s = s.ok_or("the testbench: a number is missing")?;
    u64::from_str_radix(s, 16).map_err(|e| format!("the testbench: {s:?}: {e}"))
}

impl Bench {
    pub fn new(program: &str, seed: u64) -> R<Self> {
        let mut child = Command::new(program)
            .arg(seed.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        let input = child.stdin.take().ok_or("no stdin")?;
        let output = child.stdout.take().ok_or("no stdout")?;
        Ok(Self {
            child,
            input: BufWriter::new(input),
            output: BufReader::new(output),
            line: String::new(),
            known: [None; STATES],
            memory: vec![0; WORDS],
        })
    }

    fn send(&mut self, line: std::fmt::Arguments) -> R<()> {
        self.input.write_fmt(line).map_err(text)
    }

    fn answer(&mut self) -> R<&str> {
        self.line.clear();
        match self.output.read_line(&mut self.line).map_err(text)? {
            0 => Err("the testbench ended".into()),
            _ => Ok(self.line.trim_end()),
        }
    }

    /// Makes the memory the same as `words`.
    pub fn sync(&mut self, words: &[u16]) -> R<()> {
        const BLOCK: usize = 1024;
        for (n, block) in words.chunks(BLOCK).enumerate() {
            let old = &mut self.memory[n * BLOCK..][..block.len()];
            if old == block {
                continue;
            }
            for (k, (old, &word)) in old.iter_mut().zip(block).enumerate() {
                if *old != word {
                    *old = word;
                    let address = 2 * (n * BLOCK + k);
                    self.input
                        .write_fmt(format_args!("m {address:x} {word:x}\n"))
                        .map_err(text)?;
                }
            }
        }
        Ok(())
    }

    /// Writes a part of the state, if the core has another value.
    pub fn set(&mut self, at: u32, value: u32) -> R<()> {
        if self.known[at as usize].replace(value) == Some(value) {
            return Ok(());
        }
        self.send(format_args!("s {at:x} {value:x}\n"))
    }

    pub fn get(&mut self, at: u32) -> R<u32> {
        self.send(format_args!("t {at:x}\n"))?;
        self.input.flush().map_err(text)?;
        number(Some(self.answer()?)).map(|n| n as u32)
    }

    pub fn run(&mut self, limit: u32, clocks: u64, slow: bool) -> R<Run> {
        self.send(format_args!(
            "g {limit:x} {clocks:x} {:x}\n",
            u8::from(slow)
        ))?;
        self.input.flush().map_err(text)?;
        let mut run = Run {
            records: Vec::new(),
            stores: Vec::new(),
            cause: Cause::Time,
            clocks: 0,
        };
        loop {
            let mut words = self.answer()?.split(' ');
            let kind = words.next().unwrap_or("");
            let mut next = || number(words.next());
            match kind {
                "r" => {
                    let mut record = Record {
                        pc: next()? as u16,
                        ps: next()? as u16,
                        ..Record::default()
                    };
                    for r in &mut record.registers {
                        *r = next()? as u16;
                    }
                    run.records.push(record);
                }
                "w" => run
                    .stores
                    .push((next()? as u32, next()? as u16, next()? as u8)),
                "e" => {
                    run.cause = match next()? {
                        1 => Cause::Instruction,
                        2 => Cause::Limit,
                        _ => Cause::Time,
                    };
                    run.clocks = next()?;
                    break;
                }
                _ => return Err(format!("the testbench: {:?}", self.line)),
            }
        }
        for (address, word, bytes) in &mut run.stores {
            let mask = [0, 0o377, 0o177400, 0o177777][usize::from(*bytes)];
            *word &= mask;
            let old = &mut self.memory[*address as usize / 2];
            *old = *old & !mask | *word;
        }
        // The instructions changed these.
        self.known[..=PC as usize].fill(None);
        self.known[WRITTEN as usize..][..2].fill(None);
        if run.cause == Cause::Time {
            self.known.fill(None);
        }
        Ok(run)
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        // The end of the input ends the program.
        let _ = self
            .input
            .write_all(b"q\n")
            .and_then(|()| self.input.flush());
        let _ = self.child.wait();
    }
}
