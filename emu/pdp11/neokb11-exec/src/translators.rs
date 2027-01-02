//! The translators of `--jit` (`kb11-soft-jit`), one for each memory.

use kb11_core_soft::State;
use kb11_soft_jit::{Jit, Stats};

use crate::process::Process;

/// More processes than this can take turns only if each one translates its code again. A translator needs up to 9 MB.
const MOST: usize = 8;

/// The translated code belongs to one memory. With a translator for each of them, the processes of a pipeline keep their
/// code when they take turns.
pub struct Translators {
    /// With the number of the memory ([`crate::space::Space::id`]), the last one that ran first.
    all: Vec<(u64, Jit)>,
}

impl Translators {
    pub fn new() -> Result<Self, String> {
        let first = Jit::new().map_err(|e| format!("--jit: {e}"))?;
        // No memory has the number 0.
        Ok(Self {
            all: vec![(0, first)],
        })
    }

    /// The translator of a memory. It knows all changes of this memory.
    fn select(&mut self, p: &mut Process) -> &mut Jit {
        let id = p.space.id;
        let known = self.all.iter().position(|t| t.0 == id);
        let n = known.unwrap_or_else(|| {
            // Without memory for a new one, the oldest one has to do it.
            if self.all.len() < MOST
                && let Ok(jit) = Jit::new()
            {
                self.all.push((id, jit));
            }
            self.all.len() - 1
        });
        self.all[..=n].rotate_right(1);
        let (owner, jit) = &mut self.all[0];
        if *owner == id && known.is_some() {
            for (address, bytes) in p.space.take_dirty() {
                jit.invalidate_phys(address, bytes);
            }
        } else {
            if *owner != id {
                jit.flush();
                *owner = id;
            }
            p.space.clear_dirty();
        }
        jit
    }

    /// As [`crate::detail::steps`].
    pub fn steps(&mut self, p: &mut Process, limit: u64) -> u64 {
        let done = self.select(p).run(&mut p.cpu, &mut p.space, limit);
        // The HALT of the vector does not count.
        done - u64::from(done != 0 && p.cpu.state() == State::Halt)
    }

    pub fn stats(&self) -> Stats {
        self.all.iter().map(|t| t.1.stats).sum()
    }
}
