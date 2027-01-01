//! Two machines with the same input: the core in the PL, and `kb11-core-soft`. Their states must
//! be the same.
//!
//! KB11_PL_MODEL is the Verilator model of the core with its registers, or `board`.

use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use kb11_core_pl::Machine;
use kb11_core_soft::Bus;
use kb11_machine::State;

/// The core, or a message that the test is skipped.
pub fn model() -> Option<OsString> {
    let model = std::env::var_os("KB11_PL_MODEL");
    if model.is_none() {
        eprintln!("SKIPPED: KB11_PL_MODEL is not set");
    }
    model
}

pub struct Pair {
    pub pl: Machine,
    pub soft: kb11_machine::Machine,
}

impl Pair {
    /// Two machines from `new`.
    pub fn new(model: &OsString, new: impl Fn() -> kb11_machine::Machine) -> Self {
        let pl = match model.to_str() {
            Some("board") => Machine::on_board(new()),
            _ => Machine::on_model(new(), Path::new(model)),
        };
        Self {
            pl: pl.unwrap(),
            soft: new(),
        }
    }

    /// Does the same to both.
    pub fn both(&mut self, f: impl Fn(&mut kb11_machine::Machine)) {
        self.pl.sync();
        f(&mut self.pl);
        f(&mut self.soft);
    }

    /// Runs both for at most `time`, and compares them.
    pub fn run(&mut self, time: u64) -> Result<State, String> {
        let end = self.pl.time() + time;
        let (state, _) = self.pl.step_idle(end, &AtomicBool::new(false))?;
        while self.soft.time() < self.pl.time() && self.soft.cpu.state() != State::Halt {
            self.soft.step_idle(self.pl.time());
        }
        self.pl.sync();
        self.compare()?;
        Ok(state)
    }

    /// All that is not the memory.
    pub fn compare(&mut self) -> Result<(), String> {
        let (a, b) = (view(&self.pl), view(&self.soft));
        if a != b {
            let trace = self.pl.trace();
            let memory = self.compare_memory();
            return Err(format!(
                "the core has\n{a}\nkb11-core-soft has\n{b}\n{trace}\nthe memory: {memory:?}"
            ));
        }
        Ok(())
    }

    /// The memory.
    pub fn compare_memory(&self) -> Result<(), String> {
        let (a, b) = (self.pl.bus.memory.copy(), self.soft.bus.memory.copy());
        match a.iter().zip(&b).position(|(a, b)| a != b) {
            None => Ok(()),
            Some(n) => Err(format!(
                "the byte at {n:o} is {:o}, and must be {:o}",
                a[n], b[n]
            )),
        }
    }
}

/// The state of a machine as text, without the memory.
fn view(m: &kb11_machine::Machine) -> String {
    let octal = |words: &[u16]| {
        let words: Vec<String> = words.iter().map(|w| format!("{w:06o}")).collect();
        words.join(" ")
    };
    let s = m.cpu.core_state();
    let (base, descriptor): (Vec<u16>, Vec<u16>) = m.cpu.pages().iter().copied().unzip();
    // The words at the last instructions, if there is no relocation.
    let memory = m.bus.memory.copy();
    let end = usize::from(s.pc & !1).min(memory.len());
    let code = memory[end.saturating_sub(96)..end].as_chunks::<2>().0;
    let code: Vec<u16> = code.iter().map(|w| u16::from_le_bytes(*w)).collect();
    format!(
        "{} {:?}, PC {:06o} PS {:06o} SPL {}\n{}\n{}\n{}\nFPS {:06o} AC {:016x?} exception {:o} at {:06o}\nbefore the PC: {}\nrequest {}, quiet to {}, {} characters",
        m.time(),
        m.cpu.state(),
        s.pc,
        s.ps,
        s.hold,
        octal(&s.registers),
        octal(&base),
        octal(&descriptor),
        m.cpu.fpp.status,
        m.cpu.fpp.ac,
        m.cpu.fpp.code,
        m.cpu.fpp.address,
        octal(&code),
        m.bus.request(),
        m.bus.quiet(),
        m.bus.console.output.len(),
    )
}
