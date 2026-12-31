//! The stops: breakpoints with names, and the steps over a line, a call or the rest of a function. The emulator decides about
//! each stop, because it must not wait for the debugger at each instruction. So each place becomes an address with a condition.

use std::time::Duration;

use engine::command::quote;
use kb11_core_soft::view::{Mode, Space, View};
use kb11_debug::{Call, Place};

use crate::link::Moment;
use crate::{Kdb, Key, REGISTERS, address, condition, here, place_of};

/// The time between two looks at the keys while the machine runs.
const LOOK: Duration = Duration::from_millis(20);
/// The bytes that `csv` leaves on the stack.
const FRAME: u16 = 0o14;
/// The instructions of one line, at most: a loop without a call can be long.
const MOST: usize = 20_000;

/// Why a run ended.
enum End {
    /// At one of the places that the debugger gave it.
    There,
    /// At another stop, for this reason.
    Stopped(String),
    /// The machine still runs.
    Runs,
}

/// A place at which a run ends, for the emulator.
struct Goal {
    place: String,
    condition: String,
}

/// The program between two instructions.
struct Here {
    place: Place,
    /// The place behind the next instruction, and its first word.
    behind: Place,
    word: u16,
    line: Option<(String, u16)>,
    function: Option<String>,
    moment: Moment,
}

impl Here {
    /// JSR, EMT and TRAP, and BPT and IOT.
    fn is_call(&self) -> bool {
        let word = self.word;
        word & 0o177000 == 0o004000 || word & 0o177000 == 0o104000 || matches!(word, 3 | 4)
    }

    /// JSR PC
    fn is_function(&self) -> bool {
        self.word & 0o177700 == 0o004700
    }

    fn sp(&self) -> u16 {
        self.moment.cpu.registers()[6]
    }
}

/// The stack of this process at `sp`: another process has another memory at the same address.
fn same_stack(view: &View, sp: u16) -> Option<String> {
    let space = Space::D(view.mode());
    let physical = view.physical(space, sp).ok()?;
    Some(format!("&{space}:{sp:o}={physical:o}"))
}

impl Kdb {
    pub(crate) fn break_set(
        &mut self,
        at: &str,
        text: Option<&str>,
        once: bool,
    ) -> Result<String, String> {
        let result = self.look(|_, view| {
            let names = &self.names;
            let place = place_of(names, view, at, false)?;
            // A name alone means the function, and not an address. This is the same for its line.
            let (space, word) = at.split_once(':').unwrap_or(("k", at));
            let digit = word.starts_with(|c: char| c.is_ascii_digit());
            let number = word.contains('+') || digit && Space::parse(space, false).is_ok();
            let place = if number || REGISTERS.contains(&word) {
                place
            } else {
                names.after_csv(place)
            };
            let own = text.map(|t| condition(names, view, t)).transpose()?;
            let all = [names.overlay_condition(view, place), own];
            let all: Vec<String> = all.into_iter().flatten().collect();
            Ok::<_, String>((place, all.join(",")))
        });
        let (place, all) = result??;
        let mut label = self.label(place);
        if let Some(text) = text {
            label += &format!(" if {text}");
        }
        let command = if once { "break once" } else { "break set" };
        let line = format!(
            "{command} {} {all} --label {}",
            address(place),
            quote(&label)
        );
        self.link.text(&line)
    }

    pub(crate) fn watch_set(
        &mut self,
        at: &str,
        flags: &str,
        text: Option<&str>,
    ) -> Result<String, String> {
        let result = self.look(|_, view| {
            let place = place_of(&self.names, view, at, true)?;
            let own = text.map(|t| condition(&self.names, view, t)).transpose()?;
            Ok::<_, String>((place, own.unwrap_or_default()))
        });
        let (place, own) = result??;
        let mut label = self.label(place);
        if let Some(text) = text {
            label += &format!(" if {text}");
        }
        let line = format!(
            "watch set {} {own}{flags} --label {}",
            address(place),
            quote(&label)
        );
        self.link.text(&line)
    }

    fn here(&self) -> Result<Here, String> {
        let result = self.look(|moment, view| {
            if moment.running {
                return Err("the processor runs: give \"cpu halt\" first".into());
            }
            let place = here(&self.names, view);
            let word = self.names.word(view, place)?;
            let length = self.names.instruction(view, place)?.1;
            let address = (place.address + u32::from(length)) & 0o177_777;
            Ok(Here {
                place,
                behind: Place { address, ..place },
                word,
                line: self.names.line(place).map(|(f, n)| (f.to_string(), n)),
                function: self.names.function(place).map(String::from),
                moment: Moment {
                    cpu: moment.cpu.clone(),
                    stopped: moment.stopped.clone(),
                    text: String::new(),
                    ..*moment
                },
            })
        });
        result?
    }

