//! The lines of tb/pdp11/core/kb11_probe.sv, as the times of each instruction.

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
    /// The times that a load had to look for its word again.
    pub again: u32,
    /// The clocks from the first to the last look of the load that was done last, and if a line had to come from the
    /// memory.
    pub looks: (u64, u64),
    pub miss: bool,
    /// The guess for the branch was wrong, or it was not in the table of targets.
    pub wrong: bool,
    pub unknown: bool,
    /// The address after the instruction.
    pub next: u16,
}

/// What a clock of the core did. The reasons are letters of kb11_probe.sv.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    /// A bit for each event, from `a` on.
    events: u32,
    /// Why stage R gave no number.
    pub reason: Option<char>,
    /// Why stage K gave one place only.
    pub single: Option<char>,
    /// Why the floating point did not start its next instruction.
    pub floating: Option<char>,
    /// Why a load had to look again.
    pub again: Option<char>,
    /// The kind of a wrong guess.
    pub wrong: Option<char>,
    /// The bits of `u`.
    pub busy: u8,
}

fn bit(letter: char) -> u32 {
    1 << (letter as u32).wrapping_sub('a' as u32).min(31)
}

impl Clock {
    pub fn has(&self, letter: char) -> bool {
        self.events & bit(letter) != 0
    }
}

#[derive(Clone, Default)]
struct Place {
    last: bool,
    next: u16,
    enters: u64,
    starts: Option<u64>,
    done: u64,
    looks: Option<(u64, u64)>,
    again: u32,
    miss: bool,
    wrong: bool,
    unknown: bool,
}

#[derive(Default)]
pub struct Trace {
    pub clocks: Vec<Clock>,
    /// In the order of the program.
    pub instructions: Vec<Times>,
}

/// The numbers of the places of the window.
const NUMBERS: usize = 64;

impl Trace {
    pub fn new(lines: &str) -> R<Self> {
        let mut trace = Self::default();
        // A place that goes away after a wrong branch stays here until its number comes again.
        let mut window = vec![None::<Place>; NUMBERS];
        let mut whole: Option<Times> = None;
        for (now, line) in (0..).zip(lines.lines()) {
            let error = || format!("the testbench: p{line}");
            let number = |s: &str| u16::from_str_radix(s, 16).map_err(|_| error());
            let at = |s: &str| number(s).map(|n| usize::from(n) % NUMBERS);
            let mut clock = Clock::default();
            for event in line.split_ascii_whitespace() {
                let mut letters = event.chars();
                let kind = letters.next().ok_or_else(error)?;
                let rest = letters.as_str();
                let letter = |s: &str| s.chars().next();
                clock.events |= bit(kind);
                match kind {
                    'x' => clock.reason = letter(rest),
                    'y' => clock.single = letter(rest),
                    'z' => clock.floating = letter(rest),
                    'u' => clock.busy = number(rest)? as u8,
                    'o' => {}
                    'r' => {
                        let [num, last, next] = rest.split(',').collect::<Vec<_>>()[..] else {
                            return Err(error());
                        };
                        window[at(num)?] = Some(Place {
                            last: last == "1",
                            next: number(next)?,
                            enters: now,
                            done: now,
                            ..Place::default()
                        });
                    }
                    'c' => {
                        let place = window[at(rest)?].take().ok_or_else(error)?;
                        let starts = place.starts.unwrap_or(place.enters);
                        let times = whole.get_or_insert(Times {
                            enters: place.enters,
                            starts,
                            ..Times::default()
                        });
                        times.starts = times.starts.min(starts);
                        if place.done >= times.done {
                            times.done = place.done;
                            times.looks = place.looks.unwrap_or_default();
                            times.miss = place.miss;
                        }
                        times.ends = now;
                        times.again += place.again;
                        times.wrong |= place.wrong;
                        times.unknown |= place.unknown;
                        times.next = place.next;
                        if place.last {
                            trace.instructions.extend(whole.take());
                        }
                    }
                    _ => {
                        let (num, why) = rest.split_once(',').unwrap_or((rest, ""));
                        // The work of a place that is not there any more has no effect.
                        let mut none = Place::default();
                        let place = window[at(num)?].as_mut().unwrap_or(&mut none);
                        match kind {
                            'h' => {
                                clock.again = letter(why);
                                place.again += 1;
                                place.miss |= why == "M";
                            }
                            'w' => {
                                clock.wrong = letter(why);
                                place.wrong = true;
                            }
                            'n' => place.unknown = true,
                            'v' => {}
                            'a' | 'b' | 'l' | 'm' | 's' | 'd' | 'f' | 'g' => {
                                place.starts.get_or_insert(now);
                                place.done = now;
                                if kind == 'l' {
                                    place.looks = Some((place.looks.map_or(now, |l| l.0), now));
                                }
                            }
                            _ => return Err(error()),
                        }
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

    // An instruction with two places, a load that looks twice, and a place that goes away.
    #[test]
    fn times() {
        let t = Trace::new(" r1,0,10 r2,1,10\n r3,1,12 xB\n l1 u1\n l1 h1,M\n m1\n a2\n r3,1,20 c1\n c2 w3,2\n b3 yP\n c3")
            .unwrap();
        let first = Times {
            enters: 0,
            starts: 2,
            done: 5,
            ends: 7,
            again: 1,
            next: 0x10,
            ..Times::default()
        };
        let second = Times {
            enters: 6,
            starts: 8,
            done: 8,
            ends: 9,
            wrong: true,
            next: 0x20,
            ..Times::default()
        };
        assert_eq!(t.instructions, [first, second]);
        assert_eq!(t.clocks.len(), 10);
        assert_eq!(
            (t.clocks[1].reason, t.clocks[8].single),
            (Some('B'), Some('P'))
        );
        assert_eq!(
            (t.clocks[3].again, t.clocks[7].wrong, t.clocks[2].busy),
            (Some('M'), Some('2'), 1)
        );
        assert!(t.clocks[2].has('l') && !t.clocks[2].has('m'));
    }

    // The load of this instruction is done last.
    #[test]
    fn looks() {
        let t = Trace::new(" r1,1,2\n l1\n h1,M\n\n l1\n m1\n c1").unwrap();
        assert_eq!(
            (t.instructions[0].looks, t.instructions[0].miss),
            ((1, 4), true)
        );
    }

    #[test]
    fn wrong_lines() {
        for line in ["c1", "r1", "axyz", "r1,0,zz", "q1"] {
            assert!(Trace::new(line).is_err(), "{line}");
        }
    }
}
