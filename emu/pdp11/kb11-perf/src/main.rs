//! `kb11-perf`: the instructions for each clock of candidate cores of the PDP-11/70, on a
//! workload (docs/pdp11/perf-model.md).
//!
//! Usage: `kb11-perf SCRIPT DIRECTORY`. The program does the work of a script of
//! `tests/pdp11/` on `kb11-core-soft`. The disk images of the script are in DIRECTORY, and
//! the guest writes to them. The program gives each instruction to a model of each
//! candidate. A WAIT is not in the counts.

mod front;
mod insn;
mod pipe;
mod workload;

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::Path;

use kb11_core_soft::{Bus, IO_PAGE, State};
use kb11_machine::{Machine, Unibus};

use front::{CACHES, Front, Kind, PREDICTORS};
use insn::{Access, Alone, Divider, Flow, Insn, Unit};
use pipe::{Config, Order, Pipe, Places};
use workload::Workload;

/// The models get a part of the instructions: SAMPLE of each PERIOD, after the first
/// START. The first WARM of a sample are not in the result. The caches and the
/// predictors get all instructions.
const START: u64 = 20_000_000;
const PERIOD: u64 = 4_000_000;
const SAMPLE: u64 = 200_000;
const WARM: u64 = 20_000;
/// The memory of the machine, in bytes.
const MEMORY: usize = 1 << 20;

/// The proposal of docs/pdp11/core.md. The other candidates are changes of it.
const CORE: Config = Config {
    name: "the core: 2 instructions, window 32",
    order: Order::Out,
    places: Places::Instructions,
    width: 2,
    window: 32,
    queues: [8, 12],
    split: false,
    alus: 2,
    loads: 1,
    shared: false,
    load: 4,
    pass: false,
    penalty: 6,
    repair_at_end: false,
    hold: 0,
    code: false,
    bubble: 0,
    fetch: 8,
    buffer: 4,
    miss: 30,
    alone: [3, 10],
    cache: Some(2),
    predictor: 3,
};

const IN_ORDER: Config = Config {
    name: "in order, 1 instruction",
    order: Order::In,
    width: 1,
    window: usize::MAX,
    alus: 1,
    load: 2,
    penalty: 3,
    ..CORE
};

