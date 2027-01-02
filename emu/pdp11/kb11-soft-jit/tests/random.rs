//! Random comparisons of the translator with `kb11-core-soft`: each instruction word, short sequences of random words, and the
//! programs of `kb11-cosim` with pages that change, interrupts, and writes of devices into the code.
//!
//! `KB11_JIT_SCALE` multiplies the number of the cases, and `KB11_JIT_SEED` is the number of the first one.

use kb11_core_soft::{Bus, Cpu, State};
use kb11_cosim::machine::{MEMORY, Machine, Small};
use kb11_cosim::program::{self, Mix, PROGRAM, Random, STACK};
use kb11_soft_jit::{Jit, RamBus};

const MMR0: u32 = 0o17_777_572;
const MMR3: u32 = 0o17_772_516;
const STACK_LIMIT: u32 = 0o17_777_774;
/// The first registers of the pages of the kernel, the supervisor and the user: the descriptors, then the addresses 40 later.
const PAGES: [u32; 3] = [0o17_772_300, 0o17_772_200, 0o17_777_600];

/// The instructions of a block of the translator, at most.
const MOST_IN_A_BLOCK: u64 = 64;

fn from_environment(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |s| s.parse().expect("a number"))
}

fn seeds(count: u64) -> std::ops::Range<u64> {
    let first = from_environment("KB11_JIT_SEED", 1);
    first..first + count * from_environment("KB11_JIT_SCALE", 1)
}

struct Memory(Small);

impl Bus for Memory {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.0.read(address)
    }
    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        self.0.write(address, word)
    }
    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        self.0.write_byte(address, byte)
    }
    fn request(&self) -> u8 {
        self.0.request()
    }
    fn acknowledge(&mut self, level: u8) -> u16 {
        self.0.acknowledge(level)
    }
    fn reset(&mut self) {
        self.0.reset();
    }
}

impl RamBus for Memory {
    fn words_mut(&mut self) -> &mut [u16] {
        &mut self.0.words
    }
}

struct Side {
    cpu: Cpu,
    bus: Memory,
}

impl Side {
    fn set_register(&mut self, address: u32, word: u16) {
        self.cpu.access(&mut self.bus, address, Some(word));
    }
}

fn octal(words: &[u16]) -> String {
    let words: Vec<String> = words.iter().map(|w| format!("{w:06o}")).collect();
    words.join(" ")
}

/// What a program can see, without the memory.
fn state(cpu: &Cpu) -> String {
    let fpp = &cpu.fpp;
    format!(
        "{:?} R {} PS {:06o} all {}\n  error {:o} limit {:o} requests {:o} abort {}\n  FPS {:06o} FEC {:o} FEA {:06o} trap {} AC {:016x?}",
        cpu.state(),
        octal(&cpu.registers()),
        cpu.ps(),
        octal(&cpu.all_registers()),
        cpu.error(),
        cpu.stack_limit(),
        cpu.program_requests(),
        octal(&cpu.page_abort().unwrap_or_default()),
        fpp.status,
        fpp.code,
        fpp.address,
        fpp.trap,
        fpp.ac,
    )
}

fn same(a: &Side, b: &Side) -> bool {
    let (x, y) = (&a.cpu, &b.cpu);
    x.all_registers() == y.all_registers()
        && x.registers() == y.registers()
        && x.ps() == y.ps()
        && x.state() == y.state()
        && x.error() == y.error()
        && x.stack_limit() == y.stack_limit()
        && x.program_requests() == y.program_requests()
        && x.pages() == y.pages()
        && x.page_abort() == y.page_abort()
        && (x.fpp.status, x.fpp.code, x.fpp.address, x.fpp.trap)
            == (y.fpp.status, y.fpp.code, y.fpp.address, y.fpp.trap)
        && x.fpp.ac == y.fpp.ac
        && a.bus.0.request == b.bus.0.request
        && a.bus.0.words == b.bus.0.words
}

/// The program goes to the I/O page, and MMR0 is its next instruction.
fn at_mmr0(cpu: &Cpu) -> bool {
    cpu.registers()[7] == MMR0 as u16
}

