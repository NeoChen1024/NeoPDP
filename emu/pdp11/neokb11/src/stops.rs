//! The stops of the debugger: breakpoints, watchpoints, and the end of `cpu next` and `cpu stop-at`
//! (docs/pdp11/debugger.md, "Stops"). The guest does not see them.

use std::cmp::Ordering::{self, Equal, Greater, Less};
use std::collections::VecDeque;
use std::fmt;

use kb11_core_pl::{Marks, Watch};
use kb11_core_soft::view::{Mode, Space, View};
use kb11_machine::{Cpu, Memory, Observer, State, Time};

use crate::debug::Place;
use crate::processor::Processor;

/// The left side of a condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Register(usize),
    Ps,
    /// How often the program came to this stop.
    Count,
    /// The word at a place.
    Word(Place),
    /// The physical address of a place.
    Physical(Place),
}

/// The results of a comparison of the left and the right side that are good.
type Good = &'static [Ordering];

const OPERATORS: [(&str, Good); 6] = [
    ("!=", &[Less, Greater]),
    ("<=", &[Less, Equal]),
    (">=", &[Greater, Equal]),
    ("=", &[Equal]),
    ("<", &[Less]),
    (">", &[Greater]),
];

/// A condition of a stop, for example `r0=5` or `*kd:1200>=12,sp<1000`. All of its comparisons must be true.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    comparisons: Vec<(Value, Good, u64)>,
    text: String,
}

impl Condition {
    pub fn parse(text: &str, mode: Mode) -> Result<Self, String> {
        let comparisons = text.split(',').map(|t| Self::comparison(t, mode));
        Ok(Self {
            comparisons: comparisons.collect::<Result<_, _>>()?,
            text: text.into(),
        })
    }

