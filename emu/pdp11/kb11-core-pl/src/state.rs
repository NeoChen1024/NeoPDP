//! The state of the core in the words of the memory STATE of `spec/pdp11/regmap.toml`.

use kb11_core_soft::{CoreState, Cpu};

use crate::machine::NOT_PLAIN;
use crate::regmap::core::state::{self as words, modes};

/// The words 0 to 15: all but the floating point and the pages.
pub type Registers = [u32; words::ACCUMULATORS];
/// The accumulators and the FPS.
pub type Floating = [u32; words::FPS + 1 - words::ACCUMULATORS];

/// The page address and the page descriptor.
pub type Page = (u16, u16);
/// The bit W of a page descriptor. The core has it in the words [`words::WRITTEN`].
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
    w[words::PS_AND_PC] = two(s.ps, s.pc);
    let mmr0 = cpu.page_status();
    let mmr3 = u32::from(cpu.management()[3]);
    w[words::MODES] = modes::SPACES.of(mmr3 & 7)
        | modes::RELOCATE.of(u32::from(mmr0 & 1))
        | modes::WIDE.of(mmr3 >> 4 & 1)
        | modes::PAGE_TRAPS.of(u32::from(mmr0 >> 9 & 1))
        | modes::MMR0_PLAIN.of(u32::from(mmr0 & NOT_PLAIN == 0))
        | modes::AFTER_SPL.of(s.hold.into());
    // The first address of the stack above the yellow zone (Handbook, page 5-4).
    let limit = cpu.stack_limit().saturating_add(0o400);
    w[words::LIMITS] = two((bytes / 64) as u16, limit);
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

/// What the core wrote into MMR0, if the word [`words::MODES`] changed from `old` to `new`.
pub fn mmr0(old: u32, new: u32) -> Option<u16> {
    let own = modes::RELOCATE.mask() | modes::PAGE_TRAPS.mask() | modes::MMR0_PLAIN.mask();
    let word = modes::PAGE_TRAPS.get(new) << 9 | modes::RELOCATE.get(new);
    ((old ^ new) & own != 0).then_some(word as u16)
}

/// Gives the processor its registers, the PS and the PC.
pub fn put_registers(cpu: &mut Cpu, w: &Registers) {
    let (ps, pc) = halves(w[words::PS_AND_PC]);
    let hold = modes::AFTER_SPL.get(w[words::MODES]) != 0;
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
