//! What a part of a trace did, in numbers.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::trace::{Clock, Times};

/// An instruction ends this number of clocks after its last work, if nothing is before it.
const END: u64 = 2;

/// Where the clocks between the end of the instruction before it and its own end went. `END` clocks belong to the way
/// from the work to the end, so that these are the clocks of the work, and not those of the end.
#[derive(Clone, Copy, Default)]
pub struct Lost {
    /// It was not in the window yet.
    away: u64,
    /// It waited for an operand or a unit.
    waits: u64,
    works: u64,
    /// A load waited for a line from the memory, or for a store before it.
    miss: u64,
    store: u64,
    /// It was done, but only two places end in a clock.
    ends: u64,
}

impl Lost {
    /// `before` is the end of the instruction before it.
    pub fn new(before: u64, times: &Times) -> Self {
        let part = |from: u64, to: u64| to.min(times.ends).saturating_sub(from.max(before));
        let [enters, starts, done] = [times.enters, times.starts, times.done].map(|t| t + END);
        let looks = part(times.looks.0 + END, times.looks.1 + END);
        Self {
            away: part(0, enters),
            waits: part(enters, starts),
            works: part(starts, done) - looks,
            miss: if times.miss { looks } else { 0 },
            store: if times.miss { 0 } else { looks },
            ends: part(done, times.ends),
        }
    }

    fn add(&mut self, other: Self) {
        self.away += other.away;
        self.waits += other.waits;
        self.works += other.works;
        self.miss += other.miss;
        self.store += other.store;
        self.ends += other.ends;
    }

    pub fn all(self) -> u64 {
        self.away + self.waits + self.works + self.miss + self.store + self.ends
    }
}

/// The sums for one instruction of the program.
#[derive(Clone, Default)]
pub struct Row {
    pub count: u64,
    pub waits: u64,
    pub works: u64,
    /// From the first to the last look of a load for its word. They are not in `works`.
    pub looks: u64,
    pub holds: u64,
    pub again: u64,
    pub wrong: u64,
    pub lost: Lost,
}

impl Row {
    pub fn add(&mut self, times: &Times, lost: Lost) {
        self.count += 1;
        self.waits += times.starts - times.enters;
        let looks = times.looks.1 - times.looks.0;
        self.works += times.done - times.starts - looks;
        self.looks += looks;
        self.holds += times.ends - times.done;
        self.again += u64::from(times.again);
        self.wrong += u64::from(times.wrong);
        self.lost.add(lost);
    }

    pub fn merge(&mut self, other: &Self) {
        self.count += other.count;
        self.waits += other.waits;
        self.works += other.works;
        self.looks += other.looks;
        self.holds += other.holds;
        self.again += other.again;
        self.wrong += other.wrong;
        self.lost.add(other.lost);
    }
}

const REASONS: [(char, &str); 16] = [
    ('E', "the front end has no instruction"),
    ('K', "the next instruction is still in stage K"),
    ('M', "stage K waits for the modes of the FPS"),
    ('B', "a wrong guess of a branch"),
    ('N', "the core starts again for another reason"),
    ('W', "the window is full"),
    ('S', "the ring of the stores is full"),
    ('I', "both units for MUL, DIV and the shifts are busy"),
    ('F', "the queue of the floating point is full"),
    ('A', "the queue of ALU 0 is full"),
    ('G', "the queue of ALU 1 is full"),
    ('L', "the queue of the loads is full"),
    ('T', "the queue of the addresses of stores is full"),
    ('D', "the queue of the words of stores is full"),
    ('C', "BHI or BLOS needs the flags of two instructions"),
    ('O', "another reason"),
];
const SINGLE: [(char, &str); 7] = [
    ('E', "the front end gave no second instruction"),
    ('P', "the instruction needs more places"),
    ('1', "the second instruction must be the first of two"),
    ('F', "both instructions are for the floating point"),
    ('M', "the second instruction waits for the modes of the FPS"),
    ('C', "BHI or BLOS needs the flags of the first instruction"),
    ('O', "another reason"),
];
const FLOATING: [(char, &str); 4] = [
    ('L', "a word of the operand is not there"),
    ('P', "the integer is not there"),
    ('S', "the state after a wrong branch is not there"),
    ('E', "the results wait for the end of a branch"),
];
const AGAIN: [(char, &str); 5] = [
    ('M', "the line is not in the cache"),
    ('U', "a store before it has no address yet"),
    ('W', "a store before it has no word yet, or a part of it"),
    ('R', "a register"),
    ('O', "another reason"),
];
const WRONG: [(char, &str); 4] = [
    ('0', "conditions"),
    ('1', "jumps"),
    ('2', "returns with the PC"),
    ('3', "returns with R5"),
];

