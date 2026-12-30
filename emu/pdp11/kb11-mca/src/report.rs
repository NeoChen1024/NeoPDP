//! The report for the iterations between two ends of the first instruction of the body.

use std::collections::BTreeMap;
use std::fmt::Write;

use kb11_mca::totals::{Lost, Row, Totals};
use kb11_mca::trace::Trace;

use crate::program::Program;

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
        let mut all = Totals::default();
        for k in self.from + 1..=self.to {
            let times = &self.trace.instructions[k];
            let lost = Lost::new(self.trace.instructions[k - 1].ends, times);
            all.add_instruction(lost);
            rows.entry(self.addresses[k]).or_default().add(times, lost);
        }
        let first = self.first() as usize + 1;
        let clocks = &self.trace.clocks[first..first + self.clocks() as usize];
        clocks.iter().for_each(|clock| all.add_clock(clock));
        out += &all.text();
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

    fn table(&self, out: &mut String, rows: &BTreeMap<u16, Row>) {
        let _ = writeln!(
            out,
            "\nThe instructions. `count` is for each iteration, and `clocks` those for which the instruction was the\n\
             oldest one, also for each iteration. `waits`, `works`, `looks` and `holds` are clocks for each time: up to the\n\
             start, of the work, of a load between its first and its last look for its word, and from the end of the work to\n\
             its place in the order. `again`: the times that a load had to look again. `wrong`: the wrong guesses of a\n\
             branch.\n\n\
             {:>8} {:>8} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7}  address",
            "clocks", "count", "waits", "works", "looks", "holds", "again", "wrong"
        );
        let n = self.iterations as f64;
        for (&address, row) in rows {
            if let Some(label) = self.program.labels.get(&address) {
                let _ = writeln!(out, "{:65}  {label}:", "");
            }
            let mean = |sum: u64| sum as f64 / row.count as f64;
            let (text, _) = self.program.instruction(address);
            let some = |sum: u64| match sum {
                0 => String::new(),
                _ => format!("{:.2}", sum as f64 / n),
            };
            let (again, wrong) = (some(row.again), some(row.wrong));
            let looks = match row.looks {
                0 => String::new(),
                sum => format!("{:.1}", mean(sum)),
            };
            let _ = writeln!(
                out,
                "{:8.2} {:8.2} {:7.1} {:7.1} {looks:>7} {:7.1} {again:>7} {wrong:>7}  {address:06o}  {text}",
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
             m a load has no word yet, E the last clock of the work, - it holds its place, R it ends.\n",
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
                    _ if (times.looks.0..times.looks.1).contains(&now) => 'm',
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
