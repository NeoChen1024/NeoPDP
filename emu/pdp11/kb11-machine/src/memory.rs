//! The main memory and the Unibus map (Handbook, chapter 6).

use crate::devregs::memory::{MAP, MAP_END};

/// The addresses of the Unibus have 18 bits. The top 8 KiB are the I/O page.
const UNIBUS: u32 = 0o777_777;
const UNIBUS_IO_PAGE: u32 = 0o760_000;

pub struct Memory {
    words: Vec<u16>,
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
            map: [0; _],
            map_on: false,
        }
    }

    pub fn words(&self) -> &[u16] {
        &self.words
    }

    pub fn words_mut(&mut self) -> &mut [u16] {
        &mut self.words
    }

    /// The word at a physical address.
    #[inline]
    pub(crate) fn at(&mut self, address: u32) -> Option<&mut u16> {
        self.words.get_mut(address as usize / 2)
    }

    /// The word at an address of the Unibus below its I/O page.
    pub(crate) fn at_unibus(&mut self, address: u32) -> Option<&mut u16> {
        let address = address & UNIBUS;
        if address >= UNIBUS_IO_PAGE {
            return None;
        }
        if !self.map_on {
            return self.at(address);
        }
        let entry = 2 * (address >> 13) as usize;
        let base = u32::from(self.map[entry + 1]) << 16 | u32::from(self.map[entry]);
        self.at((base + (address & 0o17777)) & 0o17_777_777)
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

/// The RH70 moves its data without the Unibus and its map (RH70, chapter 1): an address
/// has 22 bits.
/// The memory for a device that puts addresses of 18 bits on the Unibus.
pub(crate) struct UnibusMemory<'a>(pub &'a mut Memory);

impl unibus_devices::Memory for UnibusMemory<'_> {
    fn load(&mut self, address: u32, step: u32, data: &mut [u8], words: usize) -> usize {
        let places = data.as_chunks_mut::<2>().0.iter_mut().take(words);
        let mut n = 0;
        for (bytes, address) in places.zip((address..).step_by(step as usize)) {
            let Some(word) = self.0.at_unibus(address) else {
                break;
            };
            *bytes = word.to_le_bytes();
            n += 1;
        }
        n
    }

    fn store(&mut self, address: u32, step: u32, data: &[u8], words: usize) -> usize {
        let values = data.as_chunks::<2>().0.iter().take(words);
        let mut n = 0;
        for (bytes, address) in values.zip((address..).step_by(step as usize)) {
            let Some(word) = self.0.at_unibus(address) else {
                break;
            };
            *word = u16::from_le_bytes(*bytes);
            n += 1;
        }
        n
    }
}

impl unibus_devices::Memory for Memory {
    fn load(&mut self, address: u32, step: u32, data: &mut [u8], words: usize) -> usize {
        let mut n = 0;
        for bytes in data.as_chunks_mut::<2>().0.iter_mut().take(words) {
            let Some(word) = self.at((address + step * n as u32) & 0o17_777_777) else {
                break;
            };
            *bytes = word.to_le_bytes();
            n += 1;
        }
        n
    }

    fn store(&mut self, address: u32, step: u32, data: &[u8], words: usize) -> usize {
        let mut n = 0;
        for bytes in data.as_chunks::<2>().0.iter().take(words) {
            let Some(word) = self.at((address + step * n as u32) & 0o17_777_777) else {
                break;
            };
            *word = u16::from_le_bytes(*bytes);
            n += 1;
        }
        n
    }
}