    /// Runs to one of these places, or to another stop.
    fn run_to(&mut self, goals: &[Goal]) -> Result<End, String> {
        let mut numbers = Vec::new();
        let mut set = || {
            for goal in goals {
                let label = "--label \"the end of the step\"";
                let line = format!("break once {} {} {label}", goal.place, goal.condition);
                let reply = self.link.send(&line)?;
                numbers.push(reply["result"]["number"].as_u64().unwrap_or(0));
            }
            Ok(())
        };
        let end = set().and_then(|()| self.go("cpu continue"));
        for number in &numbers {
            // The one that stopped the machine is not there any more.
            let _ = self.link.send(&format!("break clear {number}"));
        }
        let end = end?;
        if let End::Stopped(why) = &end {
            let own = |n: &u64| why.starts_with(&format!("breakpoint {n}:"));
            if numbers.iter().any(own) {
                return Ok(End::There);
            }
        }
        Ok(end)
    }

    /// Lets the machine go on, and waits until it stops.
    fn go(&self, command: &str) -> Result<End, String> {
        self.link.send(command)?;
        let stop = self.link.wait()?;
        let moment = loop {
            let Some(keys) = self.keys else {
                break stop.recv().map_err(|e| e.to_string())??;
            };
            if let Ok(moment) = stop.try_recv() {
                break moment?;
            }
            match keys(LOOK) {
                Some(Key::Halt) => {
                    self.link.send("cpu halt")?;
                }
                Some(Key::Leave) => return Ok(End::Runs),
                None => {}
            }
        };
        Ok(End::Stopped(moment.stopped.unwrap_or_default()))
    }

    /// What a command shows when the machine is at a stop again.
    fn report(&mut self, end: End, instruction: bool) -> Result<String, String> {
        match end {
            End::There => self.place_text(instruction),
            End::Runs => Ok("the machine runs".into()),
            End::Stopped(why) => {
                let why = self.named(why)?;
                Ok(format!("{why}\n{}", self.place_text(instruction)?))
            }
        }
    }

    pub(crate) fn go_on(&mut self) -> Result<String, String> {
        let end = self.go("cpu continue")?;
        self.report(end, false)
    }

    /// After steps that the emulator did: its text has the reason of another stop before the line with the PC.
    pub(crate) fn after_step(&mut self, text: &str) -> Result<String, String> {
        let why = text.lines().find(|l| !l.starts_with("PC "));
        let end = why.map_or(End::There, |why| End::Stopped(why.into()));
        self.report(end, true)
    }

    /// The end of the call that is the next instruction.
    fn behind(&self, here: &Here) -> Result<Goal, String> {
        let csv = self.names.after_csv(here.place) == here.behind;
        // The code behind another link register than the PC can leave data on the stack, as `csv` does with its frame.
        let known = csv || here.is_function() || here.word & 0o177000 != 0o004000;
        let sp = here.sp().wrapping_sub(if csv { FRAME } else { 0 });
        self.look(|_, view| {
            let overlay = self.names.overlay_condition(view, here.behind);
            let stack = known.then(|| format!("sp>={sp:o}"));
            let all = [overlay, stack, same_stack(view, sp)];
            Goal {
                place: address(here.behind),
                condition: all.into_iter().flatten().collect::<Vec<_>>().join(","),
            }
        })
    }

    pub(crate) fn next(&mut self) -> Result<String, String> {
        let here = self.here()?;
        let end = self.over(&here)?;
        self.report(end, true)
    }

    /// The next instruction. A call runs to its end.
    fn over(&mut self, here: &Here) -> Result<End, String> {
        if here.is_call() {
            let goal = self.behind(here)?;
            return self.run_to(&[goal]);
        }
        self.one(here)
    }

