//! The registers of the devices, as a processor in the PL sees them (docs/pdp11/core.md, "The
//! registers of the devices"): what it can do with an access while the devices do not run.
//! `rtl/common/unibus/unibus_cells.sv` has a word with marks for each register.

/// What an access to a register needs from its device (`quiet`, `early` and `plain` in
/// spec/common/unibus.toml). Each machine has a table of them, and the conditions of the devices.
#[derive(Clone, Copy, Debug)]
pub struct Marks {
    /// The address on the bus of the machine.
    pub address: u32,
    pub quiet_read: bool,
    pub quiet_write: bool,
    pub early_read: bool,
    pub early_write: bool,
    pub plain: bool,
}

/// What an access does without the device. The default is a register that the processor cannot use: it leaves the
/// complete instruction to the PS.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// The word of a read, if the processor does not need the device for it. It stays until something changes the
    /// device.
    pub word: Option<u16>,
    /// The read has an effect, and the device must learn of it before the next instruction.
    pub read_stops: bool,
    /// The device can get a write later.
    pub posts: bool,
    /// The same for a write as `read_stops`. Without it, a write changes only this register.
    pub post_stops: bool,
    /// A write sets all bits, and a read gives them back.
    pub plain: bool,
}

impl Cell {
    /// The marks of [`Cell::bits`]: a read takes the word, a write goes to the queue, and the processor stops after the
    /// instruction with the read or with the write.
    pub const READ: u32 = 1 << 16;
    pub const POST: u32 = 1 << 17;
    pub const READ_STOPS: u32 = 1 << 18;
    pub const POST_STOPS: u32 = 1 << 19;

    /// The cell of a register whose device is there. `word` is that of a read, if the device can tell it now, and
    /// `writes` tells if a write has no effect on another register.
    #[inline]
    pub fn of(marks: &Marks, word: Option<u16>, writes: bool) -> Self {
        let quiet = marks.quiet_write && writes;
        Self {
            word: word.filter(|_| marks.quiet_read || marks.early_read),
            read_stops: marks.early_read,
            posts: marks.quiet_write || marks.early_write,
            post_stops: !quiet,
            plain: marks.plain && quiet,
        }
    }

    /// The word of the memory CELLS of a register map, which has the same form in each machine.
    #[inline]
    pub fn bits(&self) -> u32 {
        let flag = |on: bool, bit: u32| if on { bit } else { 0 };
        let quiet = self.posts && !self.post_stops;
        let read = match self.word {
            // Without `plain`, the word after a quiet write is not that of the write.
            Some(w) if !quiet || self.plain => {
                Self::READ | flag(self.read_stops, Self::READ_STOPS) | u32::from(w)
            }
            _ => 0,
        };
        read | flag(self.posts, Self::POST) | flag(self.posts && self.post_stops, Self::POST_STOPS)
    }
}

/// The words of CELLS that the logic has, one for each entry of a table of [`Marks`].
pub struct Shadow<const N: usize>([u32; N]);

/// The memory CELLS is 0 at the start of a driver.
impl<const N: usize> Default for Shadow<N> {
    fn default() -> Self {
        Self([0; N])
    }
}

impl<const N: usize> Shadow<N> {
    /// The entry must have `bits` ([`Cell::bits`]). Returns true if the logic has another word.
    #[inline]
    pub fn update(&mut self, n: usize, bits: u32) -> bool {
        std::mem::replace(&mut self.0[n], bits) != bits
    }

    /// The program wrote the bits of `mask` of a register. The logic did this in its copy too, if a read takes the word
    /// from there. Returns true if the device must work before the next instruction.
    #[inline]
    pub fn wrote(&mut self, n: usize, word: u16, mask: u16) -> bool {
        let cell = &mut self.0[n];
        if *cell & Cell::POST_STOPS != 0 {
            return true;
        }
        if *cell & Cell::READ != 0 {
            *cell = *cell & !u32::from(mask) | u32::from(word & mask);
        }
        false
    }
}

/// The bits of a write, from the field BYTES of the register POSTED.
pub fn byte_mask(bytes: u32) -> u16 {
    [0, 0xFF, 0xFF00, 0xFFFF][bytes as usize & 3]
}

