//! The depth of the stack at an instruction, from the code of its function.
//!
//! In the code of a compiler, each instruction changes SP by a constant, and all ways to an instruction give the same depth.
//! So the return address has a known place in the stack, also if the function has no frame. Code in assembly can do other
//! things. Its depth can be unknown or wrong here: `calls` looks for a call before each return address.

use std::collections::HashMap;

use kb11_core_soft::disasm::info;
use kb11_core_soft::instructions::{Format, Op};

use crate::names::{CSV, Names, Place};
use kb11_core_soft::view::{Mode, Space, View};

const SP: u16 = 6;
const PC: u16 = 7;
/// `csv` saves R5, the overlay and R4 to R2, and leaves a word for the arguments of the next call.
const FRAME: u16 = 12;
/// No `switch` has more cases.
const CASES: u16 = 1000;

/// The distance from SP and from R5 up to the return address, if it is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Depth {
    pub sp: Option<u16>,
    pub r5: Option<u16>,
    /// R5 is still that of the caller.
    pub kept: bool,
    /// The integers of the floating point instructions have 32 bits (`SETL`).
    long: bool,
}

/// The function of an instruction, and the stack before this instruction.
#[derive(Debug, Default)]
pub(crate) struct Frame {
    pub depth: Depth,
    /// R5 is below the return address, and the overlay of the caller below R5, as soon as the stack has them.
    pub linked: bool,
}

enum Operand {
    Register(u16),
    Number(u16),
    Address(u16),
    /// `@TABLE(R)`: the address comes from a table.
    Table(u16),
    Other,
}

impl Depth {
    /// Only the distance from SP is known.
    pub fn from_sp(sp: Option<u16>) -> Self {
        Self {
            sp,
            ..Self::default()
        }
    }

    fn register(&mut self, r: u16) -> Option<&mut Option<u16>> {
        match r {
            5 => Some(&mut self.r5),
            SP => Some(&mut self.sp),
            _ => None,
        }
    }

    fn get(&mut self, r: u16) -> Option<u16> {
        self.register(r).and_then(|d| *d)
    }

    fn set(&mut self, r: u16, distance: Option<u16>) {
        self.kept &= r != 5;
        if let Some(d) = self.register(r) {
            *d = distance;
        }
    }

    /// The register gets a higher value, so the return address is nearer. Some functions in assembly take it from the
    /// stack: then its place is not known.
    fn add(&mut self, r: u16, n: u16) {
        let distance = self
            .get(r)
            .and_then(|d| d.checked_add_signed((n as i16).wrapping_neg()));
        self.set(r, distance);
    }
}

/// An instruction. `after` goes over its words.
struct Instruction<'a> {
    code: &'a dyn Fn(u16) -> Option<u16>,
    after: u16,
    depth: Depth,
}

impl Instruction<'_> {
    fn word(&mut self) -> u16 {
        let word = (self.code)(self.after).unwrap_or(0);
        self.after = self.after.wrapping_add(2);
        word
    }

    fn operand(&mut self, spec: u16, size: u16) -> Operand {
        let (mode, r) = (spec >> 3 & 7, spec & 7);
        match (mode, r) {
            (0, _) => Operand::Register(r),
            (2, PC) => Operand::Number(self.word()),
            (3, PC) => Operand::Address(self.word()),
            (6, PC) => {
                let distance = self.word();
                Operand::Address(self.after.wrapping_add(distance))
            }
            (7, PC) | (6, _) => {
                self.word();
                Operand::Other
            }
            (7, _) => Operand::Table(self.word()),
            (2..=5, _) => {
                // A register that points to an address changes by 2, and SP also for a byte.
                let n = match (mode & 1, r) {
                    (1, _) => 2,
                    (_, SP) => size.max(2),
                    _ => size,
                };
                self.depth
                    .add(r, if mode < 4 { n } else { n.wrapping_neg() });
                Operand::Other
            }
            _ => Operand::Other,
        }
    }

    /// The instruction writes an operand, and the new value is not known here.
    fn writes(&mut self, to: &Operand) {
        if let Operand::Register(r) = to {
            self.depth.set(*r, None);
        }
    }

    /// Does the instruction, and calls `next` for each address that can follow. `table` gives the addresses in a table.
    fn step(
        &mut self,
        start: bool,
        table: &dyn Fn(u16) -> Vec<u16>,
        next: &mut dyn FnMut(u16, Depth),
    ) {
        let word = self.word();
        let Some(info) = info(word) else { return };
        let op = info.op;
        let r = word >> 6 & 7;
        match info.format {
            Format::Branch | Format::Rnn => {
                let words = match info.format {
                    Format::Branch => (word as i8).into(),
                    _ => -((word & 0o77) as i16),
                };
                next(self.after.wrapping_add_signed(2 * words), self.depth);
                if op == Op::Br {
                    return;
                }
            }
            Format::Rdd if op == Op::Jsr => {
                let function = self.operand(word, 2);
                match (r, function) {
                    (PC, _) => {}
                    // `csv` returns to this function with the frame.
                    (5, Operand::Address(_)) if start => {
                        self.depth.set(5, self.depth.sp.map(|d| d.wrapping_add(2)));
                        self.depth.add(SP, FRAME.wrapping_neg());
                    }
                    _ => return,
                }
            }
            Format::Rdd => {
                let to = self.operand(word, 2);
                self.writes(&to);
            }
            Format::Rss => {
                self.operand(word, 2);
                self.depth.set(r, None);
                if op != Op::Ash {
                    self.depth.set(r | 1, None);
                }
            }
            Format::Ssdd => {
                let size = if word >> 15 != 0 && op != Op::Sub {
                    1
                } else {
                    2
                };
                let from = self.operand(word >> 6, size);
                let to = self.operand(word, size);
                match (op, from, to) {
                    (Op::Cmp | Op::Cmpb | Op::Bit | Op::Bitb, ..) => {}
                    (Op::Mov, Operand::Register(from), Operand::Register(to)) => {
                        let distance = self.depth.get(from);
                        self.depth.set(to, distance);
                    }
                    (Op::Add, Operand::Number(n), Operand::Register(to)) => self.depth.add(to, n),
                    (Op::Sub, Operand::Number(n), Operand::Register(to)) => {
                        self.depth.add(to, n.wrapping_neg())
                    }
                    (_, _, to) => self.writes(&to),
                }
            }
            Format::Dd => {
                let size = match op {
                    Op::Stst => 4,
                    Op::Mfpd | Op::Mtpd => 2,
                    _ if word >> 12 == 0o10 => 1,
                    _ => 2,
                };
                if matches!(op, Op::Mtpi | Op::Mtpd) {
                    self.depth.add(SP, 2);
                }
                let to = self.operand(word, size);
                match op {
                    Op::Jmp => {
                        match to {
                            Operand::Address(a) => next(a, self.depth),
                            Operand::Table(t) => {
                                table(t).into_iter().for_each(|a| next(a, self.depth))
                            }
                            _ => {}
                        }
                        return;
                    }
                    Op::Mfpi | Op::Mfpd => self.depth.add(SP, 2u16.wrapping_neg()),
                    // The SP of the other mode
                    Op::Mtpi | Op::Mtpd if matches!(to, Operand::Register(SP)) => {}
                    Op::Tst | Op::Tstb | Op::Ldfps => {}
                    _ => self.writes(&to),
                }
            }
            // The mode 0 is an accumulator here. The code of 2.11BSD has double precision.
            Format::Fop | Format::Acfop => {
                self.operand(
                    word,
                    if matches!(op, Op::Stcfd | Op::Ldcdf) {
                        4
                    } else {
                        8
                    },
                );
            }
            Format::Acdd => {
                let long = matches!(op, Op::Stcfi | Op::Ldcif) && self.depth.long;
                let to = self.operand(word, if long { 4 } else { 2 });
                if matches!(op, Op::Stcfi | Op::Stexp) {
                    self.writes(&to);
                }
            }
            Format::R | Format::Nn => return,
            Format::None | Format::Cc | Format::N | Format::Code => match op {
                Op::Halt | Op::Rti | Op::Rtt => return,
                Op::Setl => self.depth.long = true,
                Op::Seti => self.depth.long = false,
                _ => {}
            },
        }
        next(self.after, self.depth);
    }
}

