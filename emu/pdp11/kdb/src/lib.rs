//! The debugger for programs of 2.11BSD and Unix in `neokb11` (docs/pdp11/debugger.md). The emulator knows addresses, pages and
//! stops. All that is of a program or of its system is here: names, lines of the source, overlays and calls.

mod bsd;
mod cmd;
mod expr;
mod link;
mod run;
mod source;

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use engine::command::words;
use kb11_core_soft::view::{Mode, Space, View};
use kb11_debug::{Call, Names, Place};

pub use cmd::TABLE;
use cmd::{Cmd, Command};
use expr::{Format, Scope, Value};
use link::{Link, Moment};
use source::Source;

/// What the user wants while the machine runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Stop the machine.
    Halt,
    /// The prompt, while the machine runs.
    Leave,
}

/// Waits for a key, at most this time.
pub type Keys = fn(Duration) -> Option<Key>;

pub struct Kdb {
    link: Link,
    names: Names,
    source: Source,
    keys: Option<Keys>,
    /// Where the next `disasm`, `mem peek` and `list` without an address go on.
    code: Option<Place>,
    data: Option<Place>,
    list: Option<(String, u16)>,
    /// The call of `bt` that `print` is about.
    frame: usize,
    /// The number of instructions at the last command: after a step, all of these start at the PC again.
    count: u64,
}

/// The registers that are an address, with `.` for the PC.
const REGISTERS: [&str; 8] = ["r0", "r1", "r2", "r3", "r4", "r5", "sp", "."];
const INSTRUCTIONS: u64 = 10;
const WORDS: u64 = 32;
const TRACE: u64 = 20;
/// The words in a line.
const LINE: usize = 8;
/// The lines of `list`, and those before the line that it is about.
const LIST: u16 = 10;
const BEFORE: u16 = 5;
/// The most lines of an answer.
const MOST: u64 = 1000;

fn line_text((file, line): (&str, u16)) -> String {
    format!("{file}:{line}")
}

fn overlay_text(overlay: u16) -> String {
    match overlay {
        0 => String::new(),
        n => format!("  overlay {n}"),
    }
}

fn address(place: Place) -> String {
    format!("{}:{:o}", place.space, place.address)
}

/// The place of the next instruction.
fn here(names: &Names, view: &View) -> Place {
    let (mode, pc) = (view.mode(), view.cpu.registers()[7]);
    Place {
        space: Space::I(mode),
        overlay: names.overlay(view, mode, pc),
        address: pc.into(),
    }
}

/// The place that a person gives: also `.` for the PC, and the addresses in the registers, of the current mode or of the space
/// before them.
fn place_of(names: &Names, view: &View, text: &str, data: bool) -> Result<Place, String> {
    let (space, rest) = match text.split_once(':') {
        Some((space, rest)) => (Some(space), rest),
        None => (None, text),
    };
    let (base, offset) = rest.split_once('+').unwrap_or((rest, "0"));
    let start = if base == "." && space.is_none() {
        here(names, view)
    } else if let Some(n) = REGISTERS[..7].iter().position(|r| *r == base) {
        let address = view.cpu.registers()[n];
        let mode = view.mode();
        let space = match space {
            Some(s) => Space::parse(s, data)?,
            None if data => Space::D(mode),
            None => Space::I(mode),
        };
        let overlay = match space {
            Space::I(mode) => names.overlay(view, mode, address),
            _ => 0,
        };
        Place {
            space,
            overlay,
            address: address.into(),
        }
    } else {
        return names.parse(view, text, view.mode(), data);
    };
    let offset = u32::from_str_radix(offset, 8)
        .map_err(|_| format!("{text:?}: an octal number after + expected"))?;
    let address = (start.address + offset) & 0o177_777;
    Ok(Place { address, ..start })
}

/// A condition with numbers in the place of the names, for the emulator.
fn condition(names: &Names, view: &View, text: &str) -> Result<String, String> {
    let one = |text: &str| {
        let Some(first) = text.chars().next().filter(|c| "*&".contains(*c)) else {
            return Ok(text.into());
        };
        let end = text.find(['=', '<', '>', '!']).unwrap_or(text.len());
        let place = place_of(names, view, &text[1..end], true)?;
        Ok(format!(
            "{first}{}:{:o}{}",
            place.space,
            place.address,
            &text[end..]
        ))
    };
    let all: Result<Vec<String>, String> = text.split(',').map(one).collect();
    Ok(all?.join(","))
}

