//! The testbench of the core (tb/pdp11/core/tb_core.cpp) as a child process.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use kb11_core_pl::regmap::core::{STATE, state as words};

pub type R<T> = Result<T, String>;

/// The state after an instruction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub pc: u16,
    pub ps: u16,
    /// As `Cpu::all_registers`.
    pub registers: [u16; 16],
    /// The FPS and the accumulators.
    pub fps: u16,
    pub ac: [u64; 6],
}

/// A write of the memory: the address of the word, the word, and a bit for each of its bytes.
pub type Store = (u32, u16, u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The PS does the instruction at the PC.
    Instruction,
    Limit,
    /// The PS does the trap of the interrupt.
    Interrupt,
    /// The core did not stop, and had a reset.
    Time,
}

/// An access to a register that the core does not have, or the vector of an interrupt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Read,
    Write,
}

/// What a word of CELLS lets the core do with an access (spec/pdp11/regmap.toml).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// The core stops before the instruction.
    Refuse,
    Quiet,
    /// The core stops after the instruction.
    Stops,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub kind: Kind,
    /// The address of the word in the I/O page.
    pub address: u16,
    pub word: u16,
    pub bytes: u8,
}

impl std::fmt::Display for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let Self {
            kind,
            address,
            word,
            bytes,
        } = self;
        write!(f, "{kind:?} {address:o}: {word:06o} (bytes {bytes})")
    }
}

/// What the testbench tells during a run.
pub enum Event {
    /// The end of one or two instructions, and the state after them.
    Record(u8, Record),
    Store(Store),
    /// The core waits for [`Bench::answer`].
    Request(Request),
    /// The core got the input of [`Bench::stop_at`].
    Stop,
    /// The clocks, and the word [`MODES`].
    End(Cause, u64, u32),
}

/// The places at which a debugger wants to stop. The core stops before each instruction and each interrupt with one of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    /// The addresses of instructions.
    pub breaks: [Option<u16>; 4],
    /// The even physical address of a word, and if a read and a write of it count.
    pub watches: [Option<(u32, bool, bool)>; 2],
}

impl Marks {
    /// A reference has one of the words. The core compares only 18 bits for an address in the I/O page.
    pub fn watched(&self, address: u32, write: bool) -> bool {
        self.watches.iter().flatten().any(|&(at, reads, writes)| {
            let same = (address ^ at) & 0o777_776 == 0;
            let bank = (address ^ at) >> 18 == 0 || at & 0o760_000 == 0o760_000;
            same && bank && if write { writes } else { reads }
        })
    }
}

/// The numbers of the state (the port `set_at` of the core).
pub const REGISTERS: u32 = words::REGISTERS as u32;
pub const PS_AND_PC: u32 = words::PS_AND_PC as u32;
pub const MODES: u32 = words::MODES as u32;
pub const LIMITS: u32 = words::LIMITS as u32;
pub const NEW_PAGES: u32 = words::NEW_PAGES as u32;
pub const WRITTEN: u32 = words::WRITTEN as u32;
pub const ACCUMULATORS: u32 = words::ACCUMULATORS as u32;
pub const FPS: u32 = words::FPS as u32;
pub const PAGES: u32 = words::PAGES as u32;
const STATES: usize = STATE.depth;

/// MMR0 has no abort, no trap and no maintenance mode. Then the core gives MMR0 to MMR2 itself.
pub fn plain(mmr0: u16) -> bool {
    mmr0 & 0o170400 == 0
}
/// The words of the memory of the testbench, at the start all 0.
const WORDS: usize = 1 << 21;

/// The times of the memory.
#[derive(Clone, Copy)]
pub enum Times {
    Board,
    Random,
    /// The writes are very slow, so that the stores fill all places of the core.
    SlowWrites,
}

