//! `kb11-cosim`: the core of rtl/pdp11/core on random programs, against `kb11-core-soft`
//! (docs/pdp11/core.md). `kb11-core-soft` does each instruction that the core ended, and the
//! state after it must be the same. If the core stops before an instruction, only
//! `kb11-core-soft` does it, and the core gets the new state.
//!
//! Usage: `kb11-cosim TESTBENCH [SEED [PROGRAMS [INSTRUCTIONS [FIRST]]]]`, with the programs
//! FIRST to PROGRAMS - 1, which have floating point if SEED is 100 to 199 or has an `f` at its end,
//! and the work of a system if it is 200 to 299. Those of 300 to 399 also write into their own
//! instructions (`Mix::numbers`), those of 400 to 499 have stops for a debugger, and those of 500 to 599
//! have stops from outside at any clock, or
//! `kb11-cosim TESTBENCH real SCRIPT DIRECTORY [PART PARTS]` for the instructions of a
//! workload (`real.rs`), or `kb11-cosim TESTBENCH diag IMAGE NAME END [LIMIT]` for a DEC
//! diagnostic, up to the message END or for LIMIT instructions (`diag.rs`).

mod diag;
mod real;

use std::collections::VecDeque;

use kb11_core_soft::Cpu;

use kb11_cosim::bench::{Bench, Marks, R, Times};
use kb11_cosim::compare::{Counts, Step, compare, runs};
use kb11_cosim::machine::{MEMORY, Machine, Small, Words};
use kb11_cosim::program::{self, Mix, Random, STACK};

/// The programs of these seeds have floating point, or the work of a system. All others must stay as
/// they are: `tests/pdp11/core-seeds.txt` has some of them.
const FLOATING: std::ops::Range<u64> = 100..200;
const SYSTEM: [std::ops::Range<u64>; 2] = [200..300, 350..400];
const LATE: std::ops::Range<u64> = 250..300;
const NUMBERS: std::ops::Range<u64> = 300..400;
/// Programs with floating point or with the work of a system, and the marks of a debugger.
const MARKS: std::ops::Range<u64> = 400..500;
/// The same programs, with a stop from outside in the middle of a run.
const STOPS: std::ops::Range<u64> = 500..600;

fn one_program(
    bench: &mut Bench,
    seed: u64,
    floating: bool,
    steps: u64,
    counts: &mut Counts,
) -> R<()> {
    let mut rng = Random::new(seed);
    let marks = MARKS.contains(&(seed / 1_000_000));
    let stops = STOPS.contains(&(seed / 1_000_000));
    let both = marks || stops;
    let mix = Mix {
        other: rng.one_in(2),
        code: rng.one_in(4),
        modes: rng.one_in(2),
        registers: rng.one_in(2),
        stores: seed.is_multiple_of(2),
        // Without a number of `rng`, so that the programs of the other seeds stay the same.
        floating: floating || FLOATING.contains(&(seed / 1_000_000)) || both && seed & 2 == 0,
        system: both && seed & 2 != 0 || SYSTEM.iter().any(|s| s.contains(&(seed / 1_000_000))),
        late: LATE.contains(&(seed / 1_000_000)),
        numbers: NUMBERS.contains(&(seed / 1_000_000)),
    };
    let relocated = rng.one_in(2);
    let times = match rng.one_in(3) {
        true if mix.stores => Times::SlowWrites,
        true => Times::Random,
        false if mix.system => Times::SlowAnswers,
        false => Times::Board,
    };
    let (start, memory) = program::memory(&mut rng, mix, MEMORY as usize / 2);
    let mut bus = Small::new(memory);
    let mut cpu = Cpu::new(MEMORY);
    let mut m = Machine::new(&mut cpu, &mut bus);
    if relocated {
        m.relocate(&mut rng);
    }
    for r in 0..6 {
        m.cpu.set_register(r, 0o10000 + 2 * rng.below(200) as u16);
    }
    m.cpu.set_register(6, STACK);
    m.cpu.start(start, 0);
    if marks {
        bench.set_marks(&Marks::default())?;
    }
    let end = counts.instructions + steps;
    let mut last = VecDeque::new();
    let mut soft = 0;
    // The words that the program used.
    let mut used = vec![0; 16];
    while counts.instructions + soft < end && runs(&m) {
        soft += 1;
        if !m.core_can() {
            m.step_alone();
            continue;
        }
        if rng.one_in(8) {
            m.remap(&mut rng);
        }
        let limit = if rng.one_in(2) {
            5000
        } else {
            1 + rng.below(60) as u32
        };
        if rng.one_in(6) {
            let vector = 4 * rng.below(64) as u16;
            m.memory.bus.request = Some((4 + rng.below(4) as u8, vector));
        }
        if marks {
            if rng.one_in(3) {
                m.marks = random_marks(&mut rng, &last, &used);
                bench.set_marks(&m.marks)?;
            }
            let references = m.memory.references.iter().map(|r| r.0);
            let place = rng.below(used.len() as u64) as usize;
            used.splice(place..place + 1, references.take(1));
            used.resize(16, 0);
        }
        bench.sync(m.memory.bus.words(), &[])?;
        if stops && rng.one_in(2) {
            bench.stop_at(1 + rng.below(400))?;
        }
        compare(bench, &mut m, limit, times, counts, &mut last)?;
    }
    Ok(())
}

