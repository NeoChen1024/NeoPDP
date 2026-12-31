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

/// A word has 2 bytes, the low byte first.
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
        self.map.read_bytes(address, data);
    }

    fn store(&mut self, address: usize, data: &[u8]) {
        self.map.write_bytes(address, data);
    }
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
