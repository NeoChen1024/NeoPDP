//! Shared `#[repr(C)]` runtime state between Rust and SLJIT-generated blocks.

use std::mem::{offset_of, size_of};

use kb11_core_soft::{Fpp, Window};

/// Number of entries in the fast in-JIT indirect/cross-page dispatch table.
/// Must be a power of two.
pub const DISPATCH_BITS: u32 = 14;
pub const DISPATCH_SIZE: usize = 1 << DISPATCH_BITS;
pub const DISPATCH_MASK: usize = DISPATCH_SIZE - 1;

/// Exit reasons returned in `R0` from the shared trampoline exit.
pub const EXIT_BUDGET: usize = 0;
pub const EXIT_LOOKUP: usize = 1;
pub const EXIT_CHAIN: usize = 2;
pub const EXIT_SOFT: usize = 3;
pub const EXIT_SMC: usize = 4;
/// Current instruction completed and raised a deferred trap (such as FPP vector 244).
pub const EXIT_TRAP: usize = 5;

/// Number of 64-byte physical memory lines in 4 MiB (1 bit per line = 8 KiB).
pub const SMC_BYTES: usize = (4 * 1024 * 1024) / 64 / 8;

/// Direct-mapped entry in the in-JIT dispatch table.
///
/// `tag == 0` means empty. Otherwise:
/// - bit 0: valid (1)
/// - bits 1..=21: `phys_pc >> 1`
/// - bits 22..=24: virtual I-page (`vpc >> 13`)
/// - bit 25: kernel mode (`mode == 0`)
/// - bit 26: FP11-C double precision (`FPS.FD`)
/// - bit 27: FP11-C long integer mode (`FPS.FL`)
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DispatchEntry {
    pub tag: usize,
    pub target: usize,
}

pub const ENTRY_SHIFT: u8 = if size_of::<DispatchEntry>() == 16 {
    4
} else {
    3
};

const _: () = assert!(size_of::<DispatchEntry>() == (1usize << ENTRY_SHIFT));
const _: () = assert!(size_of::<Window>() == 8);

/// Pack a block's identity into the dispatch tag (fits in 28 bits on 32- and 64-bit hosts).
#[inline]
pub const fn make_tag(
    phys_pc: u32,
    v_page: u8,
    kernel: bool,
    fp_double: bool,
    fp_long: bool,
) -> u32 {
    1 | (phys_pc & 0x003f_fffe)
        | ((v_page as u32 & 7) << 22)
        | ((kernel as u32) << 25)
        | ((fp_double as u32) << 26)
        | ((fp_long as u32) << 27)
}

/// Mode half of the tag (combined with `phys_pc | (v_page << 22)` inside `dispatch_stub`).
#[inline]
pub const fn mode_tag(kernel: bool, fp_double: bool, fp_long: bool) -> u32 {
    1 | ((kernel as u32) << 25) | ((fp_double as u32) << 26) | ((fp_long as u32) << 27)
}

/// Execution state accessed directly from SLJIT code via `S0`.
#[repr(C)]
pub struct JitContext {
    /// R0..R5, R6 (SP), R7 (PC). Kept in one L1 cache line at offset 0.
    pub r: [u16; 8],
    /// Condition codes (`N=8, Z=4, V=2, C=1`).
    pub cc: u32,
    /// Remaining instruction budget in the current burst.
    pub budget: i32,
    /// `1 | (kernel << 25) | (fp_double << 26) | (fp_long << 27)` for dispatch tags.
    pub mode_tag: u32,
    /// Kernel stack guard: `stack_limit.saturating_add(0o400)`.
    pub stack_guard: u32,
    /// Block index owning an unlinked intra-page jump (`EXIT_CHAIN`).
    pub exit_block: u32,
    /// Exit slot (0 or 1) inside `exit_block` (`EXIT_CHAIN`).
    pub exit_slot: u32,
    /// Cached `fpp.status & 0o17` for single-instruction `CFCC`.
    pub fpp_cc: u32,
    /// 32-bit integer scratch for `LDCIF`/`STCFI` helpers.
    pub fpp_u32: u32,
    /// 64-bit floating-point operand transfer buffer (host little-endian `u64`;
    /// PDP-11 word 0 lives at byte offset +6, word 3 at +0).
    pub fpp_tmp: u64,
    /// Base pointer to guest physical RAM (`ram.as_mut_ptr()` as byte pointer).
    pub ram_ptr: usize,
    /// Base pointer to the 8 KiB self-modifying-code bitmap.
    pub smc_ptr: usize,
    /// Base pointer to the `DISPATCH_SIZE`-entry [`DispatchEntry`] table.
    pub dispatch_ptr: usize,
    /// 24 active translation windows:
    /// `[0..8]` I-read, `[8..16]` D-read, `[16..24]` D-write.
    pub windows: [Window; 24],
    /// Active FP11-C state (accessed only from Rust `extern "C"` helpers).
    pub fpp: Fpp,
}

impl Default for JitContext {
    fn default() -> Self {
        Self {
            r: [0; 8],
            cc: 0,
            budget: 0,
            mode_tag: 1,
            stack_guard: 0o400,
            exit_block: 0,
            exit_slot: 0,
            fpp_cc: 0,
            fpp_u32: 0,
            fpp_tmp: 0,
            ram_ptr: 0,
            smc_ptr: 0,
            dispatch_ptr: 0,
            windows: [Window::default(); 24],
            fpp: Fpp::default(),
        }
    }
}

// Compile-time verified byte offsets for SLJIT memory operands.
pub const OFF_R: isize = offset_of!(JitContext, r) as isize;
pub const OFF_CC: isize = offset_of!(JitContext, cc) as isize;
pub const OFF_BUDGET: isize = offset_of!(JitContext, budget) as isize;
pub const OFF_MODE_TAG: isize = offset_of!(JitContext, mode_tag) as isize;
pub const OFF_STACK_GUARD: isize = offset_of!(JitContext, stack_guard) as isize;
pub const OFF_EXIT_BLOCK: isize = offset_of!(JitContext, exit_block) as isize;
pub const OFF_EXIT_SLOT: isize = offset_of!(JitContext, exit_slot) as isize;
pub const OFF_FPP_CC: isize = offset_of!(JitContext, fpp_cc) as isize;
pub const OFF_FPP_U32: isize = offset_of!(JitContext, fpp_u32) as isize;
pub const OFF_FPP_TMP: isize = offset_of!(JitContext, fpp_tmp) as isize;
pub const OFF_RAM_PTR: isize = offset_of!(JitContext, ram_ptr) as isize;
pub const OFF_SMC_PTR: isize = offset_of!(JitContext, smc_ptr) as isize;
pub const OFF_DISPATCH_PTR: isize = offset_of!(JitContext, dispatch_ptr) as isize;
pub const OFF_WINDOWS: isize = offset_of!(JitContext, windows) as isize;

pub const OFF_WIN_BASE: isize = offset_of!(Window, base) as isize;
pub const OFF_WIN_START: isize = offset_of!(Window, start) as isize;
pub const OFF_WIN_SIZE: isize = offset_of!(Window, size) as isize;

pub const OFF_ENTRY_TAG: isize = offset_of!(DispatchEntry, tag) as isize;
pub const OFF_ENTRY_TARGET: isize = offset_of!(DispatchEntry, target) as isize;
