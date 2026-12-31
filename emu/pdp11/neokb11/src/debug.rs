//! The operator console looks at the machine: the memory, the instructions, the pages and the stops. It knows addresses and no
//! names: `kdb` is the debugger for programs (docs/pdp11/debugger.md). These commands only read. The guest does not see them,
//! and a record does not have them.

use std::fmt::{self, Write};

use engine::Reply;
use kb11_core_soft::disasm::disassemble;
use kb11_core_soft::view::{Mode, Space, View};
use kb11_machine::State;
use serde_json::{Value, json};

use crate::kb11::{Engine, Input, Kb11};
use crate::stops::{Condition, Entry, Stops, What};

/// What the debugger knows. It is no state of the machine.
#[derive(Default)]
pub struct Debugger {
    pub stops: Stops,
    /// Where the next `disasm` and `mem peek` without an address go on.
    code: Option<Place>,
    data: Option<Place>,
    /// The number of instructions at the last `disasm`: after a step, it starts at the PC again.
    time: u64,
}

pub const NAMES: [&str; 8] = ["R0", "R1", "R2", "R3", "R4", "R5", "SP", "PC"];
/// The registers that are an address, with `.` for the PC.
const REGISTERS: [&str; 8] = ["r0", "r1", "r2", "r3", "r4", "r5", "sp", "."];
const PC: usize = 7;
const INSTRUCTIONS: u64 = 10;
const WORDS: u64 = 32;
const TRACE: u64 = 20;
/// The words in a line.
const LINE: usize = 8;
/// The most lines of an answer.
const MOST: u64 = 1000;

/// An address of a program, or of the memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub space: Space,
    pub address: u32,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{:o}", self.space, self.address)
    }
}

impl Place {
    /// `[SPACE:]OCTAL[+OCTAL]`. Without a space, it is `mode`, and `data` selects its D space.
    pub fn parse(text: &str, mode: Mode, data: bool) -> Result<Self, String> {
        let (space, rest) = match text.split_once(':') {
            Some((space, rest)) => (Space::parse(space, data)?, rest),
            None if data => (Space::D(mode), text),
            None => (Space::I(mode), text),
        };
        let (base, offset) = rest.split_once('+').unwrap_or((rest, "0"));
        let number = |t| u32::from_str_radix(t, 8).ok();
        let address = number(base)
            .zip(number(offset))
            .map(|(a, b)| a.saturating_add(b));
        let address = address.filter(|&a| a <= space.last()).ok_or_else(|| {
            format!(
                "{text:?}: an octal address up to {:o} expected",
                space.last()
            )
        })?;
        Ok(Self { space, address })
    }

    pub fn physical(self, view: &View) -> Result<u32, String> {
        match self.space {
            Space::Physical => Ok(self.address),
            space => view.physical(space, self.address as u16),
        }
    }

    pub fn word(self, view: &View) -> Result<u16, String> {
        view.word_at(self.physical(view)?)
    }

    /// The instruction here, and its length in bytes.
    fn instruction(self, view: &View) -> Result<(String, u16), String> {
        let word = |k| {
            let address = (self.address + k) & self.space.last();
            Self { address, ..self }.word(view)
        };
        // The words behind it are only a part of it for some instructions.
        let words = [word(0)?, word(2).unwrap_or(0), word(4).unwrap_or(0)];
        Ok(disassemble(words, self.address as u16, &|a| {
            format!("{a:o}")
        }))
    }

    fn next(self, length: u16) -> Self {
        let address = (self.address + u32::from(length)) & self.space.last();
        Self { address, ..self }
    }
}

impl Kb11 {
    /// Calls `f` with the processor and the memory.
    pub fn look<T>(&self, f: impl FnOnce(&View) -> T) -> T {
        let memory = |address| self.machine.bus.memory.peek(address);
        let view = View {
            cpu: &self.machine.cpu,
            memory: &memory,
        };
        f(&view)
    }

