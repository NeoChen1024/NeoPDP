//! The pipelined core in the PL as the processor of a machine (docs/pdp10/core.md,
//! "PS integration").
//!
//! [`Machine`] has a `ks10-core-soft` machine with the devices, the 8080, the
//! timer and the instruction count. The core does the instructions between two
//! events in its place. The core is that of the board, or the Verilator model of
//! the same logic (`tb/pdp10/core/tb_pl.cpp`): the code is the same.

mod cells;
pub mod machine;
pub mod place;
/// The registers of the core, from `spec/pdp10/regmap.toml`.
#[rustfmt::skip]
pub mod regmap;
pub mod state;

pub use machine::{Error, Machine};

#[cfg(test)]
mod tests {
    use crate::regmap::core as map;

    // The expected values are from spec/pdp10/regmap.toml, read by hand.
    #[test]
    fn generated_map() {
        assert_eq!(map::ID.reset, map::ID_VALUE);
        assert_eq!(map::ID_VALUE, 0x5044_5058);
        assert_eq!(map::STATUS.offset, 0x044);
        assert_eq!(map::forget::LINES.mask(), 0x0FFE_0000);
        assert_eq!(map::CELLS.word_offset(8191), Some(0xFFFC));
        assert_eq!(map::status::STATE.max(), 3);
        assert_eq!(map::TRACE.word_offset(511), Some(0x17FC));
        assert_eq!(map::HP_BASE % map::HP_SIZE, 0);
    }
}
