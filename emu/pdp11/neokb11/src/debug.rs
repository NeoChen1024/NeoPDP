//! The debugger of the operator console: the names of the programs, the memory, the instructions, the calls and the pages
//! (docs/pdp11/debugger.md). These commands only read. The guest does not see them, and a record does not have them.

use std::fmt::Write;
use std::path::Path;

use engine::Reply;
use kb11_debug::{Call, Mode, Names, Place, Space, View};
use kb11_machine::State;
use serde_json::{Value, json};

use crate::kb11::{Engine, Input, Kb11};
use crate::stops::{Condition, Entry, Stops, What};

/// What the debugger knows. It is no state of the machine.
#[derive(Default)]
pub struct Debugger {
    pub names: Names,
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
const INSTRUCTIONS: u64 = 10;
const WORDS: u64 = 32;
const TRACE: u64 = 20;
/// The words in a line.
const LINE: usize = 8;
/// The most lines of an answer.
const MOST: u64 = 1000;

fn space_name(space: Space) -> String {
    match space {
        Space::Physical => String::new(),
        space => format!("{space}:"),
    }
}

fn line_text((file, line): (&str, u16)) -> String {
    format!("{file}:{line}")
}

impl Kb11 {
    /// Calls `f` with the names and with the processor and the memory.
    pub fn look<T>(&self, f: impl FnOnce(&Names, &View) -> T) -> T {
        let memory = |address| self.machine.bus.memory.peek(address);
        let view = View {
            cpu: &self.machine.cpu,
            memory: &memory,
        };
        f(&self.debugger.names, &view)
    }

    /// The place of the next instruction.
    fn here(&self) -> Place {
        self.look(|names, view| {
            let (mode, pc) = (view.mode(), view.cpu.registers()[7]);
            Place {
                space: Space::I(mode),
                overlay: names.overlay(view, mode, pc),
                address: pc.into(),
            }
        })
    }

    /// The next instruction, with its name if there is one.
    pub fn next_instruction(&self) -> String {
        let here = self.here();
        self.look(|names, view| {
            let text = names.instruction(view, here).map_or_else(|e| e, |i| i.0);
            match names.of(view.mode()) {
                Some(_) => format!("{}: {text}", names.text(here)),
                None => text,
            }
        })
    }