/// The form and the expression of a line that is `print`, `p` or `p/x`.
fn print(line: &str) -> Option<(Result<Format, String>, &str)> {
    let line = line.trim();
    let end = line.find([' ', '/']).unwrap_or(line.len());
    let (first, rest) = line.split_at(end);
    if !matches!(first, "p" | "print") {
        return None;
    }
    let Some(form) = rest.strip_prefix('/') else {
        return Some((Ok(Format::Usual), rest.trim()));
    };
    let (form, rest) = form.split_once(' ').unwrap_or((form, ""));
    Some((Format::parse(form), rest.trim()))
}

impl Kdb {
    /// `keys` gives the keys while the machine runs, if there is a terminal.
    pub fn connect(path: &Path, keys: Option<Keys>) -> Result<Self, String> {
        Ok(Self {
            link: Link::connect(path)?,
            names: Names::default(),
            source: Source::default(),
            keys,
            code: None,
            data: None,
            list: None,
            frame: 0,
            count: 0,
        })
    }

    fn look<T>(&self, f: impl FnOnce(&Moment, &View) -> T) -> Result<T, String> {
        self.link.look(f)
    }

    pub fn add_source(&mut self, directory: PathBuf) {
        self.source.add(directory);
    }

    /// `FILE[:MODE]`
    pub fn load_file(&mut self, file: &str) -> Result<String, String> {
        let mode = |m: &Mode| Some((file.strip_suffix(m.name())?.strip_suffix(':')?, *m));
        let found = Mode::ALL.iter().find_map(mode);
        let (path, mode) = found.unwrap_or((file, Mode::Kernel));
        self.load_names(path, mode)
    }

    /// The complete words of a line that a person typed. The emulator has more commands than the table.
    pub fn typed(&self, line: &str) -> Result<String, String> {
        if print(line).is_some() {
            return Ok(line.into());
        }
        let first = words(line)?.into_iter().next().unwrap_or_default();
        let known = |n: &str| n.starts_with(&first);
        let own =
            TABLE.nouns.iter().any(|n| known(n.0)) || TABLE.short.iter().any(|s| s.0 == first);
        if first == "emu" || !own {
            return Ok(line.into());
        }
        TABLE.expand(line)
    }

    /// Does a line, and gives its answer.
    pub fn command(&mut self, line: &str) -> Result<String, String> {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("emu ") {
            return self.emulator(rest);
        }
        if let Some((format, rest)) = print(line) {
            return self.print(format?, rest);
        }
        let call = match TABLE.parse(line) {
            Ok(Some(call)) => call,
            Ok(None) => return Ok(String::new()),
            Err(_) if !Self::own(line)? => return self.emulator(line),
            Err(e) => return Err(e),
        };
        match call.command {
            Command::Machine(Cmd::Emulator) => self.emulator(&TABLE.expand(line)?),
            Command::Machine(c) => self.own_command(c),
            Command::Quit => Ok(String::new()),
            _ => Ok(TABLE.help()),
        }
    }

    /// The fixed words at the start of a line are those of a command of the debugger.
    fn own(line: &str) -> Result<bool, String> {
        let words = words(line)?;
        if TABLE
            .short
            .iter()
            .any(|s| words.first().is_some_and(|w| w == s.0))
        {
            return Ok(true);
        }
        Ok(TABLE.commands.iter().any(|spec| {
            let fixed = spec.toks.iter().map_while(|t| match t {
                engine::command::Tok::Lit(l) => Some(*l),
                _ => None,
            });
            let fixed: Vec<&str> = fixed.collect();
            words.len() >= fixed.len() && words.iter().zip(&fixed).all(|(a, b)| a == b)
        }))
    }

