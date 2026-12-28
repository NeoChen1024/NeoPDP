//! `kb11-cosim`: the core of rtl/pdp11/core on random programs, against `kb11-core-soft`
//! (docs/pdp11/core.md). `kb11-core-soft` does each instruction that the core ended, and the
//! state after it must be the same. If the core stops before an instruction, only
//! `kb11-core-soft` does it, and the core gets the new state.
//!
//! Usage: `kb11-cosim TESTBENCH [SEED [PROGRAMS [INSTRUCTIONS [FIRST]]]]`, with the programs
//! FIRST to PROGRAMS - 1, which have floating point if SEED is 100 or more, or
//! `kb11-cosim TESTBENCH real SCRIPT DIRECTORY [PART PARTS]` for the instructions of a
//! workload (`real.rs`), or `kb11-cosim TESTBENCH diag IMAGE NAME END [LIMIT]` for a DEC
//! diagnostic, up to the message END or for LIMIT instructions (`diag.rs`).

mod bench;
mod compare;
mod diag;
mod machine;
mod program;
mod real;
mod stops;

use std::collections::VecDeque;

use kb11_core_soft::Cpu;

use bench::{Bench, R, Times};
use compare::{Counts, compare, runs};
use machine::{MEMORY, Machine, Small, Words};
use program::{Mix, Random, STACK};

/// The programs of these seeds have floating point.
const FLOATING: u64 = 100;

fn one_program(bench: &mut Bench, seed: u64, steps: u64, counts: &mut Counts) -> R<()> {
    let mut rng = Random::new(seed);
    let mix = Mix {
        other: rng.one_in(2),
        code: rng.one_in(4),
        modes: rng.one_in(2),
        registers: rng.one_in(2),
        stores: seed.is_multiple_of(2),
        // Without a number of `rng`, so that the programs of the other seeds stay the same.
        floating: seed >= FLOATING * 1_000_000,
    };
    let relocated = rng.one_in(2);
    let times = match rng.one_in(3) {
        true if mix.stores => Times::SlowWrites,
        true => Times::Random,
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
    let end = counts.instructions + steps;
    let mut last = VecDeque::new();
    let mut soft = 0;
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
        bench.sync(m.memory.bus.words(), &[])?;
        compare(bench, &mut m, limit, times, counts, &mut last)?;
    }
    Ok(())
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
            s.parse().map_err(|e| format!("{s:?}: {e}"))
        })
    };
    let (seed, programs, steps) = (number(0, 1)?, number(1, 200)?, number(2, 3000)?);
    let first = number(3, 0)?;
    let mut bench = Bench::new(testbench, seed)?;
    let mut counts = Counts::default();
    for n in first..programs {
        let seed = seed * 1_000_000 + n;
        one_program(&mut bench, seed, steps, &mut counts)
            .map_err(|e| format!("program {seed}: {e}"))?;
    }
    println!(
        "seed {seed}: {programs} programs, {} instructions of the core in {} clocks, {} by kb11-core-soft",
        counts.instructions, counts.clocks, counts.stops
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