/// Steps of `kb11-core-soft`, with the address and the word of each instruction. After an abort of the memory management,
/// it does only `after` instructions: MMR0 closes all windows up to the work of the system. It stops before it uses MMR0 as
/// an instruction. This is the only way to see that the translator does not record the page of the last reference.
fn soft(side: &mut Side, mut limit: u64, after: u64, trace: &mut Vec<(u16, u16)>) -> u64 {
    trace.clear();
    let mut aborted = false;
    while (trace.len() as u64) < limit && side.cpu.state() == State::Run && !at_mmr0(&side.cpu) {
        // Not through the bus: a register can change when something reads it.
        let word = side.cpu.next_address().map_or(0, |a| a as usize / 2);
        let word = side.bus.0.words.get(word).copied().unwrap_or(0o177777);
        trace.push((side.cpu.registers()[7], word));
        side.cpu.step(&mut side.bus);
        if !aborted && side.cpu.page_abort().is_some() {
            aborted = true;
            limit = limit.min(trace.len() as u64 + after);
        }
    }
    trace.len() as u64
}

fn compare(jit: &Side, soft: &Side, counts: [u64; 2], trace: &[(u16, u16)], name: &str) {
    if counts[0] == counts[1] && same(jit, soft) {
        return;
    }
    let differ: Vec<String> = (0..soft.bus.0.words.len())
        .filter(|&n| jit.bus.0.words[n] != soft.bus.0.words[n])
        .take(8)
        .map(|n| {
            format!(
                "{:o}: {:06o} {:06o}",
                2 * n,
                jit.bus.0.words[n],
                soft.bus.0.words[n]
            )
        })
        .collect();
    let last: Vec<String> = trace[trace.len().saturating_sub(40)..]
        .iter()
        .map(|(pc, word)| format!("{pc:o}: {word:06o}"))
        .collect();
    panic!(
        "{name}: instructions {counts:?}\njit  {}\nsoft {}\nmemory {differ:?}\nlast instructions {last:?}",
        state(&jit.cpu),
        state(&soft.cpu)
    );
}

// ---- Instruction words -------------------------------------------------------------------

/// The memory of these tests, in bytes: three pages.
const SMALL: u16 = 0o60000;
const CODE: u16 = 0o1000;
const DATA: u16 = 0o20000;
const DATA_BYTES: u64 = 0o4000;
const HANDLER: u16 = 0o700;
/// The first 64 bytes that a page has that grows down.
const FIRST_BLOCK: u16 = 4;

fn floating(rng: &mut Random) -> u64 {
    // With the sign, the exponent 0 is an undefined variable, and the result of a number with 255 can be too large.
    let exponent = [0, 0, 0, 1, 2, 255, 255, 128, 129, 130, 72, 103, 160][rng.below(13) as usize];
    let fraction = match rng.below(4) {
        0 => 0,
        1 => (1 << 55) - 1,
        2 => rng.number() & 0x7f_ffff_0000_0000,
        _ => rng.number() & ((1 << 55) - 1),
    };
    (rng.number() & 1) << 63 | exponent << 55 | fraction
}

fn number(rng: &mut Random) -> u16 {
    let near = rng.below(8) as u16 * 2;
    match rng.below(12) {
        0..=2 => DATA + (rng.below(DATA_BYTES) as u16 & !1),
        // The start of a floating point number.
        3..=5 => DATA + (rng.below(DATA_BYTES) as u16 & !7),
        6 => DATA + rng.below(DATA_BYTES) as u16,
        7 => rng.below(40) as u16,
        8 => [0, 1, 0o177777, 0o100000, 0o77777, 0o377, 0o177776, 0o20377][rng.below(8) as usize],
        // The ends of pages: the end of page 0, that of the memory, and the start of the page that grows down.
        9 => [0o20000, SMALL, DATA + 64 * FIRST_BLOCK][rng.below(3) as usize] - 8 + near,
        // The data in page 7.
        10 => 0o160000 + (rng.below(DATA_BYTES) as u16 & !1),
        _ => rng.number() as u16,
    }
}

/// The words of an instruction behind its first one.
fn words_after(word: u16) -> usize {
    let more = |field: u16| matches!(field & 0o77, 0o60..=0o77 | 0o27 | 0o37);
    let two = matches!(word >> 12 & 7, 1..=6);
    usize::from(two && more(word >> 6)) + usize::from(more(word))
}

