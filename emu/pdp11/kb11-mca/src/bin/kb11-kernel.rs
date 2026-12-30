//! The clocks of the kernel of 2.11BSD on the core in the PL, by function (docs/pdp11/mca.md, "The kernel").
//!
//! The complete machine runs on `kb11-core-soft`. In a sample, the Verilator model of the core does the same instructions,
//! with a comparison of each one, and tb/pdp11/core/kb11_probe.sv gives the clocks.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::ExitCode;

use kb11_core_soft::State;
use kb11_cosim::bench::{Bench, R, Times};
use kb11_cosim::compare::{Counts, Stop, compare};
use kb11_cosim::machine::{Machine, Words};
use kb11_debug::symbols::{Library, Symbols};
use kb11_machine::Machine as Whole;
use kb11_mca::programs::{Place, Program, Run, Sums, report};
use kb11_mca::totals::Row;
use kb11_perf::workload::Workload;

const USAGE: &str = "usage: kb11-kernel TESTBENCH SCRIPT DIRECTORY UNIX NETNIX SAMPLES

The script starts 2.11BSD from the disk system.dsk in DIRECTORY, which does not change. The samples are in the last
commands of the script. UNIX and NETNIX are the files of the kernel on this disk.";

const MEMORY: usize = 3840 << 10;
/// The instructions of a sample that fill the caches, and those that count.
const WARM: u64 = 100_000;
const COUNT: u64 = 100_000;
/// The instructions between two looks at the devices.
const RUN: u64 = 2000;
/// The line clock of the board: its core does this number of instructions in a tick, at 90 MIPS and 60 Hz. The time of the
/// machine is another one, a microsecond for each instruction.
const TICK: u64 = 1_500_000;
/// No disk needs this time in microseconds.
const LONG: u64 = 1_000_000;
/// The programs of the report.
const KERNEL: usize = 0;
const NETWORK: usize = 1;
const USER: usize = 2;
const INTERRUPT: usize = 3;
/// The words of an overlay in the memory that show which one it is.
const WORDS: usize = 256;

/// The start of the code of each overlay in the file of the kernel, and the part of them that is in the memory now.
struct Overlays {
    code: Vec<Vec<u16>>,
    first: u16,
    known: HashMap<u32, u16>,
}

impl Overlays {
    /// The file has the largest size of an overlay and the 15 sizes behind its header (`/usr/include/sys/exec.h`).
    fn new(file: &[u8]) -> Option<Self> {
        let word = |at: usize| Some(u16::from_le_bytes(*file.get(at..)?.first_chunk()?));
        let text = word(2)?;
        let mut at = 48 + usize::from(text);
        let mut code = Vec::new();
        for n in 1..16 {
            let size = usize::from(word(16 + 2 * n)?);
            let bytes = file.get(at..at + size)?.as_chunks::<2>().0;
            code.push(
                bytes
                    .iter()
                    .take(WORDS)
                    .map(|&w| u16::from_le_bytes(w))
                    .collect(),
            );
            at += size;
        }
        let first = text.checked_next_multiple_of(0o20000)?;
        Some(Self {
            code,
            first,
            known: HashMap::new(),
        })
    }

    /// The overlay with this address, if its page is at `base` in the memory.
    fn number(&mut self, pc: u16, base: u32, memory: &[u16]) -> u16 {
        if pc < self.first {
            return 0;
        }
        *self.known.entry(base).or_insert_with(|| {
            let there = &memory[base as usize / 2..];
            let found = self
                .code
                .iter()
                .position(|c| !c.is_empty() && there.starts_with(c));
            found.map_or(0, |n| n as u16 + 1)
        })
    }
}

/// The line clock.
struct Clock(u64);

impl Clock {
    /// The time of these instructions.
    fn pass(&mut self, m: &mut Whole, instructions: u64) {
        self.0 += instructions;
        if self.0 >= TICK {
            self.0 = 0;
            m.line_tick();
        }
    }

    /// An instruction, or the time to the next event in a WAIT. The disk of the board is much faster than that of the
    /// machine, so this time does not count. If nothing comes, the program waits for the clock.
    fn step(&mut self, m: &mut Whole) -> State {
        let before = m.time();
        let waits = m.cpu.state() == State::Wait;
        let state = m.step(before + LONG);
        if !waits {
            self.pass(m, 1);
        } else if m.time() - before >= LONG {
            self.pass(m, TICK);
        }
        state
    }
}

/// The machine at the start of the script, with a copy of the disk.
fn start(script: &str, directory: &Path, name: &str) -> R<(Whole, Workload, std::path::PathBuf)> {
    let own = directory.join(name);
    std::fs::create_dir_all(&own).map_err(|e| format!("{}: {e}", own.display()))?;
    let disk = directory.join("system.dsk");
    std::fs::copy(&disk, own.join("system.dsk")).map_err(|e| format!("{}: {e}", disk.display()))?;
    Ok((Whole::new(MEMORY), Workload::read(script)?, own))
}

