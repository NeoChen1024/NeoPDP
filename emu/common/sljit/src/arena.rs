//! Contiguous executable code arena backed by `mmap`.
//!
//! All generated blocks of one JIT instance live in a single bump-allocated
//! RWX region:
//! - Direct jumps between chained blocks stay within short branch range.
//! - Flushing the entire translation cache resets the bump cursor in O(1)
//!   without `munmap` syscalls or fragmentation.
//! - Generation counters on [`CodeAddr`] and [`JumpSite`] catch stale handles
//!   after [`CodeArena::clear`].

use std::ffi::c_void;
use std::io;
use std::ptr::NonNull;

use crate::ffi;

/// Alignment of each generated code fragment inside the arena.
const CODE_ALIGN: usize = 16;

/// Address of an entry point or label inside a [`CodeArena`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodeAddr {
    addr: usize,
    generation: u32,
}

impl CodeAddr {
    /// Raw executable address, for indirect jump tables or jump targets.
    pub const fn raw(self) -> usize {
        self.addr
    }

    /// Arena generation this handle belongs to.
    pub const fn generation(self) -> u32 {
        self.generation
    }
}

/// Patchable jump instruction inside a [`CodeArena`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JumpSite {
    addr: usize,
    generation: u32,
}

impl JumpSite {
    /// Arena generation this jump site belongs to.
    pub const fn generation(self) -> u32 {
        self.generation
    }
}

/// Bump-allocated executable memory region for SLJIT output.
pub struct CodeArena {
    base: NonNull<u8>,
    capacity: usize,
    used: usize,
    generation: u32,
}

// SAFETY: `CodeArena` owns its private anonymous mapping exclusively; no
// thread-local state or interior mutability is tied to it.
unsafe impl Send for CodeArena {}