/// A processor in one of some modes, with all its windows open. 0: without the memory management. 1: the kernel with a high
/// stack limit. 2: a user with its own data space. 3: a user whose page 1 grows down, so that the first data are not in it. Page 7 of
/// the modes 1 to 3 has the data again, so that addresses can go from 177776 to 0. It is not for writes in the mode 2.
fn template(kind: u64, words: &[u16]) -> Cpu {
    let mut side = Side {
        cpu: Cpu::new(u32::from(SMALL)),
        bus: Memory(Small::new(words.to_vec(), 0)),
    };
    let ps = [0, 0, 0o170000, 0o140000][kind as usize];
    if kind != 0 {
        for first in PAGES {
            for n in 0..16 {
                let page = if n % 8 == 7 { 1 } else { n % 8 };
                let descriptor = match page {
                    1 if kind == 3 => (FIRST_BLOCK << 8) | 0o16,
                    1 if kind == 2 && n % 8 == 7 => 0o77402,
                    0..3 => 0o77406,
                    _ => 0,
                };
                let base = u32::from(DATA) / 64 * page;
                side.set_register(first + 0o40 + 2 * n, base as u16);
                side.set_register(first + 2 * n, descriptor);
            }
        }
        side.set_register(MMR3, if kind == 3 { 0o20 } else { 0o27 });
        side.set_register(MMR0, 1);
    }
    if kind == 1 {
        side.set_register(STACK_LIMIT, DATA);
    }
    for page in [0, 1, 2, 7] {
        // This is only an abort where the page is not for writes, or not there.
        for word in [0o005237, 0o005737] {
            side.bus.0.words[usize::from(CODE / 2)] = word;
            side.bus.0.words[usize::from(CODE / 2) + 1] = page * DATA + 0o1100;
            side.cpu.start(CODE, ps);
            side.cpu.set_register(6, DATA + 0o1000);
            side.cpu.step(&mut side.bus);
            if side.cpu.page_abort().is_some() {
                side.set_register(MMR0, 1);
            }
        }
    }
    side.cpu.start(CODE, ps);
    side.cpu
}

/// The program starts with other numbers in the registers and in the memory `turns` times.
struct Words {
    jit: Jit,
    templates: Vec<Cpu>,
    sides: [Side; 2],
    trace: Vec<(u16, u16)>,
}

impl Words {
    fn new() -> Self {
        let words = vec![0; usize::from(SMALL / 2)];
        let templates: Vec<Cpu> = (0..4).map(|kind| template(kind, &words)).collect();
        let side = || Side {
            cpu: templates[0].clone(),
            bus: Memory(Small::new(words.clone(), 0)),
        };
        Self {
            jit: Jit::new().unwrap(),
            sides: [side(), side()],
            templates,
            trace: Vec::new(),
        }
    }

    fn run(&mut self, rng: &mut Random, code: &[u16], turns: u64, limit: u64, name: &str) {
        self.jit.invalidate_phys(0, u32::from(SMALL));
        let mut memory = vec![0; usize::from(SMALL / 2)];
        for vector in 0..64 {
            memory[2 * vector] = HANDLER;
            memory[2 * vector + 1] = 0o340;
        }
        memory[usize::from(CODE / 2)..][..code.len()].copy_from_slice(code);
        let data = usize::from(DATA / 2)..usize::from(DATA / 2) + DATA_BYTES as usize / 2;
        for four in memory[data].chunks_mut(4) {
            if code[0] >= 0o170000 || rng.one_in(2) {
                let number = floating(rng);
                for (k, word) in four.iter_mut().enumerate() {
                    *word = (number >> (48 - 16 * k)) as u16;
                }
            } else {
                four.fill_with(|| number(rng));
            }
        }
        for turn in 0..turns {
            let mut cpu = self.templates[rng.below(4) as usize].clone();
            let ps = cpu.ps() & 0o170000 | rng.below(16) as u16;
            cpu.start(CODE, ps);
            for r in 0..6 {
                cpu.set_register(r, number(rng));
            }
            let stack = match rng.below(8) {
                0 => 0o340 + 2 * rng.below(60) as u16,
                1 => number(rng),
                _ => DATA + 2 * rng.below(DATA_BYTES / 2) as u16,
            };
            cpu.set_register(6, stack);
            cpu.fpp.status = rng.number() as u16 & 0o147757;
            if rng.one_in(2) {
                // All traps of the floating point.
                cpu.fpp.status = cpu.fpp.status & !0o40000 | 0o7400;
            }
            cpu.fpp.ac = std::array::from_fn(|_| floating(rng));
            for side in &mut self.sides {
                side.cpu = cpu.clone();
                side.bus.0.words.copy_from_slice(&memory);
                side.bus.0.request = None;
            }
            if turn != 0 && rng.one_in(4) {
                // The first turn can have changed the code.
                self.jit.invalidate_phys(0, u32::from(SMALL));
            }
            let limit = if rng.one_in(4) {
                1 + rng.below(limit)
            } else {
                limit
            };
            let [a, b] = &mut self.sides;
            let count = soft(b, limit, limit, &mut self.trace);
            // Both with the same limit, and not with the number of the instructions up to the HALT of a trap: the translator
            // does not start a block that is longer than the limit, so the trap would never be in a block.
            let limit = if at_mmr0(&b.cpu) { count } else { limit };
            let counts = [self.jit.run(&mut a.cpu, &mut a.bus, limit), count];
            if counts[0] != counts[1] || !same(a, b) {
                let name = format!(
                    "{name}, turn {turn}, limit {limit}, code {}\nbefore {}\n",
                    octal(code),
                    state(&cpu)
                );
                compare(a, b, counts, &self.trace, &name);
            }
            // The memory of the next turn is that of the start again. The translator did not see this.
            if a.bus.0.words[..usize::from(DATA / 2)] != memory[..usize::from(DATA / 2)] {
                self.jit.invalidate_phys(0, u32::from(DATA));
            }
            self.jit
                .invalidate_phys(u32::from(DATA), u32::from(SMALL - DATA));
        }
    }