    fn own_command(&mut self, command: Cmd) -> Result<String, String> {
        match command {
            Cmd::SymLoad(path, mode) => self.load_names(&path, mode),
            Cmd::SymShow => Ok(self.show_names()),
            Cmd::SymFind(text) => self.find_names(&text),
            Cmd::SymClear => {
                self.names.clear();
                Ok("no names".into())
            }
            Cmd::Source(directory) => {
                if !Path::new(&directory).is_dir() {
                    return Err(format!("{directory}: no directory"));
                }
                self.add_source(directory.into());
                Ok(String::new())
            }
            Cmd::List(at) => self.list(at.as_deref()),
            Cmd::Show => self.show(),
            Cmd::Calls(None) => self.calls(),
            Cmd::Calls(Some(pid)) => self.process_calls(pid),
            Cmd::Print => unreachable!("the caller has the line"),
            Cmd::Frame(n) => self.frame(n),
            Cmd::Processes => self.processes(),
            Cmd::Buffers => self.buffers(),
            Cmd::Disassemble(at, count) => self.disassemble(at.as_deref(), count),
            Cmd::Peek(at, count) => self.peek(at.as_deref(), count),
            Cmd::Pages(mode) => self.pages(mode),
            Cmd::Trace(count) => self.trace(count),
            Cmd::Break {
                at,
                condition,
                once,
            } => self.break_set(&at, condition.as_deref(), once),
            Cmd::Watch {
                at,
                flags,
                condition,
            } => self.watch_set(&at, flags, condition.as_deref()),
            Cmd::Halt => {
                self.link.send("cpu halt")?;
                self.place_text(false)
            }
            Cmd::Continue => self.go_on(),
            Cmd::Line { over, count } => self.step_lines(over, count),
            Cmd::Step(count) => {
                let text = self.link.text(&format!("cpu step {count}"))?;
                self.after_step(&text)
            }
            Cmd::Next => self.next(),
            Cmd::Finish => self.finish(),
            Cmd::Emulator => unreachable!("the caller has the line"),
        }
    }

    /// The answer of the emulator, with names.
    fn emulator(&self, line: &str) -> Result<String, String> {
        let text = self.link.text(line)?;
        self.named(text)
    }

    fn named(&self, text: String) -> Result<String, String> {
        if !text.contains("-i:") {
            return Ok(text);
        }
        self.look(|_, view| self.with_names(view, &text))
    }

    /// Puts names in the place of the addresses of code, which the emulator writes as `kernel-i:17110`.
    fn with_names(&self, view: &View, text: &str) -> String {
        let mut result = String::new();
        let mut rest = text;
        while let Some(at) = rest.find("-i:") {
            let start = rest[..at]
                .rfind(|c: char| !c.is_ascii_lowercase())
                .map_or(0, |n| n + 1);
            let digits = &rest[at + 3..];
            let end = digits
                .find(|c: char| !c.is_digit(8))
                .unwrap_or(digits.len());
            let name = Space::parse(&rest[start..at + 2], false)
                .ok()
                .and_then(|space| {
                    let Space::I(mode) = space else {
                        return None;
                    };
                    let address = u16::from_str_radix(&digits[..end], 8).ok()?;
                    self.names.of(mode)?;
                    Some(self.names.text(Place {
                        space,
                        overlay: self.names.overlay(view, mode, address),
                        address: address.into(),
                    }))
                });
            result += &rest[..start];
            match name {
                Some(name) => result += &name,
                None => result += &rest[start..at + 3 + end],
            }
            rest = &digits[end..];
        }
        result + rest
    }

    /// The name of a place, or its address with the space.
    fn label(&self, place: Place) -> String {
        let name = self.names.text(place);
        if name == format!("{:o}", place.address) {
            return address(place);
        }
        name
    }

    /// The function, the line of the source, and this line or the next instruction.
    fn place_text(&mut self, instruction: bool) -> Result<String, String> {
        let (count, name, line, code) = self.look(|moment, view| {
            let place = here(&self.names, view);
            let line = self.names.line(place);
            let code = self.names.instruction(view, place);
            (
                moment.count,
                self.label(place),
                line.map(|(file, n)| (file.to_string(), n)),
                format!(
                    "{:06o}  {}",
                    place.address,
                    code.map_or_else(|e| e, |c| c.0)
                ),
            )
        })?;
        (self.count, self.code, self.list, self.frame) = (count, None, None, 0);
        let mut text = name;
        let mut source = None;
        if let Some((file, n)) = &line {
            let _ = write!(text, "  {file}:{n}");
            source = self.source.line(file, *n).map(|l| format!("{n}\t{l}"));
        }
        let last = source.filter(|_| !instruction).unwrap_or(code);
        Ok(format!("{text}\n{last}"))
    }

