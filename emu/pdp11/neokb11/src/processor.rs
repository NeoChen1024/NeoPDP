//! The machine with its processor: `kb11-core-soft`, or the core in the PL
//! (docs/pdp11/core.md, "The core and the PS"). The devices are the same.

use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use kb11_core_pl::Marks;
use kb11_machine::{Machine, State, Time};
use serde::Deserialize;

/// The processor of a run (`[machine] cpu`, `run --cpu`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Soft,
    /// The core in the PL.
    Pl,
}

impl Kind {
    pub fn parse(s: &str) -> Result<Kind, String> {
        match s {
            "soft" => Ok(Kind::Soft),
            "pl" => Ok(Kind::Pl),
            _ => Err(format!("cpu \"{s}\": soft or pl expected")),
        }
    }
}

/// Where the processor is.
#[derive(Clone, Debug, Default)]
pub struct Choice {
    pub kind: Kind,
    /// The Verilator model in place of the board, for [`Kind::Pl`].
    pub model: Option<PathBuf>,
}

pub enum Processor {
    Soft(Box<Machine>),
    Pl(Box<kb11_core_pl::Machine>),
}

impl Processor {
    /// A machine with `memory` bytes of memory.
    pub fn new(choice: &Choice, memory: usize) -> Result<Self, String> {
        let m = Machine::new(memory);
        Ok(match (choice.kind, &choice.model) {
            (Kind::Soft, _) => Self::Soft(Box::new(m)),
            (Kind::Pl, None) => Self::Pl(Box::new(kb11_core_pl::Machine::on_board(m)?)),
            (Kind::Pl, Some(p)) => Self::Pl(Box::new(kb11_core_pl::Machine::on_model(m, p)?)),
        })
    }

    pub fn step(&mut self) -> Result<State, String> {
        match self {
            Self::Soft(m) => Ok(m.step(m.time() + 1)),
            Self::Pl(m) => {
                m.set_marks(Marks::default());
                m.step()
            }
        }
    }

    #[inline]
    pub fn step_idle(
        &mut self,
        until: Time,
        waiting: &AtomicBool,
    ) -> Result<(State, Time), String> {
        match self {
            Self::Soft(m) => Ok(m.step_idle(until)),
            Self::Pl(m) => {
                m.set_marks(Marks::default());
                m.step_idle(until, waiting)
            }
        }
    }

    /// The PC and the PS after the last instructions, from the core in the PL.
    pub fn last(&mut self) -> Option<Vec<(u16, u16)>> {
        match self {
            Self::Soft(_) => None,
            Self::Pl(m) => Some(m.last()),
        }
    }

    /// Completes the state of the processor, which can be in the core.
    pub fn sync(&mut self) {
        if let Self::Pl(m) = self {
            m.sync();
        }
    }

    /// The state changes from outside of a step, or something reads the processor.
    pub fn wake(&mut self) {
        match self {
            Self::Soft(m) => m.wake(),
            Self::Pl(m) => m.wake(),
        }
    }

    /// As `engine::Machine::batch`. The engine can stop the core in the PL at any time.
    pub fn batch(&self) -> Option<u64> {
        match self {
            Self::Soft(_) => Some(1000),
            Self::Pl(_) => None,
        }
    }

    /// What the core in the PL did, for `--stats`.
    pub fn pl_stats(&mut self) -> Option<String> {
        let Self::Pl(m) = self else {
            return None;
        };
        let (clocks, waits) = m.clocks();
        let c = m.counts;
        let rate = |clocks: u64| c.logic as f64 / clocks.max(1) as f64;
        Some(format!(
            "{} instructions in the logic, {:.3} for each clock, {:.3} without the waits for the PS; \
             {} accesses that waited and {} that did not, {} instructions on the PS, {} starts",
            c.logic,
            rate(clocks),
            rate(clocks - waits),
            c.accesses,
            c.posted,
            c.alone,
            c.starts,
        ))
    }
}

impl Deref for Processor {
    type Target = Machine;
    fn deref(&self) -> &Machine {
        match self {
            Self::Soft(m) => m,
            Self::Pl(m) => m,
        }
    }
}

impl DerefMut for Processor {
    fn deref_mut(&mut self) -> &mut Machine {
        match self {
            Self::Soft(m) => m,
            Self::Pl(m) => m,
        }
    }
}