    /// The translator did most of the work, so that the comparison says something about it.
    fn check_stats(&self, part: f64) {
        let s = self.jit.stats;
        let all = s.jit_instructions + s.soft_instructions;
        println!("{s:?}");
        assert!(s.jit_instructions as f64 > part * all as f64);
    }
}

#[test]
fn each_instruction_word() {
    let mut words = Words::new();
    for seed in seeds(1) {
        for word in 0..=u16::MAX {
            let mut rng = Random::new(seed << 20 | u64::from(word));
            // The NOPs show if a trap comes too late, and they do not change the condition codes.
            let mut code = vec![word];
            code.extend((0..words_after(word)).map(|_| number(&mut rng)));
            code.extend([0o240, 0o240, 0]);
            // The traps of the floating point need the right number and the right bit of the FPS.
            // qemu and the processors of the board are slow, and the translator is the same there up to SLJIT.
            let turns = match word {
                _ if cfg!(target_arch = "arm") => 3,
                0o170000.. => 100,
                _ => 8,
            };
            words.run(
                &mut rng,
                &code,
                turns,
                6,
                &format!("word {word:06o}, seed {seed}"),
            );
        }
    }
    words.check_stats(0.2);
}

#[test]
fn sequences_of_random_words() {
    let mut words = Words::new();
    for seed in seeds(20_000) {
        let mut rng = Random::new(seed);
        let count = 2 + rng.below(20);
        let mut code: Vec<u16> = (0..count)
            .map(|_| match rng.below(9) {
                0 => number(&mut rng),
                1 | 2 => 0o170000 | rng.number() as u16,
                // CFCC.
                8 => 0o170000,
                // Registers, whose condition codes the next ones replace.
                3 | 4 => rng.number() as u16 & 0o170707,
                _ => rng.number() as u16,
            })
            .collect();
        code.push(0);
        words.run(&mut rng, &code, 8, 24, &format!("sequence {seed}"));
    }
    words.check_stats(0.2);
}

// ---- The programs of kb11-cosim -------------------------------------------------------------

