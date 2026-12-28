//! Where the core is: the board, or a Verilator model as a child process.

use std::fs::File;
use std::path::Path;

use ks10_machine::memory::Region;
use plio::Regs;
use plio::mmio::Mapping;
use plio::place::{self, Design};

use crate::regmap::core as map;

/// The registers of the core and the guest memory that it uses.
pub struct Place {
    pub regs: Box<dyn Regs + Send>,
    pub region: Box<dyn Region>,
}

const DESIGN: Design = Design {
    window: map::WINDOW_BYTES,
    id: map::ID.offset,
    base: map::HP_BASE,
    size: map::HP_SIZE,
};

/// The guest memory in a mapping: 8 bytes for each word (docs/pdp10/memory-word.md).
struct Mapped {
    map: Mapping,
    /// The lock of the PL, on the board.
    _lock: Option<File>,
}

impl Region for Mapped {
    fn read(&self, a: usize) -> u64 {
        self.map.read64(8 * a)
    }
    fn write(&mut self, a: usize, w: u64) {
        self.map.write64(8 * a, w);
    }
}

impl From<place::Place> for Place {
    fn from(p: place::Place) -> Self {
        Place {
            regs: p.regs,
            region: Box::new(Mapped {
                map: p.memory,
                _lock: p.lock,
            }),
        }
    }
}

/// The board. The guest memory is the start of the reserved region.
pub fn on_board(words: usize) -> Result<Place, String> {
    place::on_board(&DESIGN, 8 * words).map(Place::from)
}

/// The model `program`.
pub fn on_model(program: &Path, words: usize) -> Result<Place, String> {
    place::on_model(&DESIGN, program, 8 * words).map(Place::from)
}
