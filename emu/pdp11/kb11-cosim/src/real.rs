//! The core on the instructions of a workload: samples of a script of `tests/pdp11/`, as in
//! `kb11-perf`. The devices and the interrupts work only between two runs of the core. The
//! report has the instructions for each clock, and what the core left to the PS.

use std::cmp::Reverse;
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use kb11_core_soft::State;
use kb11_core_soft::instructions::decode;
use kb11_machine::Machine as Whole;
use kb11_perf::workload::Workload;

use kb11_cosim::bench::{Bench, R, Times};
use kb11_cosim::compare::{Counts, Stop, compare};
use kb11_cosim::machine::{Machine, Words};
use kb11_cosim::stops::is_for_the_ps;

/// A sample has SAMPLE of each PERIOD instructions, after the first START. The first WARM of
/// them fill the caches, and are not in the result.
const START: u64 = 20_000_000;
const PERIOD: u64 = 12_000_000;
const SAMPLE: u64 = 300_000;
const WARM: u64 = 150_000;
/// The instructions between two looks at the devices.
const RUN: u32 = 2000;
const MEMORY: usize = 1 << 20;

/// The reasons of the stops.
type Reasons = BTreeMap<String, u64>;

fn reason(word: u16, m: &Machine<impl Words>) -> String {
    let name = format!("{:?}", decode(word));
    if is_for_the_ps(word) {
        return format!("{name} {word:06o}");
    }
    match m.memory.device {
        Some(address) => format!("{name} at {address:o}"),
        None => format!("{name} at {:06o}", m.cpu.last_reference().0),
    }
}

fn sample(
    bench: &mut Bench,
    whole: &mut Whole,
    counts: &mut Counts,
    reasons: &mut Reasons,
) -> R<()> {
    let mut last = VecDeque::new();
    let mut done = 0;
    let mut warm = true;
    let mut new = Counts::default();
    while done < SAMPLE && whole.cpu.state() != State::Halt {
        if whole.cpu.state() == State::Wait {
            whole.step(u64::MAX);
            continue;
        }
        if warm && done >= WARM {
            warm = false;
            new = Counts::default();
        }
        let before = new.instructions;
        let mut m = Machine::new(&mut whole.cpu, &mut whole.bus);
        let why = if m.core_can() {
            bench.sync(m.memory.bus.words(), &[])?;
            match compare(bench, &mut m, RUN, Times::Board, &mut new, &mut last)? {
                Stop::Limit => None,
                Stop::Alone(Some(word)) => Some(reason(word, &m)),
                Stop::Alone(None) => Some("an interrupt".into()),
            }
        } else {
            m.step_alone();
            Some("not for the core".into())
        };
        if let Some(why) = why {
            if !warm {
                *reasons.entry(why).or_default() += 1;
            }
            done += 1;
        }
        let time = new.instructions - before + 1;
        done += time;
        whole.bus.advance(time);
    }
    if !warm {
        counts.instructions += new.instructions;
        counts.clocks += new.clocks;
        counts.stops += new.stops;
    }
    Ok(())
}

pub fn run(testbench: &str, script: &str, directory: &str, part: &[String]) -> R<()> {
    let number = |s: &String| s.parse::<u64>().map_err(|e| format!("{s:?}: {e}"));
    let (part, parts) = match part {
        [] => (0, 1),
        [part, parts] => (number(part)?, number(parts)?.max(1)),
        _ => return Err(crate::USAGE.into()),
    };
    let directory = Path::new(directory);
    let mut bench = Bench::new(testbench, 1)?;
    let mut work = Workload::read(script)?;
    let mut m = Whole::new(MEMORY);
    let (mut counts, mut reasons) = (Counts::default(), Reasons::new());
    let mut output = usize::MAX;
    let mut look = 0;
    let mut next = START;
    let mut n = 0;
    let mut instructions = 0;
    loop {
        // The script looks at the output if it is new, and again after some time.
        if m.bus.console.output.len() != output || m.time() >= look {
            output = m.bus.console.output.len();
            look = m.time() + 10_000;
            if !work.work(&mut m, directory)? {
                break;
            }
        }
        if instructions >= next && m.cpu.state() == State::Run {
            next += PERIOD;
            n += 1;
            if n % parts == part {
                sample(&mut bench, &mut m, &mut counts, &mut reasons)
                    .map_err(|e| format!("sample {n}: {e}"))?;
            }
            instructions += SAMPLE;
        }
        match m.step(u64::MAX) {
            State::Run => instructions += 1,
            State::Wait => {}
            State::Halt => return Err("the processor stopped".into()),
        }
    }
    println!("instructions {}", counts.instructions);
    println!("clocks {}", counts.clocks);
    println!("stops {}", counts.stops);
    let mut reasons: Vec<_> = reasons.into_iter().collect();
    reasons.sort_by_key(|r| Reverse(r.1));
    for (why, n) in reasons {
        println!("why {n} {why}");
    }
    Ok(())
}
