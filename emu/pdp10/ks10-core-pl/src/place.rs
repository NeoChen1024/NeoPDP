//! The guest memory in the memory of the PS.

use ks10_machine::memory::Region;
use plio::mmio::Mapping;
use plio::place::Design;

use crate::regmap::core as map;

pub static DESIGN: Design = Design {
    window: map::WINDOW_BYTES,
    base: map::HP_BASE,
    size: map::HP_SIZE,
    id: (map::ID, map::ID_VALUE),
    version: (map::VERSION, map::VERSION_VALUE),
    clocks: [map::CLOCKS_LO, map::CLOCKS_HI],
    trace: map::TRACE,
    trace_position: map::TRACE_POS,
    lamps: map::PANEL_LAMPS,
};

/// 8 bytes for each word (docs/pdp10/memory-word.md).
pub struct Mapped(pub Mapping);

impl Region for Mapped {
    fn read(&self, a: usize) -> u64 {
        self.0.read64(8 * a)
    }
    fn write(&mut self, a: usize, w: u64) {
        self.0.write64(8 * a, w);
    }
}