    fn comparison(text: &str, mode: Mode) -> Result<(Value, Good, u64), String> {
        let split = OPERATORS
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
            _ => match (left.strip_prefix('*'), left.strip_prefix('&')) {
                (Some(place), _) => Value::Word(Place::parse(place, mode, true)?),
                (_, Some(place)) => Value::Physical(Place::parse(place, mode, true)?),
                _ => {
                    return Err(format!(
                        "{left:?}: r0 to r5, sp, ps, count, *WHERE or &WHERE expected"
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
        Ok((left, good, right))
    }

    /// All comparisons are true. Without a count, those of `count` are left out.
    fn holds(&self, view: &View, count: Option<u64>) -> bool {
        self.comparisons.iter().all(|(left, good, right)| {
            let left = match *left {
                Value::Register(n) => Some(view.cpu.registers()[n].into()),
                Value::Ps => Some(view.cpu.ps().into()),
                Value::Count => match count {
                    Some(count) => Some(count),
                    None => return true,
                },
                Value::Word(place) => place.word(view).ok().map(u64::from),
                Value::Physical(place) => place.physical(view).ok().map(u64::from),
            };
            left.is_some_and(|left| good.contains(&left.cmp(right)))
        })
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
    pub place: Place,
    pub condition: Option<Condition>,
    /// What a message has in the place of the address and the condition, from a debugger that knows names.
    pub label: Option<String>,
    /// How often the program came to it with a condition that is true, apart from the count in it.
    pub count: u64,
    pub on: bool,
    /// It goes away when it stops the machine.
    pub once: bool,
    /// The watched word after the last step: a device can change it.
    word: Option<u16>,
    /// It stopped the machine.
    reached: bool,
}

impl Stop {
    /// A stop of one kind, with this number if there is one.
    fn is(&self, watch: bool, number: Option<u64>) -> bool {
        matches!(self.what, What::Watch { .. }) == watch && number.is_none_or(|n| n == self.number)
    }

    /// The program came to this place or this word: true if the machine stops. A debugger with names can tell only in the
    /// condition that the place is in another overlay now, so the count has only the times at which the rest of it is true.
    fn stops(&mut self, view: &View) -> bool {
        let holds = |count| self.condition.as_ref().is_none_or(|c| c.holds(view, count));
        if !holds(None) {
            return false;
        }
        let count = self.count + 1;
        let stops = holds(Some(count));
        self.count = count;
        stops
    }

    fn name(&self) -> String {
        let label = self.label.clone();
        label.unwrap_or_else(|| self.place.to_string())
    }
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}: ", self.number)?;
        match self.what {
            What::Break(_) => write!(f, "before {}", self.name())?,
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
                write!(f, "{kind} of {} (phys:{address:o})", self.name())?;
            }
        }
        if let Some(c) = self.condition.as_ref().filter(|_| self.label.is_none()) {
            write!(f, " if {}", c.text)?;
        }
        if self.once {
            f.write_str(", once")?;
        }
        Ok(())
    }
}

/// The place behind a call, for `cpu next`.
#[derive(Clone, Copy, Debug)]
struct Return {
    place: Place,
    /// The stack at the call, and its physical address. A call of the same function by itself has a lower one, and another
    /// process has another memory. None: the call can leave data on the stack.
    stack: Option<(u16, Option<u32>)>,
}

#[derive(Default)]
pub struct Stops {
    list: Vec<Stop>,
    /// The time of `cpu stop-at`.
    at: Option<Time>,
    back: Option<Return>,
    /// The machine stopped for the debugger, and not for the guest or `cpu halt`.
    pub stopped: bool,
    /// The machine stopped between a trap and the first instruction of its handler ([`kb11_machine::Machine::step_observed`]).
    pub split: bool,
    /// The time of the last stop before an instruction: it does not stop there again.
    skip: Option<Time>,
    /// The last instructions of the software processor, if `trace on` was given.
    pub trace: Option<VecDeque<Entry>>,
}

/// An instruction of the trace: the PS at its start, and its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub ps: u16,
    pub place: Place,
    pub physical: Option<u32>,
}

impl Entry {
    pub fn new(view: &View, mode: Mode, pc: u16, ps: u16) -> Self {
        let place = Place {
            space: Space::I(mode),
            address: pc.into(),
        };
        Self {
            ps,
            place,
            physical: place.physical(view).ok(),
        }
    }
}

/// The entries of the trace.
const ENTRIES: usize = 4096;

fn same_place(view: &View, place: Place) -> bool {
    let (mode, pc) = (view.mode(), view.cpu.registers()[7]);
    match place.space {
        Space::Physical => view.physical(Space::I(mode), pc) == Ok(place.address),
        Space::I(own) | Space::D(own) => place.address == u32::from(pc) && own == mode,
    }
}

impl Stops {
    /// The run needs the observer.
    pub fn on(&self) -> bool {
        self.split
            || self.at.is_some()
            || self.back.is_some()
            || self.list.iter().any(|s| s.on)
            || self.trace.is_some()
    }

    pub fn add(
        &mut self,
        what: What,
        place: Place,
        condition: Option<Condition>,
        label: Option<String>,
        once: bool,
    ) -> &Stop {
        let last = self.list.iter().map(|s| s.number).max();
        self.list.push(Stop {
            number: last.unwrap_or(0) + 1,
            what,
            place,
            condition,
            label,
            count: 0,
            on: true,
            once,
            word: None,
            reached: false,
        });
        self.list.last().expect("it is not empty")
    }

    /// Removes a stop of one kind, or all of them. The result is their number.
    pub fn clear(&mut self, watch: bool, number: Option<u64>) -> usize {
        let before = self.list.len();
        self.list.retain(|s| !s.is(watch, number));
        before - self.list.len()
    }