/// Entries of a table of [`Marks`], a bit for each: those whose cell can be another one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed(u64);

impl Changed {
    pub const NONE: Self = Self(0);

    pub const fn all(table: &[Marks]) -> Self {
        assert!(table.len() <= 64);
        Self(u64::MAX >> (64 - table.len()))
    }

    /// The entries with an address from `first` on and before `end`.
    pub const fn between(table: &[Marks], first: u32, end: u32) -> Self {
        let mut all = 0;
        let mut n = 0;
        while n < table.len() {
            if first <= table[n].address && table[n].address < end {
                all |= 1 << n;
            }
            n += 1;
        }
        Self(all)
    }

    /// The entry with the register at `address`.
    pub const fn one(table: &[Marks], address: u32) -> Self {
        Self::between(table, address & !1, (address & !1) + 2)
    }

    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn add(&mut self, other: Self) {
        *self = self.with(other);
    }

    pub fn has(self, n: usize) -> bool {
        self.0 >> n & 1 != 0
    }
}

/// The numbers of the entries.
impl Iterator for Changed {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        let n = self.0.trailing_zeros();
        self.0 &= self.0.wrapping_sub(1);
        (n < 64).then_some(n as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn marks(address: u32) -> Marks {
        Marks {
            address,
            quiet_read: true,
            quiet_write: true,
            early_read: false,
            early_write: false,
            plain: true,
        }
    }

    // The bits of docs/pdp11/regmap.md, CELLS.
    #[test]
    fn the_word_for_the_logic() {
        let quiet = marks(0);
        let bits = |m: &Marks, word, writes| Cell::of(m, word, writes).bits();
        assert_eq!(bits(&quiet, Some(0o1234), true), 0x3_0000 | 0o1234);
        // The device is busy: a write has an effect, and a read does not wait for it.
        assert_eq!(bits(&quiet, Some(5), false), 0xB_0005);
        assert_eq!(bits(&quiet, None, true), 0x2_0000);
        // The program cannot read back what it wrote.
        let masked = Marks {
            plain: false,
            ..quiet
        };
        assert_eq!(bits(&masked, Some(5), true), 0x2_0000);
        let early = Marks {
            early_read: true,
            quiet_read: false,
            quiet_write: false,
            early_write: true,
            plain: false,
            address: 0,
        };
        assert_eq!(bits(&early, Some(7), true), 0xF_0007);
        assert_eq!(Cell::default().bits(), 0);
    }

    #[test]
    fn the_copy_of_the_logic() {
        let mut s = Shadow::<2>::default();
        assert!(!s.update(1, 0));
        let plain = Cell::READ | Cell::POST | 0o1234;
        assert!(s.update(1, plain) && !s.update(1, plain));
        // The logic changed its word, so the PS need not write the same one.
        assert!(!s.wrote(1, 0o177777, byte_mask(1)));
        assert!(!s.update(1, Cell::READ | Cell::POST | 0o1377));
        assert!(!s.wrote(1, 0, byte_mask(2)));
        assert!(!s.update(1, Cell::READ | Cell::POST | 0o377));
        // It did not change that of a write with an effect, or that of a register without reads.
        for bits in [plain | Cell::POST_STOPS, Cell::POST] {
            s.update(0, bits);
            assert_eq!(s.wrote(0, 7, byte_mask(3)), bits & Cell::POST_STOPS != 0);
            assert!(!s.update(0, bits));
        }
    }

    #[test]
    fn sets_of_entries() {
        const TABLE: [Marks; 4] = [marks(0o10), marks(0o12), marks(0o20), marks(0o24)];
        assert_eq!(Changed::all(&TABLE).collect::<Vec<_>>(), [0, 1, 2, 3]);
        let two = Changed::between(&TABLE, 0o12, 0o24);
        assert_eq!(two.collect::<Vec<_>>(), [1, 2]);
        assert_eq!(Changed::one(&TABLE, 0o13), Changed::one(&TABLE, 0o12));
        assert_eq!(Changed::one(&TABLE, 0o22), Changed::NONE);
        let rest = Changed::all(&TABLE).without(two);
        assert!(rest.has(0) && !rest.has(1) && rest.has(3));
        assert_eq!(rest.with(two), Changed::all(&TABLE));
    }
}