pub struct Bench {
    child: Child,
    input: BufWriter<ChildStdin>,
    output: BufReader<ChildStdout>,
    line: String,
    /// The state that the core has, as far as it is known.
    known: [Option<u32>; STATES],
    /// The memory of the testbench.
    memory: Vec<u16>,
    /// The FPS and the accumulators after the last instruction.
    floating: (u16, [u64; 6]),
    /// The lines of `kb11_probe.sv`, one for each clock, without the `p`. Only `tb_mca` gives them.
    pub probe: String,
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
            floating: (0, [0; 6]),
            probe: String::new(),
        })
    }

    fn send(&mut self, line: std::fmt::Arguments) -> R<()> {
        self.input.write_fmt(line).map_err(text)
    }

    fn line(&mut self) -> R<&str> {
        loop {
            self.line.clear();
            if self.output.read_line(&mut self.line).map_err(text)? == 0 {
                return Err("the testbench ended".into());
            }
            match self.line.strip_prefix('p') {
                Some(clock) => self.probe.push_str(clock),
                None => return Ok(self.line.trim_end()),
            }
        }
    }

    /// Makes the memory the same as `words`, without the words that the core itself is going to
    /// write.
    pub fn sync(&mut self, words: &[u16], except: &[Store]) -> R<()> {
        const BLOCK: usize = 1024;
        for (n, block) in words.chunks(BLOCK).enumerate() {
            let old = &mut self.memory[n * BLOCK..][..block.len()];
            if old == block {
                continue;
            }
            for (k, (old, &word)) in old.iter_mut().zip(block).enumerate() {
                let address = 2 * (n * BLOCK + k);
                if *old != word && !except.iter().any(|s| s.0 as usize == address) {
                    *old = word;
                    self.input
                        .write_fmt(format_args!("m {address:x} {word:x}\n"))
                        .map_err(text)?;
                }
            }
        }
        Ok(())
    }

    /// Writes the FPS and the accumulators.
    pub fn set_floating(&mut self, fps: u16, ac: &[u64; 6]) -> R<()> {
        self.floating = (fps, *ac);
        self.set(FPS, fps.into())?;
        for (k, &ac) in (ACCUMULATORS..).step_by(2).zip(ac) {
            self.set(k, ac as u32)?;
            self.set(k + 1, (ac >> 32) as u32)?;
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

    pub fn clear_new_pages(&mut self) -> R<()> {
        self.send(format_args!("s {NEW_PAGES:x} 0\n"))
    }

    /// The program in the core changed registers of pages.
    pub fn pages_changed(&mut self) {
        self.known[PAGES as usize..][..64].fill(None);
    }

    pub fn get(&mut self, at: u32) -> R<u32> {
        self.send(format_args!("t {at:x}\n"))?;
        self.input.flush().map_err(text)?;
        let value = number(Some(self.line()?))? as u32;
        self.known[at as usize] = Some(value);
        Ok(value)
    }

    /// Writes the registers BREAK and WATCH (spec/pdp11/regmap.toml).
    pub fn set_marks(&mut self, marks: &Marks) -> R<()> {
        for (k, &pc) in marks.breaks.iter().enumerate() {
            self.send(format_args!("b {k:x} {:x}\n", pc.map_or(0, |pc| pc | 1)))?;
        }
        for (k, w) in marks.watches.iter().enumerate() {
            let word = w.map_or(0, |(address, read, write)| {
                address | u32::from(read) | u32::from(write) << 22
            });
            self.send(format_args!("c {k:x} {word:x}\n"))?;
        }
        Ok(())
    }

    /// Starts a run. [`Bench::event`] gives what happens, up to the end.
    pub fn run(&mut self, limit: u32, clocks: u64, times: Times, level: u8) -> R<()> {
        self.send(format_args!(
            "g {limit:x} {clocks:x} {:x} {level:x}\n",
            times as u8
        ))?;
        self.input.flush().map_err(text)
    }

    /// The next run gets the input `stop` in this clock, if it is that long.
    pub fn stop_at(&mut self, clock: u64) -> R<()> {
        self.send(format_args!("x {clock:x}\n"))
    }

    /// The word of a register, or `None` for an error. With `stop`, the instruction is the last one of the run.
    pub fn answer(&mut self, word: Option<u16>, stop: bool) -> R<()> {
        let (error, stop) = (u8::from(word.is_none()), u8::from(stop));
        self.send(format_args!("a {:x} {error} {stop}\n", word.unwrap_or(0)))?;
        self.input.flush().map_err(text)
    }

    pub fn event(&mut self) -> R<Event> {
        let mut line = self.line()?.to_string();
        if let Some(numbers) = line.strip_prefix("f ") {
            let mut words = numbers.split(' ');
            self.floating.0 = number(words.next())? as u16;
            for ac in &mut self.floating.1 {
                *ac = number(words.next())?;
            }
            line = self.line()?.to_string();
        }
        let mut words = line.split(' ');
        let kind = words.next().unwrap_or("");
        let mut next = || number(words.next());
        Ok(match kind {
            "x" => Event::Stop,
            "r" => {
                let count = next()? as u8;
                let mut record = Record {
                    pc: next()? as u16,
                    ps: next()? as u16,
                    fps: self.floating.0,
                    ac: self.floating.1,
                    ..Record::default()
                };
                for r in &mut record.registers {
                    *r = next()? as u16;
                }
                Event::Record(count, record)
            }
            "w" => {
                let (address, word, bytes) = (next()? as u32, next()? as u16, next()? as u8);
                let mask = [0, 0o377, 0o177400, 0o177777][usize::from(bytes)];
                let old = &mut self.memory[address as usize / 2];
                *old = *old & !mask | word & mask;
                Event::Store((address, word & mask, bytes))
            }
            "d" => {
                let kind = match next()? {
                    0 => Kind::Read,
                    _ => Kind::Write,
                };
                Event::Request(Request {
                    kind,
                    address: next()? as u16 & !1,
                    word: next()? as u16,
                    bytes: next()? as u8,
                })
            }
            "e" => {
                let cause = match next()? {
                    1 => Cause::Instruction,
                    2 => Cause::Limit,
                    3 => Cause::Interrupt,
                    _ => Cause::Time,
                };
                let (clocks, _, modes) = (next()?, next()?, next()? as u32);
                // The instructions changed these.
                self.known[..=MODES as usize].fill(None);
                self.known[WRITTEN as usize..][..2].fill(None);
                self.known[ACCUMULATORS as usize..=FPS as usize].fill(None);
                if cause == Cause::Time {
                    self.known.fill(None);
                }
                Event::End(cause, clocks, modes)
            }
            _ => return Err(format!("the testbench: {:?}", self.line)),
        })
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        // The end of the input ends the program.
        let _ = self
            .input
            .write_all(b"q\n")
            .and_then(|()| self.input.flush());
        // After an error, it can still wait for a reader of the rest of its output.
        let _ = std::io::copy(&mut self.output, &mut std::io::sink());
        let _ = self.child.wait();
    }
}