    /// Turns a stop of one kind on or off, or all of them. The result is their number. Err: the processor has no place for them,
    /// and nothing changed.
    pub fn turn(
        &mut self,
        m: &Processor,
        watch: bool,
        number: Option<u64>,
        on: bool,
    ) -> Result<usize, String> {
        let before: Vec<bool> = self.list.iter().map(|s| s.on).collect();
        let mut count = 0;
        for s in self.list.iter_mut().filter(|s| s.is(watch, number)) {
            s.on = on;
            count += 1;
        }
        self.check(m).inspect_err(|_| {
            for (s, on) in self.list.iter_mut().zip(before) {
                s.on = on;
            }
        })?;
        Ok(count)
    }

    pub fn list(&self, watch: bool) -> impl Iterator<Item = &Stop> {
        self.list.iter().filter(move |s| s.is(watch, None))
    }

    /// The places for the core in the PL. It has a few of them, and none for a physical address of an instruction.
    fn marks(&self) -> Result<Marks, String> {
        let mut marks = Marks::default();
        let mut breaks = Vec::new();
        let mut watches = Vec::new();
        let places = self.list.iter().filter(|s| s.on);
        let places = places.filter_map(|s| match s.what {
            What::Break(place) => Some(place),
            What::Watch { .. } => None,
        });
        for place in places.chain(self.back.map(|b| b.place)) {
            if place.space == Space::Physical {
                return Err("a breakpoint at a physical address needs `--cpu soft`".into());
            }
            let pc = Some(place.address as u16);
            if !breaks.contains(&pc) {
                breaks.push(pc);
            }
        }
        for s in self.list.iter().filter(|s| s.on) {
            let What::Watch {
                address,
                read,
                write,
            } = s.what
            else {
                continue;
            };
            let place = watches
                .iter_mut()
                .find(|w: &&mut Watch| w.address == address);
            match place {
                Some(w) => (w.read, w.write) = (w.read || read, w.write || write),
                None => watches.push(Watch {
                    address,
                    read,
                    write,
                }),
            }
        }
        if breaks.len() > marks.breaks.len() || watches.len() > marks.watches.len() {
            return Err(format!(
                "the core in the PL has {} places for breakpoints, with that of `cpu next`, and {} for \
                 watchpoints; `--cpu soft` has no limit",
                marks.breaks.len(),
                marks.watches.len()
            ));
        }
        marks.breaks[..breaks.len()].copy_from_slice(&breaks);
        for (place, watch) in marks.watches.iter_mut().zip(watches) {
            *place = Some(watch);
        }
        Ok(marks)
    }

    /// Err: the processor has no places for all of them.
    fn check(&self, m: &Processor) -> Result<(), String> {
        match m {
            Processor::Soft(_) => Ok(()),
            Processor::Pl(_) => self.marks().map(|_| ()),
        }
    }

    /// Err: the last stop is not possible with this processor, and it is not there any more.
    pub fn check_last(&mut self, m: &Processor) -> Result<(), String> {
        self.check(m).inspect_err(|_| {
            self.list.pop();
        })
    }

    pub fn stop_at(&mut self, time: Option<Time>) {
        self.at = time;
    }