type Counts = BTreeMap<char, u64>;

#[derive(Clone, Default)]
pub struct Totals {
    pub clocks: u64,
    pub instructions: u64,
    lost: Lost,
    reasons: Counts,
    single: Counts,
    floating: Counts,
    again: Counts,
    wrong: Counts,
    /// The clocks with an event.
    events: Counts,
    busy: [u64; 5],
}

impl Totals {
    pub fn add_clock(&mut self, clock: &Clock) {
        self.clocks += 1;
        for (counts, letter) in [
            (&mut self.reasons, clock.reason),
            (&mut self.single, clock.single),
            (&mut self.floating, clock.floating),
            (&mut self.again, clock.again),
            (&mut self.wrong, clock.wrong),
        ] {
            if let Some(letter) = letter {
                *counts.entry(letter).or_default() += 1;
            }
        }
        for letter in ['a', 'b', 'l', 's', 'd', 'n', 'o', 'v'] {
            if clock.has(letter) {
                *self.events.entry(letter).or_default() += 1;
            }
        }
        for (k, busy) in self.busy.iter_mut().enumerate() {
            *busy += u64::from(clock.busy >> k & 1);
        }
    }

    pub fn add_instruction(&mut self, lost: Lost) {
        self.instructions += 1;
        self.lost.add(lost);
    }

    pub fn merge(&mut self, other: &Self) {
        self.clocks += other.clocks;
        self.instructions += other.instructions;
        self.lost.add(other.lost);
        for (counts, others) in [
            (&mut self.reasons, &other.reasons),
            (&mut self.single, &other.single),
            (&mut self.floating, &other.floating),
            (&mut self.again, &other.again),
            (&mut self.wrong, &other.wrong),
            (&mut self.events, &other.events),
        ] {
            for (&letter, n) in others {
                *counts.entry(letter).or_default() += n;
            }
        }
        for (busy, other) in self.busy.iter_mut().zip(other.busy) {
            *busy += other;
        }
    }

