//! The registers of which a processor in the PL has a copy (`quiet` and `early` in spec/pdp10/devices.toml and
//! spec/common/unibus.toml): a quiet access that `Io::cell` permits without the devices must change nothing else,
//! and the result of an early one must be known before it.

use std::fs::File;

use ks10_machine::devregs::{
    CHAOS, DISK, DZ0, IMP, MARKS, TAPE, ch11, dz11, lhdh, rh11, tm03, uba,
};
use ks10_machine::memory::Memory;
use ks10_machine::unibus::{Io, Reply};
use unibus_devices::cells::Cell;

const WORD: u16 = 0o177777;
const WORDS: usize = 0o4000;

/// An empty image without a name.
fn image(name: &str) -> File {
    let path = std::env::temp_dir().join(format!("ks10-cells-{name}-{}", std::process::id()));
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    std::fs::remove_file(path).unwrap();
    file
}

struct Bus {
    io: Io,
    mem: Memory,
    now: u64,
}

impl Bus {
    fn cells(&self) -> Vec<Cell> {
        (0..MARKS.len())
            .map(|n| self.io.cell(n, self.now))
            .collect()
    }

    fn read(&mut self, address: u32) -> u64 {
        match self.io.read(&self.mem, address, self.now) {
            Reply::Value(v) => v,
            Reply::NoDevice => panic!("{address:o}: no device"),
        }
    }

    fn write(&mut self, address: u32, word: u64, mask: u16) {
        assert!(self.io.write(&mut self.mem, self.now, address, word, mask));
    }

    /// The time goes on, with the events.
    fn advance(&mut self, time: u64) {
        self.now += time;
        self.io.poll(self.now);
        self.io.run_events(&mut self.mem, self.now);
    }

    /// What an access can change outside of the registers.
    fn state(&self) -> (u8, u64) {
        (self.io.requests(), self.io.deadline())
    }
}

