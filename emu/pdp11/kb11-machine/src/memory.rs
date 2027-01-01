//! The main memory and the Unibus map (Handbook, chapter 6).

use crate::devregs::memory::{MAP, MAP_END};

/// The addresses of the Unibus have 18 bits. The top 8 KiB are the I/O page.
const UNIBUS: u32 = 0o777_777;
const UNIBUS_IO_PAGE: u32 = 0o760_000;

/// A place for the words outside of this process: the memory of the core in the PL.
/// The addresses are in bytes.
pub trait Region: Send {
    fn read(&self, address: usize) -> u16;
    fn write(&mut self, address: usize, word: u16);
    /// Many words, the low byte of each one first.
    fn load(&self, address: usize, data: &mut [u8]);
    fn store(&mut self, address: usize, data: &[u8]);
}

/// The memory in a [`Region`].
struct Outside {
    region: Box<dyn Region>,
    /// What changed since the last [`Memory::take_lines`]: the first line of 32 bytes, and
    /// the number of lines. The caches of the core can have the old words.
    lines: Vec<(u32, u32)>,
}

impl Outside {
    fn changed(&mut self, address: usize, bytes: usize) {
        let first = (address / LINE) as u32;
        let end = (address + bytes).div_ceil(LINE) as u32;
        match self.lines.last_mut() {
            // The next words of the same work.
            Some((line, count)) if (*line..=*line + *count).contains(&first) => {
                *count = (*count).max(end - *line);
            }
            _ => self.lines.push((first, end - first)),
        }
    }
}

/// The bytes of a line of the caches of the core in the PL.
const LINE: usize = 32;

pub struct Memory {
    /// Empty if the words are outside.
    words: Vec<u16>,
    outside: Option<Outside>,
    /// The number of bytes.
    len: usize,
    /// The 31 registers of the Unibus map, two words for each one: the low 16
    /// bits of the base address, then the high 6 bits.
    map: [u16; ((MAP_END - MAP) / 2) as usize],
    /// Bit 5 of MMR3.
    map_on: bool,
}

impl Memory {
    pub(crate) fn new(bytes: usize) -> Self {
        Self {
            words: vec![0; bytes / 2],
            outside: None,
            len: bytes,
            map: [0; _],
            map_on: false,
        }
    }

    /// The size in bytes.
    pub fn bytes(&self) -> usize {
        self.len
    }

    /// The words, if they are in this process. [`Memory::copy`] has them in each case.
    pub fn words(&self) -> &[u16] {
        &self.words
    }

    /// The word at an even address, without an effect.
    pub fn peek(&self, address: u32) -> Option<u16> {
        let address = address as usize;
        match &self.outside {
            _ if address >= self.len => None,
            None => self.words.get(address / 2).copied(),
            Some(o) => Some(o.region.read(address)),
        }
    }

    pub fn words_mut(&mut self) -> &mut [u16] {
        &mut self.words
    }

    /// All words, with the low byte first.
    pub fn copy(&self) -> Vec<u8> {
        match &self.outside {
            None => self.words.iter().flat_map(|w| w.to_le_bytes()).collect(),
            Some(o) => {
                let mut all = vec![0; self.len];
                o.region.load(0, &mut all);
                all
            }
        }
    }

    /// Moves the words to a region, which has room for all of them.
    pub fn move_to(&mut self, mut region: Box<dyn Region>) {
        region.store(0, &self.copy());
        self.outside = Some(Outside {
            region,
            lines: Vec::new(),
        });
        self.words = Vec::new();
    }

    /// True if lines of the region changed since the last [`Memory::take_lines`].
    pub fn has_lines(&self) -> bool {
        self.outside.as_ref().is_some_and(|o| !o.lines.is_empty())
    }

    /// Takes the lines of the region that changed since the last call.
    pub fn take_lines(&mut self) -> impl Iterator<Item = (u32, u32)> {
        self.outside.iter_mut().flat_map(|o| o.lines.drain(..))
    }

    /// The word at a physical address of the memory.
    #[inline]
    pub fn read(&self, address: u32) -> Option<u16> {
        match self.words.get(address as usize / 2) {
            Some(&word) => Some(word),
            None => self.read_outside(address),
        }
    }

    #[cold]
    fn read_outside(&self, address: u32) -> Option<u16> {
        let o = self.outside.as_ref()?;
        let address = address as usize & !1;
        (address < self.len).then(|| o.region.read(address))
    }

    /// Writes the bits of `mask`: a byte or the word.
    #[inline]
    pub(crate) fn write(&mut self, address: u32, word: u16, mask: u16) -> Option<()> {
        match self.words.get_mut(address as usize / 2) {
            Some(old) => *old = *old & !mask | word & mask,
            None => self.write_outside(address, word, mask)?,
        }
        Some(())
    }

