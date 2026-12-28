//! The guest memory in the memory of the PS.

use std::fs::File;

use kb11_machine::Region;
use plio::mmio::Mapping;
use plio::place::Design;

use crate::regmap::core as map;

pub const DESIGN: Design = Design {
    window: map::WINDOW_BYTES,
    id: map::ID.offset,
    base: map::HP_BASE,
    size: map::HP_SIZE,
};

/// A word has 2 bytes, the low byte first. An access to the mapping takes the same time for
/// 2 and for 8 bytes.
pub struct Mapped {
    pub map: Mapping,
    /// The lock of the PL, on the board.
    pub _lock: Option<File>,
}

impl Region for Mapped {
    fn read(&self, address: usize) -> u16 {
        self.map.read16(address)
    }

    fn write(&mut self, address: usize, word: u16) {
        self.map.write16(address, word);
    }

    fn load(&self, address: usize, data: &mut [u8]) {
        let (first, rest) = data.split_at_mut(to_8(address).min(data.len()));
        let mut at = address;
        for two in first.as_chunks_mut::<2>().0 {
            *two = self.map.read16(at).to_le_bytes();
            at += 2;
        }
        let (many, last) = rest.as_chunks_mut::<8>();
        for eight in many {
            *eight = self.map.read64(at).to_le_bytes();
            at += 8;
        }
        for two in last.as_chunks_mut::<2>().0 {
            *two = self.map.read16(at).to_le_bytes();
            at += 2;
        }
    }

    fn store(&mut self, address: usize, data: &[u8]) {
        let (first, rest) = data.split_at(to_8(address).min(data.len()));
        let mut at = address;
        for two in first.as_chunks::<2>().0 {
            self.map.write16(at, u16::from_le_bytes(*two));
            at += 2;
        }
        let (many, last) = rest.as_chunks::<8>();
        for eight in many {
            self.map.write64(at, u64::from_le_bytes(*eight));
            at += 8;
        }
        for two in last.as_chunks::<2>().0 {
            self.map.write16(at, u16::from_le_bytes(*two));
            at += 2;
        }
    }
}

/// The bytes up to the next multiple of 8.
fn to_8(address: usize) -> usize {
    address.wrapping_neg() % 8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_at_each_place() {
        let path = std::env::temp_dir().join(format!("kb11-mapped-{}", std::process::id()));
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.set_len(4096).unwrap();
        let map = Mapping::new(&file, 0, 4096).unwrap();
        std::fs::remove_file(path).unwrap();
        let mut m = Mapped { map, _lock: None };
        let data: Vec<u8> = (1..=40).collect();
        for at in (0..16).step_by(2) {
            for length in (0..=data.len()).step_by(2) {
                m.store(0, &[0; 64]);
                m.store(at, &data[..length]);
                let mut all = [0; 64];
                m.load(0, &mut all);
                let mut expected = [0; 64];
                expected[at..][..length].copy_from_slice(&data[..length]);
                assert_eq!(all, expected, "{length} bytes at {at}");
                let mut part = vec![0; length];
                m.load(at, &mut part);
                assert_eq!(part, data[..length]);
                assert_eq!(m.read(at), u16::from_le_bytes([all[at], all[at + 1]]));
            }
        }
    }
}