/// Marks at the last instructions and at words that the program used. Some are only for a read or a write.
fn random_marks(rng: &mut Random, last: &VecDeque<Step>, used: &[u32]) -> Marks {
    let mut marks = Marks::default();
    for pc in &mut marks.breaks {
        if !last.is_empty() && rng.one_in(3) {
            *pc = Some(last[rng.below(last.len() as u64) as usize].0.pc & !1);
        }
    }
    for watch in &mut marks.watches {
        if rng.one_in(2) {
            let kind = rng.below(3);
            *watch = Some((
                used[rng.below(used.len() as u64) as usize],
                kind != 1,
                kind != 2,
            ));
        }
    }
    marks
}

const USAGE: &str = "usage: kb11-cosim TESTBENCH [SEED [PROGRAMS [INSTRUCTIONS [FIRST]]]]
       kb11-cosim TESTBENCH real SCRIPT DIRECTORY [PART PARTS]
       kb11-cosim TESTBENCH diag IMAGE NAME END [LIMIT]";

fn run(args: &[String]) -> R<()> {
    let [testbench, numbers @ ..] = args else {
        return Err(USAGE.into());
    };
    if let [kind, script, directory, part @ ..] = numbers
        && kind == "real"
    {
        return real::run(testbench, script, directory, part);
    }
    if let [kind, image, name, end, limit @ ..] = numbers
        && kind == "diag"
    {
        let limit = limit
            .first()
            .map(|n| n.parse().map_err(|e| format!("{n:?}: {e}")));
        return diag::run(testbench, image, name, end, limit.transpose()?);
    }
    let number = |n: usize, default: u64| {
        numbers.get(n).map_or(Ok(default), |s| {
            let digits = if n == 0 { s.trim_end_matches('f') } else { s };
            digits.parse().map_err(|e| format!("{s:?}: {e}"))
        })
    };
    let (seed, programs, steps) = (number(0, 1)?, number(1, 200)?, number(2, 3000)?);
    let first = number(3, 0)?;
    let floating = numbers.first().is_some_and(|s| s.ends_with('f'));
    let mut bench = Bench::new(testbench, seed)?;
    let mut counts = Counts::default();
    for n in first..programs {
        let seed = seed * 1_000_000 + n;
        one_program(&mut bench, seed, floating, steps, &mut counts)
            .map_err(|e| format!("program {seed}: {e}"))?;
    }
    println!(
        "seed {seed}: {programs} programs, {} instructions of the core in {} clocks, {} by kb11-core-soft, {} of these for a debugger, {} stops from outside",
        counts.instructions, counts.clocks, counts.stops, counts.marks, counts.early
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("kb11-cosim: {e}");
        std::process::exit(1);
    }
}