    /// The place of the next instruction.
    fn here(&self) -> Place {
        self.look(|view| Place {
            space: Space::I(view.mode()),
            address: view.cpu.registers()[7].into(),
        })
    }

    pub fn next_instruction(&self) -> String {
        let here = self.here();
        self.look(|view| here.instruction(view).map_or_else(|e| e, |i| i.0))
    }

    fn place_of(&self, text: &str, data: bool) -> Result<Place, String> {
        // `.` is the PC. The registers are addresses of the current mode, or of the space before them.
        let (space, rest) = match text.split_once(':') {
            Some((space, rest)) => (Some(space), rest),
            None => (None, text),
        };
        let (base, offset) = rest.split_once('+').unwrap_or((rest, "0"));
        let address = match REGISTERS.iter().position(|r| *r == base) {
            Some(PC) if space.is_some() => None,
            n => n.map(|n| self.machine.cpu.registers()[n]),
        };
        let mode = self.look(|view| view.mode());
        let Some(address) = address else {
            return Place::parse(text, mode, data);
        };
        let space = match space {
            _ if base == "." => Space::I(mode).to_string(),
            Some(space) => space.into(),
            None if data => Space::D(mode).to_string(),
            None => Space::I(mode).to_string(),
        };
        let mut place = Place::parse(&format!("{space}:0+{offset}"), mode, data)?;
        place.address = (place.address + u32::from(address)) & 0o177_777;
        Ok(place)
    }

    pub fn disassemble(&mut self, at: Option<&str>, count: Option<u64>) -> Reply {
        let time = self.machine.time();
        let same = self.debugger.time == time;
        let start = match (at, self.debugger.code.filter(|_| same)) {
            (Some(text), _) => match self.place_of(text, false) {
                Ok(p) => p,
                Err(e) => return Reply::err(e),
            },
            (None, Some(next)) => next,
            (None, None) => self.here(),
        };
        let here = self.here();
        let mut place = start;
        let (mut text, mut list) = (format!("{}:\n", start.space), Vec::new());
        self.look(|view| {
            for _ in 0..count.unwrap_or(INSTRUCTIONS).min(MOST) {
                let (code, length) = match place.instruction(view) {
                    Ok(i) => i,
                    Err(e) => {
                        let _ = writeln!(text, "{e}");
                        break;
                    }
                };
                let mark = if place == here { '>' } else { ' ' };
                let _ = writeln!(text, "{mark}{:06o}  {code}", place.address);
                list.push(json!({ "address": format!("{:06o}", place.address), "text": code }));
                place = place.next(length);
            }
        });
        self.debugger.code = Some(place);
        self.debugger.time = time;
        Reply::ok(
            text,
            json!({ "space": start.space.to_string(), "instructions": list }),
        )
    }

    pub fn peek(&mut self, at: Option<&str>, count: Option<u64>) -> Reply {
        let start = match (at, self.debugger.data) {
            (Some(text), _) => match self.place_of(text, true) {
                Ok(p) => p,
                Err(e) => return Reply::err(e),
            },
            (None, Some(next)) => next,
            (None, None) => return Reply::err("mem peek: give an address first"),
        };
        let mut place = Place {
            address: start.address & !1,
            ..start
        };
        let (mut text, mut words, mut end) = (String::new(), Vec::new(), None);
        self.look(|view| {
            let count = count.unwrap_or(WORDS).min(MOST) as usize;
            while words.len() < count && end.is_none() {
                let line = place;
                let mut bytes = String::new();
                let mut row = String::new();
                for _ in 0..LINE.min(count - words.len()) {
                    match place.word(view) {
                        Ok(word) => {
                            words.push(word);
                            let _ = write!(row, " {word:06o}");
                            for byte in word.to_le_bytes() {
                                let c = char::from(byte & 0o177);
                                bytes.push(if c == ' ' || c.is_ascii_graphic() {
                                    c
                                } else {
                                    '.'
                                });
                            }
                        }
                        Err(e) => {
                            end = Some(e);
                            break;
                        }
                    }
                    place.address += 2;
                }
                if !row.is_empty() {
                    let _ = writeln!(
                        text,
                        "{}:{:06o}:{row:<56}  {bytes}",
                        line.space, line.address
                    );
                }
            }
        });
        if let Some(e) = end {
            if words.is_empty() {
                return Reply::err(e);
            }
            let _ = writeln!(text, "{e}");
        }
        self.debugger.data = Some(place);
        let words: Vec<String> = words.iter().map(|w| format!("{w:06o}")).collect();
        Reply::ok(
            text,
            json!({ "address": format!("{:o}", start.address), "words": words }),
        )
    }