    /// The lines of the report. The parts of which nothing happened are not there.
    pub fn text(&self) -> String {
        let mut out = String::new();
        let part = |n: u64| 100.0 * n as f64 / self.clocks.max(1) as f64;
        let mut table = |title: &str, rows: &[(u64, &str)], all: bool| {
            if all || rows.iter().any(|r| r.0 != 0) {
                let _ = writeln!(out, "\n{title}");
                for (n, text) in rows.iter().filter(|r| all || r.0 != 0) {
                    let _ = writeln!(out, "{:7.1}  {text}", part(*n));
                }
            }
        };
        let of = |counts: &Counts, names: &[(char, &'static str)]| -> Vec<(u64, &'static str)> {
            let count = |letter| counts.get(&letter).copied().unwrap_or(0);
            names
                .iter()
                .map(|&(letter, text)| (count(letter), text))
                .collect()
        };
        let event = |letter| self.events.get(&letter).copied().unwrap_or(0);
        table(
            "What the next instruction to end did, in % of the clocks:",
            &[
                (self.lost.away, "it is not in the window yet"),
                (self.lost.waits, "it waits for an operand or for a unit"),
                (self.lost.works, "a unit works on it"),
                (self.lost.miss, "its load waits for a line from the memory"),
                (self.lost.store, "its load waits for a store before it"),
                (
                    self.lost.ends,
                    "it is done, and two others end before it in the same clock",
                ),
            ],
            true,
        );
        let title = "Stage R gives no instruction to the window, in % of the clocks:";
        table(title, &of(&self.reasons, &REASONS), false);
        let title = "Stage K gives one place and not two, in % of the clocks:";
        table(title, &of(&self.single, &SINGLE), false);
        table(
            "The units, in % of the clocks:",
            &[
                (event('a'), "ALU 0"),
                (event('b'), "ALU 1"),
                (event('l'), "loads"),
                (event('s'), "addresses of stores"),
                (event('d'), "words of stores"),
                (self.busy[1], "MUL, DIV and shifts 0"),
                (self.busy[2], "MUL, DIV and shifts 1"),
                (self.busy[0], "floating point"),
                (self.busy[3], "a line of data comes from the memory"),
                (self.busy[4], "a line of instructions comes from the memory"),
            ],
            true,
        );
        let title = "The floating point does not start its next instruction, in % of the clocks:";
        table(title, &of(&self.floating, &FLOATING), false);

        // These are events, and not clocks.
        let each = |n: u64| 1000.0 * n as f64 / self.instructions.max(1) as f64;
        let mut table = |title: &str, rows: &[(u64, &str)]| {
            if rows.iter().any(|r| r.0 != 0) {
                let _ = writeln!(out, "\n{title}");
                for (n, text) in rows.iter().filter(|r| r.0 != 0) {
                    let _ = writeln!(out, "{:7.2}  {text}", each(*n));
                }
            }
        };
        let mut rows = of(&self.again, &AGAIN);
        rows.push((
            event('v'),
            "an operation started, and the word of a load was not there",
        ));
        table(
            "A load looks for its word again, for each 1000 instructions:",
            &rows,
        );
        let mut rows = of(&self.wrong, &WRONG);
        rows.push((event('n'), "branches that are not in the table of targets"));
        rows.push((
            event('o'),
            "the second predictor is of another opinion than the first one",
        ));
        table(
            "Wrong guesses of branches, for each 1000 instructions:",
            &rows,
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each clock between two ends belongs to one of the parts, and those of the end are not the reason for a wait.
    #[test]
    fn the_clocks_before_an_end() {
        let times = Times {
            enters: 10,
            starts: 14,
            done: 20,
            ends: 24,
            ..Times::default()
        };
        let parts = |times: &Times, before| {
            let lost = Lost::new(before, times);
            assert_eq!(lost.all(), 24 - before);
            [
                lost.away, lost.waits, lost.works, lost.miss, lost.store, lost.ends,
            ]
        };
        assert_eq!(parts(&times, 5), [7, 4, 6, 0, 0, 2]);
        assert_eq!(parts(&times, 14), [0, 2, 6, 0, 0, 2]);
        assert_eq!(parts(&times, 23), [0, 0, 0, 0, 0, 1]);
        assert_eq!(parts(&times, 24), [0; 6]);
        let looks = Times {
            looks: (15, 19),
            ..times
        };
        assert_eq!(parts(&looks, 5), [7, 4, 2, 0, 4, 2]);
        assert_eq!(
            parts(
                &Times {
                    miss: true,
                    ..looks
                },
                18
            ),
            [0, 0, 1, 3, 0, 2]
        );
    }

    #[test]
    fn the_sum_of_two_parts() {
        let mut one = Totals::default();
        let trace = crate::trace::Trace::new(" xE\n xE u1\n a1 b2 w1,0").unwrap();
        trace.clocks.iter().for_each(|c| one.add_clock(c));
        one.instructions = 1;
        let mut both = one.clone();
        both.merge(&one);
        assert_eq!((both.clocks, both.instructions), (6, 2));
        assert_eq!(both.text(), one.text());
        assert!(
            one.text()
                .contains("   66.7  the front end has no instruction\n")
        );
        assert!(one.text().contains("1000.00  conditions\n"));
    }
}
