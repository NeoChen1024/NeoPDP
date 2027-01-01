//! The RH70 with its disks in the machine. `unibus-devices` has the tests of the
//! controller itself. The addresses and the bits are here in octal a second time, from the
//! PDP-11 Peripherals Handbook of 1976 (pages 4-387 to 4-402).

use std::fs::File;

use kb11_core_soft::Bus;
use kb11_machine::{DiskType, DriveType, MEMORY, MEMORY_MAX, Machine};

const CS1: u32 = 0o17_776_700;
const WC: u32 = 0o17_776_702;
const BA: u32 = 0o17_776_704;
const DA: u32 = 0o17_776_706;
const CS2: u32 = 0o17_776_710;
const DT: u32 = 0o17_776_726;
const OF: u32 = 0o17_776_732;
const BAE: u32 = 0o17_776_750;
const CS3: u32 = 0o17_776_752;

const RKDS: u32 = 0o17_777_400;
const RKDA: u32 = 0o17_777_412;

const PRESET: u16 = 0o21;
const READ: u16 = 0o71;
const ENABLE: u16 = 0o100;
const FORMAT_16: u16 = 0o10000;

/// An image of `blocks` blocks: each word has the number of its block.
fn image(name: &str, blocks: u16, size: Option<u64>) -> File {
    let path = std::env::temp_dir().join(format!("rh70-{}-{name}.dsk", std::process::id()));
    let words = (0..blocks).flat_map(|b| [b; 256]);
    std::fs::write(&path, words.flat_map(u16::to_le_bytes).collect::<Vec<_>>()).unwrap();
    let file = File::options().read(true).write(true).open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    if let Some(size) = size {
        file.set_len(size).unwrap();
    }
    file
}

fn put(m: &mut Machine, writes: &[(u32, u16)]) {
    for &(register, word) in writes {
        m.bus.write(register, word).unwrap();
    }
}

// The interrupt has the vector 254 and the level 5 (PH, page 4-412). A WAIT ends with it.
#[test]
fn a_transfer_interrupts() {
    let mut m = Machine::new(MEMORY);
    let kind = Some(DiskType::Massbus(DriveType::Rp06));
    m.attach_disk(3, image("irq", 4, None), false, kind)
        .unwrap();
    let words = m.bus.memory.words_mut();
    words[..2].copy_from_slice(&[0o000001, 0o000776]); // WAIT; BR .-2
    words[0o254 / 2..][..2].copy_from_slice(&[0o1000, 0o340]);
    // At 1000: HALT.
    m.cpu.start(0, 0o240);
    m.cpu.set_register(6, 0o700);
    put(&mut m, &[(CS2, 3), (CS1, PRESET), (OF, FORMAT_16), (DA, 2)]);
    put(
        &mut m,
        &[(WC, 0o177776), (BA, 0o2000), (CS1, READ | ENABLE)],
    );
    m.run(1000);
    assert_ne!(
        m.cpu.registers()[7],
        0o1002,
        "level 5 is not above the priority 5"
    );
    assert_eq!(m.bus.memory.words()[0o1000..][..3], [2, 2, 0]);
    assert_eq!(m.bus.request(), 5);
    m.cpu.start(0, 0o200);
    m.cpu.set_register(6, 0o700);
    m.run(2000);
    assert_eq!(m.cpu.registers()[7], 0o1002);
    let enable = m.bus.read(CS3).map(|w| w & ENABLE);
    assert_eq!((m.bus.request(), enable), (0, Some(0)));
}

// RH70, chapter 1: the data does not go through the map of the Unibus, and an address has
// 22 bits. The memory ends at 17000000.
#[test]
fn the_data_goes_to_the_memory() {
    let mut m = Machine::new(MEMORY_MAX);
    m.attach_disk(0, image("map", 4, Some(174_423_040)), true, None)
        .unwrap();
    m.bus.unibus_map(true);
    put(&mut m, &[(CS1, PRESET), (OF, FORMAT_16), (DA, 1)]);
    put(
        &mut m,
        &[
            (WC, 0o177776),
            (BA, 0o177774),
            (BAE, 0o73),
            (CS1, READ | 0o1400),
        ],
    );
    m.cpu.start(0, 0o340);
    m.bus.memory.words_mut()[..2].copy_from_slice(&[0o000001, 0o000776]);
    m.run(1000);
    let end = MEMORY_MAX / 2;
    assert_eq!(m.bus.memory.words()[end - 3..], [0, 1, 1]);
    assert_eq!((m.bus.read(BAE), m.bus.read(BA)), (Some(0o74), Some(0)));
    assert_eq!(m.bus.read(CS1).map(|w| w & 0o140000), Some(0));
    // One word more: a nonexistent memory (CS2 bit 11).
    put(&mut m, &[(WC, 0o177777), (CS1, READ)]);
    m.run(2000);
    assert_eq!(m.bus.read(CS2).map(|w| w & 0o177400), Some(0o4000));
}

