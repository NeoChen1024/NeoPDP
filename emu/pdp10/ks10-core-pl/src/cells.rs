//! The registers of the devices in the memory CELLS of `spec/pdp10/regmap.toml`: the number of a
//! word for an I/O address, as rtl/pdp10/core/pdp10_cells.sv has it.

use ks10_machine::devregs::uba;

/// The part of an adapter that has its registers: these have an address for each word, and not for each byte.
const OWN: u32 = 0o763000;
/// The first address of a Unibus with a cell.
const FIRST: u32 = 0o760000;

/// The number of the word for an I/O address, if the logic has one.
pub const fn place(address: u32) -> Option<usize> {
    let (adapter, a) = (address >> 18, address & 0o777777);
    if !matches!(adapter, 1 | 3) || a < FIRST {
        return None;
    }
    let low = match a & 0o777000 {
        OWN if a >= OWN + 0o200 => return None,
        OWN => (OWN - FIRST) / 2 + (a & 0o177),
        _ => (a - FIRST) / 2,
    };
    Some(((adapter >> 1) << 12 | low) as usize)
}

/// The I/O address of a word.
pub const fn address(place: u32) -> u32 {
    let (adapter, low) = (place >> 12 << 1 | 1, place & 0o7777);
    let own = (OWN - FIRST) / 2;
    let a = if low & !0o377 == own {
        OWN | low & 0o177
    } else {
        FIRST + 2 * low
    };
    adapter << 18 | a
}

/// The page RAM of the two adapters. Its writes tell no device anything, so they wait for the next stop
/// (`quiet` of PAGE in spec/pdp10/devices.toml).
pub fn maps() -> impl Iterator<Item = u32> {
    [1, 3]
        .into_iter()
        .flat_map(|a| (0..uba::PAGE_COUNT).map(move |n| a << 18 | (uba::PAGE + n)))
}

#[cfg(test)]
mod tests {
    use ks10_machine::devregs::{DISK, DZ0, MARKS, rh11};

    use super::*;

    // Worked out by hand from the description of CELLS in spec/pdp10/regmap.toml.
    #[test]
    fn the_numbers() {
        let disk = place(DISK.at(rh11::CS1));
        assert_eq!(disk, Some(0o16700 / 2));
        assert_eq!(place(DZ0.at(2)), Some(0o10000 + 0o12 / 2));
        assert_eq!(place(1 << 18 | uba::PAGE), Some(0o1400));
        assert_eq!(place(3 << 18 | uba::STA), Some(0o11500));
        for none in [
            0o100000,
            2 << 18 | 0o776700,
            1 << 18 | 0o757776,
            1 << 18 | 0o763200,
        ] {
            assert_eq!(place(none), None, "{none:o}");
        }
    }

    #[test]
    fn each_register_has_its_own_word() {
        let mut all: Vec<_> = MARKS.iter().map(|m| m.address).chain(maps()).collect();
        for &a in &all {
            assert_eq!(address(place(a).unwrap() as u32), a, "{a:o}");
        }
        all.sort_unstable_by_key(|&a| place(a));
        assert!(all.windows(2).all(|w| place(w[0]) != place(w[1])));
    }
}
