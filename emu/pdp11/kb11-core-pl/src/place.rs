//! The guest memory in the memory of the PS.

use kb11_machine::Region;
use plio::mmio::Mapping;
use plio::place::{Design, Link};

use crate::regmap::core as map;

pub static DESIGN: Design = Design {
    window: map::WINDOW_BYTES,
    base: map::HP_BASE,
    size: map::HP_SIZE,
    id: (map::ID, map::ID_VALUE),
    version: (map::VERSION, map::VERSION_VALUE),
    link: Link {
        command: map::CMD,
        stop: map::cmd::OP.of(map::cmd::op::STOP),
        status: map::STATUS,
        state: map::status::STATE,
        bus_error: map::status::BUS_ERROR,
        done: map::status::DONE,
        forget: map::FORGET,
        line: map::forget::LINE,
        lines: map::forget::LINES,
    },
    clocks: [map::CLOCKS_LO, map::CLOCKS_HI],
    trace: map::TRACE,
    trace_position: map::TRACE_POS,
    lamps: map::PANEL_LAMPS,
};

/// A word has 2 bytes, the low byte first.
pub struct Mapped(pub Mapping);

impl Region for Mapped {
    fn read(&self, address: usize) -> u16 {
        self.0.read16(address)
    }

    fn write(&mut self, address: usize, word: u16) {
        self.0.write16(address, word);
    }

    fn load(&self, address: usize, data: &mut [u8]) {
        self.0.read_bytes(address, data);
    }

    fn store(&mut self, address: usize, data: &[u8]) {
        self.0.write_bytes(address, data);
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;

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
        let mut m = Mapped(map);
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