    pub fn pages(&self, mode: Option<Mode>) -> Reply {
        self.look(|view| {
            let mode = mode.unwrap_or(view.mode());
            let mut text = format!(
                "{} mode, {:?}, MMR0 {:06o}, D space {}\n",
                mode.name(),
                view.cpu.mapping(),
                view.cpu.page_status(),
                if view.separate(mode) { "on" } else { "off" },
            );
            let abort = view.abort();
            if let Some(a) = &abort {
                // The trap of the abort put the mode of the instruction into the previous mode.
                let at = Place {
                    space: Space::I(Mode::of(view.cpu.ps() << 2)),
                    address: a.at.into(),
                };
                let changes = a
                    .changes
                    .iter()
                    .map(|&(n, by)| format!(", {} {by:+}", NAMES[n]));
                let _ = writeln!(
                    text,
                    "abort: {}, {} {}, by the instruction at {at}{}",
                    a.reasons.join(", "),
                    a.space,
                    a.page,
                    changes.collect::<String>(),
                );
            }
            let mut list = Vec::new();
            for data in [false, true] {
                if data && !view.separate(mode) {
                    break;
                }
                let space = if data { Space::D(mode) } else { Space::I(mode) };
                for n in 0..8u16 {
                    let first = n << 13;
                    let page = view.page(mode, data, first);
                    let (low, high) = page.limits();
                    let access = page.access();
                    let physical = view.physical(space, first + low).ok();
                    let used = match (page.trapped(), page.written()) {
                        (_, true) => "written",
                        (true, false) => "trap",
                        _ => "",
                    };
                    let range = match physical {
                        Some(p) => format!("{:06o}-{:06o}  {p:08o}", first + low, first + high),
                        None => format!("{first:06o}                  "),
                    };
                    let line = format!("{space} {n}  {range}  {access:<5}  {used}");
                    let _ = writeln!(text, "{}", line.trim_end());
                    list.push(json!({
                        "space": space.to_string(),
                        "page": n,
                        "address_register": format!("{:06o}", page.address),
                        "descriptor": format!("{:06o}", page.descriptor),
                        "access": access,
                    }));
                }
            }
            let abort = abort.map(|a| {
                json!({
                    "reasons": a.reasons,
                    "space": a.space.to_string(),
                    "page": a.page,
                    "changes": a.changes,
                    "instruction": format!("{:06o}", a.at),
                })
            });
            Reply::ok(
                text,
                json!({ "mode": mode.name(), "abort": abort, "pages": list }),
            )
        })
    }

    fn condition(&self, text: Option<&str>) -> Result<Option<Condition>, String> {
        let mode = self.look(|view| view.mode());
        text.map(|t| Condition::parse(t, mode)).transpose()
    }

    pub fn break_set(
        &mut self,
        at: &str,
        condition: Option<&str>,
        label: Option<String>,
        once: bool,
    ) -> Reply {
        let set = || {
            let place = self.place_of(at, false)?;
            if place.address & 1 != 0 {
                return Err(format!("{at:?}: an instruction has an even address"));
            }
            Ok((place, self.condition(condition)?))
        };
        match set() {
            Ok((place, condition)) => self.add_stop(
                "breakpoint",
                What::Break(place),
                place,
                condition,
                label,
                once,
            ),
            Err(e) => Reply::err(e),
        }
    }