/// The candidates in groups. Each group changes one thing.
const GROUPS: &[(&str, &[Config])] = &[
    (
        "The structure",
        &[
            IN_ORDER,
            Config {
                name: "in order, 1 instruction, load 3 clocks",
                load: 3,
                ..IN_ORDER
            },
            Config {
                name: "in order, 2 instructions",
                width: 2,
                alus: 2,
                ..IN_ORDER
            },
            Config {
                name: "out of order, 1 instruction, window 16",
                width: 1,
                window: 16,
                alus: 1,
                ..CORE
            },
            Config {
                name: "2 parts, window 32",
                places: Places::Parts,
                ..CORE
            },
            CORE,
            Config {
                name: "3 instructions, window 48, 2 loads, 3 ALUs",
                width: 3,
                window: 48,
                queues: [12, 18],
                loads: 2,
                alus: 3,
                ..CORE
            },
        ],
    ),
    (
        "The window",
        &[
            Config {
                name: "window 12",
                window: 12,
                ..CORE
            },
            Config {
                name: "window 16",
                window: 16,
                ..CORE
            },
            Config {
                name: "window 24",
                window: 24,
                ..CORE
            },
            Config {
                name: "window 48",
                window: 48,
                ..CORE
            },
        ],
    ),
    (
        "The queues: memory, ALU",
        &[
            Config {
                name: "4, 4",
                queues: [4, 4],
                ..CORE
            },
            Config {
                name: "4, 8",
                queues: [4, 8],
                ..CORE
            },
            Config {
                name: "8, 8",
                queues: [8, 8],
                ..CORE
            },
            Config {
                name: "16, 16",
                queues: [16, 16],
                ..CORE
            },
            Config {
                name: "8, 12, each unit has its own",
                split: true,
                ..CORE
            },
            Config {
                name: "12, 16, each unit has its own",
                queues: [12, 16],
                split: true,
                ..CORE
            },
        ],
    ),
    (
        "The units",
        &[
            Config {
                name: "1 address unit for loads and stores",
                shared: true,
                ..CORE
            },
            Config {
                name: "1 ALU",
                alus: 1,
                ..CORE
            },
            Config {
                name: "3 ALUs",
                alus: 3,
                ..CORE
            },
            Config {
                name: "2 loads",
                loads: 2,
                ..CORE
            },
            Config {
                name: "a load passes unknown stores",
                pass: true,
                ..CORE
            },
        ],
    ),
    (
        "The clocks of a load",
        &[
            Config {
                name: "3 clocks",
                load: 3,
                ..CORE
            },
            Config {
                name: "5 clocks",
                load: 5,
                ..CORE
            },
            Config {
                name: "6 clocks",
                load: 6,
                ..CORE
            },
        ],
    ),
    (
        "The front end",
        &[
            Config {
                name: "4 bytes in a clock",
                fetch: 4,
                ..CORE
            },
            Config {
                name: "16 bytes in a clock",
                fetch: 16,
                ..CORE
            },
            Config {
                name: "1 clock lost at a taken branch",
                bubble: 1,
                ..CORE
            },
            Config {
                name: "a buffer of 2 reads",
                buffer: 2,
                ..CORE
            },
            Config {
                name: "4 clocks after a wrong branch",
                penalty: 4,
                ..CORE
            },
            Config {
                name: "8 clocks after a wrong branch",
                penalty: 8,
                ..CORE
            },
            Config {
                name: "10 clocks after a wrong branch",
                penalty: 10,
                ..CORE
            },
        ],
    ),
    (
        "The predictor",
        &[
            Config {
                name: PREDICTORS[0].0,
                predictor: 0,
                ..CORE
            },
            Config {
                name: PREDICTORS[1].0,
                predictor: 1,
                ..CORE
            },
            Config {
                name: PREDICTORS[2].0,
                predictor: 2,
                ..CORE
            },
            Config {
                name: PREDICTORS[4].0,
                predictor: 4,
                ..CORE
            },
            Config {
                name: PREDICTORS[5].0,
                predictor: 5,
                ..CORE
            },
        ],
    ),
    (
        "The caches, each of the two",
        &[
            Config {
                name: "8 KiB",
                cache: Some(0),
                ..CORE
            },
            Config {
                name: "16 KiB",
                cache: Some(1),
                ..CORE
            },
            Config {
                name: "64 KiB",
                cache: Some(3),
                ..CORE
            },
            Config {
                name: "no miss",
                cache: None,
                ..CORE
            },
            Config {
                name: "a miss of 20 clocks",
                miss: 20,
                ..CORE
            },
            Config {
                name: "a miss of 45 clocks",
                miss: 45,
                ..CORE
            },
        ],
    ),
    (
        "More speculation, and more in order",
        &[
            Config {
                name: "in order, 2 instructions, 16 Ki counters",
                width: 2,
                alus: 2,
                predictor: 4,
                ..IN_ORDER
            },
            Config {
                name: "in order, 3 instructions, 2 loads, 3 ALUs",
                width: 3,
                alus: 3,
                loads: 2,
                predictor: 4,
                ..IN_ORDER
            },
            Config {
                name: "3 clocks, passes stores",
                load: 3,
                pass: true,
                ..CORE
            },
            Config {
                name: "the same, 16 Ki counters",
                load: 3,
                pass: true,
                predictor: 4,
                ..CORE
            },
            Config {
                name: "the same, 2 loads",
                load: 3,
                pass: true,
                predictor: 4,
                loads: 2,
                ..CORE
            },
            Config {
                name: "the same, 3 instructions, window 48, 3 ALUs",
                load: 3,
                pass: true,
                predictor: 4,
                loads: 2,
                width: 3,
                window: 48,
                queues: [12, 18],
                alus: 3,
                ..CORE
            },
        ],
    ),
    (
        "The timing experiment",
        &[
            Config {
                name: "as built",
                split: true,
                penalty: 7,
                ..CORE
            },
            Config {
                name: "the same, queues of 6 and 8 places",
                split: true,
                penalty: 7,
                queues: [12, 16],
                ..CORE
            },
            Config {
                name: "guess of the hit: a load of 2 clocks",
                split: true,
                penalty: 7,
                load: 2,
                ..CORE
            },
            Config {
                name: "the same, passes stores, 16 Ki counters",
                split: true,
                penalty: 7,
                load: 2,
                pass: true,
                predictor: 4,
                ..CORE
            },
        ],
    ),
    (
        "The design of step 3, after the timing experiment",
        &[
            Config {
                name: "a wrong branch waits for its end",
                split: true,
                penalty: 7,
                load: 2,
                repair_at_end: true,
                ..CORE
            },
            Config {
                name: "parts stay in their queue for 2 clocks",
                split: true,
                penalty: 7,
                load: 2,
                hold: 2,
                ..CORE
            },
            Config {
                name: "a store to cached instructions",
                split: true,
                penalty: 7,
                load: 2,
                code: true,
                ..CORE
            },
            Config {
                name: "all three",
                split: true,
                penalty: 7,
                load: 2,
                repair_at_end: true,
                hold: 2,
                code: true,
                ..CORE
            },
            Config {
                name: "all three, queues of 8 and 6",
                split: true,
                penalty: 7,
                load: 2,
                repair_at_end: true,
                hold: 2,
                code: true,
                queues: [12, 16],
                ..CORE
            },
            Config {
                name: "all three, 1 instruction",
                split: true,
                penalty: 7,
                load: 2,
                repair_at_end: true,
                hold: 2,
                code: true,
                width: 1,
                ..CORE
            },
        ],
    ),
    (
        "The PS, the memory management and the devices",
        &[
            Config {
                name: "10 clocks for all",
                alone: [10, 10],
                ..CORE
            },
            Config {
                name: "20 clocks for all",
                alone: [20, 20],
                ..CORE
            },
            Config {
                name: "50 clocks for a device",
                alone: [3, 50],
                ..CORE
            },
            Config {
                name: "160 clocks for a device",
                alone: [3, 160],
                ..CORE
            },
            Config {
                name: "300 clocks for a device",
                alone: [3, 300],
                ..CORE
            },
        ],
    ),
];