    fn show(&mut self) -> Result<String, String> {
        let text = self.link.moment()?.text;
        // The last line is the next instruction without names.
        let lines: Vec<&str> = text.lines().take(3).collect();
        let text = self.named(lines.join("\n"))?;
        Ok(format!("{text}\n{}", self.place_text(false)?))
    }

    fn list(&mut self, at: Option<&str>) -> Result<String, String> {
        let next = self.list.clone();
        let (file, first) = match (at, next) {
            (None, Some(next)) => next,
            _ => {
                let found = self.look(|_, view| {
                    let place = place_of(&self.names, view, at.unwrap_or("."), false)?;
                    let line = self.names.line(place).map(|(f, n)| (f.to_string(), n));
                    line.ok_or_else(|| format!("{}: no line of the source", self.names.text(place)))
                });
                let (file, line) = found??;
                (file, line.saturating_sub(BEFORE).max(1))
            }
        };
        let lines = self
            .source
            .lines(&file)
            .ok_or_else(|| format!("{file}: not in a directory of the source: `source DIR`"))?;
        let numbered = (first..).zip(lines.iter().skip(usize::from(first) - 1));
        let mut text = format!("{file}\n");
        let mut last = first;
        for (n, line) in numbered.take(LIST.into()) {
            let _ = writeln!(text, "{n}\t{line}");
            last = n + 1;
        }
        if last == first {
            return Err(format!("{file}: the end"));
        }
        self.list = Some((file, last));
        Ok(text)
    }

    fn calls(&self) -> Result<String, String> {
        self.look(|_, view| self.calls_text(view))
    }

    fn calls_text(&self, view: &View) -> String {
        let names = &self.names;
        let named = names.of(view.mode()).is_some();
        let calls = names.calls(view);
        let mut text = String::new();
        for (n, call) in calls.iter().enumerate() {
            let place = call.place;
            let _ = writeln!(
                text,
                "#{n:<2} {:06o}  {}({}){}{}",
                place.address,
                names.text(place),
                self.arguments(view, call, n),
                overlay_text(place.overlay),
                self.line_of_call(call)
                    .map_or(String::new(), |l| format!("  {l}"))
            );
            if call.missing && named {
                text += match n + 1 == calls.len() {
                    true => "    the calls before this one are not known\n",
                    false => "    a call can be missing here\n",
                };
            }
        }
        if !named {
            text += "without names (`sym load`), only functions with a frame are here\n";
        }
        text
    }