    pub fn watch_set(
        &mut self,
        at: &str,
        read: bool,
        write: bool,
        condition: Option<&str>,
        label: Option<String>,
    ) -> Reply {
        let set = || {
            let place = self.place_of(at, true)?;
            let address = self.look(|view| place.physical(view))? & !1;
            Ok::<_, String>((place, address, self.condition(condition)?))
        };
        match set() {
            Ok((place, address, condition)) => {
                let what = What::Watch {
                    address,
                    read,
                    write,
                };
                self.add_stop("watchpoint", what, place, condition, label, false)
            }
            Err(e) => Reply::err(e),
        }
    }

    fn add_stop(
        &mut self,
        kind: &str,
        what: What,
        place: Place,
        condition: Option<Condition>,
        label: Option<String>,
        once: bool,
    ) -> Reply {
        let stops = &mut self.debugger.stops;
        let stop = stops.add(what, place, condition, label, once);
        let (number, text) = (stop.number, format!("{kind} {stop}"));
        match stops.check_last(&self.machine) {
            Ok(()) => Reply::ok(text, json!({ "number": number })),
            Err(e) => Reply::err(e),
        }
    }

    pub fn show_stops(&self, watch: bool) -> Reply {
        let mut text = String::new();
        let mut list = Vec::new();
        for stop in self.debugger.stops.list(watch) {
            let off = if stop.on { "" } else { ", off" };
            let _ = writeln!(text, "{stop}, {} times{off}", stop.count);
            list.push(json!({
                "number": stop.number,
                "where": stop.place.to_string(),
                "label": stop.label,
                "count": stop.count,
                "on": stop.on,
                "once": stop.once,
                "text": stop.to_string(),
            }));
        }
        if list.is_empty() {
            text = if watch {
                "no watchpoints"
            } else {
                "no breakpoints"
            }
            .into();
        }
        Reply::ok(text, json!({ "stops": list }))
    }

    pub fn clear_stops(&mut self, watch: bool, number: Option<u64>) -> Reply {
        match (self.debugger.stops.clear(watch, number), number) {
            (0, Some(n)) => Reply::err(format!("there is no number {n}")),
            (n, _) => Reply::ok(format!("{n} removed"), Value::Null),
        }
    }

    pub fn turn_stops(
        &mut self,
        watch: bool,
        number: Option<u64>,
        on: bool,
    ) -> Result<String, String> {
        let count = self.debugger.stops.turn(&self.machine, watch, number, on)?;
        match (count, number) {
            (0, Some(n)) => Err(format!("there is no number {n}")),
            (n, _) => Ok(format!("{n} turned {}", if on { "on" } else { "off" })),
        }
    }

    pub fn stop_at(&mut self, time: u64) -> Result<String, String> {
        let now = engine::Machine::count(self);
        if time <= now {
            return Err(format!("cpu stop-at: {now} instructions are done already"));
        }
        self.debugger.stops.stop_at(Some(time));
        Ok(format!("stop before instruction {time}"))
    }

    /// `cpu next`: true if the next instruction is a call, and the run ends behind it.
    pub fn stop_after_call(&mut self) -> Result<bool, String> {
        let here = self.here();
        let next = self.look(|view| Ok::<_, String>((here.word(view)?, here.instruction(view)?.1)));
        let (word, length) = next?;
        let subroutine = word & 0o177000 == 0o004000;
        // EMT and TRAP, and BPT and IOT.
        let trap = word & 0o177000 == 0o104000 || matches!(word, 3 | 4);
        if !subroutine && !trap {
            return Ok(false);
        }
        let memory = |address| self.machine.bus.memory.peek(address);
        let view = View {
            cpu: &self.machine.cpu,
            memory: &memory,
        };
        // Only JSR PC and a trap put no more than the return on the stack. The code behind another link register can leave its
        // own data there, as the start of a function of C does.
        let stack = (trap || word >> 6 & 7 == 7).then(|| self.machine.cpu.registers()[6]);
        let stops = &mut self.debugger.stops;
        stops.stop_after_call(&self.machine, &view, here.next(length), stack)?;
        Ok(true)
    }