/// The bus of the machine, with a list of the accesses.
struct Traced<'a> {
    bus: &'a mut Unibus,
    accesses: &'a mut Vec<Access>,
    /// The instruction word: the first word that the instruction reads.
    word: Option<u16>,
}

impl Traced<'_> {
    fn note(&mut self, address: u32, write: bool) {
        self.accesses.push(Access { address, write });
    }
}

impl Bus for Traced<'_> {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.note(address, false);
        let word = self.bus.read(address);
        self.word = self.word.or(word);
        word
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        self.note(address, true);
        self.bus.write(address, word)
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        self.note(address, true);
        self.bus.write_byte(address, byte)
    }

    fn request(&self) -> u8 {
        self.bus.request()
    }

    fn acknowledge(&mut self, level: u8) -> u16 {
        self.bus.acknowledge(level)
    }

    fn reset(&mut self) {
        self.bus.reset();
    }

    fn unibus_map(&mut self, on: bool) {
        self.bus.unibus_map(on);
    }
}

/// Does one instruction, and gives it to `insn`. Returns false for a step without an
/// instruction. An interrupt and the first instruction of its handler are one instruction.
fn step(m: &mut Machine, accesses: &mut Vec<Access>, insn: &mut Insn) -> bool {
    if m.cpu.state() != State::Run {
        m.step(u64::MAX);
        return false;
    }
    m.bus.advance(1);
    let pc = m.cpu.registers()[7];
    accesses.clear();
    let mut bus = Traced {
        bus: &mut m.bus,
        accesses,
        word: None,
    };
    if !m.cpu.service(&mut bus) {
        return false;
    }
    insn.pc = m.cpu.registers()[7];
    let interrupt = insn.pc != pc;
    let ps = m.cpu.ps();
    bus.accesses.clear();
    bus.word = None;
    m.cpu.execute(&mut bus);
    let (Some(word), Some(first)) = (bus.word, accesses.first()) else {
        return false;
    };
    insn.address = first.address;
    insn.next = m.cpu.registers()[7];
    Divider::divide(insn, ps, word, &accesses[1..]);
    if interrupt {
        insn.alone = Some(Alone::Interrupt);
    }
    true
}

