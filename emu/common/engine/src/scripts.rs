//! The scripts and the texts that a client waits for.

use std::path::Path;
use std::sync::mpsc::Sender;

use serde_json::json;

use crate::script::Script;
use crate::{Command, Engine, Input, Machine, Reply};

/// The default limit of `expect`, in instructions.
pub const EXPECT_STEPS: u64 = 1_000_000_000;

/// A running script.
pub struct ScriptRun<C> {
    pub s: Script<C>,
    /// The output position after the last match.
    pub from: usize,
    /// The instruction count of the last step.
    pub at: u64,
    /// An expect that waits: text, limit, line.
    pub wait: Option<(Vec<u8>, u64, usize)>,
    /// The script of the command line: its failure ends the run. A script
    /// of `script run` only stops, so that the other users go on.
    pub startup: bool,
}

pub(crate) struct Expect {
    pub(crate) text: Vec<u8>,
    pub(crate) from: usize,
    pub(crate) until: u64,
    pub(crate) reply: Sender<(Reply, usize)>,
}

/// The end of the first match of `pat` in `hay`. The terminal has 7 bits for a character.
pub(crate) fn find(hay: &[u8], pat: &[u8]) -> Option<usize> {
    if pat.is_empty() {
        return Some(0);
    }
    hay.windows(pat.len())
        .position(|w| w.iter().zip(pat).all(|(a, b)| a & 0o177 == *b))
        .map(|k| k + pat.len())
}

impl<M: Machine> Engine<M> {
    /// Answers the clients that wait for a stop. Their expects cannot succeed now: the instruction count does not move.
    pub fn processor_stopped(&mut self, why: &str) {
        for e in std::mem::take(&mut self.expects) {
            let _ = e.reply.send((Reply::err(why), e.from));
        }
        for (from, reply) in std::mem::take(&mut self.waits) {
            let _ = reply.send((M::show(self), from));
        }
    }

    /// Answer the expects that have their text or their limit.
    pub(crate) fn check_expects(&mut self) {
        let out = self.m.output();
        let count = self.m.count();
        self.expects.retain(|e| {
            let from = e.from.min(out.len());
            let answer = if let Some(end) = find(&out[from..], &e.text) {
                (Reply::ok("", json!({"next": from + end})), from + end)
            } else if count >= e.until {
                (Reply::err("expect: the text did not come"), e.from)
            } else {
                return true;
            };
            let _ = e.reply.send(answer);
            false
        });
    }

    /// Start a script. Its first `expect` looks at the output that
    /// comes after this moment.
    pub fn set_script(&mut self, s: Script<M::Command>, startup: bool) {
        self.script = Some(ScriptRun {
            s,
            from: self.m.output().len(),
            at: self.m.count(),
            wait: None,
            startup,
        });
    }

    /// `script run FILE`: load a script while the machine runs.
    pub(crate) fn load_script(&mut self, path: &str) -> Result<String, String> {
        if let Some(r) = &self.script {
            return Err(format!("{} runs; give \"script stop\" first", r.s.name));
        }
        let s = Script::load(M::TABLE, Path::new(path))?;
        if s.steps
            .iter()
            .any(|(_, c)| matches!(c.command, Command::ScriptRun(_)))
        {
            return Err(format!("{path}: a script cannot start a script"));
        }
        let t = format!("{}: {} steps", s.name, s.steps.len());
        self.set_script(s, false);
        Ok(t)
    }

    fn script_fail(&mut self, line: usize, e: &str) {
        let Some(r) = self.script.take() else { return };
        let name = &r.s.name;
        if r.startup {
            self.notice(format!("{name}:{line}: {e}"));
            self.exit = 1;
            self.quit = true;
        } else {
            self.notice(format!("{name}:{line}: {e}; the script stops"));
        }
    }

    /// Do the steps of the script that are due.
    pub fn script_tick(&mut self) {
        loop {
            let Some(r) = &mut self.script else { return };
            if let Some((_, until, line)) = r.wait {
                if self.m.count() >= until {
                    self.script_fail(line, "expect: the text did not come");
                } else if !self.running {
                    self.script_fail(line, "expect: the processor stopped");
                }
                return;
            }
            let Some((line, call)) = r.s.steps.front().cloned() else {
                let name = r.s.name.clone();
                self.script = None;
                self.notice(format!("{name}: done"));
                return;
            };
            match call.command {
                Command::Expect { text, steps } => {
                    let from = r.from.min(self.m.output().len());
                    r.s.steps.pop_front();
                    if let Some(end) = find(&self.m.output()[from..], &text) {
                        r.from = from + end;
                        r.at = self.m.count();
                    } else {
                        let until = self.m.count().saturating_add(steps.unwrap_or(EXPECT_STEPS));
                        r.wait = Some((text, until, line));
                    }
                }
                Command::CtySend(b) => {
                    // The answer comes when the output is quiet
                    // (docs/pdp10/emulator.md, "Input without loss").
                    let quiet = self.m.quiet_at(M::QUIET);
                    if !quiet.is_some_and(|t| self.m.count() >= t.max(r.at)) {
                        if self.m.count() >= r.at.saturating_add(EXPECT_STEPS) {
                            self.script_fail(line, "send: the CTY output did not stop");
                        } else if !self.running {
                            self.script_fail(line, "send: the processor stopped");
                        }
                        return;
                    }
                    r.s.steps.pop_front();
                    r.at = self.m.count();
                    if let Err(e) = self.input(Input::Cty(b)) {
                        self.script_fail(line, &e);
                        return;
                    }
                }
                _ => {
                    r.s.steps.pop_front();
                    r.at = self.m.count();
                    let (tx, _rx) = std::sync::mpsc::channel();
                    if let Some((rep, _)) = self.command_now(call, 0, &tx)
                        && !rep.ok
                    {
                        self.script_fail(line, &rep.text);
                        return;
                    }
                    if self.quit {
                        return;
                    }
                }
            }
        }
    }

    /// Type the next text of `cty send --when-quiet` if it is due: by the
    /// rule of a script `send` (docs/pdp10/emulator.md, "Input without loss"),
    /// it comes when the output is quiet, here for the time of the
    /// text. It also waits until the guest took the text before it,
    /// which may have no echo.
    pub fn answer_tick(&mut self) {
        while let Some(&(_, quiet)) = self.answers.front() {
            if let Some(q) = quiet
                && (!self.m.input_taken()
                    || !self.m.quiet_at(q).is_some_and(|t| self.m.count() >= t))
            {
                return;
            }
            if let Some((b, _)) = self.answers.pop_front()
                && let Err(e) = self.input(Input::Cty(b))
            {
                self.notice(format!("cty send: {e}"));
            }
        }
    }

    /// After an instruction that printed: does the waiting expect match?
    pub(crate) fn script_match(&mut self, before: usize) -> bool {
        let out = self.m.output();
        let Some(r) = &mut self.script else {
            return false;
        };
        let Some((text, _, _)) = &r.wait else {
            return false;
        };
        let from = r.from.max(before.saturating_sub(text.len())).min(out.len());
        match find(&out[from..], text) {
            Some(end) => {
                r.from = from + end;
                r.at = self.m.count();
                r.wait = None;
                true
            }
            None => false,
        }
    }
}