impl CodeArena {
    /// Allocate an executable arena of at least `capacity` bytes.
    pub fn new(capacity: usize) -> io::Result<Self> {
        if capacity == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "code arena capacity must be non-zero",
            ));
        }
        // SAFETY: anonymous private mapping owned exclusively by this struct.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                capacity,
                libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let base = NonNull::new(ptr.cast::<u8>())
            .ok_or_else(|| io::Error::other("mmap returned null pointer"))?;
        Ok(Self {
            base,
            capacity,
            used: 0,
            generation: 1,
        })
    }

    /// Total capacity of the arena in bytes.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Bytes currently occupied in the arena.
    pub const fn used(&self) -> usize {
        self.used
    }

    /// Remaining free bytes in the arena.
    pub const fn remaining(&self) -> usize {
        self.capacity - self.used
    }

    /// Current generation number; increments on every [`Self::clear`].
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    /// Reset the arena to empty in O(1), invalidating all prior handles.
    pub fn clear(&mut self) {
        self.used = 0;
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.generation = 1;
        }
    }

    /// Raw pointer and remaining size for SLJIT's `SLJIT_GENERATE_CODE_BUFFER`.
    pub(crate) fn next_buffer(&mut self) -> Option<(*mut c_void, usize)> {
        let aligned = (self.used + (CODE_ALIGN - 1)) & !(CODE_ALIGN - 1);
        if aligned >= self.capacity {
            return None;
        }
        // SAFETY: `aligned < self.capacity`, staying inside the mmap region.
        let ptr = unsafe { self.base.as_ptr().add(aligned) };
        Some((ptr.cast::<c_void>(), self.capacity - aligned))
    }

    /// Commit `written` bytes produced by SLJIT starting at the aligned cursor.
    pub(crate) fn commit(&mut self, addr: usize, written: usize) -> CodeAddr {
        let aligned = (self.used + (CODE_ALIGN - 1)) & !(CODE_ALIGN - 1);
        let expected = self.base.as_ptr() as usize + aligned;
        debug_assert_eq!(addr, expected);
        debug_assert!(aligned + written <= self.capacity);
        self.used = aligned + written;
        CodeAddr {
            addr,
            generation: self.generation,
        }
    }

    pub(crate) fn make_code_addr(&self, addr: usize) -> CodeAddr {
        self.assert_in_bounds(addr);
        CodeAddr {
            addr,
            generation: self.generation,
        }
    }

    pub(crate) fn make_jump_site(&self, addr: usize) -> JumpSite {
        self.assert_in_bounds(addr);
        JumpSite {
            addr,
            generation: self.generation,
        }
    }

    fn assert_in_bounds(&self, addr: usize) {
        let start = self.base.as_ptr() as usize;
        let end = start + self.used;
        assert!(
            addr >= start && addr <= end,
            "code address {addr:#x} outside arena [{start:#x}..{end:#x}]"
        );
    }

    /// Rewrite a `REWRITABLE_JUMP` emitted inside this arena to jump to `target`.
    pub fn patch_jump(&mut self, site: JumpSite, target: CodeAddr) {
        assert_eq!(
            site.generation, self.generation,
            "stale jump site after arena clear"
        );
        assert_eq!(
            target.generation, self.generation,
            "stale target address after arena clear"
        );
        self.assert_in_bounds(site.addr);
        self.assert_in_bounds(target.addr);
        // SAFETY: both addresses are valid in the current arena generation;
        // SLJIT flushes the host instruction cache as needed.
        unsafe {
            ffi::sljit_set_jump_addr(site.addr, target.addr, 0);
        }
    }

    /// Invoke a compiled function with signature `SLJIT_ARGS1(W, P)`.
    ///
    /// The caller is responsible for ensuring `entry` was compiled with that
    /// ABI and respects Rust's aliasing rules for `ctx`.
    pub fn call_ctx<Ctx>(&self, entry: CodeAddr, ctx: &mut Ctx) -> usize {
        assert_eq!(
            entry.generation, self.generation,
            "stale entry address after arena clear"
        );
        self.assert_in_bounds(entry.addr);
        let ptr: *mut Ctx = ctx;
        // SAFETY: `entry.addr` points into executable memory emitted by SLJIT
        // in this arena with the `extern "C" fn(*mut Ctx) -> usize` ABI.
        unsafe {
            let f: extern "C" fn(*mut Ctx) -> usize = std::mem::transmute(entry.addr);
            f(ptr)
        }
    }

    /// Invoke a compiled trampoline with signature `SLJIT_ARGS2(W, P_R, P)`:
    /// arg 1 in `R0` is `target` (a block inside this arena), arg 2 in `S0` is `ctx`.
    pub fn call_trampoline<Ctx>(
        &self,
        trampoline: CodeAddr,
        target: CodeAddr,
        ctx: &mut Ctx,
    ) -> usize {
        assert_eq!(
            trampoline.generation, self.generation,
            "stale trampoline address after arena clear"
        );
        assert_eq!(
            target.generation, self.generation,
            "stale target address after arena clear"
        );
        self.assert_in_bounds(trampoline.addr);
        self.assert_in_bounds(target.addr);
        let ptr: *mut Ctx = ctx;
        // SAFETY: `trampoline.addr` points into executable memory emitted by SLJIT
        // in this arena with `SLJIT_ARGS2(W, P_R, P)`.
        unsafe {
            let f: extern "C" fn(usize, *mut Ctx) -> usize = std::mem::transmute(trampoline.addr);
            f(target.addr, ptr)
        }
    }
}

impl Drop for CodeArena {
    fn drop(&mut self) {
        // SAFETY: matches the `mmap` call in `CodeArena::new`.
        unsafe {
            libc::munmap(self.base.as_ptr().cast::<c_void>(), self.capacity);
        }
    }
}

/// Typed `extern "C"` helper address wrappers so safe JIT crates can pass
/// Rust helper functions into `Compiler::call_addr` without `unsafe` or
/// pointer-cast lints.
pub fn helper1<Ctx, R>(f: extern "C" fn(&mut Ctx) -> R) -> usize {
    f as usize
}

pub fn helper2<Ctx, A1, R>(f: extern "C" fn(&mut Ctx, A1) -> R) -> usize {
    f as usize
}

pub fn helper3<Ctx, A1, A2, R>(f: extern "C" fn(&mut Ctx, A1, A2) -> R) -> usize {
    f as usize
}

pub fn helper4<Ctx, A1, A2, A3, R>(f: extern "C" fn(&mut Ctx, A1, A2, A3) -> R) -> usize {
    f as usize
}
