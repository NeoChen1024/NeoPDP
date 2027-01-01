//! One run of the core, and the same instructions on `kb11-core-soft`.

use std::collections::VecDeque;

use kb11_core_soft::State;
use kb11_core_soft::disasm::disassemble;

use crate::bench::{self, Bench, Cause, Event, Kind, R, Record, Request, Times};
use crate::machine::{Machine, Words};
use crate::stops::only_writes;

/// An instruction or an interrupt: the state before and after it, and its words.
pub type Step = (Record, Record, String, bool);

#[derive(Default)]
pub struct Counts {
    pub instructions: u64,
    pub clocks: u64,
    pub stops: u64,
    /// Those of them for a debugger.
    pub marks: u64,
    /// The runs that the input `stop` ended before the limit.
    pub early: u64,
    /// If it is there, it gets the place of each instruction: the PS, the PC, and the physical address of the page. `None`
    /// is an interrupt.
    pub places: Option<Vec<Option<(u16, u16, u32)>>>,
}

impl Counts {
    fn place<B: Words>(&mut self, m: &mut Machine<B>) {
        if let Some(places) = &mut self.places {
            let pc = m.cpu.registers()[7];
            places.push(Some((m.cpu.ps(), pc, m.code_page(pc))));
        }
    }
}

fn state<B: Words>(m: &Machine<B>) -> Record {
    Record {
        pc: m.cpu.registers()[7],
        ps: m.cpu.ps(),
        registers: m.cpu.all_registers(),
        fps: m.cpu.fpp.status,
        ac: m.cpu.fpp.ac,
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
    if old.fps != new.fps {
        text += &format!(" FPS {:06o}", new.fps);
    }
    for (n, (a, b)) in old.ac.iter().zip(&new.ac).enumerate() {
        if a != b {
            text += &format!(" AC{n} {b:016x}");
        }
    }
    text
}

fn store(s: Option<&bench::Store>) -> String {
    s.map_or("missing".into(), |(address, word, bytes)| {
        format!("{address:o}: {word:06o} (bytes {bytes})")
    })
}

/// The instruction at an address, for a message.
fn words<B: Words>(m: &mut Machine<B>, pc: u16) -> String {
    let base = m.code_page(pc);
    let word = |k: u32| {
        let at = (base + u32::from(pc & 0o17776)) / 2 + k;
        m.memory.bus.words().get(at as usize).copied().unwrap_or(0)
    };
    let words = [word(0), word(1), word(2)];
    let (text, length) = disassemble(words, pc, &|a| format!("{a:o}"));
    let words = words[..usize::from(length / 2)]
        .iter()
        .map(|w| format!("{w:06o}"));
    format!("{} {text}", words.collect::<Vec<_>>().join(" "))
}

/// How a run ended.
pub enum Stop {
    Limit,
    /// The PS did this instruction, or an interrupt.
    Alone(Option<u16>),
}

/// The instructions that can end after the input `stop`: the 32 places of the window, two places and a record behind it,
/// and the next instruction.
const AFTER_STOP: u64 = 36;

/// Runs the core for `limit` instructions, or to a stop, and compares. `last` has the last
/// instructions, for a message.
pub fn compare<B: Words>(
    bench: &mut Bench,
    m: &mut Machine<B>,
    limit: u32,
    times: Times,
    counts: &mut Counts,
    last: &mut VecDeque<Step>,
) -> R<Stop> {
    m.give(bench)?;
    m.memory.stores.clear();
    m.memory.pages = 0;
    let level = m.memory.bus.request();
    bench.run(limit, 2000 + 600 * u64::from(limit), times, level)?;
    let mut stores = Vec::new();
    let mut n = 0;
    // An access to a register: `kb11-core-soft` did the instruction already. This is its word,
    // and the number of the stores before it.
    let mut ahead: Option<(Option<u16>, usize)> = None;
    let mut before = state(m);
    let mut stop_at = None;
    let (cause, clocks, spl) = loop {
        match bench.event()? {
            Event::Stop => stop_at = Some(n),
            Event::Store(store) => stores.push(store),
            Event::Request(request) => {
                if ahead.is_none() {
                    before = state(m);
                    let stores = m.memory.stores.len();
                    if m.interrupt_is_due() != (request.kind == Kind::Vector) {
                        return Err(format!(
                            "the core asks for {request}, and an interrupt is due: {}; {}",
                            m.interrupt_is_due(),
                            context(m, last)
                        ));
                    }
                    if request.kind == Kind::Vector {
                        if let Some(places) = &mut counts.places {
                            places.push(None);
                        }
                        let vector = m.interrupt();
                        m.memory.accesses.push_front((request, vector));
                        ahead = Some((None, stores));
                    } else {
                        counts.place(m);
                        ahead = Some((m.word(), stores));
                        m.step();
                    }
                }
                let clears = request.kind == Kind::Write
                    && ahead.is_some_and(|a| a.0.is_some_and(only_writes));
                m.memory.skip_own(Some(&request));
                let accesses = &mut m.memory.accesses;
                if clears {
                    accesses.pop_front_if(|a| a.0.kind == Kind::Read && a.1.is_some());
                }
                let answer = match m.memory.accesses.pop_front() {
                    Some((expected, answer)) if same(&expected, &request) => answer,
                    // The read before it had no answer.
                    Some((_, None)) if clears => None,
                    other => {
                        return Err(format!(
                            "the core asks for {request}, and must ask for {}; {}",
                            other.map_or("nothing".into(), |a| a.0.to_string()),
                            context(m, last)
                        ));
                    }
                };
                // A device can change the memory, and a register the relocation.
                let own = ahead.map_or(0, |a| a.1);
                bench.sync(m.memory.bus.words(), &m.memory.stores[own..])?;
                // `kb11-core-soft` did all accesses of the instruction. The core gets the
                // relocation after the last one, because it can come from that one.
                if m.memory.accesses.is_empty() {
                    m.give_relocation(bench)?;
                }
                // An interrupt with a push to a register is for the PS.
                let push = request.kind == Kind::Vector && m.memory.device.is_some();
                let refused = answer.is_none() || push || !m.core_can();
                let level = m.memory.bus.request();
                bench.answer(answer.unwrap_or(0), refused, level)?;
            }
            Event::Record(count, interrupt, record) => {
                for _ in 0..count {
                    let pc;
                    if let Some((word, _)) = ahead.take() {
                        pc = before.pc;
                        m.memory.skip_own(None);
                        if interrupt != word.is_none() || !m.memory.accesses.is_empty() {
                            return Err(format!(
                                "the core did not ask for {}; {}",
                                rest(m),
                                context(m, last)
                            ));
                        }
                    } else {
                        before = state(m);
                        pc = before.pc;
                        if m.interrupt_is_due() {
                            return Err(format!(
                                "the core did not take an interrupt; {}",
                                context(m, last)
                            ));
                        }
                        counts.place(m);
                        m.step();
                        m.memory.skip_own(None);
                        if interrupt || !m.memory.accesses.is_empty() {
                            return Err(format!(
                                "the core did an interrupt, or it did not ask for {}; {}",
                                rest(m),
                                context(m, last)
                            ));
                        }
                    }
                    if m.due {
                        let marks = m.marks;
                        return Err(format!(
                            "the core did not stop before the last one for {marks:?}; {}",
                            context(m, last)
                        ));
                    }
                    let expected = state(m);
                    if last.len() == 12 {
                        last.pop_front();
                    }
                    last.push_back((before, expected, words(m, pc), interrupt));
                    n += u64::from(!interrupt);
                }
                let expected = state(m);
                if record != expected {
                    return Err(format!(
                        "instruction {n} of the run; {}\nthe core has here: {}",
                        context(m, last),
                        changes(&before, &record)
                    ));
                }
            }
            Event::End(cause, clocks, spl) => break (cause, clocks, spl),
        }
    };
    counts.clocks += clocks;
    counts.instructions += n;
    if let (Some(places), true) = (&mut counts.places, ahead.is_some()) {
        // The core left the last one to the PS.
        places.pop();
    }
    if cause == Cause::Time {
        return Err(format!(
            "no stop after {n} of {limit} instructions in {clocks} clocks; {}",
            context(m, last)
        ));
    }
    if m.memory.pages != 0 {
        bench.pages_changed();
    }
    if let Some((_, stores)) = ahead {
        m.memory.stores.truncate(stores);
    }
    if stores != m.memory.stores {
        let (stores, expected) = (&stores, &m.memory.stores);
        let at = stores
            .iter()
            .zip(expected)
            .position(|(a, b)| a != b)
            .unwrap_or(stores.len().min(expected.len()));
        return Err(format!(
            "store {at} is {}, and must be {}; {}",
            store(stores.get(at)),
            store(expected.get(at)),
            context(m, last)
        ));
    }
    if ahead.is_none() {
        // The pages 32 to 47 are not those of a mode.
        let written = u64::from(bench.get(bench::WRITTEN + 1)? >> 16) << 48
            | u64::from(bench.get(bench::WRITTEN)?);
        if written != m.written() {
            return Err(format!(
                "the pages with a write are {written:016x}, and must be {:016x}; {}",
                m.written(),
                context(m, last)
            ));
        }
        let new = u64::from(bench.get(bench::NEW_PAGES + 1)?) << 32
            | u64::from(bench.get(bench::NEW_PAGES)?);
        // The PS needs to know that the last instruction was SPL. It is not a stop.
        let expected = m.memory.pages;
        if new != expected || m.cpu.core_state().hold != spl {
            return Err(format!(
                "the new pages are {new:016x}, and must be {expected:016x}; the last one was SPL: {spl}; {}",
                context(m, last)
            ));
        }
        let pages = if new != 0 { 64 } else { 0 };
        for page in 0..pages {
            let (new, expected) = (
                bench.get(bench::PAGES + page)? & !(0o100 << 16),
                m.page(page),
            );
            if new != expected {
                return Err(format!(
                    "page {page} is {new:o}, and must be {expected:o}; {}",
                    context(m, last)
                ));
            }
        }
    }
    if let Some(at) = stop_at
        && n > at + AFTER_STOP
    {
        return Err(format!(
            "{} instructions ended after the input `stop`; {}",
            n - at,
            context(m, last)
        ));
    }
    counts.early += u64::from(stop_at.is_some() && cause == Cause::Limit && n < u64::from(limit));
    let word = match (cause, ahead) {
        (Cause::Limit, _)
            if n != u64::from(limit) && (stop_at.is_none() || n == 0) || ahead.is_some() =>
        {
            return Err(format!(
                "a stop at the limit after {n} of {limit} instructions; {}",
                context(m, last)
            ));
        }
        (Cause::Limit, _) => return Ok(Stop::Limit),
        (_, Some((word, _))) => word,
        (Cause::Interrupt | Cause::Time, None) => {
            return Err(format!("no interrupt was there; {}", context(m, last)));
        }
        (Cause::Instruction, None) => {
            let word = m.word();
            m.step();
            if word.is_none() {
                // The PS does all that is in the I/O page.
                counts.stops += 1;
                return Ok(Stop::Alone(None));
            }
            word
        }
    };
    counts.stops += 1;
    counts.marks += u64::from(m.due);
    if !m.due && !m.for_the_ps(word) {
        return Err(format!(
            "the core left {}, which it has; {}",
            word.map_or("an interrupt".into(), |w| format!("{w:06o}")),
            context(m, last)
        ));
    }
    Ok(Stop::Alone(word))
}

/// The first access that the core did not ask for.
fn rest<B: Words>(m: &Machine<B>) -> String {
    let first = m.memory.accesses.front();
    first.map_or("nothing".into(), |a| a.0.to_string())
}

/// If the core asks for the right access. A read has no word.
fn same(a: &Request, b: &Request) -> bool {
    let mask = [0, 0o377, 0o177400, 0o177777][usize::from(a.bytes & 3)];
    a.kind == b.kind
        && a.address == b.address
        && (a.kind != Kind::Write || a.bytes == b.bytes && a.word & mask == b.word & mask)
}

/// The last instructions, and the next one.
pub fn context<B: Words>(m: &mut Machine<B>, last: &VecDeque<Step>) -> String {
    let mut text = String::from("after");
    for (before, after, words, interrupt) in last {
        let what = if *interrupt { "an interrupt" } else { words };
        text += &format!("\n{:06o}: {what}  -> {}", before.pc, changes(before, after));
    }
    let pc = m.cpu.registers()[7];
    text + &format!("\n{pc:06o}: {}", words(m, pc))
}

/// If the processor goes on.
pub fn runs<B: Words>(m: &Machine<B>) -> bool {
    m.cpu.state() == State::Run
}
