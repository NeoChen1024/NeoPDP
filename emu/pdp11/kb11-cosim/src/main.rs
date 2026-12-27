//! `kb11-cosim`: the core of rtl/pdp11/core on random programs, against `kb11-core-soft`
//! (docs/pdp11/core.md). `kb11-core-soft` does each instruction that the core ended, and the
//! state after it must be the same. If the core stops before an instruction, only
//! `kb11-core-soft` does it, and the core gets the new state.
//!
//! Usage: `kb11-cosim TESTBENCH [SEED [PROGRAMS [INSTRUCTIONS]]]`

mod bench;
mod machine;
mod program;
mod stops;

use bench::{Bench, Cause, R, Record};
use machine::{MEMORY, Machine};
use program::{Mix, Random, STACK};

#[derive(Default)]
struct Counts {
    instructions: u64,
    clocks: u64,
    stops: u64,
}

fn state(m: &Machine) -> Record {
    Record {
        pc: m.cpu.registers()[7],
        flags: m.cpu.ps() & 0o17,
        registers: m.cpu.all_registers(),
    }
}

const NAMES: [&str; 16] = [
    "R0", "R1", "R2", "R3", "R4", "R5", "R0'", "R1'", "R2'", "R3'", "R4'", "R5'", "KSP", "SSP",
    "SP2", "USP",
];

/// What is different in `new`.
fn changes(old: &Record, new: &Record) -> String {
    let mut text = format!("PC {:06o}", new.pc);
    if old.flags != new.flags {
        text += &format!(" flags {:04b}", new.flags);
    }
    for (name, (a, b)) in NAMES.iter().zip(old.registers.iter().zip(&new.registers)) {
        if a != b {
            text += &format!(" {name} {b:06o}");
        }
    }
    text
}

fn store(s: Option<&bench::Store>) -> String {
    s.map_or("missing".into(), |(address, word, bytes)| {
        format!("{address:o}: {word:06o} (bytes {bytes})")
    })
}

/// The words at an address, for a message.
fn words(m: &mut Machine, pc: u16) -> String {
    let base = m.code_page(pc);
    let word = |k: u32| {
        let at = (base + u32::from(pc & 0o17776)) / 2 + k;
        m.memory.words.get(at as usize).copied().unwrap_or(0)
    };
    format!("{:06o} {:06o} {:06o}", word(0), word(1), word(2))
}

fn one_program(bench: &mut Bench, seed: u64, steps: u64, counts: &mut Counts) -> R<()> {
    let mut rng = Random::new(seed);
    let mix = Mix {
        other: rng.one_in(2),
        code: rng.one_in(4),
        modes: rng.one_in(2),
    };
    let relocated = rng.one_in(2);
    let slow = rng.one_in(3);
    let (start, memory) = program::memory(&mut rng, mix, MEMORY as usize / 2);
    let mut m = Machine::new(memory);
    if relocated {
        m.relocate(&mut rng);
        m.memory.stores.clear();
    }
    for (k, &word) in m.memory.words.iter().enumerate() {
        bench.write(2 * k as u32, word)?;
    }
    for r in 0..6 {
        m.cpu.set_register(r, 0o10000 + 2 * rng.below(200) as u16);
    }
    m.cpu.set_register(6, STACK);
    m.cpu.start(start, 0);
    let mut done = 0;
    let mut last = Vec::new();
    while done < steps {
        if !m.core_can() {
            done += 1;
            m.memory.stores.clear();
            m.cpu.step(&mut m.memory);
            if m.cpu.state() != kb11_core_soft::State::Run {
                break;
            }
            for (address, _, _) in std::mem::take(&mut m.memory.stores) {
                bench.write(address, m.memory.words[address as usize / 2])?;
            }
            continue;
        }
        if rng.one_in(8) {
            m.remap(&mut rng);
        }
        m.give(bench)?;
        let limit = if rng.one_in(2) {
            5000
        } else {
            1 + rng.below(60) as u32
        };
        let run = bench.run(limit, 2000 + 600 * u64::from(limit), slow)?;
        counts.clocks += run.clocks;
        counts.instructions += run.records.len() as u64;
        done += run.records.len() as u64 + 1;
        m.memory.stores.clear();
        for (n, record) in run.records.iter().enumerate() {
            let pc = m.cpu.registers()[7];
            let line = format!("{pc:06o}: {}", words(&mut m, pc));
            let before = state(&m);
            m.cpu.step(&mut m.memory);
            let expected = state(&m);
            last.push(format!("{line}  -> {}", changes(&before, &expected)));
            if *record != expected {
                let from = last.len().saturating_sub(12);
                return Err(format!(
                    "instruction {n} of the run\n{}\nthe core has here: {}",
                    last[from..].join("\n"),
                    changes(&expected, record)
                ));
            }
        }
        let from = last.len().saturating_sub(12);
        last.drain(..from);
        let pc = m.cpu.registers()[7];
        let context = format!(
            "at {pc:06o}: {}, after\n{}",
            words(&mut m, pc),
            last.join("\n")
        );
        let stores: Vec<_> = run
            .stores
            .iter()
            .map(|&(a, w, b)| {
                let mask = [0, 0o377, 0o177400, 0o177777][usize::from(b)];
                (a, w & mask, b)
            })
            .collect();
        if stores != m.memory.stores {
            let at = stores
                .iter()
                .zip(&m.memory.stores)
                .position(|(a, b)| a != b)
                .unwrap_or(stores.len().min(m.memory.stores.len()));
            return Err(format!(
                "store {at} is {}, and must be {}; {}",
                store(stores.get(at)),
                store(m.memory.stores.get(at)),
                context
            ));
        }
        if run.cause != Cause::Time {
            // The pages 32 to 47 are not those of a mode.
            let written = u64::from(bench.get(bench::WRITTEN + 1)? >> 16) << 48
                | u64::from(bench.get(bench::WRITTEN)?);
            if written != m.written() {
                return Err(format!(
                    "the pages with a write are {written:016x}, and must be {:016x}; {}",
                    m.written(),
                    context
                ));
            }
        }
        match run.cause {
            Cause::Time => {
                return Err(format!(
                    "no stop after {} of {limit} instructions in {} clocks; {}",
                    run.records.len(),
                    run.clocks,
                    context
                ));
            }
            Cause::Limit if run.records.len() != limit as usize => {
                return Err(format!(
                    "a stop at the limit after {} of {limit} instructions; {context}",
                    run.records.len()
                ));
            }
            Cause::Limit => {}
            Cause::Instruction => {
                counts.stops += 1;
                m.memory.stores.clear();
                if !m.step_for_core() {
                    return Err(format!(
                        "the core left an instruction that it has; {context}"
                    ));
                }
                if m.cpu.state() != kb11_core_soft::State::Run {
                    break;
                }
                for (address, _, _) in std::mem::take(&mut m.memory.stores) {
                    bench.write(address, m.memory.words[address as usize / 2])?;
                }
            }
        }
    }
    Ok(())
}

fn run(args: &[String]) -> R<()> {
    let [testbench, numbers @ ..] = args else {
        return Err("usage: kb11-cosim TESTBENCH [SEED [PROGRAMS [INSTRUCTIONS]]]".into());
    };
    let number = |n: usize, default: u64| {
        numbers.get(n).map_or(Ok(default), |s| {
            s.parse().map_err(|e| format!("{s:?}: {e}"))
        })
    };
    let (seed, programs, steps) = (number(0, 1)?, number(1, 200)?, number(2, 3000)?);
    let mut bench = Bench::new(testbench, seed)?;
    let mut counts = Counts::default();
    for n in 0..programs {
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