    #[cold]
    fn write_outside(&mut self, address: u32, word: u16, mask: u16) -> Option<()> {
        let o = self.outside.as_mut()?;
        let address = address as usize & !1;
        if address >= self.len {
            return None;
        }
        let word = match mask {
            0o177777 => word,
            _ => o.region.read(address) & !mask | word & mask,
        };
        o.region.write(address, word);
        o.changed(address, 2);
        Some(())
    }

    /// The physical address of an address of the Unibus below its I/O page.
    pub(crate) fn unibus_address(&self, address: u32) -> Option<u32> {
        let address = address & UNIBUS;
        if address >= UNIBUS_IO_PAGE {
            return None;
        }
        if !self.map_on {
            return Some(address);
        }
        let entry = 2 * (address >> 13) as usize;
        let base = u32::from(self.map[entry + 1]) << 16 | u32::from(self.map[entry]);
        Some((base + (address & 0o17777)) & 0o17_777_777)
    }

    pub(crate) fn write_unibus(&mut self, address: u32, word: u16, mask: u16) -> Option<()> {
        self.write(self.unibus_address(address)?, word, mask)
    }

    /// The number of the words from `address` on, at most `words`, that are one after the
    /// other in the memory.
    fn run(&self, address: u32, step: u32, words: usize) -> usize {
        let room = self.len.saturating_sub(address as usize) / 2;
        if step == 2 { words.min(room) } else { 0 }
    }

    pub(crate) fn set_map(&mut self, on: bool) {
        self.map_on = on;
    }

    pub(crate) fn read_map(&self, address: u32) -> u16 {
        self.map[((address - MAP) / 2) as usize]
    }

    /// Bit 0 of a base address is always 0, and it has 22 bits.
    pub(crate) fn write_map(&mut self, address: u32, word: u16, mask: u16) {
        let n = ((address - MAP) / 2) as usize;
        let bits = if n % 2 == 0 { !1 } else { 0o77 };
        self.map[n] = (self.map[n] & !mask | word & mask) & bits;
    }
}

/// The memory for a device that puts addresses of 18 bits on the Unibus.
pub(crate) struct UnibusMemory<'a>(pub &'a mut Memory);

impl UnibusMemory<'_> {
    /// The physical address of the word at `address`, and how many of `words` words come after each other
    /// from there on: an entry of the map is for 8 KiB. `None`: nothing answers.
    fn run(&self, address: u32, step: u32, words: usize) -> Option<(u32, usize)> {
        let physical = self.0.unibus_address(address)?;
        let room = (0o20000 - (address & 0o17776)) as usize / 2;
        Some((physical, words.min(if step == 2 { room } else { 1 })))
    }
}

impl unibus_devices::Memory for UnibusMemory<'_> {
    fn load(&mut self, address: u32, step: u32, data: &mut [u8], words: usize) -> usize {
        let words = words.min(data.len() / 2);
        let mut n = 0;
        while n < words {
            let Some((from, run)) = self.run(address + step * n as u32, step, words - n) else {
                break;
            };
            let moved = self.0.load(from, 2, &mut data[2 * n..], run);
            n += moved;
            if moved < run {
                break;
            }
        }
        n
    }

    fn store(&mut self, address: u32, step: u32, data: &[u8], words: usize) -> usize {
        let words = words.min(data.len() / 2);
        let mut n = 0;
        while n < words {
            let Some((to, run)) = self.run(address + step * n as u32, step, words - n) else {
                break;
            };
            let moved = self.0.store(to, 2, &data[2 * n..], run);
            n += moved;
            if moved < run {
                break;
            }
        }
        n
    }
}

/// The RH70 moves its data without the Unibus and its map (RH70, chapter 1): an address
/// has 22 bits.
impl unibus_devices::Memory for Memory {
    fn load(&mut self, address: u32, step: u32, data: &mut [u8], words: usize) -> usize {
        let mut n = self.run(address, step, words);
        match &self.outside {
            Some(o) if n != 0 => {
                o.region.load(address as usize & !1, &mut data[..2 * n]);
            }
            _ => n = 0,
        }
        for bytes in data.as_chunks_mut::<2>().0.iter_mut().take(words).skip(n) {
            let Some(word) = self.read((address + step * n as u32) & 0o17_777_777) else {
                break;
            };
            *bytes = word.to_le_bytes();
            n += 1;
        }
        n
    }

