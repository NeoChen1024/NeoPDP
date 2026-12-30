//! The debugger of the operator console: the names of the programs, the memory, the instructions, the calls and the pages
//! (docs/pdp11/debugger.md). These commands only read. The guest does not see them, and a record does not have them.

use std::fmt::Write;
use std::path::Path;

use engine::Reply;
use kb11_debug::{Mode, Names, Place, Space, View};
use serde_json::{Value, json};

use crate::kb11::Kb11;

/// What the debugger knows. It is no state of the machine.
#[derive(Default)]
pub struct Debugger {
    pub names: Names,
    /// Where the next `disasm` and `mem peek` without an address go on.
    code: Option<Place>,
    data: Option<Place>,
    /// The number of instructions at the last `disasm`: after a step, it starts at the PC again.
    time: u64,
}

const INSTRUCTIONS: u64 = 10;
const WORDS: u64 = 32;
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
        let here = self.here();
        // `.` is the PC, also with an offset.
        if let Some(rest) = text.strip_prefix('.') {
            let offset = match rest.strip_prefix('+') {
                None if rest.is_empty() => 0,
                offset => offset
                    .and_then(|o| u32::from_str_radix(o, 8).ok())
                    .ok_or_else(|| format!("{text:?}: an octal number after + expected"))?,
            };
            return Ok(Place {
                address: (here.address + offset) & 0o177_777,
                ..here
            });
        }
        self.look(|names, view| names.parse(view, text, view.mode(), data))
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
        let (mut text, mut list) = (String::new(), Vec::new());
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
                let _ = writeln!(text, "{mark}{:06o}  {name:<24} {code}", place.address);
                list.push(json!({
                    "address": format!("{:06o}", place.address),
                    "overlay": place.overlay,
                    "name": name,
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
        let calls = self.look(|names, view| {
            let calls = names.calls(view);
            calls
                .into_iter()
                .map(|c| (names.text(c.place), c))
                .collect::<Vec<_>>()
        });
        let mut text = String::new();
        let mut list = Vec::new();
        for (n, (name, call)) in calls.iter().enumerate() {
            let arguments: Vec<String> = call.arguments.iter().map(|a| format!("{a:o}")).collect();
            let place = call.place;
            let _ = writeln!(
                text,
                "#{n:<2} {:06o}  {name}({}){}",
                place.address,
                arguments.join(", "),
                overlay_text(place.overlay)
            );
            list.push(json!({
                "address": format!("{:06o}", place.address),
                "overlay": place.overlay,
                "name": name,
                "arguments": arguments,
            }));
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
            Reply::ok(text, json!({ "mode": mode.name(), "pages": list }))
        })
    }

    pub fn load_names(&mut self, path: &str, mode: Mode) -> Reply {
        let name = Path::new(path)
            .file_name()
            .map_or(path.into(), |n| n.to_string_lossy());
        let names = &mut self.debugger.names;
        let result = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|file| names.load(mode, &name, &file));
        match result {
            Ok(n) => Reply::ok(
                format!("{n} names for the {} mode", mode.name()),
                json!({ "names": n, "mode": mode.name() }),
            ),
            Err(e) => Reply::err(format!("{path}: {e}")),
        }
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
        self.debugger = Debugger::default();
        Reply::ok("no names", Value::Null)
    }
}

fn overlay_text(overlay: u16) -> String {
    match overlay {
        0 => String::new(),
        n => format!("  overlay {n}"),
    }
}
