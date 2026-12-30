//! The clocks of a program on the core in the PL. The program always runs on `kb11-core-soft`. In a sample, this module
//! records the state of the processor and what the system calls change in the memory. Other threads do the same
//! instructions again on the Verilator model of the core with tb/pdp11/core/kb11_probe.sv, and compare each result.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use kb11_core_soft::{Cpu, State};
use kb11_cosim::bench::{Bench, R, Times};
use kb11_cosim::compare::{Counts, Stop, compare};
use kb11_cosim::machine::{Machine, Words};
use kb11_mca::totals::{Lost, Row, Totals};
use kb11_mca::trace::Trace;

use crate::process::Process;
use crate::space::Space;
use crate::symbols::{Library, Symbols};

#[derive(Clone)]
pub struct Options {
    pub testbench: String,
    /// The samples start at calls of this function.
    pub function: Option<String>,
    /// The instructions that fill the caches at the start of a sample, those that count, and those from the start of one
    /// sample to the start of the next one.
    pub warm: u64,
    pub count: u64,
    pub period: u64,
    /// The lines of each table of the report.
    pub lines: usize,
}

/// An executable file.
pub struct Program {
    pub name: String,
    /// Two files can have the same name.
    hash: u64,
    pub symbols: Symbols,
}

/// The memory of a process at the start of a part of a sample.
enum Memory {
    /// The process is new in the sample.
    All(Box<Space>),
    /// What changed since the last part with this process: the system calls did it.
    Changes(Vec<(u32, u16)>),
}

/// Instructions without a system call between them.
struct Code {
    program: usize,
    overlay: u16,
    cpu: Box<Cpu>,
    instructions: u64,
}

struct Part {
    process: u16,
    memory: Memory,
    code: Code,
    /// It is not one of those that only fill the caches.
    counts: bool,
}

/// An instruction of a program: the program, the overlay and the address.
pub type Place = (usize, u16, u16);

/// The sums of samples.
#[derive(Clone, Default)]
pub struct Sums {
    pub totals: Totals,
    pub rows: BTreeMap<Place, (Row, [u16; 3])>,
    /// The core left these to the PS. They have no clocks.
    pub alone: u64,
}

impl Sums {
    fn merge(&mut self, other: Self) {
        self.totals.merge(&other.totals);
        self.alone += other.alone;
        for (place, (row, words)) in other.rows {
            self.rows
                .entry(place)
                .or_insert_with(|| (Row::default(), words))
                .0
                .merge(&row);
        }
    }
}

/// Those that count, and those before them.
type Result = R<[Sums; 2]>;

/// Runs a process up to its next trap. The result is the number of its instructions.
pub fn steps(p: &mut Process, limit: u64) -> u64 {
    for n in 0..limit {
        if p.cpu.step(&mut p.space) == State::Halt {
            return n;
        }
    }
    limit
}

#[derive(Clone, Copy)]
enum Phase {
    /// No sample before this number of instructions.
    Rests(u64),
    /// The instructions up to the end of the phase.
    Warms(u64),
    Counts(u64),
}

pub struct Recorder {
    pub options: Options,
    pub programs: Vec<Program>,
    library: Library,
    phase: Phase,
    time: u64,
    parts: Vec<Part>,
    /// The memory of the processes of this sample after their last part.
    known: HashMap<u16, Vec<u16>>,
    pub samples: usize,
    send: Option<SyncSender<Vec<Part>>>,
    workers: Vec<JoinHandle<Vec<Result>>>,
}

impl Recorder {
    pub fn new(options: Options, library: Library) -> Self {
        // Each worker has work for two processors: the model and the thread that reads its output.
        let threads = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .div_ceil(2);
        // A program that is faster than the workers waits for them here, so the memory has a limit.
        let (send, samples) = sync_channel(2);
        let samples = Arc::new(Mutex::new(samples));
        let workers = (0..threads).map(|_| {
            let (samples, testbench) = (samples.clone(), options.testbench.clone());
            std::thread::spawn(move || work(&samples, &testbench))
        });
        Self {
            workers: workers.collect(),
            options,
            programs: Vec::new(),
            library,
            phase: Phase::Rests(0),
            time: 0,
            parts: Vec::new(),
            known: HashMap::new(),
            samples: 0,
            send: Some(send),
        }
    }

