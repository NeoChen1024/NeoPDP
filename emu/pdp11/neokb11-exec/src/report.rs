//! The report of the samples.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::Write;

use kb11_core_soft::disasm::disassemble;
use kb11_mca::totals::Row;

use crate::detail::{Place, Program, Recorder, Sums};

struct Report<'a> {
    programs: &'a [Program],
    sums: &'a Sums,
    lines: usize,
}

impl Report<'_> {
    fn part(&self, n: u64, all: u64) -> f64 {
        100.0 * n as f64 / all.max(1) as f64
    }

    /// The name of an address: a function and an offset, or a number.
    fn name(&self, (program, overlay, address): Place) -> String {
        match self.programs[program].symbols.function(overlay, address) {
            Some(((_, at), name)) if at == address => name.into(),
            Some(((_, at), name)) => format!("{name}+{:o}", address - at),
            None => format!("{address:o}"),
        }
    }

    /// The part of the clocks and of the instructions, and the instructions for each clock.
    fn shares(&self, row: &Row) -> String {
        let (clocks, instructions) = (row.lost.all(), self.sums.totals.instructions);
        format!(
            "{:7.1} {:7.1} {:7.2}",
            self.part(clocks, self.sums.totals.clocks),
            self.part(row.count, instructions),
            row.count as f64 / clocks.max(1) as f64
        )
    }

    /// The sums of the rows with the same name, those with the most clocks first.
    fn groups(&self, name: impl Fn(Place) -> String) -> Vec<(String, Row)> {
        let mut groups: BTreeMap<String, Row> = BTreeMap::new();
        for (&place, (row, _)) in &self.sums.rows {
            groups.entry(name(place)).or_default().merge(row);
        }
        let mut groups: Vec<_> = groups.into_iter().filter(|g| g.1.count != 0).collect();
        groups.sort_by_key(|g| Reverse(g.1.lost.all()));
        groups
    }

    fn shared(&self, out: &mut String, title: &str, groups: &[(String, Row)]) {
        let _ = writeln!(
            out,
            "\n{title}, in % of the clocks and of the instructions. `rate`: instructions for each clock.\n\n\
             {:>7} {:>7} {:>7}",
            "clocks", "instr", "rate"
        );
        for (name, row) in groups.iter().take(self.lines) {
            let _ = writeln!(out, "{}  {name}", self.shares(row));
        }
        if groups.len() > self.lines {
            let _ = writeln!(out, "{:25}{} more", "", groups.len() - self.lines);
        }
    }

    fn text(&self, place: Place, words: [u16; 3]) -> String {
        let (program, overlay, address) = place;
        disassemble(words, address, &|a| self.name((program, overlay, a))).0
    }

    /// The instructions with the most clocks.
    fn instructions(&self, out: &mut String) {
        let mut rows: Vec<_> = self.sums.rows.iter().filter(|r| r.1.0.count != 0).collect();
        rows.sort_by_key(|r| Reverse(r.1.0.lost.all()));
        let _ = writeln!(
            out,
            "\nThe instructions with the most clocks. The other columns are for each time: the clocks up to\n\
             the start, of the work, of a load between its first and its last look for its word, and from the end of the\n\
             work to the place in the order. Then the times that a load looked again, and the wrong guesses.\n\n\
             {:>7} {:>7} {:>7} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6}",
            "clocks", "instr", "rate", "waits", "works", "looks", "holds", "again", "wrong"
        );
        for (&place, (row, words)) in rows.into_iter().take(self.lines) {
            let _ = writeln!(
                out,
                "{} {}  {:<24} {}  ({})",
                self.shares(row),
                mean(row),
                self.name(place),
                self.text(place, *words),
                self.programs[place.0].name
            );
        }
    }

    /// All instructions of a function, for each call of it.
    fn function(&self, out: &mut String, name: &str) {
        for (n, program) in self.programs.iter().enumerate() {
            let Some(start) = program.symbols.find(name) else {
                continue;
            };
            let calls = self
                .sums
                .rows
                .get(&(n, start.0, start.1))
                .map_or(0, |r| r.0.count);
            if calls == 0 {
                continue;
            }
            let of = |place: &Place| {
                place.0 == n
                    && program
                        .symbols
                        .function(place.1, place.2)
                        .is_some_and(|f| f.0 == start)
            };
            let rows: Vec<_> = self
                .sums
                .rows
                .iter()
                .filter(|r| of(r.0) && r.1.0.count != 0)
                .collect();
            let each = |n: u64| n as f64 / calls as f64;
            let _ = writeln!(
                out,
                "\nThe function {name} of {}: {calls} calls, {:.1} clocks and {:.1} instructions for each one, without the\n\
                 functions that it calls. `clocks` and `count` are for each call.\n\n\
                 {:>8} {:>8} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6}",
                program.name,
                each(rows.iter().map(|r| r.1.0.lost.all()).sum()),
                each(rows.iter().map(|r| r.1.0.count).sum()),
                "clocks",
                "count",
                "waits",
                "works",
                "looks",
                "holds",
                "again",
                "wrong"
            );
            for (&place, (row, words)) in rows {
                let _ = writeln!(
                    out,
                    "{:8.2} {:8.2} {}  {:06o}  {}",
                    each(row.lost.all()),
                    each(row.count),
                    mean(row),
                    place.2,
                    self.text(place, *words)
                );
            }
        }
    }
}

fn mean(row: &Row) -> String {
    let mean = |sum: u64| sum as f64 / row.count.max(1) as f64;
    let some = |sum: u64, digits| match sum {
        0 => String::new(),
        _ => format!("{:.digits$}", mean(sum)),
    };
    format!(
        "{:6.1} {:6.1} {:>6} {:6.1} {:>6} {:>6}",
        mean(row.waits),
        mean(row.works),
        some(row.looks, 1),
        mean(row.holds),
        some(row.again, 2),
        some(row.wrong, 2)
    )
}

/// `instructions` is the number of all instructions of the run.
pub fn report(recorder: &Recorder, sums: &Sums, warm: bool, instructions: u64) -> String {
    let report = Report {
        programs: &recorder.programs,
        sums,
        lines: recorder.options.lines,
    };
    let totals = &sums.totals;
    let mut out = format!(
        "Samples: {}\nInstructions in them: {} of {instructions}\nClocks of these: {}\nInstructions for each clock: {:.2}\n",
        recorder.samples,
        totals.instructions,
        totals.clocks,
        totals.instructions as f64 / totals.clocks.max(1) as f64
    );
    if !warm {
        out +=
            "The run is so short that the instructions which fill the caches are in the result.\n";
    }
    if sums.alone != 0 {
        let _ = writeln!(
            out,
            "Instructions that the PS does, without a time: {}",
            sums.alone
        );
    }
    out += &totals.text();
    let programs = |place: Place| report.programs[place.0].name.clone();
    report.shared(&mut out, "The programs", &report.groups(programs));
    let functions = |place: Place| {
        let program = &report.programs[place.0];
        let function = program.symbols.function(place.1, place.2);
        format!(
            "{}  ({})",
            function.map_or("no name", |f| f.1),
            program.name
        )
    };
    report.shared(&mut out, "The functions", &report.groups(functions));
    match &recorder.options.function {
        Some(name) => report.function(&mut out, name),
        None => report.instructions(&mut out),
    }
    out
}