    fn place_of(&self, text: &str, data: bool) -> Result<Place, String> {
        // `.` is the PC. The registers are addresses of the current mode, or of the space before them.
        let (space, rest) = match text.split_once(':') {
            Some((space, rest)) => (Some(space), rest),
            None => (None, text),
        };
        let (base, offset) = rest.split_once('+').unwrap_or((rest, "0"));
        let start = if base == "." && space.is_none() {
            self.here()
        } else if let Some(n) = REGISTERS.iter().position(|r| *r == base) {
            let address = self.machine.cpu.registers()[n];
            let space = space.map(|s| Names::space(s, data)).transpose()?;
            self.look(|names, view| {
                let mode = view.mode();
                let space = space.unwrap_or(if data { Space::D(mode) } else { Space::I(mode) });
                let overlay = match space {
                    Space::I(mode) => names.overlay(view, mode, address),
                    _ => 0,
                };
                Place {
                    space,
                    overlay,
                    address: address.into(),
                }
            })
        } else {
            return self.look(|names, view| names.parse(view, text, view.mode(), data));
        };
        let offset = u32::from_str_radix(offset, 8)
            .map_err(|_| format!("{text:?}: an octal number after + expected"))?;
        let address = (start.address + offset) & 0o177_777;
        Ok(Place { address, ..start })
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
        let (mut text, mut list, mut line) = (String::new(), Vec::new(), None);
        self.look(|names, view| {
            for _ in 0..count.unwrap_or(INSTRUCTIONS).min(MOST) {
                let (code, length) = match names.instruction(view, place) {
                    Ok(i) => i,
                    Err(e) => {
                        let _ = writeln!(text, "{e}");
                        break;
                    }
                };
                let mark = if place == here { '>' } else { ' ' };
                let name = names.text(place);
                let new = names.line(place).map(line_text);
                if new != line {
                    let _ = writeln!(text, "{}:", new.as_deref().unwrap_or("no line"));
                    line = new;
                }
                let _ = writeln!(text, "{mark}{:06o}  {name:<24} {code}", place.address);
                list.push(json!({
                    "address": format!("{:06o}", place.address),
                    "overlay": place.overlay,
                    "name": name,
                    "line": line,
                    "text": code,
                }));
                place.address = (place.address + u32::from(length)) & 0o177_777;
            }
        });
        self.debugger.code = Some(place);
        self.debugger.time = time;
        let title = format!(
            "{}{}\n",
            space_name(start.space),
            overlay_text(start.overlay)
        );
        Reply::ok(title + &text, json!({ "instructions": list }))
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
        self.look(|names, view| {
            let count = count.unwrap_or(WORDS).min(MOST) as usize;
            while words.len() < count && end.is_none() {
                let line = place;
                let mut bytes = String::new();
                let mut row = String::new();
                for _ in 0..LINE.min(count - words.len()) {
                    match names.word(view, place) {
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
                    let name = names.text(line);
                    let at = format!("{:06o}", line.address);
                    let name = if name == format!("{:o}", line.address) {
                        String::new()
                    } else {
                        name
                    };
                    let _ = writeln!(
                        text,
                        "{}{at}:{row:<56}  {bytes:<16}  {name}",
                        space_name(line.space)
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

    pub fn calls(&self) -> Reply {
        let (calls, named) = self.look(|names, view| {
            let calls = names.calls(view).into_iter();
            // The line of a call is that of the JSR, not that of the instruction behind it.
            let line = |c: &Call| {
                let address = c.place.address.saturating_sub(c.waits.into());
                names.line(Place { address, ..c.place }).map(line_text)
            };
            let calls: Vec<_> = calls.map(|c| (names.text(c.place), line(&c), c)).collect();
            (calls, names.of(view.mode()).is_some())
        });
        let mut text = String::new();
        let mut list = Vec::new();
        for (n, (name, line, call)) in calls.iter().enumerate() {
            let arguments: Vec<String> = call.arguments.iter().map(|a| format!("{a:o}")).collect();
            let place = call.place;
            let _ = writeln!(
                text,
                "#{n:<2} {:06o}  {name}({}){}{}",
                place.address,
                arguments.join(", "),
                overlay_text(place.overlay),
                line.as_ref().map_or(String::new(), |l| format!("  {l}"))
            );
            if call.missing && named {
                text += match n + 1 == calls.len() {
                    true => "    the calls before this one are not known\n",
                    false => "    a call can be missing here\n",
                };
            }
            list.push(json!({
                "address": format!("{:06o}", place.address),
                "overlay": place.overlay,
                "name": name,
                "arguments": arguments,
                "line": line,
                "missing": call.missing,
            }));
        }
        if !named {
            text += "without names (`sym load`), only functions with a frame are here\n";
        }
        Reply::ok(text, json!({ "calls": list }))
    }

    pub fn pages(&self, mode: Option<Mode>) -> Reply {
        self.look(|names, view| {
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
                let own = Mode::of(view.cpu.ps() << 2);
                let at = Place {
                    space: Space::I(own),
                    overlay: names.overlay(view, own, a.at),
                    address: a.at.into(),
                };
                let changes = a
                    .changes
                    .iter()
                    .map(|&(n, by)| format!(", {} {by:+}", NAMES[n]));
                let _ = writeln!(
                    text,
                    "abort: {}, {} {}, by the instruction at {}{}",
                    a.reasons.join(", "),
                    a.space,
                    a.page,
                    names.text(at),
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
                    let overlay = if data {
                        0
                    } else {
                        names.overlay(view, mode, first)
                    };
                    let range = match physical {
                        Some(p) => format!("{:06o}-{:06o}  {p:08o}", first + low, first + high),
                        None => format!("{first:06o}                  "),
                    };
                    let line = format!(
                        "{space} {n}  {range}  {access:<5}  {used:<7}{}",
                        overlay_text(overlay)
                    );
                    let _ = writeln!(text, "{}", line.trim_end());
                    list.push(json!({
                        "space": space.to_string(),
                        "page": n,
                        "address_register": format!("{:06o}", page.address),
                        "descriptor": format!("{:06o}", page.descriptor),
                        "access": access,
                        "overlay": overlay,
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
        let parse = |t: &str| self.look(|names, view| Condition::parse(names, view, t));
        text.map(parse).transpose()
    }

    pub fn break_set(
        &mut self,
        at: &str,
        condition: Option<&str>,
        once: bool,
    ) -> Result<String, String> {
        let place = self.place_of(at, false)?;
        if place.address & 1 != 0 {
            return Err(format!("{at:?}: an instruction has an even address"));
        }
        // A name alone means the function, and not an address.
        let word = at.rsplit(':').next().unwrap_or(at);
        let place = if word.contains('+')
            || word.starts_with(|c: char| c.is_ascii_digit())
            || REGISTERS.contains(&word)
        {
            place
        } else {
            self.debugger.names.after_csv(place)
        };
        let condition = self.condition(condition)?;
        let name = self.debugger.names.text(place);
        let stops = &mut self.debugger.stops;
        let text = stops
            .add(What::Break(place), name, condition, once)
            .to_string();
        stops.check_last(&self.machine)?;
        Ok(format!("breakpoint {text}"))
    }

    pub fn watch_set(
        &mut self,
        at: &str,
        read: bool,
        write: bool,
        condition: Option<&str>,
    ) -> Result<String, String> {
        let place = self.place_of(at, true)?;
        let condition = self.condition(condition)?;
        let (name, address) = self.look(|names, view| {
            let address = match place.space {
                Space::Physical => Ok(place.address),
                space => view.physical(space, place.address as u16),
            };
            (names.text(place), address)
        });
        let address = address? & !1;
        let what = What::Watch {
            address,
            read,
            write,
        };
        let stops = &mut self.debugger.stops;
        let text = stops.add(what, name, condition, false).to_string();
        stops.check_last(&self.machine)?;
        Ok(format!("watchpoint {text}"))
    }

    pub fn show_stops(&self, watch: bool) -> Reply {
        let mut text = String::new();
        let mut list = Vec::new();
        for stop in self.debugger.stops.list(watch) {
            let off = if stop.on { "" } else { ", off" };
            let _ = writeln!(text, "{stop}, {} times{off}", stop.count);
            list.push(json!({ "number": stop.number, "where": stop.name, "count": stop.count, "on": stop.on, "once": stop.once, "text": stop.to_string() }));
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
        let next = self.look(|names, view| {
            let word = names.word(view, here)?;
            // JSR, EMT and TRAP, and BPT and IOT.
            let call =
                word & 0o177000 == 0o004000 || word & 0o177000 == 0o104000 || matches!(word, 3 | 4);
            Ok::<_, String>((call, names.instruction(view, here)?.1))
        });
        let (call, length) = next?;
        if call {
            let place = Place {
                address: (here.address + u32::from(length)) & 0o177_777,
                ..here
            };
            // `csv` returns with its frame on the stack: six words.
            let frame = if self.debugger.names.after_csv(here) == place {
                0o14
            } else {
                0
            };
            self.stop_behind(place, self.machine.cpu.registers()[6].wrapping_sub(frame))?;
        }
        Ok(call)
    }

    /// `cpu finish`: the run ends where the current function returns.
    pub fn stop_after_function(&mut self) -> Result<String, String> {
        let calls = self.look(|names, view| names.calls(view));
        let [
            Call {
                after: Some(sp), ..
            },
            caller,
            ..,
        ] = &calls[..]
        else {
            return Err("cpu finish: the return address of this function is not known".into());
        };
        self.stop_behind(caller.place, *sp)?;
        Ok(self.debugger.names.text(caller.place))
    }

    fn stop_behind(&mut self, place: Place, sp: u16) -> Result<(), String> {
        let memory = |address| self.machine.bus.memory.peek(address);
        let view = View {
            cpu: &self.machine.cpu,
            memory: &memory,
        };
        let stops = &mut self.debugger.stops;
        stops.stop_after_call(&self.machine, &view, place, sp)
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
            (Some(last), _) => self.look(|names, view| {
                let place = |&(pc, ps): &(u16, u16)| {
                    let mode = Mode::of(ps);
                    Entry {
                        ps,
                        place: Place {
                            space: Space::I(mode),
                            overlay: names.overlay(view, mode, pc),
                            address: pc.into(),
                        },
                    }
                };
                last.iter().map(place).collect()
            }),
            (None, Some(trace)) => trace.iter().copied().collect(),
            (None, None) => return Reply::err("the trace is off: `trace on`"),
        };
        let mut text = String::new();
        let mut list = Vec::new();
        self.look(|names, view| {
            for e in &entries[entries.len().saturating_sub(count)..] {
                let name = names.text(e.place);
                let code = names.instruction(view, e.place).map_or_else(|e| e, |i| i.0);
                let _ = writeln!(
                    text,
                    "{:06o}  {:06o}  {name:<24} {code}",
                    e.ps, e.place.address
                );
                list.push(json!({
                    "ps": format!("{:06o}", e.ps),
                    "address": format!("{:06o}", e.place.address),
                    "overlay": e.place.overlay,
                    "name": name,
                    "text": code,
                }));
            }
        });
        Reply::ok(text, json!({ "instructions": list }))
    }

    /// A step for the debugger.
    pub fn step_with_stops(&mut self, until: u64) -> Result<State, String> {
        let Debugger { names, stops, .. } = &mut self.debugger;
        stops.step(&mut self.machine, names, until)
    }

    pub fn load_names(&mut self, path: &str, mode: Mode) -> Reply {
        let name = Path::new(path)
            .file_name()
            .map_or(path.into(), |n| n.to_string_lossy());
        let names = &mut self.debugger.names;
        let result = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|file| names.load(mode, &name, &file));
        let count = match result {
            Ok(n) => n,
            Err(e) => return Reply::err(format!("{path}: {e}")),
        };
        // kb11cc -g
        let table = format!("{path}.kdbg");
        let lines = match std::fs::read(&table) {
            Ok(file) => names
                .load_lines(mode, &file)
                .map_err(|e| format!("{table}: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(format!("{table}: {e}")),
        };
        let more = match &lines {
            Ok(0) => String::new(),
            Ok(n) => format!(", {n} lines"),
            Err(e) => format!("\nno lines: {e}"),
        };
        Reply::ok(
            format!("{count} names for the {} mode{more}", mode.name()),
            json!({ "names": count, "lines": lines.unwrap_or(0), "mode": mode.name() }),
        )
    }

    pub fn show_names(&self) -> Reply {
        let mut text = String::new();
        let mut list = Vec::new();
        for (mode, file, symbols) in self.debugger.names.files() {
            let _ = writeln!(
                text,
                "{:<6}  {file}, {} names",
                mode.name(),
                symbols.count()
            );
            list.push(json!({ "mode": mode.name(), "file": file, "names": symbols.count() }));
        }
        if list.is_empty() {
            text = "no names: `sym load FILE`".into();
        }
        Reply::ok(text, json!({ "files": list }))
    }

    pub fn find_names(&self, part: &str) -> Reply {
        let mut text = String::new();
        let mut list = Vec::new();
        for (mode, _, symbols) in self.debugger.names.files() {
            for (overlay, address, name) in symbols.search(part) {
                let space = if overlay.is_some() {
                    Space::I(mode)
                } else {
                    Space::D(mode)
                };
                let overlay = overlay.unwrap_or(0);
                let _ = writeln!(
                    text,
                    "{space}:{address:06o}  {name}{}",
                    overlay_text(overlay)
                );
                list.push(json!({
                    "space": space.to_string(),
                    "address": format!("{address:06o}"),
                    "overlay": overlay,
                    "name": name,
                }));
            }
        }
        if list.is_empty() {
            return Reply::err(format!("no name has {part:?} in it"));
        }
        Reply::ok(text, json!({ "names": list }))
    }

    pub fn clear_names(&mut self) -> Reply {
        self.debugger.names.clear();
        Reply::ok("no names", Value::Null)
    }
}

/// `cpu next` and `cpu finish`: the processor runs, as after `cpu continue`.
pub fn run_to_return(e: &mut Engine, how: Result<Option<String>, String>) -> Reply {
    let text = match how {
        Ok(text) => text,
        Err(t) => return Reply::err(t),
    };
    if let Some(r) = <Kb11 as engine::Machine>::leave_stop(e, None) {
        return r;
    }
    match e.input(Input::Continue) {
        Ok(t) => Reply::ok(text.unwrap_or(t), Value::Null),
        Err(t) => Reply::err(t),
    }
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

fn overlay_text(overlay: u16) -> String {
    match overlay {
        0 => String::new(),
        n => format!("  overlay {n}"),
    }
}
