//! Which words of the physical memory are in translated blocks.
//!
//! The data of a program can follow its code directly, so a store next to the code must cost nothing. A first table has one
//! byte for each 512 bytes of memory. Only if it is not zero, the generated code looks at the second one, which has a bit for
//! each word.

/// The physical memory that the tables describe: 22 bits.
const MEMORY: usize = 4 << 20;
const AREA_SHIFT: u32 = 9;
const AREAS: usize = MEMORY >> AREA_SHIFT;
/// The words of a byte in the second table: `address >> 4`, and its bit is `address >> 1 & 7`.
const BITS: usize = MEMORY / 2 / 8;

pub struct CodeMap {
    /// Each table has one byte more, because a store of more than one word reads two bytes.
    areas: Box<[u8]>,
    words: Box<[u8]>,
}

impl CodeMap {
    pub fn new() -> Self {
        Self {
            areas: vec![0; AREAS + 1].into(),
            words: vec![0; BITS + 1].into(),
        }
    }

    /// The addresses of both tables for the generated code.
    pub fn addresses(&self) -> [usize; 2] {
        [self.areas.as_ptr() as usize, self.words.as_ptr() as usize]
    }

    /// The words of a block, which are in the memory.
    pub fn mark(&mut self, address: u32, bytes: u32) {
        for word in address / 2..(address + bytes).div_ceil(2) {
            self.words[word as usize / 8] |= 1 << (word % 8);
            self.areas[(word >> (AREA_SHIFT - 1)) as usize] = 1;
        }
    }

    /// Takes the marks of a block away, and maybe those of other words near it: for the removal of all blocks.
    pub fn clear(&mut self, address: u32, bytes: u32) {
        let end = (address + bytes) as usize;
        self.words[address as usize >> 4..end.div_ceil(16)].fill(0);
        self.areas[address as usize >> AREA_SHIFT..end.div_ceil(1 << AREA_SHIFT)].fill(0);
    }

    /// A word of this range is in a block.
    pub fn has(&self, address: u32, bytes: u32) -> bool {
        let first = (address as usize).min(MEMORY);
        let end = first.saturating_add(bytes as usize).min(MEMORY);
        let mut at = first;
        while at < end {
            let next = ((at >> AREA_SHIFT) + 1) << AREA_SHIFT;
            if self.areas[at >> AREA_SHIFT] != 0
                && (at / 2..next.min(end).div_ceil(2))
                    .any(|w| self.words[w / 8] >> (w % 8) & 1 != 0)
            {
                return true;
            }
            at = next;
        }
        false
    }

    /// The same for the word of one address.
    #[inline]
    pub fn has_word(&self, address: u32) -> bool {
        let byte = self.words.get(address as usize >> 4);
        byte.is_some_and(|b| b >> (address >> 1 & 7) & 1 != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_words_of_the_blocks() {
        let mut map = CodeMap::new();
        map.mark(0o1776, 4);
        map.mark(4 * 1024 * 1024 - 2, 2);
        for (address, bytes, there) in [
            (0o1774, 2, false),
            (0o1774, 3, true),
            (0o1776, 1, true),
            (0o1777, 1, true),
            (0o2000, 2, true),
            (0o2002, 0o1_000_000, false),
            (0, 0o1776, false),
            (0, u32::MAX, true),
            (0o1776, 0, false),
            (4 * 1024 * 1024 - 1, 100, true),
            (4 * 1024 * 1024, 100, false),
            (u32::MAX, 2, false),
        ] {
            assert_eq!(map.has(address, bytes), there, "{address:o} {bytes}");
        }
        assert!(map.has_word(0o1777) && map.has_word(0o2001));
        assert!(!map.has_word(0o1775) && !map.has_word(0o2002) && !map.has_word(u32::MAX));
        map.clear(0o1776, 4);
        map.clear(4 * 1024 * 1024 - 2, 2);
        assert!(map.areas.iter().chain(&map.words[..]).all(|&b| b == 0));
    }
}