    pub fn trace(&mut self, on: bool) -> Reply {
        if self.machine.last().is_some() {
            return Reply::ok(
                "the core in the PL keeps its last instructions",
                Value::Null,
            );
        }
        self.debugger.stops.trace = on.then(Default::default);
        let text = if on {
            "the trace is on"
        } else {
            "the trace is off"
        };
        Reply::ok(text, Value::Null)
    }

    pub fn show_trace(&mut self, count: Option<u64>) -> Reply {
        let last = self.machine.last();
        let count = count.unwrap_or(TRACE).min(MOST) as usize;
        let entries: Vec<Entry> = match (&last, &self.debugger.stops.trace) {
            // After an instruction, the PC is that of the next one.
            (Some(last), _) => self.look(|view| {
                let entry = |&(pc, ps): &(u16, u16)| Entry::new(view, Mode::of(ps), pc, ps);
                last.iter().map(entry).collect()
            }),
            (None, Some(trace)) => trace.iter().copied().collect(),
            (None, None) => return Reply::err("the trace is off: `trace on`"),
        };
        let mut text = String::new();
        let mut list = Vec::new();
        self.look(|view| {
            for e in &entries[entries.len().saturating_sub(count)..] {
                // The page can have another part of the memory now.
                let physical = e.physical.map(|address| Place {
                    space: Space::Physical,
                    address,
                });
                let code = |p: Place| {
                    let word = |k| p.next(k).word(view).unwrap_or(0);
                    let words = [p.word(view)?, word(2), word(4)];
                    let name = |a| format!("{a:o}");
                    Ok(disassemble(words, e.place.address as u16, &name).0)
                };
                let code = physical.map_or(Err("no page".into()), code);
                let code = code.unwrap_or_else(|e: String| e);
                let at = e.place.to_string();
                let _ = writeln!(text, "{:06o}  {at:<16}  {code}", e.ps);
                list.push(json!({
                    "ps": format!("{:06o}", e.ps),
                    "space": e.place.space.to_string(),
                    "address": format!("{:06o}", e.place.address),
                    "physical": e.physical.map(|p| format!("{p:o}")),
                    "text": code,
                }));
            }
        });
        Reply::ok(text, json!({ "instructions": list }))
    }

    /// A step for the debugger.
    pub fn step_with_stops(&mut self, until: u64) -> Result<State, String> {
        self.debugger.stops.step(&mut self.machine, until)
    }
}

/// `cpu next`: the processor runs, as after `cpu continue`.
pub fn run_to_return(e: &mut Engine) -> Reply {
    if let Some(r) = <Kb11 as engine::Machine>::leave_stop(e, None) {
        return r;
    }
    e.input(Input::Continue).into()
}

/// `cpu step N` at a stop of the debugger. The record does not have it: a replay does not stop there.
pub fn step_from_stop(e: &mut Engine, steps: u64) -> Reply {
    let mut why = None;
    for _ in 0..steps {
        if let Err(t) = engine::Machine::step(&mut e.m) {
            why = Some(t);
            break;
        }
    }
    // It is still at a stop of the debugger, if the program did not stop itself.
    e.m.debugger.stops.stopped = e.m.machine.cpu.state() != State::Halt;
    let count = engine::Machine::count(&e.m);
    let mut text = format!(
        "{} after {count} instructions",
        engine::Machine::place(&e.m)
    );
    if let Some(why) = why {
        text = format!("{why}\n{text}");
        e.stopped = Some(why);
    }
    Reply::ok(text, Value::Null)
}