    /// What the names in the function of call `n` are.
    fn scope<'a>(&'a self, view: &'a View<'a>, call: &Call, n: usize) -> Scope<'a> {
        let address = call.place.address.saturating_sub(call.waits.into());
        let place = Place {
            address,
            ..call.place
        };
        // An interrupt can stop another function at its start, but the registers are those of the first one.
        let starts = n == 0 && !call.waits && self.names.starts(place);
        Scope {
            names: &self.names,
            view,
            place,
            registers: starts.then(|| [0, 1].map(|n| view.cpu.registers()[n])),
            arguments: call.after,
            frame: call.frame,
        }
    }

    /// The arguments of a call. With the types of the program, they have names. Without them, their number comes from the code
    /// around the call.
    fn arguments(&self, view: &View, call: &Call, n: usize) -> String {
        let scope = self.scope(view, call, n);
        let known = scope.function().is_some() && call.after.is_some() && !call.missing;
        if !known {
            let numbers = call.arguments.iter().map(|a| format!("{a:o}"));
            return numbers.collect::<Vec<_>>().join(", ");
        }
        let arguments = scope.arguments_of_function().into_iter();
        let short = |v: Option<Value>| v.map_or("?".into(), |v| v.short(&scope));
        let arguments = arguments.map(|(name, value)| format!("{name}={}", short(value)));
        arguments.collect::<Vec<_>>().join(", ")
    }

    fn frame(&mut self, n: Option<u64>) -> Result<String, String> {
        let result = self.look(|moment, view| {
            let same = moment.count == self.count;
            let n = n.map_or(if same { self.frame } else { 0 }, |n| n as usize);
            let calls = self.names.calls(view);
            let call = calls
                .get(n)
                .ok_or_else(|| format!("frame: `bt` has the calls 0 to {}", calls.len() - 1))?;
            let line = self.line_of_call(call);
            let line = line.map_or(String::new(), |l| format!("  {l}"));
            let text = format!("#{n}  {}{line}", self.names.text(call.place));
            Ok::<_, String>((moment.count, n, text))
        });
        let (count, n, text) = result??;
        if count != self.count {
            (self.count, self.code, self.list) = (count, None, None);
        }
        self.frame = n;
        Ok(text)
    }

    fn print(&self, format: Format, text: &str) -> Result<String, String> {
        self.look(|moment, view| {
            let n = if moment.count == self.count {
                self.frame
            } else {
                0
            };
            let calls = self.names.calls(view);
            let call = calls.get(n).ok_or("there is no such call any more")?;
            let scope = self.scope(view, call, n);
            if !text.is_empty() {
                return Ok(scope.eval(text)?.text(&scope, format));
            }
            let variables = scope.variables();
            if variables.is_empty() {
                return Err("the variables of this function are not known".into());
            }
            let lines = variables.iter();
            let text =
                |v: &Option<Value>| v.as_ref().map_or("?".into(), |v| v.text(&scope, format));
            let lines = lines.map(|(name, v)| format!("{name} = {}\n", text(v)));
            Ok(lines.collect())
        })?
    }

    /// The line of a call is that of the JSR, not that of the instruction behind it.
    fn line_of_call(&self, call: &Call) -> Option<String> {
        let address = call.place.address.saturating_sub(call.waits.into());
        let place = Place {
            address,
            ..call.place
        };
        self.names.line(place).map(line_text)
    }

    fn disassemble(&mut self, at: Option<&str>, count: Option<u64>) -> Result<String, String> {
        let result = self.look(|moment, view| {
            let names = &self.names;
            let pc = here(names, view);
            let start = match (at, self.code.filter(|_| self.count == moment.count)) {
                (Some(text), _) => place_of(names, view, text, false)?,
                (None, Some(next)) => next,
                (None, None) => pc,
            };
            let mut place = start;
            let mut text = format!("{}:{}\n", start.space, overlay_text(start.overlay));
            let mut line = None;
            for _ in 0..count.unwrap_or(INSTRUCTIONS).min(MOST) {
                let (code, length) = match names.instruction(view, place) {
                    Ok(i) => i,
                    Err(e) => {
                        let _ = writeln!(text, "{e}");
                        break;
                    }
                };
                let new = names.line(place).map(line_text);
                if new != line {
                    let _ = writeln!(text, "{}:", new.as_deref().unwrap_or("no line"));
                    line = new;
                }
                let mark = if place == pc { '>' } else { ' ' };
                let name = names.text(place);
                let _ = writeln!(text, "{mark}{:06o}  {name:<24} {code}", place.address);
                place.address = (place.address + u32::from(length)) & 0o177_777;
            }
            Ok::<_, String>((text, place, moment.count))
        });
        let (text, place, count) = result??;
        (self.code, self.count) = (Some(place), count);
        Ok(text)
    }

    fn peek(&mut self, at: Option<&str>, count: Option<u64>) -> Result<String, String> {
        let result = self.look(|_, view| {
            let names = &self.names;
            let start = match (at, self.data) {
                (Some(text), _) => place_of(names, view, text, true)?,
                (None, Some(next)) => next,
                (None, None) => return Err("mem peek: give an address first".into()),
            };
            let mut place = Place {
                address: start.address & !1,
                ..start
            };
            let mut text = String::new();
            let mut left = count.unwrap_or(WORDS).min(MOST) as usize;
            while left > 0 {
                let line = place;
                let (mut row, mut bytes, mut end) = (String::new(), String::new(), None);
                for _ in 0..LINE.min(left) {
                    let word = match names.word(view, place) {
                        Ok(word) => word,
                        Err(e) => {
                            end = Some(e);
                            break;
                        }
                    };
                    let _ = write!(row, " {word:06o}");
                    bytes.extend(word.to_le_bytes().map(|b| match char::from(b & 0o177) {
                        c if c == ' ' || c.is_ascii_graphic() => c,
                        _ => '.',
                    }));
                    place.address += 2;
                    left -= 1;
                }
                if !row.is_empty() {
                    let name = names.text(line);
                    let number = name == format!("{:o}", line.address);
                    let _ = writeln!(
                        text,
                        "{}:{:06o}:{row:<56}  {bytes:<16}  {}",
                        line.space,
                        line.address,
                        if number { "" } else { &name }
                    );
                }
                if let Some(e) = end {
                    if text.is_empty() {
                        return Err(e);
                    }
                    let _ = writeln!(text, "{e}");
                    break;
                }
            }
            Ok((text, place))
        });
        let (text, place) = result??;
        self.data = Some(place);
        Ok(text)
    }

    fn pages(&self, mode: Option<Mode>) -> Result<String, String> {
        let mode_text = mode.map_or(String::new(), |m| format!(" {}", m.name()));
        let mut text = self.emulator(&format!("mmu show{mode_text}"))?;
        let overlay = self.look(|_, view| {
            let mode = mode.unwrap_or(view.mode());
            let first = self.names.of(mode)?.overlays?;
            Some((mode, first >> 13, self.names.overlay(view, mode, first)))
        })?;
        if let Some((mode, page, overlay)) = overlay {
            let _ = writeln!(
                text,
                "the overlay {overlay} is in {} from page {page} on",
                Space::I(mode)
            );
        }
        Ok(text)
    }

    fn trace(&self, count: Option<u64>) -> Result<String, String> {
        let reply = self
            .link
            .send(&format!("trace show {}", count.unwrap_or(TRACE)))?;
        let entries = reply["result"]["instructions"].as_array().cloned();
        self.look(|_, view| {
            let names = &self.names;
            let mut text = String::new();
            for e in entries.unwrap_or_default() {
                let field = |name: &str| e[name].as_str().unwrap_or_default().to_string();
                let number = |name: &str| u32::from_str_radix(&field(name), 8).ok();
                let (Ok(space), Some(address)) =
                    (Space::parse(&field("space"), false), number("address"))
                else {
                    continue;
                };
                let overlay = match (space, number("physical")) {
                    (Space::I(mode), Some(p)) => names.overlay_of(view, mode, address as u16, p),
                    _ => 0,
                };
                let place = Place {
                    space,
                    overlay,
                    address,
                };
                // The code can be out of the memory now.
                let code = names
                    .instruction(view, place)
                    .map_or(field("text"), |c| c.0);
                let _ = writeln!(
                    text,
                    "{}  {address:06o}  {:<24} {code}",
                    field("ps"),
                    names.text(place)
                );
            }
            text
        })
    }

    fn load_names(&mut self, path: &str, mode: Mode) -> Result<String, String> {
        let name = Path::new(path)
            .file_name()
            .map_or(path.into(), |n| n.to_string_lossy());
        let file = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let names = &mut self.names;
        let count = names
            .load(mode, &name, &file)
            .map_err(|e| format!("{path}: {e}"))?;
        // kb11cc -g
        let table = format!("{path}.kdbg");
        let lines = match std::fs::read(&table) {
            Ok(file) => names
                .load_lines(mode, &file)
                .map_err(|e| format!("{table}: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(format!("{table}: {e}")),
        };
        let more = match lines {
            Ok(0) => String::new(),
            Ok(n) => format!(", {n} lines"),
            Err(e) => format!("\nno lines: {e}"),
        };
        Ok(format!("{count} names for the {} mode{more}", mode.name()))
    }

    fn show_names(&self) -> String {
        let mut text = String::new();
        for (mode, file, symbols) in self.names.files() {
            let _ = writeln!(
                text,
                "{:<6}  {file}, {} names",
                mode.name(),
                symbols.count()
            );
        }
        if text.is_empty() {
            text = "no names: `sym load FILE`".into();
        }
        text
    }

    fn find_names(&self, part: &str) -> Result<String, String> {
        let mut text = String::new();
        for (mode, _, symbols) in self.names.files() {
            for (overlay, address, name) in symbols.search(part) {
                let space = if overlay.is_some() {
                    Space::I(mode)
                } else {
                    Space::D(mode)
                };
                let overlay = overlay_text(overlay.unwrap_or(0));
                let _ = writeln!(text, "{space}:{address:06o}  {name}{overlay}");
            }
        }
        if text.is_empty() {
            return Err(format!("no name has {part:?} in it"));
        }
        Ok(text)
    }
}