    /// One instruction of the program. If an interrupt came before it, its handler runs to its end.
    fn one(&mut self, before: &Here) -> Result<End, String> {
        let text = self.link.text("cpu step")?;
        if let Some(why) = text.lines().find(|l| !l.starts_with("PC ")) {
            return Ok(End::Stopped(why.into()));
        }
        let interrupted = self.look(|moment, view| {
            const KERNEL: usize = 12;
            let sp = before.moment.cpu.all_registers()[KERNEL];
            let below = |n| view.word(Space::D(Mode::Kernel), sp.wrapping_sub(n)).ok();
            view.mode() == Mode::Kernel
                && moment.cpu.registers()[6] <= sp.wrapping_sub(4)
                && below(2) == Some(before.moment.cpu.ps())
                && below(4) == Some(before.place.address as u16)
        })?;
        if !interrupted {
            return Ok(End::There);
        }
        // The state from before the step has the pages of the program, but the memory is that of now.
        let goal = self.look(|_, now| {
            let view = View {
                cpu: &before.moment.cpu,
                memory: now.memory,
            };
            let overlay = self.names.overlay_condition(&view, before.place);
            let all = [overlay, same_stack(&view, before.sp())];
            Goal {
                place: address(before.place),
                condition: all.into_iter().flatten().collect::<Vec<_>>().join(","),
            }
        })?;
        self.run_to(&[goal])
    }

    /// The next instruction. A call stops in its function, if the source of this function is known.
    fn into(&mut self, here: &Here) -> Result<End, String> {
        if !here.is_function() {
            return self.over(here);
        }
        let back = self.behind(here)?;
        match self.one(here)? {
            End::There => {}
            end => return Ok(end),
        }
        let goal = self.look(|_, view| {
            let names = &self.names;
            let now = crate::here(names, view);
            let Space::I(mode) = now.space else {
                return None;
            };
            // A function in an overlay has a thunk.
            let symbols = names.of(mode)?;
            let place = match symbols.thunk(now.address as u16) {
                Some(function) => {
                    let (overlay, at) = symbols.find(function)?;
                    Place {
                        space: now.space,
                        overlay,
                        address: at.into(),
                    }
                }
                None => now,
            };
            names.line(place)?;
            let place = names.after_csv(place);
            Some((
                place == now,
                Goal {
                    place: address(place),
                    condition: names.overlay_condition(view, place).unwrap_or_default(),
                },
            ))
        })?;
        match goal {
            Some((true, _)) => Ok(End::There),
            Some((false, goal)) => self.run_to(&[goal, back]),
            None => self.run_to(&[back]),
        }
    }

    /// `step` and `next`
    pub(crate) fn step_lines(&mut self, over: bool, count: u64) -> Result<String, String> {
        for n in 1..=count {
            let start = self.here()?;
            let mut here = start;
            let (line, function) = (here.line.clone(), here.function.clone());
            let mut end = None;
            for _ in 0..MOST {
                let done = if over {
                    self.over(&here)?
                } else {
                    self.into(&here)?
                };
                if !matches!(done, End::There) {
                    end = Some(done);
                    break;
                }
                here = self.here()?;
                // Without lines, a step is an instruction.
                let other = here.line.is_some() && (here.line != line || here.function != function);
                if line.is_none() || other {
                    end = Some(End::There);
                    break;
                }
                if self
                    .keys
                    .is_some_and(|k| k(Duration::ZERO) == Some(Key::Halt))
                {
                    end = Some(End::Stopped("the step is not at its end".into()));
                    break;
                }
            }
            let end = end.unwrap_or_else(|| {
                End::Stopped(format!("the line has more than {MOST} instructions"))
            });
            if n == count || !matches!(end, End::There) {
                return self.report(end, false);
            }
        }
        self.place_text(false)
    }

    pub(crate) fn finish(&mut self) -> Result<String, String> {
        self.here()?;
        let goal = self.look(|_, view| {
            let calls = self.names.calls(view);
            let [
                Call {
                    after: Some(sp), ..
                },
                caller,
                ..,
            ] = &calls[..]
            else {
                return Err("cpu finish: the return address of this function is not known");
            };
            let overlay = self.names.overlay_condition(view, caller.place);
            let all = [overlay, Some(format!("sp>={sp:o}")), same_stack(view, *sp)];
            Ok(Goal {
                place: address(caller.place),
                condition: all.into_iter().flatten().collect::<Vec<_>>().join(","),
            })
        });
        let end = self.run_to(&[goal??])?;
        let there = matches!(end, End::There);
        let mut text = self.report(end, false)?;
        if there {
            let r0 = self.link.moment()?.cpu.registers()[0];
            text += &format!("\nR0 {r0:06o}");
        }
        Ok(text)
    }
}