    /// Stop at `place`, if `sp` is there only with the stack at `sp` or above.
    pub fn stop_after_call(
        &mut self,
        m: &Processor,
        view: &View,
        place: Place,
        sp: Option<u16>,
    ) -> Result<(), String> {
        let physical = |sp| view.physical(Space::D(view.mode()), sp).ok();
        self.back = Some(Return {
            place,
            stack: sp.map(|sp| (sp, physical(sp))),
        });
        self.check(m).inspect_err(|_| self.back = None)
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
    pub fn step(&mut self, m: &mut Processor, until: Time) -> Result<State, String> {
        let time = m.time();
        if !self.split && self.at.is_some_and(|at| at <= time) {
            self.at = None;
            return Err(self.stop(format!("{time} instructions")));
        }
        self.stopped = false;
        let until = self.at.map_or(until, |at| until.min(at)).max(time + 1);
        let mut split = std::mem::take(&mut self.split);
        let marks = self.marks().unwrap_or_default();
        let memory = |m: &kb11_machine::Machine, address| m.bus.memory.peek(address);
        for s in &mut self.list {
            if let What::Watch { address, .. } = s.what {
                s.word = memory(m, address);
            }
        }
        let mut look = Look {
            stops: &mut *self,
            at: (Mode::Kernel, 0),
            why: None,
            seen: Vec::new(),
        };
        let state = match m {
            Processor::Soft(m) => m.step_observed(until, &mut split, &mut look),
            Processor::Pl(m) => {
                m.set_marks(marks);
                m.step_observed(until, &mut split, &mut look)?
            }
        };
        let Look { why, seen, .. } = look;
        self.split = split;
        let Some(state) = state else {
            self.skip = (!split).then(|| m.time());
            self.list.retain(|s| !(s.once && s.reached));
            return Err(self.stop(why.expect("the observer stopped it")));
        };
        self.skip = None;
        let peek = |address| memory(m, address);
        let view = View {
            cpu: &m.cpu,
            memory: &peek,
        };
        let mut why = None;
        for s in self.list.iter_mut().filter(|s| s.on) {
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
            let written = seen.iter().any(|r| r.0 == address && r.1);
            let device = write && !written && memory(m, address) != s.word;
            if program.is_none() && !device {
                continue;
            }
            if s.stops(&view) {
                let text = |(mode, pc): (Mode, u16)| Place {
                    space: Space::I(mode),
                    address: pc.into(),
                };
                let how = match program {
                    Some(&(_, true, at)) => format!("written at {}", text(at)),
                    Some(&(_, _, at)) => format!("read at {}", text(at)),
                    None => "written by a device".into(),
                };
                why.get_or_insert(format!("watchpoint {}: {} {how}", s.number, s.name()));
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
    /// The mode and the PC at the start of the instruction.
    at: (Mode, u16),
    /// Why it stopped before an instruction.
    why: Option<String>,
    /// The watched references: the address, true for a write, and the instruction.
    seen: Vec<(u32, bool, (Mode, u16))>,
}

impl Observer for Look<'_> {
    fn starts(&mut self, cpu: &Cpu) {
        self.at = (Mode::of(cpu.ps()), cpu.registers()[7]);
    }

    fn executes(&mut self, cpu: &Cpu, memory: &Memory) {
        let (mode, pc) = (Mode::of(cpu.ps()), cpu.registers()[7]);
        self.at = (mode, pc);
        if let Some(trace) = &mut self.stops.trace {
            let peek = |address| memory.peek(address);
            let view = View { cpu, memory: &peek };
            if trace.len() == ENTRIES {
                trace.pop_front();
            }
            trace.push_back(Entry::new(&view, mode, pc, cpu.ps()));
        }
    }

    fn before(&mut self, cpu: &Cpu, memory: &Memory, time: Time) -> bool {
        // The machine stopped here before.
        if self.stops.skip.take() == Some(time) {
            return false;
        }
        let peek = |address| memory.peek(address);
        let view = View { cpu, memory: &peek };
        for s in self.stops.list.iter_mut().filter(|s| s.on) {
            let What::Break(place) = s.what else {
                continue;
            };
            if same_place(&view, place) && s.stops(&view) {
                s.reached = true;
                self.why
                    .get_or_insert(format!("breakpoint {}: {}", s.number, s.name()));
            }
        }
        let returned = |sp, physical| {
            view.cpu.registers()[6] >= sp
                && view.physical(Space::D(view.mode()), sp).ok() == physical
        };
        if let Some(Return { place, stack }) = self.stops.back
            && same_place(&view, place)
            && stack.is_none_or(|(sp, physical)| returned(sp, physical))
        {
            self.why.get_or_insert("the call returned".into());
        }
        self.why.is_some()
    }

    fn reference(&mut self, address: u32, write: bool) {
        let address = address & !1;
        let watched =
            |s: &Stop| s.on && matches!(s.what, What::Watch { address: a, .. } if a == address);
        if self.stops.list.iter().any(watched) {
            self.seen.push((address, write, self.at));
        }
    }
}
