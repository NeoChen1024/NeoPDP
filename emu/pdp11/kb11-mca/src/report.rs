//! The report for the iterations between two ends of the first instruction of the body.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::program::Program;
use crate::trace::{Times, Trace};

pub struct Report<'a> {
    pub program: &'a Program,
    pub trace: &'a Trace,
    /// The address of each instruction that ended.
    pub addresses: &'a [u16],
    /// The instructions of the iterations: from the first one of the first iteration up to that after the last one.
    pub from: usize,
    pub to: usize,
    pub iterations: usize,
}

/// An instruction ends this number of clocks after its last work, if nothing is before it.
const END: u64 = 2;

/// Where the clocks between the end of the instruction before it and its own end went. `END` clocks belong to the way
/// from the work to the end, so that these are the clocks of the work, and not those of the end.
#[derive(Clone, Copy, Default)]
struct Lost {
    /// It was not in the window yet.
    away: u64,
    /// It waited for an operand or a unit.
    waits: u64,
    works: u64,
    /// It was done, but only two places end in a clock.
    ends: u64,
}

impl Lost {
    fn new(before: u64, times: &Times) -> Self {
        let part = |from: u64, to: u64| to.min(times.ends).saturating_sub(from.max(before));
        let [enters, starts, done] = [times.enters, times.starts, times.done].map(|t| t + END);
        Self {
            away: part(0, enters),
            waits: part(enters, starts),
            works: part(starts, done),
            ends: part(done, times.ends),
        }
    }

    fn add(&mut self, other: Self) {
        self.away += other.away;
        self.waits += other.waits;
        self.works += other.works;
        self.ends += other.ends;
    }

    fn all(self) -> u64 {
        self.away + self.waits + self.works + self.ends
    }
}

#[derive(Default)]
struct Row {
    count: u64,
    waits: u64,
    works: u64,
    holds: u64,
    again: u64,
    lost: Lost,
}

const REASONS: [(char, &str); 10] = [
    ('E', "the front end has no instruction"),
    ('K', "the next instruction is still in stage K"),
    ('B', "a wrong guess of a branch"),
    ('W', "the window is full"),
    ('S', "the ring of the stores is full"),
    ('I', "both units for MUL, DIV and the shifts are busy"),
    ('F', "the queue of the floating point is full"),
    ('Q', "the queue of a unit is full"),
    ('C', "BHI or BLOS needs the flags of two instructions"),
    ('O', "another reason"),
];