#[test]
fn the_marks_are_right() {
    let mut b = Bus {
        io: Io::default(),
        mem: Memory::new(WORDS),
        now: 0,
    };
    b.io.attach_disk(0, image("disk"), false);
    b.io.tape.attach(0, image("tape"), false);
    let mut seed = 5_u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 20) % n
    };
    let mut seen = b.cells();
    b.io.take_changed();
    let mut counts = [[0; 4]; MARKS.len()];
    for _ in 0..200_000 {
        // Work for the devices: a random write to a register, and some time.
        let word = next(0x1_0000) as u16;
        let any = MARKS[next(MARKS.len() as u64) as usize].address;
        let there = b.io.cell(
            (0..MARKS.len()).find(|&n| MARKS[n].address == any).unwrap(),
            b.now,
        ) != Cell::default();
        let (address, word) = match next(20) {
            0 => {
                let commands = [0o71, 0o61, 0o5, 0o7, 0o11, 0o21, 0o100, 0o40100];
                (DISK.at(rh11::CS1), commands[next(8) as usize])
            }
            1 => (DISK.at(rh11::CS2), if next(8) == 0 { word & 7 } else { 0 }),
            2 => (DISK.at(rh11::AS), 0o377),
            3 => {
                let commands = [0o61, 0o71, 0o7, 0o11, 0o27, 0o31, 0o100];
                (TAPE.at(tm03::CS1), commands[next(7) as usize])
            }
            4 => (TAPE.at(tm03::CS2), if next(8) == 0 { word & 7 } else { 0 }),
            5 => (TAPE.at(tm03::AS), 1),
            6 if next(8) == 0 => (DZ0.at(dz11::CSR), word & 0o50160 | 0o40),
            6 => (DZ0.at(dz11::RBUF), word & 7 | 0o17470),
            7 => (DZ0.at(dz11::TCR), word & 3),
            8 | 9 => (CHAOS.at(ch11::CSR), word & 0o567),
            10 => (IMP.at(lhdh::ICS), word & 0o177),
            11 => (IMP.at(lhdh::OCS), word & 0o177),
            12 => (u32::from(word & 2 | 1) << 18 | uba::STA, word & 0o677),
            13 if there => (any, word),
            14 if there => {
                b.read(any);
                (0, 0)
            }
            15 => {
                let line = &mut b.io.dz.lines[next(8) as usize];
                line.carrier = word & 1 != 0;
                line.input.extend([word as u8]);
                b.io.touch_all();
                (0, 0)
            }
            16 => {
                b.io.chaos.arrive(vec![word, 1, 0, 0, 0]);
                b.io.touch_all();
                (0, 0)
            }
            // The map of each adapter, so that a transfer can come to the memory.
            17 => (
                u32::from(word & 2 | 1) << 18 | (uba::PAGE + u32::from(word >> 8 & 0o77)),
                uba::page::W_VAL as u16 | word >> 4 & 1,
            ),
            18 if next(50) == 0 => {
                b.io.reset(&mut b.mem);
                (0, 0)
            }
            _ => (0, 0),
        };
        if address != 0 {
            b.write(address, word.into(), WORD);
        }
        if b.io.requests() != 0 && next(4) == 0 {
            let level = (1..8)
                .find(|n| b.io.requests() >> (7 - n) & 1 != 0)
                .unwrap();
            b.io.acknowledge(level);
        }
        b.advance(next(40_000));
        let before = b.cells();
        // The bus tells which devices changed.
        let changed = b.io.take_changed();
        for (n, (old, new)) in seen.iter().zip(&before).enumerate() {
            let address = MARKS[n].address;
            assert!(changed.has(n) || old == new, "{address:o}: {old:?} {new:?}");
        }
        // Any time before the next event is as good as now.
        let room = b.io.deadline().saturating_sub(b.now + 1).min(10_000_000);
        b.now += next(room + 1);
        assert_eq!(b.cells(), before);

        let n = next(MARKS.len() as u64) as usize;
        let (address, cell, quiet) = (MARKS[n].address, before[n], b.state());
        if let (Some(word), true) = (cell.word, cell.read_stops) {
            // The instruction can use the memory after the read.
            let memory = b.mem.data().to_vec();
            assert_eq!(b.read(address), word.into(), "{address:o}");
            assert!(
                b.mem.data()[..] == memory[..],
                "the memory after a read of {address:o}"
            );
            counts[n][2] += 1;
        } else if let Some(word) = cell.word {
            assert_eq!(b.read(address), word.into(), "{address:o}");
            assert_eq!(b.cells(), before, "a read of {address:o}");
            assert_eq!(b.state(), quiet, "a read of {address:o}");
            counts[n][0] += 1;
        }
        if cell.posts && cell.post_stops {
            assert!(!cell.plain);
            b.write(address, next(0x1_0000), WORD);
            counts[n][3] += 1;
        } else if cell.posts {
            let word = next(0x1_0000) as u16;
            let mask = [0o377, 0o177400, WORD, WORD][next(4) as usize];
            b.write(address, (word & mask).into(), mask);
            let mut after = b.cells();
            if cell.plain {
                let old = cell.word.unwrap();
                assert_eq!(
                    after[n].word,
                    Some(old & !mask | word & mask),
                    "{address:o}"
                );
            }
            after[n] = cell;
            assert_eq!(after, before, "a write of {address:o}");
            assert_eq!(b.state(), quiet, "a write of {address:o}");
            counts[n][1] += 1;
        }
        seen = b.cells();
        b.io.take_changed();
    }
    for (n, m) in MARKS.iter().enumerate() {
        let marks = [m.quiet_read, m.quiet_write, m.early_read, m.early_write];
        // The RH11 has no registers of the RH70.
        if (DISK.at(rh11::BAE)..=DISK.at(rh11::CS3)).contains(&m.address) {
            assert_eq!(b.io.cell(n, b.now), Cell::default());
            continue;
        }
        for (k, what) in ["reads", "writes", "early reads", "early writes"]
            .iter()
            .enumerate()
        {
            assert!(
                !marks[k] || counts[n][k] > 100,
                "{:o}: {} {what}",
                m.address,
                counts[n][k]
            );
        }
    }
}

/// The map of an adapter tells no device of a write, so the writes can wait until the next transfer (the mark `quiet`
/// of PAGE, which has no entry in the table).
#[test]
fn the_map_is_quiet() {
    let mut b = Bus {
        io: Io::default(),
        mem: Memory::new(WORDS),
        now: 0,
    };
    let (before, quiet) = (b.cells(), b.state());
    b.io.take_changed();
    for adapter in [1, 3] {
        for page in 0..uba::PAGE_COUNT {
            b.write(adapter << 18 | (uba::PAGE + page), 0o777777, WORD);
        }
    }
    assert_eq!((b.cells(), b.state()), (before, quiet));
    assert_eq!(b.io.take_changed().count(), 0);
}