/// The counts of all instructions.
#[derive(Default)]
struct Counts {
    instructions: u64,
    words: u64,
    parts: u64,
    places: u64,
    loads: u64,
    stores: u64,
    updates: u64,
    taken: u64,
    /// By [`Flow`]: conditional, jump, indirect or indirect call, call, return.
    flows: [u64; 5],
    alone: [u64; 4],
    fetch_misses: [u64; CACHES.len()],
    load_misses: [u64; CACHES.len()],
    wrong_conditions: [u64; PREDICTORS.len()],
    /// Wrong targets of the indirect jumps and of the returns.
    wrong_targets: [u64; 2],
    /// Stores to a line of the instruction cache of 32 KiB.
    code: u64,
    /// The reads and the writes of each register in the I/O page.
    registers: BTreeMap<u32, [u64; 2]>,
}

impl Counts {
    fn add(&mut self, insn: &Insn, found: &front::Found) {
        self.instructions += 1;
        self.words += u64::from(insn.words);
        for (k, n) in self.fetch_misses.iter_mut().enumerate() {
            *n += u64::from(found.fetch_misses >> k & 1);
        }
        if let Some(why) = insn.alone {
            self.alone[why as usize] += 1;
            return;
        }
        self.parts += insn.parts.len() as u64;
        self.places += insn.places() as u64;
        self.loads += insn.count(Unit::Load) as u64;
        self.stores += insn.stores() as u64;
        self.updates += insn.updates() as u64;
        self.taken += u64::from(insn.taken());
        self.code += u64::from(found.code >> 2 & 1);
        for part in &insn.parts {
            for (k, n) in self.load_misses.iter_mut().enumerate() {
                *n += u64::from(part.misses >> k & 1);
            }
        }
        let wrong = u64::from(found.wrong & 1);
        match insn.flow {
            Flow::Next => {}
            Flow::Condition => {
                self.flows[0] += 1;
                for (k, n) in self.wrong_conditions.iter_mut().enumerate() {
                    *n += u64::from(found.wrong >> k & 1);
                }
            }
            Flow::Jump => self.flows[1] += 1,
            Flow::Indirect | Flow::Call { indirect: true, .. } => {
                self.flows[2] += 1;
                self.wrong_targets[0] += wrong;
            }
            Flow::Call { .. } => self.flows[3] += 1,
            Flow::Return { .. } => {
                self.flows[4] += 1;
                self.wrong_targets[1] += wrong;
            }
        }
    }

    fn access(&mut self, accesses: &[Access]) {
        for a in accesses.iter().filter(|a| a.address >= IO_PAGE) {
            self.registers.entry(a.address & !1).or_default()[usize::from(a.write)] += 1;
        }
    }

    fn print(&self) {
        let each = |n: u64| n as f64 / self.instructions as f64;
        let percent = |n: u64, all: u64| 100.0 * n as f64 / all.max(1) as f64;
        println!(
            "{} million instructions. For each one:",
            self.instructions / 1_000_000
        );
        for (name, n) in [
            ("words", self.words),
            ("loads", self.loads),
            ("stores", self.stores),
            ("(Rn)+ and -(Rn)", self.updates),
            ("parts", self.parts),
            ("places", self.places),
            ("taken branches", self.taken),
        ] {
            println!("  {name:<32}{:7.3}", each(n));
        }
        println!("For each 1000 instructions:");
        let flows = [
            "conditional branches",
            "jumps",
            "indirect jumps",
            "calls",
            "returns",
        ];
        let alone = [
            "interrupts",
            "traps",
            "accesses to the PS or MMU",
            "device accesses",
        ];
        let names = flows.iter().chain(&alone);
        for (name, &n) in names.zip(self.flows.iter().chain(&self.alone)) {
            println!("  {name:<32}{:7.2}", 1000.0 * each(n));
        }
        println!(
            "  {:<32}{:7.2}",
            "stores to cached instructions",
            1000.0 * each(self.code)
        );
        println!("Misses, in % of the instructions and of the loads:");
        for (k, size) in CACHES.iter().enumerate() {
            let fetches = percent(self.fetch_misses[k], self.instructions);
            let loads = percent(self.load_misses[k], self.loads);
            println!("  {:<32}{fetches:7.2}{loads:7.2}", format!("{size} KiB"));
        }
        println!("Wrong predictions in %:");
        for ((name, _), n) in PREDICTORS.iter().zip(self.wrong_conditions) {
            println!("  {name:<32}{:7.2}", percent(n, self.flows[0]));
        }
        println!(
            "  {:<32}{:7.2}",
            "indirect jumps",
            percent(self.wrong_targets[0], self.flows[2])
        );
        println!(
            "  {:<32}{:7.2}",
            "returns",
            percent(self.wrong_targets[1], self.flows[4])
        );
        println!("The registers with the most accesses, reads and writes in 1000 instructions:");
        let mut registers: Vec<_> = self.registers.iter().collect();
        registers.sort_by_key(|(_, n)| Reverse(n[0] + n[1]));
        for (address, [reads, writes]) in registers.into_iter().take(12) {
            println!(
                "  {address:<32o}{:7.3}{:7.3}",
                1000.0 * each(*reads),
                1000.0 * each(*writes)
            );
        }
    }
}