/// The stack at the first instruction of the code with this name.
fn entry(mode: Mode, name: &str) -> Depth {
    let (sp, r5) = match name {
        // A function jumps to it, with its frame.
        "cret" => (None, Some(2)),
        // `JSR R5,csv` puts R5 on the stack, and `JSR R0,call`, the entry of an interrupt, R0.
        "csv" => (Some(2), None),
        "call" | "call1" if mode == Mode::Kernel => (Some(2), None),
        _ if name.starts_with("ovhndlr") => (Some(2), None),
        _ => (Some(0), None),
    };
    Depth {
        sp,
        r5,
        kept: true,
        long: false,
    }
}

/// What two ways to an instruction have in common.
fn both(a: Depth, b: Depth) -> Depth {
    let same = |a, b| if a == b { a } else { None };
    Depth {
        sp: same(a.sp, b.sp),
        r5: same(a.r5, b.r5),
        kept: a.kept && b.kept,
        ..a
    }
}

impl Names {
    /// The stack at a place, or None if the place is in no function with a name.
    pub(crate) fn frame(&self, view: &View, place: Place) -> Option<Frame> {
        let Space::I(mode) = place.space else {
            return None;
        };
        let here = place.address as u16;
        let symbols = self.of(mode)?;
        let ((overlay, start), name) = symbols.function(place.overlay, here)?;
        let own = start..=symbols.last(overlay, start);
        let read = self.code(view, mode, overlay);
        let code = |a: u16| own.contains(&a).then(|| read(a).ok()).flatten();
        let table = |at: u16| {
            let entry = |n: u16| view.word(Space::D(mode), at.wrapping_add(2 * n)).ok();
            (0..CASES)
                .map_while(entry)
                .take_while(|a| a & 1 == 0 && own.contains(a))
                .collect()
        };
        let mut depths = HashMap::from([(start, entry(mode, name))]);
        let mut todo = vec![start];
        while let Some(at) = todo.pop() {
            let mut instruction = Instruction {
                code: &code,
                after: at,
                depth: depths[&at],
            };
            instruction.step(at == start, &table, &mut |to, depth| {
                if to & 1 != 0 || !own.contains(&to) {
                    return;
                }
                let old = depths.get(&to).copied();
                let new = old.map_or(depth, |old| both(old, depth));
                if old != Some(new) {
                    depths.insert(to, new);
                    todo.push(to);
                }
            });
        }
        let framed = code(start) == Some(CSV);
        // No way to the instruction was found. After `csv`, R5 points to the frame in all functions of C.
        let unknown = Depth {
            r5: (framed && here >= start + 4).then_some(2),
            ..Depth::default()
        };
        Some(Frame {
            depth: depths.get(&here).copied().unwrap_or(unknown),
            linked: framed || name == "csv" || name == "cret" || name.starts_with("ovhndlr"),
        })
    }
}
