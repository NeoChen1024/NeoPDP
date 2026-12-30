//! The stops of the debugger: breakpoints, watchpoints, and the end of `cpu next`, `cpu finish` and `cpu stop-at`
//! (docs/pdp11/debugger.md, "Stops"). The guest does not see them.

use std::fmt;

use kb11_debug::{Mode, Names, Place, Space, View};
use kb11_machine::{Cpu, Memory, Observer, Time};

/// The left side of a condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Register(usize),
    Ps,
    /// How often the program came to this stop.
    Count,
    /// The word at a place.
    Word(Place),
}

/// A condition of a stop, for example `r0=5` or `*nproc>=12`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    left: Value,
    /// The results of a comparison of the left and the right side that are good.
    good: &'static [std::cmp::Ordering],
    right: u64,
    text: String,
}

impl Condition {
    pub fn parse(names: &Names, view: &View, text: &str) -> Result<Self, String> {
        use std::cmp::Ordering::{Equal, Greater, Less};
        let operators: [(&str, &[std::cmp::Ordering]); 6] = [
            ("!=", &[Less, Greater]),
            ("<=", &[Less, Equal]),
            (">=", &[Greater, Equal]),
            ("=", &[Equal]),
            ("<", &[Less]),
            (">", &[Greater]),
        ];
        let split = operators
            .iter()
            .find_map(|(o, good)| Some((text.split_once(o)?, *good)));
        let Some(((left, right), good)) = split else {
            return Err(format!(
                "{text:?}: a condition as r0=5 expected, with = != < <= > or >="
            ));
        };
        let left = match left {
            "count" => Value::Count,
            "ps" => Value::Ps,
            "sp" => Value::Register(6),
            "r0" | "r1" | "r2" | "r3" | "r4" | "r5" => {
                Value::Register(usize::from(left.as_bytes()[1] - b'0'))
            }
            _ => match left.strip_prefix('*') {
                Some(place) => Value::Word(names.parse(view, place, view.mode(), true)?),
                None => {
                    return Err(format!(
                        "{left:?}: r0 to r5, sp, ps, count or *WHERE expected"
                    ));
                }
            },
        };
        // As in MACRO-11, a point at the end makes a number decimal.
        let number = match right.strip_suffix('.') {
            Some(decimal) => decimal.parse().ok(),
            None => u64::from_str_radix(right, 8).ok(),
        };
        let right = number.ok_or_else(|| {
            format!("{right:?}: an octal number, or a decimal one as 10. expected")
        })?;
        let text = text.into();
        Ok(Self {
            left,
            good,
            right,
            text,
        })
    }

    fn holds(&self, names: &Names, view: &View, count: u64) -> bool {
        let left = match self.left {
            Value::Register(n) => view.cpu.registers()[n].into(),
            Value::Ps => view.cpu.ps().into(),
            Value::Count => count,
            Value::Word(place) => match names.word(view, place) {
                Ok(word) => word.into(),
                Err(_) => return false,
            },
        };
        self.good.contains(&left.cmp(&self.right))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// Before the instruction at a place.
    Break(Place),
    /// After a reference to a word of the memory or a device, at an even physical address.
    Watch {
        address: u32,
        read: bool,
        write: bool,
    },
}

pub struct Stop {
    pub number: u64,
    pub what: What,
    /// The place as the operator gave it.
    pub name: String,
    pub condition: Option<Condition>,
    /// How often the program came to it.
    pub count: u64,
    /// The watched word after the last step: a device can change it.
    word: Option<u16>,
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}: ", self.number)?;
        match self.what {
            What::Break(_) => write!(f, "before {}", self.name)?,
            What::Watch {
                address,
                read,
                write,
            } => {
                let kind = match (read, write) {
                    (true, false) => "reads",
                    (false, true) => "writes",
                    _ => "reads and writes",
                };
                write!(f, "{kind} of {} (phys:{address:o})", self.name)?;
            }
        }
        match &self.condition {
            Some(c) => write!(f, " if {}", c.text),
            None => Ok(()),
        }
    }
}

/// The place behind a call, for `cpu next` and `cpu finish`.
#[derive(Clone, Copy, Debug)]
struct Return {
    place: Place,
    /// The stack at the call, and its physical address. A call of the same function by itself has a lower one, and another
    /// process has another memory.
    stack: (u16, Option<u32>),
}

#[derive(Default)]
pub struct Stops {
    list: Vec<Stop>,
    last: u64,
    /// The time of `cpu stop-at`.
    at: Option<Time>,
    back: Option<Return>,
    /// The machine stopped for the debugger, and not for the guest or `cpu halt`.
    pub stopped: bool,
    /// The machine stopped between a trap and the first instruction of its handler ([`kb11_machine::Machine::step_observed`]).
    pub split: bool,
    /// The time of the last stop before an instruction: it does not stop there again.
    skip: Option<Time>,
}

fn same_place(names: &Names, view: &View, place: Place) -> bool {
    let (mode, pc) = (view.mode(), view.cpu.registers()[7]);
    match place.space {
        Space::Physical => view.physical(Space::I(mode), pc) == Ok(place.address),
        Space::I(own) | Space::D(own) => {
            place.address == u32::from(pc)
                && own == mode
                && (place.overlay == 0 || names.overlay(view, mode, pc) == place.overlay)
        }
    }
}

impl Stops {
    /// The run needs the observer.
    pub fn on(&self) -> bool {
        self.split || self.at.is_some() || self.back.is_some() || !self.list.is_empty()
    }

