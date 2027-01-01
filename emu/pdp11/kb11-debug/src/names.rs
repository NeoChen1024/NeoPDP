//! The names of the programs in the machine, and the places that they give.

use kb11_core_soft::disasm::disassemble;

use crate::lines::Lines;
use crate::symbols::Symbols;
use kb11_core_soft::view::{Mode, Space, View};

/// `JSR R5,csv` with a relative address is the first instruction of a function of C.
pub(crate) const CSV: u16 = 0o004567;

/// The names of the program in each mode, with the name of its file.
#[derive(Default)]
pub struct Names([Option<(String, Symbols)>; 3]);

/// An address of a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub space: Space,
    /// The overlay, or 0. It is not that of the page now, if the place is in a function that waits for a call.
    pub overlay: u16,
    pub address: u32,
}

impl Names {
    fn at(mode: Mode) -> usize {
        match mode {
            Mode::Kernel => 0,
            Mode::Super => 1,
            Mode::User => 2,
        }
    }

    /// The names of a file for a mode. The result is their number.
    pub fn load(&mut self, mode: Mode, name: &str, file: &[u8]) -> Result<usize, String> {
        let symbols = Symbols::read(file).ok_or("it is no executable file of 2.11BSD or Unix")?;
        let count = symbols.count();
        if count == 0 {
            return Err("the file has no names (`strip` removes them)".into());
        }
        self.0[Self::at(mode)] = Some((name.into(), symbols));
        Ok(count)
    }

    /// The lines of the source for the names of a mode, from another file. The result is their number.
    pub fn load_lines(&mut self, mode: Mode, file: &[u8]) -> Result<usize, String> {
        let program = self.0[Self::at(mode)].as_mut();
        let (_, symbols) = program.ok_or("no names are here: `sym load`")?;
        let (lines, types) = Lines::read(file, symbols)?;
        let count = lines.count();
        symbols.lines = Some(lines);
        symbols.set_types(types);
        Ok(count)
    }

    /// The line of the source of an instruction: its file and its number.
    pub fn line(&self, place: Place) -> Option<(&str, u16)> {
        let Space::I(mode) = place.space else {
            return None;
        };
        let lines = self.of(mode)?.lines.as_ref()?;
        lines.at(place.overlay, place.address as u16)
    }

    /// The words of the arguments that the function at a place got in R0 and R1.
    pub fn in_registers(&self, place: Place) -> u16 {
        let Space::I(mode) = place.space else {
            return 0;
        };
        let lines = self.of(mode).and_then(|s| s.lines.as_ref());
        lines.map_or(0, |l| l.in_registers(place.overlay, place.address as u16))
    }

