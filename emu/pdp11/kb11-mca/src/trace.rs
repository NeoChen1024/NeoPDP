//! The lines of tb/pdp11/core/kb11_probe.sv, as the times of each instruction.

use std::collections::BTreeMap;

use kb11_cosim::bench::R;

/// The clocks of an instruction that ended. An instruction can have more than one place in the window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Times {
    /// Stage R gives its first place a number.
    pub enters: u64,
    /// The first unit starts, and the last one is done. An instruction without work has the same clock in all.
    pub starts: u64,
    pub done: u64,
    pub ends: u64,
    /// The loads that had to look for their word again.
    pub again: u32,
    /// The address after the instruction.
    pub next: u16,
}

/// What a clock of the core did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    /// The parts that started, by their letters in kb11_probe.sv.
    pub starts: Vec<char>,
    /// Why stage R gave no number.
    pub reason: Option<char>,
    /// The bits of `u`.
    pub busy: u8,
}

struct Place {
    last: bool,
    next: u16,
    enters: u64,
    starts: Option<u64>,
    done: u64,
    loads: u32,
}

#[derive(Default)]
pub struct Trace {
    pub clocks: Vec<Clock>,
    /// In the order of the program.
    pub instructions: Vec<Times>,
}

impl Trace {
    pub fn new(lines: &[String]) -> R<Self> {
        let mut trace = Self::default();
        // A place that goes away after a wrong branch stays here until its number comes again.
        let mut window: BTreeMap<u8, Place> = BTreeMap::new();
        let mut whole: Option<Times> = None;
        for (now, line) in (0..).zip(lines) {
            let error = || format!("the testbench: p {line}");
            let number = |s: &str| u16::from_str_radix(s, 16).map_err(|_| error());
            let mut clock = Clock::default();
            for event in line.split_whitespace() {
                let mut letters = event.chars();
                let kind = letters.next().ok_or_else(error)?;
                let rest = letters.as_str();
                match kind {
                    'x' => clock.reason = rest.chars().next(),
                    'u' => clock.busy = number(rest)? as u8,
                    'r' => {
                        let [num, last, next] = rest.split(',').collect::<Vec<_>>()[..] else {
                            return Err(error());
                        };
                        let place = Place {
                            last: last == "1",
                            next: number(next)?,
                            enters: now,
                            starts: None,
                            done: now,
                            loads: 0,
                        };
                        window.insert(number(num)? as u8, place);
                    }
                    'c' => {
                        let place = window.remove(&(number(rest)? as u8)).ok_or_else(error)?;
                        let starts = place.starts.unwrap_or(place.enters);
                        let times = whole.get_or_insert(Times {
                            enters: place.enters,
                            starts,
                            ..Times::default()
                        });
                        times.starts = times.starts.min(starts);
                        times.done = times.done.max(place.done);
                        times.ends = now;
                        times.again += place.loads.saturating_sub(1);
                        times.next = place.next;
                        if place.last {
                            trace.instructions.extend(whole.take());
                        }
                    }
                    _ => {
                        // The work of a place that is not there any more has no effect.
                        if let Some(place) = window.get_mut(&(number(rest)? as u8)) {
                            place.starts.get_or_insert(now);
                            place.done = now;
                            place.loads += u32::from(kind == 'l');
                        }
                        clock.starts.push(kind);
                    }
                }
            }
            trace.clocks.push(clock);
        }
        Ok(trace)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(text: &str) -> Trace {
        Trace::new(&text.lines().map(str::to_string).collect::<Vec<_>>()).unwrap()
    }

    // An instruction with two places, a load that looks twice, and a place that goes away.
    #[test]
    fn times() {
        let t = trace("r1,0,10 r2,1,10\nr3,1,12 xB\nl1 u1\nl1\nm1\na2\nr3,1,20 c1\nc2\nb3\nc3");
        let first = Times {
            enters: 0,
            starts: 2,
            done: 5,
            ends: 7,
            again: 1,
            next: 0x10,
        };
        let second = Times {
            enters: 6,
            starts: 8,
            done: 8,
            ends: 9,
            again: 0,
            next: 0x20,
        };
        assert_eq!(t.instructions, [first, second]);
        assert_eq!(t.clocks.len(), 10);
        assert_eq!(t.clocks[1].reason, Some('B'));
        assert_eq!(
            t.clocks[2],
            Clock {
                starts: vec!['l'],
                reason: None,
                busy: 1
            }
        );
    }

    #[test]
    fn wrong_lines() {
        for line in ["c1", "r1", "axyz", "r1,0,zz"] {
            assert!(Trace::new(&[line.to_string()]).is_err(), "{line}");
        }
    }
}