/// A candidate, with its results.
struct Candidate {
    pipe: Pipe,
    /// The clock at which the sample starts to count.
    from: u64,
    clocks: u64,
}

fn run(script: &str, directory: &Path) -> Result<(), String> {
    let mut work = Workload::read(script)?;
    let mut m = Machine::new(MEMORY);
    let mut front = Front::new();
    let mut counts = Counts::default();
    let mut candidates: Vec<Candidate> = GROUPS
        .iter()
        .flat_map(|g| g.1)
        .map(|&config| Candidate {
            pipe: Pipe::new(config),
            from: 0,
            clocks: 0,
        })
        .collect();
    let mut counted = 0;
    let mut accesses = Vec::new();
    let mut insn = Insn::default();
    let mut output = usize::MAX;
    let mut look = 0;
    loop {
        // The script looks at the output if it is new, and again after some time.
        if m.bus.console.output.len() != output || m.time() >= look {
            output = m.bus.console.output.len();
            look = m.time() + 10_000;
            if !work.work(&mut m, directory)? {
                break;
            }
        }
        if !step(&mut m, &mut accesses, &mut insn) {
            if m.cpu.state() == State::Halt {
                return Err("the processor stopped".into());
            }
            continue;
        }
        let found = front.look(&mut insn);
        counts.add(&insn, &found);
        counts.access(&accesses);
        if counts.instructions < START {
            continue;
        }
        let place = counts.instructions % PERIOD;
        if place >= SAMPLE {
            continue;
        }
        for c in &mut candidates {
            if place == 0 {
                c.pipe = Pipe::new(c.pipe.config);
            }
            c.pipe.step(&insn, &found);
            if place == WARM {
                c.from = c.pipe.clocks();
            }
            if place == SAMPLE - 1 {
                c.clocks += c.pipe.clocks() - c.from;
            }
        }
        if place == SAMPLE - 1 {
            counted += SAMPLE - 1 - WARM;
        }
    }
    if counted == 0 {
        return Err("the work is too short".into());
    }
    counts.print();
    println!(
        "\nInstructions for each clock ({} million):",
        counted / 1_000_000
    );
    let rate = |c: &Candidate| counted as f64 / c.clocks as f64;
    let mut rest = candidates.iter();
    for (name, group) in GROUPS {
        println!("{name}");
        for c in rest.by_ref().take(group.len()) {
            println!("  {:<44}{:6.3}", c.pipe.config.name, rate(c));
        }
    }
    Ok(())
}

fn main() {
    // The perfect predictor is the last one, for `Front`.
    assert_eq!(PREDICTORS.last().unwrap().1, Kind::Perfect);
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [script, directory] = &arguments[..] else {
        eprintln!("usage: kb11-perf SCRIPT DIRECTORY");
        std::process::exit(2);
    };
    if let Err(e) = run(script, Path::new(directory)) {
        eprintln!("kb11-perf: {e}");
        std::process::exit(1);
    }
}
