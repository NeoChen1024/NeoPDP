//! The registers of which a processor in the PL has a copy (`quiet` and `early` in spec/pdp11/devices.toml):
//! a quiet access that `Unibus::cell` permits without the devices must change nothing else, and the result of an
//! early one must be known before it.

use std::fs::File;

use kb11_core_soft::Bus;
use kb11_machine::devregs::{MARKS, dz11, rh11, rk11, tm11, uda50};
use kb11_machine::{Cell, DiskType, DriveType, Machine};

/// An empty image without a name.
fn image(name: &str) -> File {
    let path = std::env::temp_dir().join(format!("kb11-cells-{name}-{}", std::process::id()));
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    std::fs::remove_file(path).unwrap();
    file
}

fn cells(m: &mut Machine) -> Vec<Cell> {
    (0..MARKS.len()).map(|n| m.bus.cell(n)).collect()
}

#[test]
fn the_marks_are_right() {
    let mut m = Machine::new(0o200000);
    let massbus = Some(DiskType::Massbus(DriveType::Rp06));
    m.attach_disk(0, image("rp"), false, massbus).unwrap();
    m.attach_disk(1, image("rk"), false, Some(DiskType::Rk05))
        .unwrap();
    m.bus.tape.mount(0, image("tape"), false).unwrap();
    m.bus.add_ethernet([2, 0, 0, 0, 0, 1]);
    m.bus.add_serial();
    let mut seed = 5_u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 20) % n
    };
    let mut seen = cells(&mut m);
    let (mut reads, mut writes) = ([0; MARKS.len()], [0; MARKS.len()]);
    let (mut early_reads, mut early_writes) = ([0; MARKS.len()], [0; MARKS.len()]);
    for _ in 0..200_000 {
        // Work for the devices: a random write to a register, and some time.
        let word = next(0x1_0000) as u16;
        match next(15) {
            0 => m.bus.write(
                rh11::CS1,
                [0o71, 0o61, 0o5, 0o7, 0o11, 0o21, 0o100, 0o40100][next(8) as usize],
            ),
            1 => m
                .bus
                .write(rh11::CS2, if next(8) == 0 { word & 7 } else { 0 }),
            2 => m.bus.write(rk11::RKCS, word & 0o117),
            3 => m.bus.write(tm11::MTC, word & 0o117),
            4 => m
                .bus
                .write(MARKS[next(MARKS.len() as u64) as usize].address, word),
            5 => m
                .bus
                .read(MARKS[next(MARKS.len() as u64) as usize].address)
                .map(|_| ()),
            6 => m.bus.write(rh11::AS, 0o377),
            // The steps of the UDA50, and its polling.
            7 if next(4) == 0 => m.bus.write(uda50::IP, word),
            7 => m.bus.write(uda50::SA, word | 0o100001),
            // Seldom, because the status of the receiver is quiet only without input.
            8 if next(2) == 0 && m.bus.console.input_done() => {
                m.bus.type_text(&[word as u8]);
                Some(())
            }
            8 => m.bus.read(uda50::IP).map(|_| ()),
            9 if next(50) == 0 => {
                m.bus.reset();
                Some(())
            }
            // The scanner with the receivers, a line for the transmitter, and the terminals.
            12 if next(8) == 0 => m.bus.write(dz11::CSR, word & 0o50160 | 0o40),
            12 => m.bus.write(dz11::RBUF, word & 7 | 0o17470),
            13 => m.bus.write(dz11::TCR, word & 0o3),
            14 => {
                let line = &mut m.bus.lines().lines[next(8) as usize];
                line.carrier = word & 1 != 0;
                line.input.extend([word as u8]);
                // As the engine does after an input.
                m.wake();
                Some(())
            }
            _ => Some(()),
        };
        if m.bus.request() != 0 && next(4) == 0 {
            let level = m.bus.request();
            m.bus.acknowledge(level);
        }
        m.bus.advance(next(40));
        // Any time before the next event is as good as now.
        let before = cells(&mut m);
        // The machine tells which devices changed.
        let changed = m.bus.take_changed();
        for (n, (old, new)) in seen.iter().zip(&before).enumerate() {
            let address = MARKS[n].address;
            assert!(changed.has(n) || old == new, "{address:o}: {old:?} {new:?}");
        }
        let room = m.bus.quiet().saturating_sub(m.time()).min(10_000);
        m.bus.set_time(m.time() + next(room + 1));
        assert_eq!(cells(&mut m), before);

        let n = next(MARKS.len() as u64) as usize;
        let address = MARKS[n].address;
        let state = |m: &Machine| (m.bus.request(), m.bus.quiet());
        let quiet = state(&m);
        if let (Some(word), true) = (before[n].word, before[n].read_stops) {
            // The instruction can use the memory after the read.
            let memory: Vec<_> = (0..0o200000)
                .step_by(2)
                .map(|a| m.bus.memory.read(a))
                .collect();
            assert_eq!(m.bus.read(address), Some(word), "{address:o}");
            let after: Vec<_> = (0..0o200000)
                .step_by(2)
                .map(|a| m.bus.memory.read(a))
                .collect();
            assert!(after == memory, "the memory after a read of {address:o}");
            early_reads[n] += 1;
        } else if let Some(word) = before[n].word {
            assert_eq!(m.bus.read(address), Some(word), "{address:o}");
            assert_eq!(cells(&mut m), before, "a read of {address:o}");
            assert_eq!(state(&m), quiet, "a read of {address:o}");
            reads[n] += 1;
        }
        if before[n].posts && before[n].post_stops {
            assert!(!before[n].plain);
            assert_eq!(m.bus.write(address, next(0x1_0000) as u16), Some(()));
            early_writes[n] += 1;
        } else if before[n].posts {
            let word = next(0x1_0000) as u16;
            let mask = match next(4) {
                0 => m.bus.write_byte(address, word as u8).map(|()| 0o377),
                1 => {
                    let byte = (word >> 8) as u8;
                    m.bus.write_byte(address + 1, byte).map(|()| 0o177400)
                }
                _ => m.bus.write(address, word).map(|()| 0o177777),
            }
            .unwrap();
            let mut after = cells(&mut m);
            if before[n].plain {
                let old = before[n].word.unwrap();
                assert_eq!(after[n].word, Some(old & !mask | word & mask));
            }
            after[n] = before[n];
            assert_eq!(after, before, "a write of {address:o}");
            assert_eq!(state(&m), quiet, "a write of {address:o}");
            writes[n] += 1;
        }
        seen = cells(&mut m);
        m.bus.take_changed();
    }
    for (n, marks) in MARKS.iter().enumerate() {
        let needs = [
            (marks.quiet_read, reads[n], "reads"),
            (marks.quiet_write, writes[n], "writes"),
            (marks.early_read, early_reads[n], "early reads"),
            (marks.early_write, early_writes[n], "early writes"),
        ];
        for (mark, count, what) in needs {
            assert!(!mark || count > 100, "{:o}: {count} {what}", marks.address);
        }
    }
}

/// A device that is not there has no marks: the processor must see that nothing answers.
#[test]
fn a_device_that_is_not_there() {
    let mut m = Machine::new(0o200000);
    for (n, marks) in MARKS.iter().enumerate() {
        if m.bus.read(marks.address).is_none() {
            assert_eq!(m.bus.cell(n), Cell::default(), "{:o}", marks.address);
        }
    }
    let absent = MARKS.iter().filter(|r| m.bus.read(r.address).is_none());
    assert!(absent.count() >= 6);
}