    /// The place is the first instruction of a function.
    pub fn starts(&self, place: Place) -> bool {
        let Space::I(mode) = place.space else {
            return false;
        };
        let address = place.address as u16;
        let function = self
            .of(mode)
            .and_then(|s| s.function(place.overlay, address));
        function.is_some_and(|((_, start), _)| start == address)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The mode, the file and the names of each program.
    pub fn files(&self) -> impl Iterator<Item = (Mode, &str, &Symbols)> {
        let files = Mode::ALL.iter().zip(&self.0);
        files.filter_map(|(&mode, f)| f.as_ref().map(|(name, s)| (mode, name.as_str(), s)))
    }

    pub fn of(&self, mode: Mode) -> Option<&Symbols> {
        self.0[Self::at(mode)].as_ref().map(|f| &f.1)
    }

    /// The overlay that a mode has now, for an address in its overlays, or 0. The kernel has a table of the page addresses
    /// of its overlays. A program has the number in `__ovno`.
    pub fn overlay(&self, view: &View, mode: Mode, address: u16) -> u16 {
        let Some(symbols) = self.of(mode) else {
            return 0;
        };
        if symbols.overlays.is_none_or(|first| address < first) {
            return 0;
        }
        let word = |at: u16| view.word(Space::D(mode), at).ok();
        if mode == Mode::Kernel
            && let Some(table) = symbols.find_data("ova")
        {
            let page = view.page(mode, false, address).address;
            let same = |n: &u16| word(table.wrapping_add(2 * n)) == Some(page);
            if let Some(n) = (1..16).find(same) {
                return n;
            }
        }
        symbols.find_data("__ovno").and_then(word).unwrap_or(0)
    }

    /// The page address of an overlay of the kernel, which has all of them in the memory.
    fn overlay_page(&self, view: &View, mode: Mode, overlay: u16) -> Option<u16> {
        let symbols = self.of(mode).filter(|_| mode == Mode::Kernel)?;
        let table = symbols.find_data("ova")?;
        view.word(Space::D(mode), table.wrapping_add(2 * overlay))
            .ok()
    }

    /// What tells that the program has the overlay of a place, for an emulator without names: a comparison for `break set`.
    /// None: the place is in no overlay.
    pub fn overlay_condition(&self, view: &View, place: Place) -> Option<String> {
        let Space::I(mode) = place.space else {
            return None;
        };
        if place.overlay == 0 {
            return None;
        }
        if let Some(page) = self.overlay_page(view, mode, place.overlay) {
            let physical = 64 * u32::from(page) + (place.address & 0o17777);
            return Some(format!("&{}:{:o}={physical:o}", place.space, place.address));
        }
        let number = self.of(mode)?.find_data("__ovno")?;
        Some(format!(
            "*{}:{number:o}={:o}",
            Space::D(mode),
            place.overlay
        ))
    }

    /// The overlay of an address whose physical address is known, for example from a trace: the overlays can have changed since
    /// then. The text of a program is in one part of the memory, with its overlays one after the other (`kern_exec.c`).
    pub fn overlay_of(&self, view: &View, mode: Mode, address: u16, physical: u32) -> u16 {
        let symbols = self.of(mode);
        let Some((symbols, first)) = symbols.and_then(|s| Some((s, s.overlays?))) else {
            return 0;
        };
        let Some(offset) = address.checked_sub(first).map(u32::from) else {
            return 0;
        };
        let start = |n: u16| match self.overlay_page(view, mode, n) {
            Some(page) => Some(64 * u32::from(page)),
            None => Some(view.physical(Space::I(mode), 0).ok()? + symbols.start_of(n)?),
        };
        let same = |&n: &u16| start(n).is_some_and(|at| at + offset == physical);
        (1..16).find(same).unwrap_or(0)
    }

    /// The name of the function at a place.
    pub fn function(&self, place: Place) -> Option<&str> {
        let Space::I(mode) = place.space else {
            return None;
        };
        let function = self
            .of(mode)?
            .function(place.overlay, place.address as u16)?;
        Some(function.1)
    }

    /// The name of the function at a place, and the number of functions with the same name before it: static functions of
    /// different files can have one name.
    pub fn function_number(&self, place: Place) -> Option<(&str, usize)> {
        let Space::I(mode) = place.space else {
            return None;
        };
        let symbols = self.of(mode)?;
        let (start, name) = symbols.function(place.overlay, place.address as u16)?;
        Some((name, symbols.same_name(start, name)))
    }

    /// The text of a place: a name with an offset, or an octal number.
    pub fn text(&self, place: Place) -> String {
        let name = |start: u16, name: &str, address: u16| match address - start {
            0 => name.into(),
            offset => format!("{name}+{offset:o}"),
        };
        let address = place.address as u16;
        let found = match place.space {
            Space::Physical => None,
            Space::I(mode) => self.of(mode).and_then(|s| {
                let ((_, at), n) = s.function(place.overlay, address)?;
                Some(name(at, n, address))
            }),
            Space::D(mode) => self.of(mode).and_then(|s| {
                let (at, n) = s.data(address)?;
                Some(name(at, n, address))
            }),
        };
        found.unwrap_or_else(|| format!("{:o}", place.address))
    }

    /// The place of an argument: `[SPACE:]ADDRESS`, where the address is octal or a name, with `+OCTAL` behind it. Without a
    /// space, it is `mode`, or the program that has the name. `data` selects the D space of a mode. `FILE:LINE` is the first
    /// instruction of a line of the source.
    pub fn parse(&self, view: &View, text: &str, mode: Mode, data: bool) -> Result<Place, String> {
        if let Some((file, line)) = text.split_once(':')
            && let Ok(line) = line.parse()
        {
            for mode in [mode].into_iter().chain(Mode::ALL) {
                let lines = self.of(mode).and_then(|s| s.lines.as_ref());
                if let Some((overlay, address)) = lines.and_then(|l| l.find(file, line)) {
                    return Ok(Place {
                        space: Space::I(mode),
                        overlay,
                        address: address.into(),
                    });
                }
            }
            if Space::parse(file, data).is_err() {
                return Err(format!("{text:?}: no instruction has this line"));
            }
        }
        let (space, rest) = match text.split_once(':') {
            Some((space, rest)) => (Some(Space::parse(space, data)?), rest),
            None => (None, text),
        };
        let (base, offset) = match rest.split_once('+') {
            Some((base, offset)) => {
                let offset = u32::from_str_radix(offset, 8);
                (
                    base,
                    offset.map_err(|_| format!("{text:?}: an octal number after + expected"))?,
                )
            }
            None => (rest, 0),
        };
        if base.starts_with(|c: char| c.is_ascii_digit()) {
            let space = space.unwrap_or(if data { Space::D(mode) } else { Space::I(mode) });
            let last = space.last();
            let address = u32::from_str_radix(base, 8).ok().map(|a| a + offset);
            let address = address.filter(|&a| a <= last);
            let address = address
                .ok_or_else(|| format!("{text:?}: an octal address up to {last:o} expected"))?;
            let overlay = match space {
                Space::I(mode) => self.overlay(view, mode, address as u16),
                _ => 0,
            };
            return Ok(Place {
                space,
                overlay,
                address,
            });
        }
        let modes = match space {
            Some(Space::I(mode) | Space::D(mode)) => vec![mode],
            Some(Space::Physical) => {
                return Err(format!("{text:?}: a physical address has no name"));
            }
            None => [mode].into_iter().chain(Mode::ALL).collect(),
        };
        for mode in modes {
            let Some(symbols) = self.of(mode) else {
                continue;
            };
            let code = symbols
                .find(base)
                .map(|(overlay, at)| (Space::I(mode), overlay, at));
            let known = symbols.find_data(base).map(|at| (Space::D(mode), 0, at));
            let found = if data { known.or(code) } else { code.or(known) };
            if let Some((space, overlay, at)) = found {
                let address = u32::from(at) + offset;
                return Ok(Place {
                    space,
                    overlay,
                    address: address & 0o177_777,
                });
            }
        }
        Err(if self.files().next().is_none() {
            format!("{text:?}: no names are here: `sym load`")
        } else {
            format!("{text:?}: no such name")
        })
    }

    /// The word at a place.
    pub fn word(&self, view: &View, place: Place) -> Result<u16, String> {
        let Space::I(mode) = place.space else {
            let physical = match place.space {
                Space::Physical => place.address,
                space => view.physical(space, place.address as u16)?,
            };
            return view.word_at(physical);
        };
        self.code(view, mode, place.overlay)(place.address as u16)
    }

    /// Reads the code of an overlay, or that which is always there. The kernel has all its overlays in the memory, and the file
    /// of the names has those of a program.
    pub(crate) fn code<'a>(
        &'a self,
        view: &'a View,
        mode: Mode,
        overlay: u16,
    ) -> impl Fn(u16) -> Result<u16, String> + 'a {
        let symbols = self.of(mode);
        let first = symbols.and_then(|s| s.overlays).unwrap_or(0);
        let here = overlay == 0 || overlay == self.overlay(view, mode, first);
        let page = self.overlay_page(view, mode, overlay);
        move |address| match page {
            _ if here || address < first => view.word(Space::I(mode), address),
            Some(page) => view.word_at(64 * u32::from(page) + u32::from(address & 0o17777)),
            None => symbols
                .and_then(|s| s.code(overlay, address))
                .ok_or_else(|| format!("overlay {overlay} is not in the memory")),
        }
    }

    /// The place in a function of C at which its frame is ready, if `place` is its start. The first instruction calls `csv`. A
    /// call from another overlay does not do this instruction: its thunk calls `csv` and goes to the next one.
    /// The file of the names has this instruction: the program can be out of the memory now.
    pub fn after_csv(&self, place: Place) -> Place {
        let framed = match place.space {
            Space::I(mode) => {
                let address = place.address as u16;
                self.of(mode)
                    .is_some_and(|s| s.code(place.overlay, address) == Some(CSV))
            }
            _ => false,
        };
        Place {
            address: place.address + if framed { 4 } else { 0 },
            ..place
        }
    }

    /// The instruction at a place, and its length in bytes.
    pub fn instruction(&self, view: &View, place: Place) -> Result<(String, u16), String> {
        let word = |k| {
            self.word(
                view,
                Place {
                    address: place.address + k,
                    ..place
                },
            )
        };
        let first = word(0)?;
        // The words behind it are only a part of it for some instructions.
        let words = [first, word(2).unwrap_or(0), word(4).unwrap_or(0)];
        let Space::I(mode) = place.space else {
            return Ok(disassemble(words, place.address as u16, &|a| {
                format!("{a:o}")
            }));
        };
        // An operand can be an address of the data or of the code. The start of a function, and the places in this one, are
        // of the code. All others are of the data.
        let code = |a: u16| Place {
            space: place.space,
            overlay: place.overlay,
            address: a.into(),
        };
        let own = |a: u16| {
            self.of(mode)
                .and_then(|s| s.function(place.overlay, a))
                .map(|f| f.0)
        };
        let here = own(place.address as u16);
        let thunk = |a: u16| self.of(mode).and_then(|s| s.thunk(a));
        let name = |a: u16| match own(a) {
            _ if let Some(function) = thunk(a) => function.into(),
            Some(start) if start.1 == a || Some(start) == here => self.text(code(a)),
            _ => self.text(Place {
                space: Space::D(mode),
                overlay: 0,
                address: a.into(),
            }),
        };
        Ok(disassemble(words, place.address as u16, &name))
    }
}