    pub fn add(&mut self, what: What, name: String, condition: Option<Condition>) -> &Stop {
        self.last += 1;
        self.list.push(Stop {
            number: self.last,
            what,
            name,
            condition,
            count: 0,
            word: None,
        });
        self.list.last().expect("it is not empty")
    }

    /// Removes a stop of one kind, or all of them. The result is their number.
    pub fn clear(&mut self, watch: bool, number: Option<u64>) -> usize {
        let before = self.list.len();
        self.list.retain(|s| {
            matches!(s.what, What::Watch { .. }) != watch || number.is_some_and(|n| n != s.number)
        });
        before - self.list.len()
    }

    pub fn list(&self, watch: bool) -> impl Iterator<Item = &Stop> {
        self.list
            .iter()
            .filter(move |s| matches!(s.what, What::Watch { .. }) == watch)
    }

    pub fn stop_at(&mut self, time: Option<Time>) {
        self.at = time;
    }

    /// Stop at `place` if the stack is at `sp` or above.
    pub fn stop_after_call(&mut self, view: &View, place: Place, sp: u16) {
        let physical = view.physical(Space::D(view.mode()), sp).ok();
        self.back = Some(Return {
            place,
            stack: (sp, physical),
        });
    }

    /// The machine starts from another place, or the operator stopped it.
    pub fn forget_run(&mut self) {
        (self.back, self.split, self.stopped, self.skip) = (None, false, false, None);
    }

    fn stop(&mut self, why: String) -> String {
        self.stopped = true;
        self.back = None;
        why
    }

    /// One step. Err: why it stopped.
    pub fn step(
        &mut self,
        m: &mut kb11_machine::Machine,
        names: &Names,
        until: Time,
    ) -> Result<kb11_machine::State, String> {
        let time = m.time();
        if !self.split && self.at.is_some_and(|at| at <= time) {
            self.at = None;
            return Err(self.stop(format!("{time} instructions")));
        }
        self.stopped = false;
        let until = self.at.map_or(until, |at| until.min(at)).max(time + 1);
        let mut split = std::mem::take(&mut self.split);
        let memory = |m: &kb11_machine::Machine, address| m.bus.memory.peek(address);
        for s in &mut self.list {
            if let What::Watch { address, .. } = s.what {
                s.word = memory(m, address);
            }
        }
        let mut look = Look {
            stops: &mut *self,
            names,
            time,
            why: None,
            seen: Vec::new(),
        };
        let pc = m.cpu.registers()[7];
        let mode = Mode::of(m.cpu.ps());
        let state = m.step_observed(until, &mut split, &mut look);
        let Look { why, seen, .. } = look;
        self.split = split;
        let Some(state) = state else {
            self.skip = (!split).then_some(time);
            return Err(self.stop(why.expect("the observer stopped it")));
        };
        self.skip = None;
        let peek = |address| memory(m, address);
        let view = View {
            cpu: &m.cpu,
            memory: &peek,
        };
        let mut why = None;
        for s in &mut self.list {
            let What::Watch {
                address,
                read,
                write,
            } = s.what
            else {
                continue;
            };
            let program = seen
                .iter()
                .find(|r| r.0 == address && (r.1 && write || !r.1 && read));
            let device = write && !seen.contains(&(address, true)) && memory(m, address) != s.word;
            if program.is_none() && !device {
                continue;
            }
            s.count += 1;
            if s.condition
                .as_ref()
                .is_none_or(|c| c.holds(names, &view, s.count))
            {
                let place = Place {
                    space: Space::I(mode),
                    overlay: names.overlay(&view, mode, pc),
                    address: pc.into(),
                };
                let how = match program {
                    Some((_, true)) => format!("written at {}", names.text(place)),
                    Some(_) => format!("read at {}", names.text(place)),
                    None => "written by a device".into(),
                };
                why.get_or_insert(format!("watchpoint {}: {} {how}", s.number, s.name));
            }
        }
        match why {
            Some(why) => Err(self.stop(why)),
            None => Ok(state),
        }
    }
}

/// The observer of one step.
struct Look<'a> {
    stops: &'a mut Stops,
    names: &'a Names,
    time: Time,
    /// Why it stopped before an instruction.
    why: Option<String>,
    /// The watched references of the instruction: the address, and true for a write.
    seen: Vec<(u32, bool)>,
}

impl Observer for Look<'_> {
    fn before(&mut self, cpu: &Cpu, memory: &Memory) -> bool {
        // Only the first look of this step: the next one can be at the handler of an interrupt.
        if self.stops.skip.take() == Some(self.time) {
            return false;
        }
        let peek = |address| memory.peek(address);
        let view = View { cpu, memory: &peek };
        for s in &mut self.stops.list {
            let What::Break(place) = s.what else {
                continue;
            };
            if same_place(self.names, &view, place) {
                s.count += 1;
                if s.condition
                    .as_ref()
                    .is_none_or(|c| c.holds(self.names, &view, s.count))
                {
                    self.why
                        .get_or_insert(format!("breakpoint {}: {}", s.number, s.name));
                }
            }
        }
        if let Some(Return {
            place,
            stack: (sp, physical),
        }) = self.stops.back
            && same_place(self.names, &view, place)
            && view.cpu.registers()[6] >= sp
            && view.physical(Space::D(view.mode()), sp).ok() == physical
        {
            self.why.get_or_insert("the call returned".into());
        }
        self.why.is_some()
    }

    fn reference(&mut self, address: u32, write: bool) {
        let address = address & !1;
        let watched = |s: &Stop| matches!(s.what, What::Watch { address: a, .. } if a == address);
        if self.stops.list.iter().any(watched) {
            self.seen.push((address, write));
        }
    }
}
