//! The core of the PDP-11 in the PL as the processor of a machine (docs/pdp11/core.md, "The
//! core and the PS").
//!
//! [`Machine`] has a `kb11-machine` machine with the devices, the time and the processor
//! `kb11-core-soft`. The core does the instructions between two events in its place. The core is
//! that of the board, or the Verilator model of the same logic (`tb/common/pl/tb_pl.cpp`): the
//! code is the same.

pub mod machine;
mod place;
/// The registers of the core, from `spec/pdp11/regmap.toml`.
#[rustfmt::skip]
pub mod regmap;
mod state;

pub use machine::{Machine, Marks, Panel, Watch};
pub use place::DESIGN;

#[cfg(test)]
mod tests {
    use crate::regmap::core as map;

    // The expected values are from spec/pdp11/regmap.toml, read by hand.
    #[test]
    fn generated_map() {
        assert_eq!(map::ID.reset, map::ID_VALUE);
        assert_eq!(map::ID_VALUE.to_be_bytes(), *b"KB11");
        assert_eq!(map::status::ADDRESS.mask(), 0x000F_FF80);
        assert_eq!(map::CELLS.word_offset(4095), Some(0x7FFC));
        assert_eq!(map::HP_BASE % map::HP_SIZE, 0);
    }
}