impl Report<'_> {
    fn first(&self) -> u64 {
        self.trace.instructions[self.from].ends
    }

    /// The clocks of all iterations.
    fn clocks(&self) -> u64 {
        self.trace.instructions[self.to].ends - self.first()
    }

    /// The clocks and the instructions of an iteration.
    pub fn mean(&self) -> (f64, f64) {
        let n = self.iterations as f64;
        (self.clocks() as f64 / n, (self.to - self.from) as f64 / n)
    }

    fn name(&self, address: u16) -> String {
        match self.program.labels.range(..=address).next_back() {
            Some((&at, name)) if at == address => name.clone(),
            Some((&at, name)) => format!("{name}+{:o}", address - at),
            None => format!("{address:o}"),
        }
    }

    pub fn text(&self, timeline: usize) -> String {
        let mut out = String::new();
        self.summary(&mut out);
        let mut rows: BTreeMap<u16, Row> = BTreeMap::new();
        let mut all = Lost::default();
        for k in self.from + 1..=self.to {
            let (times, row) = (
                &self.trace.instructions[k],
                rows.entry(self.addresses[k]).or_default(),
            );
            let lost = Lost::new(self.trace.instructions[k - 1].ends, times);
            all.add(lost);
            row.lost.add(lost);
            row.count += 1;
            row.waits += times.starts - times.enters;
            row.works += times.done - times.starts;
            row.holds += times.ends - times.done;
            row.again += u64::from(times.again);
        }
        self.lost(&mut out, all);
        self.stalls(&mut out);
        self.units(&mut out);
        self.table(&mut out, &rows);
        if timeline != 0 {
            self.timeline(&mut out, timeline);
        }
        out
    }

    fn summary(&self, out: &mut String) {
        let (clocks, instructions) = self.mean();
        let _ = writeln!(
            out,
            "Iterations: {}\nClocks for each iteration: {clocks:.2}\nInstructions for each iteration: {instructions:.2}\n\
             Instructions for each clock: {:.2}",
            self.iterations,
            instructions / clocks
        );
    }

    fn lost(&self, out: &mut String, all: Lost) {
        let part = |n: u64| 100.0 * n as f64 / self.clocks().max(1) as f64;
        let _ = writeln!(
            out,
            "\nWhat the next instruction to end did, in % of the clocks:"
        );
        for (n, text) in [
            (all.away, "it is not in the window yet"),
            (all.waits, "it waits for an operand or for a unit"),
            (all.works, "a unit works on it"),
            (
                all.ends,
                "it is done, and two others end before it in the same clock",
            ),
        ] {
            let _ = writeln!(out, "{:7.1}  {text}", part(n));
        }
    }

    fn range(&self) -> std::ops::Range<usize> {
        self.first() as usize + 1..(self.first() + self.clocks()) as usize + 1
    }

    fn stalls(&self, out: &mut String) {
        let clocks = &self.trace.clocks[self.range()];
        let part = |n: usize| 100.0 * n as f64 / clocks.len().max(1) as f64;
        let _ = writeln!(
            out,
            "\nStage R gives no instruction to the window, in % of the clocks:"
        );
        let mut any = false;
        for (letter, text) in REASONS {
            let n = clocks.iter().filter(|c| c.reason == Some(letter)).count();
            if n != 0 {
                any = true;
                let _ = writeln!(out, "{:7.1}  {text}", part(n));
            }
        }
        if !any {
            let _ = writeln!(out, "{:7.1}", 0.0);
        }
    }

    fn units(&self, out: &mut String) {
        let clocks = &self.trace.clocks[self.range()];
        let part = |n: usize| 100.0 * n as f64 / clocks.len().max(1) as f64;
        let starts =
            |letter: char| part(clocks.iter().filter(|c| c.starts.contains(&letter)).count());
        let busy = |bit: u8| part(clocks.iter().filter(|c| c.busy & bit != 0).count());
        let _ = writeln!(out, "\nThe units, in % of the clocks:");
        for (n, text) in [
            (starts('a'), "ALU 0"),
            (starts('b'), "ALU 1"),
            (starts('l'), "loads"),
            (starts('s'), "addresses of stores"),
            (starts('d'), "words of stores"),
            (busy(2), "MUL, DIV and shifts 0"),
            (busy(4), "MUL, DIV and shifts 1"),
            (busy(1), "floating point"),
            (busy(8), "a line of data comes from the memory"),
            (busy(16), "a line of instructions comes from the memory"),
        ] {
            let _ = writeln!(out, "{n:7.1}  {text}");
        }
    }

    fn table(&self, out: &mut String, rows: &BTreeMap<u16, Row>) {
        let _ = writeln!(
            out,
            "\nThe instructions. `count` is for each iteration, and `clocks` those for which the instruction was the\n\
             oldest one, also for each iteration. `waits`, `works` and `holds` are clocks for each time: up to the\n\
             start, up to the end of the work, and up to its place in the order. `again`: loads that had to look again.\n\n\
             {:>8} {:>8} {:>7} {:>7} {:>7} {:>7}  address",
            "clocks", "count", "waits", "works", "holds", "again"
        );
        let n = self.iterations as f64;
        for (&address, row) in rows {
            if let Some(label) = self.program.labels.get(&address) {
                let _ = writeln!(out, "{:49}  {label}:", "");
            }
            let mean = |sum: u64| sum as f64 / row.count as f64;
            let (text, _) = self.program.instruction(address);
            let again = if row.again == 0 {
                String::new()
            } else {
                format!("{:.2}", row.again as f64 / n)
            };
            let _ = writeln!(
                out,
                "{:8.2} {:8.2} {:7.1} {:7.1} {:7.1} {again:>7}  {address:06o}  {text}",
                row.lost.all() as f64 / n,
                row.count as f64 / n,
                mean(row.waits),
                mean(row.works),
                mean(row.holds)
            );
        }
    }

    fn timeline(&self, out: &mut String, count: usize) {
        const WIDTH: u64 = 110;
        let to = (self.from + count).min(self.to);
        let start = self.trace.instructions[self.from].enters;
        let _ = writeln!(
            out,
            "\nThe first {} instructions, a column for each clock: D it enters the window, = it waits, e a unit works,\n\
             E the last clock of the work, - it holds its place, R it ends.\n",
            to - self.from
        );
        for k in self.from..to {
            let times = &self.trace.instructions[k];
            let mut line = String::new();
            for now in start..=times.ends.min(start + WIDTH) {
                line.push(match now {
                    _ if now < times.enters => {
                        if (now - start).is_multiple_of(5) {
                            '.'
                        } else {
                            ' '
                        }
                    }
                    _ if now == times.ends => 'R',
                    _ if now == times.enters => 'D',
                    _ if now < times.starts => '=',
                    _ if now < times.done => 'e',
                    _ if now == times.done => 'E',
                    _ => '-',
                });
            }
            let address = self.addresses[k];
            let (text, _) = self.program.instruction(address);
            let _ = writeln!(
                out,
                "{line:<w$} {:<16} {text}",
                self.name(address),
                w = WIDTH as usize + 1
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each clock between two ends belongs to one of the four, and those of the end are not the reason for a wait.
    #[test]
    fn the_clocks_before_an_end() {
        let times = Times {
            enters: 10,
            starts: 14,
            done: 20,
            ends: 24,
            ..Times::default()
        };
        let parts = |before| {
            let lost = Lost::new(before, &times);
            assert_eq!(lost.all(), 24 - before);
            [lost.away, lost.waits, lost.works, lost.ends]
        };
        assert_eq!(parts(5), [7, 4, 6, 2]);
        assert_eq!(parts(14), [0, 2, 6, 2]);
        assert_eq!(parts(23), [0, 0, 0, 1]);
        assert_eq!(parts(24), [0; 4]);
    }
}