    fn store(&mut self, address: u32, step: u32, data: &[u8], words: usize) -> usize {
        let mut n = self.run(address, step, words);
        match &mut self.outside {
            Some(o) if n != 0 => {
                let address = address as usize & !1;
                o.region.store(address, &data[..2 * n]);
                o.changed(address, 2 * n);
            }
            _ => n = 0,
        }
        for bytes in data.as_chunks::<2>().0.iter().take(words).skip(n) {
            let address = (address + step * n as u32) & 0o17_777_777;
            if self
                .write(address, u16::from_le_bytes(*bytes), 0o177777)
                .is_none()
            {
                break;
            }
            n += 1;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unibus_devices::Memory as _;

    struct Bytes(Vec<u8>);

    impl Region for Bytes {
        fn read(&self, address: usize) -> u16 {
            u16::from_le_bytes([self.0[address], self.0[address + 1]])
        }
        fn write(&mut self, address: usize, word: u16) {
            self.0[address..][..2].copy_from_slice(&word.to_le_bytes());
        }
        fn load(&self, address: usize, data: &mut [u8]) {
            data.copy_from_slice(&self.0[address..][..data.len()]);
        }
        fn store(&mut self, address: usize, data: &[u8]) {
            self.0[address..][..data.len()].copy_from_slice(data);
        }
    }

    /// The blocks of a device on the Unibus are the same as one word after the other through the map.
    #[test]
    fn blocks_through_the_map() {
        const BYTES: usize = 0o200000;
        let mut m = [Memory::new(BYTES), Memory::new(BYTES), Memory::new(BYTES)];
        m[1].move_to(Box::new(Bytes(vec![0; BYTES])));
        let mut seed = 1_u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        let mut short = 0;
        for trial in 0..4000 {
            if trial % 16 == 0 {
                let on = next(4) != 0;
                for register in 0..62 {
                    // Most bases are in the memory, and some at its end or in the I/O page.
                    let word = match (register % 2, next(8)) {
                        (0, _) => next(0x1_0000),
                        (_, 0) => next(0o100),
                        _ => 0,
                    };
                    for m in &mut m {
                        m.set_map(on);
                        m.write_map(MAP + 2 * register, word as u16, 0o177777);
                    }
                }
            }
            let address = 2 * next(0o400000);
            let step = if next(8) == 0 { 0 } else { 2 };
            let words = next(9000) as usize;
            let mut data: Vec<u8> = (0..2 * words).map(|_| next(256) as u8).collect();
            let [a, b, one] = &mut m;
            if next(2) == 0 {
                let mut done = 0;
                for two in data.as_chunks::<2>().0 {
                    let place = one.unibus_address(address + step * done as u32);
                    let word = u16::from_le_bytes(*two);
                    if place.and_then(|p| one.write(p, word, 0o177777)).is_none() {
                        break;
                    }
                    done += 1;
                }
                for m in [a, b] {
                    assert_eq!(UnibusMemory(m).store(address, step, &data, words), done);
                }
                short += u32::from(done < words);
            } else {
                let read = |n: usize| one.read(one.unibus_address(address + step * n as u32)?);
                let right: Vec<u16> = (0..words).map_while(read).collect();
                for m in [a, b] {
                    assert_eq!(
                        UnibusMemory(m).load(address, step, &mut data, words),
                        right.len()
                    );
                    let got = data
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| u16::from_le_bytes(*b));
                    assert!(got.take(right.len()).eq(right.iter().copied()));
                }
            }
            if trial % 64 == 0 {
                assert!(m[0].copy() == m[2].copy() && m[1].copy() == m[2].copy());
            }
        }
        assert!(short > 100, "{short}");
    }

    /// The same accesses to a memory in the process and to one outside give the same words,
    /// and each change is in a line that `take_lines` gives.
    #[test]
    fn a_memory_outside_is_the_same() {
        const BYTES: usize = 0o2000;
        let (mut a, mut b) = (Memory::new(BYTES), Memory::new(BYTES));
        a.words[7] = 0o1234;
        b.words[7] = 0o1234;
        b.move_to(Box::new(Bytes(vec![0o377; BYTES + 64])));
        let mut seed = 1_u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        for _ in 0..20_000 {
            let address = next(BYTES as u32 + 16);
            let (word, words) = (next(0x1_0000) as u16, next(40) as usize);
            let step = if next(8) == 0 { 0 } else { 2 };
            let old = b.copy();
            match next(5) {
                0 => assert_eq!(a.read(address), b.read(address)),
                1 | 2 => {
                    let mask = [0o377, 0o177400, 0o177777][next(3) as usize];
                    let two = [&mut a, &mut b].map(|m| m.write(address, word, mask));
                    assert_eq!(two[0], two[1]);
                }
                3 => {
                    let mut data = [[0; 80]; 2];
                    let address = address & !1;
                    let n = a.load(address, step, &mut data[0], words);
                    assert_eq!(n, b.load(address, step, &mut data[1], words));
                    assert_eq!(data[0], data[1]);
                }
                _ => {
                    let data: Vec<u8> = (0..80).map(|_| next(256) as u8).collect();
                    let address = address & !1;
                    let n = a.store(address, step, &data, words);
                    assert_eq!(n, b.store(address, step, &data, words));
                }
            }
            let new = b.copy();
            assert_eq!(a.copy(), new);
            let lines: Vec<_> = b.take_lines().collect();
            for (k, _) in old
                .iter()
                .zip(&new)
                .enumerate()
                .filter(|(_, (o, n))| o != n)
            {
                let line = (k / LINE) as u32;
                assert!(lines.iter().any(|&(l, n)| (l..l + n).contains(&line)));
            }
        }
    }
}
