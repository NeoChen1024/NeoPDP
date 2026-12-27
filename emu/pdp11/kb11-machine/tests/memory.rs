//! The Unibus map against the PDP-11/70 Processor Handbook of 1977-78, chapter 6
//! ("Unibus Map"), pages 6-1 to 6-4 and 6-18.

use std::fs::File;
use std::path::Path;

use kb11_machine::{MEMORY_MAX, Machine, State};

const MAP: u32 = 0o17_770_200;
const MMR3: u32 = 0o17_772_516;
/// Bits 4 and 5 of MMR3.
const MAP_22_BITS: u16 = 0o20;
const UNIBUS_MAP: u16 = 0o40;

fn machine() -> Machine {
    let mut m = Machine::new(MEMORY_MAX);
    // WAIT; BR to it: the time goes on.
    m.bus.memory.words_mut()[..2].copy_from_slice(&[0o000001, 0o000776]);
    m.start(0);
    m.cpu.start(0, 0o340);
    m
}

/// Register `n` of the map: the low 16 bits, then the high 6 bits.
fn map(m: &mut Machine, n: u32, base: u32) {
    m.access(MAP + 4 * n, Some(base as u16));
    m.access(MAP + 4 * n + 2, Some((base >> 16) as u16));
}

/// The processor reaches the memory through the Unibus from 17000000 on.
#[test]
fn the_processor_through_the_map() {
    let mut m = machine();
    m.bus.memory.words_mut()[0o01_234_566 / 2] = 0o1111;
    m.bus.memory.words_mut()[0o00_054_566 / 2] = 0o2222;
    // The map is off: the address of the Unibus is that of the memory.
    assert_eq!(m.access(0o17_054_566, None), Some(0o2222));
    // Bits 17 to 13 select the register: 054566 is in the block 2.
    map(&mut m, 2, 0o01_220_000);
    m.access(MMR3, Some(UNIBUS_MAP));
    assert_eq!(m.access(0o17_054_566, None), Some(0o1111));
    m.access(0o17_054_566, Some(0o3333));
    assert_eq!(m.bus.memory.words()[0o01_234_566 / 2], 0o3333);
    // The base address can be any even address: 1217776 + 14566 is not a block.
    map(&mut m, 2, 0o01_217_776);
    assert_eq!(m.access(0o17_054_570, None), Some(0o3333));
    // The last register is for 740000 to 757777.
    map(&mut m, 0o36, 0o01_220_000);
    assert_eq!(m.access(0o17_754_566, None), Some(0o3333));
    // The other bits of MMR3 do not turn it on.
    m.access(MMR3, Some(MAP_22_BITS));
    assert_eq!(m.access(0o17_054_566, None), Some(0o2222));
}

/// An address above the memory has no answer.
#[test]
fn a_map_without_memory() {
    let mut m = machine();
    map(&mut m, 0, MEMORY_MAX as u32 - 0o100);
    m.access(MMR3, Some(UNIBUS_MAP));
    m.access(0o17_000_076, Some(1));
    assert_eq!(m.bus.memory.words()[MEMORY_MAX / 2 - 1], 1);
    assert_eq!(m.access(0o17_000_100, None), None);
}

#[test]
fn the_bits_of_the_registers() {
    let mut m = machine();
    map(&mut m, 5, u32::MAX);
    assert_eq!(m.access(MAP + 0o24, None), Some(0o177776));
    assert_eq!(m.access(MAP + 0o26, None), Some(0o77));
    // RESET does not change them, and it turns the map off.
    m.access(MMR3, Some(UNIBUS_MAP));
    m.bus.memory.words_mut()[0o1000 / 2] = 0o5;
    m.bus.memory.words_mut()[0o1002 / 2] = 0o0;
    m.cpu.start(0o1000, 0);
    m.run(m.time() + 2);
    assert_eq!(m.cpu.state(), State::Halt);
    assert_eq!(m.access(MAP + 0o24, None), Some(0o177776));
    assert_eq!(m.access(MMR3, None), Some(0));
    m.bus.memory.words_mut()[0o120000 / 2] = 0o1234;
    assert_eq!(m.access(0o17_120_000, None), Some(0o1234));
}

/// The disk gives addresses of the Unibus. A transfer goes over the limit between two
/// registers of the map.
#[test]
fn a_disk_through_the_map() {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("map.dsk");
    let words = |n: usize| (n * 7 + 1) as u16;
    let mut image: Vec<u8> = (0..256).flat_map(|n| words(n).to_le_bytes()).collect();
    image.resize(2_494_464, 0);
    std::fs::write(&path, &image).unwrap();
    let mut m = machine();
    let file = File::options().read(true).write(true).open(&path).unwrap();
    m.attach_disk(0, file, false, None).unwrap();
    // 417000 and the blocks 20 and 21 (octal): the extension bits are 2.
    map(&mut m, 0o20, 0o14_000_000);
    map(&mut m, 0o21, 0o00_400_000);
    m.access(MMR3, Some(UNIBUS_MAP));
    m.access(0o17_777_412, Some(0)); // RKDA
    m.access(0o17_777_410, Some(0o17400)); // RKBA
    m.access(0o17_777_406, Some(0o177400)); // RKWC
    m.access(0o17_777_404, Some(0o45)); // RKCS: read, GO
    m.run(m.time() + 10_000);
    assert_eq!(m.access(0o17_777_404, None), Some(0o244));
    let memory = m.bus.memory.words();
    for n in 0..0o200 {
        assert_eq!(memory[0o14_017_400 / 2 + n], words(n));
        assert_eq!(memory[0o00_400_000 / 2 + n], words(n + 0o200));
    }
}
