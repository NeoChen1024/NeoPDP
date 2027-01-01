//! The loops in which a program only waits (docs/pdp11/architecture.md, "Time").
//!
//! Unix waits with a WAIT instruction, but RT-11 waits in a loop. If one pass of a loop
//! leaves the processor and the memory as they were, and nothing in it touches a device,
//! each next pass does the same until a device has an event. [`Machine::step_idle`] thus
//! does the passes at once. The state after it is that of the single steps.

use std::ops::RangeInclusive;

use kb11_core_soft::{Bus, IO_PAGE, State};

use crate::devregs::{dl11, kw11l};
use crate::{Machine, Time, Unibus};

/// The longest loop, in instructions. That of RT-11SJ V04.00C at its prompt has 113
/// **[measured]** (2026-12-27, single steps).
const LOOP: Time = 512;
/// The times between two looks for a loop, while there is none: the look costs time.
const PAUSE: RangeInclusive<Time> = 4 * LOOP..=512 * LOOP;

/// The state of the look for a loop.
#[derive(Default)]
pub(crate) struct Idle {
    /// The pauses, if they are not those of [`PAUSE`].
    pauses: Option<RangeInclusive<Time>>,
    /// The time of the next look.
    next: Time,
    pause: Time,
    /// The program was in such a loop at the last look.
    found: bool,
    /// A step in a WAIT found no interrupt to serve. The step of the WAIT itself does not
    /// tell this: an SPL before it delays an interrupt until after the WAIT.
    pub(crate) waits: bool,
}

/// The bus during a look: it notes what a pass changes.
struct Watch<'a> {
    bus: &'a mut Unibus,
    /// The addresses that the pass writes, with their old words.
    writes: Vec<(u32, u16)>,
    /// The pass did something that is not only a wait.
    works: bool,
}

impl Watch<'_> {
    fn note(&mut self, address: u32) {
        match self.bus.memory_word(address) {
            Some(old) => self.writes.push((address & !1, old)),
            None => self.works = true,
        }
    }

    /// The memory is as it was before the pass.
    fn same_memory(&mut self) -> bool {
        // The first entry of an address has the word before the pass.
        self.writes.sort_by_key(|w| w.0);
        self.writes.dedup_by_key(|w| w.0);
        let bus = &mut *self.bus;
        self.writes
            .iter()
            .all(|&(address, old)| bus.memory_word(address) == Some(old))
    }
}

impl Bus for Watch<'_> {
    fn read(&mut self, address: u32) -> Option<u16> {
        // These registers change only with an event, and a read has no effect.
        const QUIET: [u32; 3] = [dl11::RCSR, dl11::XCSR, kw11l::LKS];
        self.works |= address >= IO_PAGE && !QUIET.contains(&address);
        self.bus.read(address)
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        self.note(address);
        self.bus.write(address, word)
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        self.note(address);
        self.bus.write_byte(address, byte)
    }

    fn request(&self) -> u8 {
        self.bus.request()
    }

    fn acknowledge(&mut self, level: u8) -> u16 {
        self.works = true;
        self.bus.acknowledge(level)
    }

    fn reset(&mut self) {
        self.works = true;
        self.bus.reset();
    }

    fn unibus_map(&mut self, on: bool) {
        self.works = true;
        self.bus.unibus_map(on);
    }
}

impl Machine {
    /// Sets the shortest and the longest pause between two looks, for a processor that is much faster than a look.
    pub fn set_look_pauses(&mut self, pauses: RangeInclusive<Time>) {
        self.idle.pauses = Some(pauses);
    }

    /// Forgets the last look: something changed from outside of the program.
    pub(crate) fn look_soon(&mut self) {
        self.idle = Idle {
            pauses: self.idle.pauses.take(),
            ..Idle::default()
        };
    }

    /// After an event from outside that changes only a device: a tick of the clock, 60 times in each second, or a datagram.
    /// The program can leave its WAIT or its loop. If it was not in a loop at the last look, it works, and the pauses stay
    /// long. Without that, the core in the PL stands still for a quarter of the time with the ticks alone, and for about 1 ms
    /// after each datagram.
    pub fn look_after_event(&mut self) {
        self.idle.waits = false;
        if self.idle.found {
            self.look_soon();
        }
    }

    /// The next [`Machine::step_idle`] looks for a loop, if the processor runs: no event can
    /// come before the end of the look.
    pub fn look_is_due(&self, until: Time) -> bool {
        let now = self.time();
        now >= self.idle.next && self.bus.quiet_until().min(until) >= now + LOOP
    }

    /// The time of the next look for a loop, or a time in the past.
    pub fn next_look(&self) -> Time {
        self.idle.next
    }

    /// As [`Machine::step`], or many instructions: one look for a loop, and its passes at
    /// once. It does not go past the time `until`. The second value is the time in which the
    /// program only waited.
    #[inline]
    pub fn step_idle(&mut self, until: Time) -> (State, Time) {
        let before = self.time();
        match self.cpu.state() {
            State::Run if before < self.idle.next => {
                // The caller must see each character of the console when it comes.
                let end = until.min(self.idle.next);
                let printed = self.bus.console.output.len();
                loop {
                    let state = self.step(until);
                    if state != State::Run
                        || self.time() >= end
                        || self.bus.console.output.len() != printed
                    {
                        return (state, 0);
                    }
                }
            }
            State::Run if self.look_is_due(until) => self.look(until),
            State::Run => (self.step(until), 0),
            _ => {
                let state = self.step(until);
                (state, self.time() - before)
            }
        }
    }

    #[cold]
    fn look(&mut self, until: Time) -> (State, Time) {
        let (start, cpu) = (self.time(), self.cpu.clone());
        let mut bus = Watch {
            bus: &mut self.bus,
            writes: Vec::new(),
            works: false,
        };
        while bus.bus.now < start + LOOP {
            bus.bus.advance(1);
            let state = self.cpu.step(&mut bus);
            if state != State::Run || bus.works {
                break;
            }
            if self.cpu != cpu {
                continue;
            }
            if !bus.same_memory() {
                break;
            }
            let pass = self.time() - start;
            let rest = self.bus.quiet_until().min(until) - self.time();
            let skipped = rest / pass * pass;
            self.bus.now += skipped;
            self.look_soon();
            self.idle.found = true;
            return (state, skipped);
        }
        let pauses = self.idle.pauses.as_ref().unwrap_or(&PAUSE);
        let pause = (2 * self.idle.pause).clamp(*pauses.start(), *pauses.end());
        self.look_soon();
        self.idle.next = self.time() + pause;
        self.idle.pause = pause;
        (self.cpu.state(), 0)
    }

    /// The program only waits, and no device has work before the next input or tick.
    pub fn idle(&self) -> bool {
        (self.idle.found || self.idle.waits) && self.bus.quiet_until() == Time::MAX
    }
}