    /// A process has this file now. The result is the number of the program.
    pub fn program(&mut self, name: &str, file: &[u8]) -> usize {
        let mut hasher = DefaultHasher::new();
        file.hash(&mut hasher);
        let hash = hasher.finish();
        if let Some(n) = self
            .programs
            .iter()
            .position(|p| p.name == name && p.hash == hash)
        {
            return n;
        }
        self.programs.push(Program {
            name: name.into(),
            hash,
            symbols: Symbols::new(file, &self.library),
        });
        self.programs.len() - 1
    }

    /// As [`steps`], with a record of the samples.
    pub fn steps(&mut self, p: &mut Process, limit: u64) -> u64 {
        let mut done = 0;
        while done < limit && p.cpu.state() == State::Run {
            let left = limit - done;
            let n = match self.phase {
                Phase::Rests(until) if self.time < until => steps(p, left.min(until - self.time)),
                Phase::Rests(_) => {
                    let (n, starts) = self.to_the_function(p, left);
                    if starts {
                        self.samples += 1;
                        self.phase = Phase::Warms(self.options.warm);
                    }
                    n
                }
                Phase::Warms(0) => {
                    self.phase = Phase::Counts(self.options.count);
                    0
                }
                Phase::Counts(0) => {
                    self.close();
                    0
                }
                Phase::Warms(rest) => {
                    let n = self.part(p, left.min(rest), false);
                    self.phase = Phase::Warms(rest - n);
                    n
                }
                Phase::Counts(rest) => {
                    let n = self.part(p, left.min(rest), true);
                    self.phase = Phase::Counts(rest - n);
                    n
                }
            };
            done += n;
            self.time += n;
        }
        done
    }

    /// Goes on up to the function of the options. The result is also true if the process is there.
    fn to_the_function(&self, p: &mut Process, limit: u64) -> (u64, bool) {
        let Some(name) = &self.options.function else {
            return (0, true);
        };
        let Some((overlay, address)) = self.programs[p.program].symbols.find(name) else {
            return (steps(p, limit), false);
        };
        let mut done = 0;
        while done < limit {
            if p.register(7) == address && (overlay == 0 || p.space.overlays.now == overlay) {
                return (done, true);
            }
            if steps(p, 1) == 0 {
                break;
            }
            done += 1;
        }
        (done, false)
    }

    fn part(&mut self, p: &mut Process, limit: u64, counts: bool) -> u64 {
        let memory = match self.known.get(&p.id) {
            Some(old) if old.len() == p.space.words().len() => {
                let new = p.space.words();
                let mut changes = Vec::new();
                const BLOCK: usize = 256;
                for (n, (old, new)) in old.chunks(BLOCK).zip(new.chunks(BLOCK)).enumerate() {
                    if old != new {
                        let words = (0..)
                            .zip(old.iter().zip(new))
                            .filter(|(_, (old, new))| old != new);
                        changes.extend(words.map(|(k, (_, &new))| ((n * BLOCK + k) as u32, new)));
                    }
                }
                Memory::Changes(changes)
            }
            _ => Memory::All(Box::new(p.space.clone())),
        };
        let cpu = Box::new(p.cpu.clone());
        let instructions = steps(p, limit);
        if instructions != 0 {
            self.parts.push(Part {
                process: p.id,
                memory,
                code: Code {
                    program: p.program,
                    overlay: p.space.overlays.now,
                    cpu,
                    instructions,
                },
                counts,
            });
            let known = self.known.entry(p.id).or_default();
            known.clear();
            known.extend(p.space.words());
        }
        instructions
    }

    /// The sample is complete.
    fn close(&mut self) {
        self.known.clear();
        self.phase = Phase::Rests(self.time.max(self.samples as u64 * self.options.period));
        let parts = std::mem::take(&mut self.parts);
        if let Some(send) = &self.send
            && !parts.is_empty()
        {
            // Without a worker, `finish` gives the error.
            let _ = send.send(parts);
        }
    }

