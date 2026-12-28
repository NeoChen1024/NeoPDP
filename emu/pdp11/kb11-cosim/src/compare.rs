//! One run of the core, and the same instructions on `kb11-core-soft`.

use kb11_core_soft::State;

use crate::bench::{self, Bench, Cause, R, Record};
use crate::machine::{Machine, Words};

#[derive(Default)]
pub struct Counts {
    pub instructions: u64,
    pub clocks: u64,
    pub stops: u64,
}

fn state<B: Words>(m: &Machine<B>) -> Record {
    Record {
        pc: m.cpu.registers()[7],
        ps: m.cpu.ps(),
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
    if old.ps != new.ps {
        text += &format!(" PS {:06o}", new.ps);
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
fn words<B: Words>(m: &mut Machine<B>, pc: u16) -> String {
    let base = m.code_page(pc);
    let word = |k: u32| {
        let at = (base + u32::from(pc & 0o17776)) / 2 + k;
        m.memory.bus.words().get(at as usize).copied().unwrap_or(0)
    };
    format!("{:06o} {:06o} {:06o}", word(0), word(1), word(2))
}

/// Runs the core for `limit` instructions, or to a stop, and compares. `last` has the last
/// instructions, for a message. At a stop, only `kb11-core-soft` does the instruction; the
/// result is then its word.
pub fn compare<B: Words>(
    bench: &mut Bench,
    m: &mut Machine<B>,
    limit: u32,
    slow: bool,
    counts: &mut Counts,
    last: &mut Vec<String>,
) -> R<Option<u16>> {
    m.give(bench)?;
    let run = bench.run(limit, 2000 + 600 * u64::from(limit), slow)?;
    counts.clocks += run.clocks;
    counts.instructions += run.records.len() as u64;
    m.memory.stores.clear();
    let from = run.records.len().saturating_sub(12);
    for (n, record) in run.records.iter().enumerate() {
        let pc = m.cpu.registers()[7];
        let before = state(m);
        let line = (n >= from).then(|| format!("{pc:06o}: {}", words(m, pc)));
        m.cpu.step(&mut m.memory);
        let expected = state(m);
        if let Some(line) = line {
            last.push(format!("{line}  -> {}", changes(&before, &expected)));
        }
        if *record != expected {
            let from = last.len().saturating_sub(12);
            return Err(format!(
                "instruction {n} of the run, at {pc:06o}: {}\n{}\nthe core has here: {}\nand must have: {}",
                words(m, pc),
                last[from..].join("\n"),
                changes(&before, record),
                changes(&before, &expected)
            ));
        }
    }
    let from = last.len().saturating_sub(12);
    last.drain(..from);
    let pc = m.cpu.registers()[7];
    let context = format!("at {pc:06o}: {}, after\n{}", words(m, pc), last.join("\n"));
    if run.stores != m.memory.stores {
        let (stores, expected) = (&run.stores, &m.memory.stores);
        let at = stores
            .iter()
            .zip(expected)
            .position(|(a, b)| a != b)
            .unwrap_or(stores.len().min(expected.len()));
        return Err(format!(
            "store {at} is {}, and must be {}; {}",
            store(stores.get(at)),
            store(expected.get(at)),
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
        Cause::Time => Err(format!(
            "no stop after {} of {limit} instructions in {} clocks; {}",
            run.records.len(),
            run.clocks,
            context
        )),
        Cause::Limit if run.records.len() != limit as usize => Err(format!(
            "a stop at the limit after {} of {limit} instructions; {context}",
            run.records.len()
        )),
        Cause::Limit => Ok(None),
        Cause::Instruction => {
            counts.stops += 1;
            let word = m
                .step_for_core()
                .ok_or_else(|| format!("the core left an instruction that it has; {context}"))?;
            Ok(Some(word))
        }
    }
}

/// If the processor goes on.
pub fn runs<B: Words>(m: &Machine<B>) -> bool {
    m.cpu.state() == State::Run
}
