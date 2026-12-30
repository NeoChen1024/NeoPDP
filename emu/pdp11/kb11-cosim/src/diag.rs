//! The core on a DEC diagnostic of an XXDP+ disk: all instructions of the program, each one
//! against `kb11-core-soft`. `make diag-pdp11` tests that one with the same programs.

use std::collections::VecDeque;

use kb11_core_soft::State;
use kb11_machine::xxdp::{MicroBreak, Operator, START, file, load, text_of};
use kb11_machine::{MEMORY, Machine as Whole};

use kb11_cosim::bench::{Bench, R, Times};
use kb11_cosim::compare::{Counts, Stop, compare, context};
use kb11_cosim::machine::{Machine, Words};

/// The instructions between two looks at the devices.
const RUN: u32 = 200;
/// The instructions after which a program must be at its end.
const LONGEST: u64 = 20_000_000;

/// Runs the program `name` until it printed `end`, or for `limit` instructions: many programs do
/// each test a large number of times. Without a limit, the program must come to its end.
pub fn run(testbench: &str, image: &str, name: &str, end: &str, limit: Option<u64>) -> R<()> {
    let disk = std::fs::read(image).map_err(|e| format!("{image}: {e}"))?;
    let mut bench = Bench::new(testbench, 1)?;
    let mut whole = Whole::new(MEMORY);
    load(whole.bus.memory.words_mut(), &file(&disk, name));
    whole.cpu.start(START, 0o340);
    let (mut counts, mut last) = (Counts::default(), VecDeque::new());
    let mut operator = Operator::new(end, 1, &[]);
    let mut alone = 0;
    let mut micro_break = MicroBreak::default();
    let mut ended = false;
    while !ended && counts.instructions + alone < limit.unwrap_or(LONGEST) {
        match whole.cpu.state() {
            State::Halt => {
                let m = &mut Machine::new(&mut whole.cpu, &mut whole.bus);
                let context = context(m, &last);
                let text = text_of(&whole.bus.console.output);
                return Err(format!("{name}: HALT after\n{text}\n{context}"));
            }
            State::Wait => {
                whole.step(u64::MAX);
                continue;
            }
            State::Run => {}
        }
        // The PS does LDFPS that turns the maintenance mode on. The core does not have the trap that
        // can come after it.
        if micro_break.is_armed() {
            micro_break.step(&mut whole, |m| m.step(u64::MAX));
            alone += 1;
            ended = operator.look(&mut whole)?;
            continue;
        }
        let before = counts.instructions;
        let mut m = Machine::new(&mut whole.cpu, &mut whole.bus);
        if m.core_can() {
            bench.sync(m.memory.bus.words(), &[])?;
            let stop = compare(
                &mut bench,
                &mut m,
                RUN,
                Times::Board,
                &mut counts,
                &mut last,
            )
            .map_err(|e| format!("{name}: {e}"))?;
            alone += u64::from(matches!(stop, Stop::Alone(_)));
            if let Stop::Alone(Some(word)) = stop {
                micro_break.done(word, whole.cpu.fpp.status);
            }
        } else {
            m.step_alone();
            alone += 1;
        }
        whole.bus.advance(counts.instructions - before + 1);
        ended = operator.look(&mut whole)?;
    }
    if !ended && limit.is_none() {
        let text = text_of(&whole.bus.console.output);
        return Err(format!(
            "{name}: no end after {LONGEST} instructions:\n{text}"
        ));
    }
    println!(
        "{name}, {}: {} instructions of the core in {} clocks, {alone} by kb11-core-soft",
        if ended {
            format!("up to {end:?}")
        } else {
            "the first part".into()
        },
        counts.instructions,
        counts.clocks
    );
    Ok(())
}
