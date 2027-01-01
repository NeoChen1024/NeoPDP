//! The state of the core in the words of the memory STATE of `spec/pdp11/regmap.toml`.

use kb11_core_soft::{CoreState, Cpu, Mapping};

use crate::machine::NOT_PLAIN;

/// The words 0 to 15: the registers, the PS and the PC, the relocation, the limits, and two sets of pages.
pub type Registers = [u32; 16];
/// The PS and the PC.
pub const PS_AND_PC: usize = 8;
/// The words that the core does not give: [`MMR`] to `LIMITS`, and one without a use.
pub const ONLY_WRITTEN: std::ops::Range<usize> = MMR..12;
pub const MMR: usize = 9;
const LIMITS: usize = 10;
/// The pages whose registers the program wrote, until the PS writes a 0.
pub const NEW_PAGES: usize = 12;
/// The pages with the bit W.
pub const WRITTEN: usize = 14;
/// The halves of the accumulators, the low one first, then the FPS.
pub const FLOATING: usize = 16;
pub type Floating = [u32; 13];
pub const PAGES: usize = 64;

/// The page address and the page descriptor.
pub type Page = (u16, u16);
/// The bit W of a page descriptor. The core has it in the words [`WRITTEN`].
pub const PDR_W: u16 = 0o100;
/// The pages of the mode that does not exist. The core uses them while there is no
/// relocation.
pub const FIXED: std::ops::Range<usize> = 32..48;

pub fn two(low: u16, high: u16) -> u32 {
    u32::from(high) << 16 | u32::from(low)
}

pub fn halves(word: u32) -> (u16, u16) {
    (word as u16, (word >> 16) as u16)
}

/// The words that the core must have, for a processor with `bytes` bytes of memory.
pub fn registers(cpu: &Cpu, bytes: usize) -> Registers {
    let mut w = [0; _];
    let s = cpu.core_state();
    for (w, r) in w.iter_mut().zip(s.registers.as_chunks::<2>().0) {
        *w = two(r[0], r[1]);
    }
    w[PS_AND_PC] = two(s.ps, s.pc);
    let mapping = cpu.mapping();
    let mmr0 = cpu.page_status();
    // Without an abort, a trap and the maintenance mode in MMR0, the core does the accesses to it.
    w[MMR] = u32::from(mmr0 & NOT_PLAIN == 0) << 6
        | u32::from(mmr0 >> 9 & 1) << 5
        | u32::from(mapping == Mapping::Bits22) << 4
        | u32::from(mapping != Mapping::Bits16) << 3
        | u32::from(cpu.data_spaces());
    // The first address of the stack above the yellow zone (Handbook, page 5-4).
    let limit = cpu.stack_limit().saturating_add(0o400);
    w[LIMITS] = two((bytes / 64) as u16, limit);
    w
}

pub fn floating(cpu: &Cpu) -> Floating {
    let mut w = [0; _];
    for (w, ac) in w.as_chunks_mut::<2>().0.iter_mut().zip(cpu.fpp.ac) {
        *w = [ac as u32, (ac >> 32) as u32];
    }
    w[12] = cpu.fpp.status.into();
    w
}

pub fn put_floating(cpu: &mut Cpu, w: &Floating) {
    for (ac, w) in cpu.fpp.ac.iter_mut().zip(w.as_chunks::<2>().0) {
        *ac = u64::from(w[1]) << 32 | u64::from(w[0]);
    }
    cpu.fpp.status = w[12] as u16;
}

/// Page `n` of [`FIXED`]: the addresses do not change, and the last one is the I/O page.
/// Nothing permits an access to the second half.
pub fn fixed_page(n: usize) -> u32 {
    match n - FIXED.start {
        page @ 0..7 => two(page as u16 * 0o200, 0o77406),
        7 => two(0o177600, 0o77406),
        _ => 0,
    }
}

/// Gives the processor the registers from the words 0 to 8. `hold`: the last instruction was
/// SPL.
pub fn put_registers(cpu: &mut Cpu, w: &Registers, hold: bool) {
    let (ps, pc) = halves(w[PS_AND_PC]);
    let mut s = CoreState {
        ps,
        pc,
        hold,
        ..CoreState::default()
    };
    for (r, &w) in s.registers.as_chunks_mut::<2>().0.iter_mut().zip(w) {
        (r[0], r[1]) = halves(w);
    }
    cpu.set_core_state(&s);
}