    /// The results of all samples, after the end of the program. If no sample got to the instructions that count, all of
    /// them count.
    pub fn finish(&mut self) -> R<(Sums, bool)> {
        self.close();
        self.send = None;
        let mut sums = [Sums::default(), Sums::default()];
        for worker in self.workers.drain(..) {
            for result in worker.join().map_err(|_| "a worker ended")? {
                for (sum, new) in sums.iter_mut().zip(result?) {
                    sum.merge(new);
                }
            }
        }
        let [counts, warm] = sums;
        if counts.totals.instructions == 0 {
            Ok((warm, false))
        } else {
            Ok((counts, true))
        }
    }
}

fn work(samples: &Mutex<Receiver<Vec<Part>>>, testbench: &str) -> Vec<Result> {
    let mut results = Vec::new();
    loop {
        let next = samples.lock().map(|s| s.recv());
        let Ok(Ok(parts)) = next else { return results };
        results.push(sample(parts, testbench));
    }
}

/// Runs a sample on the core. Each one gets a new testbench, so that the result does not depend on the other samples.
fn sample(parts: Vec<Part>, testbench: &str) -> Result {
    let mut bench = Bench::new(testbench, 1)?;
    let mut spaces: HashMap<u16, Box<Space>> = HashMap::new();
    let mut sums = [Sums::default(), Sums::default()];
    for part in parts {
        if let Memory::All(space) = part.memory {
            spaces.insert(part.process, space);
        } else if let Memory::Changes(changes) = part.memory {
            let space = spaces
                .get_mut(&part.process)
                .ok_or("a process without memory")?;
            changes
                .into_iter()
                .for_each(|(at, word)| space.change(at, word));
        }
        let space = spaces
            .get_mut(&part.process)
            .ok_or("a process without memory")?;
        run(
            &mut bench,
            part.code,
            space,
            &mut sums[usize::from(!part.counts)],
        )?;
    }
    Ok(sums)
}

fn run(bench: &mut Bench, mut code: Code, space: &mut Space, sums: &mut Sums) -> R<()> {
    // The addresses of the instructions, and their words.
    let mut addresses = Vec::with_capacity(code.instructions as usize);
    let (mut cpu, mut copy) = (code.cpu.clone(), space.clone());
    for _ in 0..code.instructions {
        let pc = cpu.registers()[7];
        addresses.push(pc);
        let place = (code.program, code.overlay, pc);
        sums.rows.entry(place).or_insert_with(|| {
            let words = [0, 2, 4].map(|k| copy.instruction(pc.wrapping_add(k)));
            (Row::default(), words)
        });
        cpu.step(&mut copy);
    }
    let mut rest = &addresses[..];
    let mut last = VecDeque::new();
    while !rest.is_empty() {
        let mut m = Machine::new(&mut code.cpu, space);
        if !m.core_can() {
            m.step_alone();
            sums.alone += 1;
            rest = &rest[1..];
            continue;
        }
        bench.sync(m.memory.bus.words(), &[])?;
        bench.probe.clear();
        let mut counts = Counts::default();
        let stop = compare(
            bench,
            &mut m,
            rest.len() as u32,
            Times::Board,
            &mut counts,
            &mut last,
        )?;
        let trace = Trace::new(&bench.probe)?;
        let (now, after) = rest.split_at(counts.instructions as usize);
        if trace.instructions.len() != now.len() {
            let n = trace.instructions.len();
            return Err(format!(
                "the testbench gave {n} instructions in place of {}: does it have kb11_probe.sv?",
                now.len()
            ));
        }
        let mut before = 0;
        for (times, &pc) in trace.instructions.iter().zip(now) {
            let lost = Lost::new(before, times);
            before = times.ends;
            sums.totals.add_instruction(lost);
            if let Some((row, _)) = sums.rows.get_mut(&(code.program, code.overlay, pc)) {
                row.add(times, lost);
            }
        }
        // The clocks behind the last end belong to the stop.
        trace
            .clocks
            .iter()
            .take(before as usize)
            .for_each(|clock| sums.totals.add_clock(clock));
        rest = after;
        if let Stop::Alone(_) = stop {
            sums.alone += 1;
            rest = rest.get(1..).unwrap_or_default();
        }
    }
    Ok(())
}