// The size of an image gives the type of its disk. A unit has one disk.
#[test]
fn the_type_of_a_disk() {
    let mut m = Machine::new(MEMORY);
    let kind = |m: &mut Machine| {
        put(m, &[(CS2, 0o40), (CS2, 1)]);
        m.bus.read(DT)
    };
    let rk05 = 2_494_464;
    for (size, want) in [
        (rk05, 0),
        (rk05 + 512, 0o20022),
        (174_423_040, 0o20022),
        (174_423_552, 0o20042),
        (516_096_000, 0o20042),
        // This is an RA92, which is not on the RH70.
        (516_096_512, 0),
    ] {
        m.attach_disk(1, image("type", 0, Some(size)), false, None)
            .unwrap();
        assert_eq!(kind(&mut m), Some(want), "{size}");
    }
    let rp07 = image("small", 0, Some(516_096_000));
    let rp06 = Some(DiskType::Massbus(DriveType::Rp06));
    assert!(m.attach_disk(1, rp07, false, rp06).is_err());
    m.detach_disk(1);
    assert_eq!(kind(&mut m), Some(0), "no drive");
    // The RK11 has the unit, and then not any more (RKDS bit 7: the drive is ready).
    let ready = |m: &mut Machine| {
        put(m, &[(RKDA, 1 << 13)]);
        m.bus.read(RKDS).map(|w| w & 0o200)
    };
    m.attach_disk(1, image("rk", 4, None), false, None).unwrap();
    assert_eq!((ready(&mut m), kind(&mut m)), (Some(0o200), Some(0)));
    m.attach_disk(1, image("rp", 4, None), false, rp06).unwrap();
    assert_eq!((ready(&mut m), kind(&mut m)), (Some(0), Some(0o20022)));
}

// The driver `xp` of 2.11BSD selects the drive 0 before each look for another one. If it does not exist, the error stays and
// the driver finds no drive. So a drive without a disk exists before one with a disk: it is present (bit 8 of RMDS), and the medium
// is not online (bit 12).
#[test]
fn a_drive_without_a_disk() {
    const DS: u32 = 0o17_776_712;
    let mut m = Machine::new(MEMORY);
    let kind = Some(DiskType::Massbus(DriveType::Rp07));
    let look = |m: &mut Machine, unit: u16| {
        put(m, &[(CS2, 0o40), (CS2, unit)]);
        let status = m.bus.read(DS).unwrap() & 0o10400;
        (status, m.bus.read(CS2).unwrap() & 0o10000)
    };
    m.attach_disk(2, image("second", 4, None), false, kind)
        .unwrap();
    assert_eq!(look(&mut m, 0), (0o400, 0));
    assert_eq!(look(&mut m, 1), (0o400, 0));
    assert_eq!(look(&mut m, 2), (0o10400, 0));
    assert_eq!(look(&mut m, 3).1, 0o10000, "no such drive");
    assert!(m.boot_disk(1).is_err());
    // An RA92 as the unit 1 does not change the RH70.
    let mscp = Some(DiskType::Mscp(kb11_machine::MscpType::Ra92));
    m.attach_disk(1, image("other", 4, None), false, mscp)
        .unwrap();
    assert_eq!(look(&mut m, 1), (0o400, 0));
    m.detach_disk(2);
    assert_eq!(look(&mut m, 0).1, 0o10000);
}

// The RESET instruction is an INIT on the bus: the commands stop (PH, page 4-388).
#[test]
fn a_reset() {
    let mut m = Machine::new(MEMORY);
    let kind = Some(DiskType::Massbus(DriveType::Rp06));
    m.attach_disk(0, image("reset", 4, None), false, kind)
        .unwrap();
    put(
        &mut m,
        &[(CS1, PRESET), (OF, FORMAT_16), (CS1, READ | ENABLE)],
    );
    assert_eq!(m.bus.read(CS1).map(|w| w & 0o301), Some(0o101));
    m.bus.reset();
    assert_eq!(m.bus.read(CS1).map(|w| w & 0o301), Some(0o200));
}

// The registers that the boot program gets are those of the boot ROM in SIMH.
#[test]
fn the_boot_block() {
    let mut m = Machine::new(MEMORY);
    let kind = Some(DiskType::Massbus(DriveType::Rp07));
    let file = image("boot", 1, None);
    std::os::unix::fs::FileExt::write_all_at(&file, &[0xa0, 0, 7, 0], 0).unwrap();
    m.attach_disk(5, file, true, kind).unwrap();
    m.boot_disk(5).unwrap();
    assert_eq!(m.bus.memory.words()[..3], [0o240, 7, 0]);
    let r = m.cpu.registers();
    assert_eq!((r[0], r[1], r[7]), (5, 0o176700, 0));
    assert!(m.boot_disk(4).is_err());
}