fn one_program(seed: u64, steps: u64, sums: &mut [u64; 2]) {
    let mut rng = Random::new(seed);
    let mix = Mix {
        other: rng.one_in(3),
        code: rng.one_in(4),
        modes: rng.one_in(2),
        registers: rng.one_in(3),
        stores: rng.one_in(2),
        floating: rng.one_in(2),
        system: rng.one_in(3),
        late: rng.one_in(3),
        numbers: rng.one_in(4),
    };
    let relocated = !rng.one_in(3);
    let (start, mut memory) = program::memory(&mut rng, mix, MEMORY as usize / 2);
    let mut cpu = Cpu::new(MEMORY);
    if relocated {
        let mut bus = Small::new(memory, seed);
        Machine::new(&mut cpu, &mut bus).relocate(&mut rng);
        memory = bus.words;
    }
    for r in 0..6 {
        cpu.set_register(r, 0o10000 + 2 * rng.below(200) as u16);
    }
    cpu.set_register(6, STACK);
    cpu.start(start, 0);
    let side = || Side {
        cpu: cpu.clone(),
        bus: Memory(Small::new(memory.clone(), seed)),
    };
    let mut sides = [side(), side()];
    // The physical addresses of the copies of the program.
    let mut copies: Vec<u32> = PAGES
        .iter()
        .flat_map(|first| [0, 0o20].map(|n| first + 0o40 + n))
        .map(|at| 64 * u32::from(sides[0].cpu.access(&mut sides[0].bus, at, None).unwrap()))
        .collect();
    copies.sort_unstable();
    copies.dedup();
    // A small one is full after some blocks, and starts again in the middle of a burst.
    let bytes = if rng.one_in(3) { 32 << 10 } else { 1 << 20 };
    let mut jit = Jit::with_capacity(bytes).unwrap();
    let mut trace = Vec::new();
    let mut done = 0;
    while done < steps {
        if sides[1].cpu.state() == State::Wait {
            for side in &mut sides {
                side.bus.0.request = Some((7, 0o100));
                side.cpu.step(&mut side.bus);
            }
            // The pushes of the interrupt can be in the code, and the translator did not see them.
            jit.invalidate_phys(0, MEMORY);
        }
        if sides[1].cpu.state() != State::Run {
            break;
        }
        let mut event = String::new();
        if sides[1].cpu.page_abort().is_some() {
            // The system reads the cause of an abort, and lets MMR0 go on. Until then, all windows are closed.
            for side in &mut sides {
                side.set_register(MMR0, 1);
            }
        }
        if relocated && rng.one_in(3) {
            // As if the system starts another process, or changes the memory of this one.
            for _ in 0..1 + rng.below(4) {
                let page = [0, 1, 8, 9][rng.below(4) as usize];
                let at = PAGES[rng.below(3) as usize] + 2 * page;
                let copy = copies[rng.below(copies.len() as u64) as usize];
                let base = ((copy + 0o20000 * (page % 8)) / 64) as u16;
                let (at, word) = match rng.below(8) {
                    0..=3 => (at + 0o40, base),
                    4 => (
                        at + 0o40,
                        base.wrapping_add(rng.below(9) as u16).wrapping_sub(4),
                    ),
                    5 => (at, rng.below(0o200) as u16 & 0o177 << 8 | 0o6),
                    6 => (at, (rng.below(0o200) as u16) << 8 | 0o6),
                    _ => (at, 0o77406),
                };
                event += &format!(" {at:o}={word:06o}");
                for side in &mut sides {
                    side.set_register(at, word);
                }
            }
        }
        if rng.one_in(6) {
            let request = (4 + rng.below(4) as u8, 4 * rng.below(64) as u16);
            event += &format!(" request {request:?}");
            for side in &mut sides {
                side.bus.0.request = Some(request);
            }
        }
        if rng.one_in(12) {
            // A device moves a part of the program to the same place in another copy.
            let pick = |rng: &mut Random| copies[rng.below(copies.len() as u64) as usize];
            let (from, to) = (pick(&mut rng), pick(&mut rng));
            let first = rng.below(u64::from(PROGRAM) / 2) as u32;
            let count = (1 + rng.below(200) as u32).min(u32::from(PROGRAM) / 2 - first);
            event += &format!(" device {from:o} to {to:o}, {count} words from {first:o}");
            for side in &mut sides {
                let from = (from / 2 + first) as usize;
                let to = (to / 2 + first) as usize;
                side.bus
                    .0
                    .words
                    .copy_within(from..from + count as usize, to);
            }
            jit.invalidate_phys(to + 2 * first, 2 * count);
        }
        let limit = match rng.below(4) {
            0 => 1 + rng.below(4),
            1 => 1 + rng.below(70),
            2 => 1 + rng.below(200),
            _ => 1000,
        };
        let before = state(&sides[1].cpu);
        let [a, b] = &mut sides;
        // The translator has to come to the abort in a block, and not with a limit in this block.
        let count = soft(b, limit, MOST_IN_A_BLOCK, &mut trace);
        let counts = [jit.run(&mut a.cpu, &mut a.bus, count), count];
        if counts[0] != counts[1] || !same(a, b) {
            let name = format!(
                "program {seed}, after {done} instructions, limit {limit}, {event}\nbefore {before}\n"
            );
            compare(a, b, counts, &trace, &name);
        }
        done += counts[1];
        if counts[1] == 0 {
            // At MMR0.
            break;
        }
    }
    sums[0] += jit.stats.jit_instructions;
    sums[1] += jit.stats.soft_instructions;
}

#[test]
fn programs_of_the_cosimulation() {
    let mut sums = [0; 2];
    for seed in seeds(300) {
        one_program(seed, 30_000, &mut sums);
    }
    println!("{sums:?}");
    // The translator did most of the work, so that the comparison says something about it.
    assert!(sums[0] > 2 * sums[1]);
}