/// Runs the script to its end, and calls `sample` before an instruction of its last commands. The result is the number of
/// their instructions.
fn run(
    script: &str,
    directory: &Path,
    name: &str,
    mut sample: impl FnMut(&mut Whole, &mut Clock, u64) -> R<u64>,
) -> R<u64> {
    let (mut m, mut work, own) = start(script, directory, name)?;
    m.set_outside_clock();
    let mut clock = Clock(0);
    let (mut output, mut look, mut instructions) = (usize::MAX, 0, 0);
    loop {
        // The script looks at the output if it is new, and again after some time.
        if m.bus.console.output.len() != output || m.time() >= look {
            output = m.bus.console.output.len();
            look = m.time() + 10_000;
            if !work.work(&mut m, &own)? {
                break;
            }
        }
        if work.is_at_the_end() && m.cpu.state() == State::Run {
            instructions += sample(&mut m, &mut clock, instructions)?;
        }
        match clock.step(&mut m) {
            State::Run => instructions += u64::from(work.is_at_the_end()),
            State::Wait => {}
            State::Halt => return Err("the processor stopped".into()),
        }
    }
    std::fs::remove_dir_all(&own).map_err(|e| format!("{}: {e}", own.display()))?;
    Ok(instructions)
}

/// Runs a sample on the core too. The result is the number of its instructions.
fn sample(
    bench: &mut Bench,
    whole: &mut Whole,
    clock: &mut Clock,
    overlays: &mut Overlays,
    sums: &mut Sums,
) -> R<u64> {
    let mut last = VecDeque::new();
    let mut done = 0;
    while done < WARM + COUNT && whole.cpu.state() != State::Halt {
        if whole.cpu.state() == State::Wait {
            clock.step(whole);
            continue;
        }
        let end = if done < WARM { WARM } else { WARM + COUNT };
        let mut counts = Counts {
            places: Some(Vec::new()),
            ..Counts::default()
        };
        let mut m = Machine::new(&mut whole.cpu, &mut whole.bus);
        let alone = if m.core_can() {
            bench.sync(m.memory.bus.words(), &[])?;
            bench.probe.clear();
            let limit = RUN.min(end - done) as u32;
            matches!(
                compare(bench, &mut m, limit, Times::Board, &mut counts, &mut last)?,
                Stop::Alone(_)
            )
        } else {
            m.step_alone();
            true
        };
        if done >= WARM {
            let memory = whole.bus.words();
            let mut places: Vec<Place> = Vec::new();
            for place in counts.places.take().unwrap_or_default() {
                let (place, at) = match place {
                    None => ((INTERRUPT, 0, 0), 0),
                    Some((ps, pc, base)) => {
                        let place = match ps >> 14 {
                            0 => (KERNEL, overlays.number(pc, base, memory), pc),
                            1 => (NETWORK, 0, pc),
                            _ => (USER, 0, 0),
                        };
                        (place, (base + u32::from(pc & 0o17776)) as usize / 2)
                    }
                };
                sums.rows.entry(place).or_insert_with(|| {
                    let words = [0, 1, 2].map(|k| memory.get(at + k).copied().unwrap_or(0));
                    (Row::default(), words)
                });
                places.push(place);
            }
            if !places.is_empty() {
                sums.add(&bench.probe, &places)?;
            }
            sums.alone += u64::from(alone);
        }
        let time = counts.instructions + u64::from(alone);
        done += time;
        whole.bus.advance(time);
        clock.pass(whole, time);
    }
    Ok(done)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [testbench, script, directory, unix, network, samples] = &arguments[..] else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let result = (|| -> R<String> {
        let read = |name: &str| std::fs::read(name).map_err(|e| format!("{name}: {e}"));
        let samples: u64 = samples.parse().map_err(|e| format!("{samples}: {e}"))?;
        let (unix, network) = (read(unix)?, read(network)?);
        let library = Library::default();
        let program = |name: &str, file: &[u8]| Program {
            name: name.into(),
            symbols: Symbols::new(file, &library),
        };
        let programs = [
            program("kernel", &unix),
            program("network", &network),
            program("user", &[]),
            program("interrupts", &[]),
        ];
        let mut overlays = Overlays::new(&unix).ok_or("the file of the kernel has no overlays")?;
        let directory = Path::new(directory);

        // The first run gives the distance of the samples.
        let instructions = run(script, directory, "first", |_, _, _| Ok(0))?;
        let period = (instructions / samples.max(1)).max(WARM + COUNT);
        // Each sample is in the middle of its part of the run. The start of a program is not like the rest of it.
        let first = (period - WARM - COUNT) / 2;
        let (mut sums, mut n) = (Sums::default(), 0);
        run(script, directory, "second", |m, clock, now| {
            // A sample after the last commands has only the clock.
            if n == samples || now < first + n * period {
                return Ok(0);
            }
            n += 1;
            // Each sample gets a new testbench, so that its result does not depend on the other ones.
            sample(
                &mut Bench::new(testbench, 1)?,
                m,
                clock,
                &mut overlays,
                &mut sums,
            )
            .map_err(|e| format!("sample {n}: {e}"))
        })?;
        let run = Run {
            programs: &programs,
            samples: n as usize,
            instructions,
            warm: true,
            function: None,
            lines: 100_000,
        };
        Ok(report(&run, &sums))
    })();
    match result {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("kb11-kernel: {e}");
            ExitCode::FAILURE
        }
    }
}
