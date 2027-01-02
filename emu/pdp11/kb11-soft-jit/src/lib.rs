//! SLJIT basic-block accelerator for the PDP-11/70 (`kb11-core-soft`).
//!
//! `kb11-core-soft` remains the architectural oracle and fallback for traps,
//! privileged instructions, MMU faults, and I/O registers. The floating-point
//! instructions call it from the generated code (`Fpp::jit_*`).
//! Basic blocks are translated into a contiguous [`sljit::CodeArena`] with:
//! - block caching by the physical and the virtual PC (surviving 2.11BSD overlay switches without flushes),
//! - inline MMU `Window` translation,
//! - a map of the translated words, so that only a store into one of them is special ([`code_map`]),
//! - intra-page direct block chaining (`SLJIT_REWRITABLE_JUMP`) and an in-JIT
//!   direct-mapped dispatch table for cross-page calls and indirect jumps (`RTS`).

mod code_map;
mod context;
mod decode;
mod emit;

use std::collections::HashMap;
use std::io;

use kb11_core_soft::{Bus, Cpu, State, Window};
use sljit::{CodeAddr, CodeArena, Error as SljitError};

use code_map::CodeMap;
use context::*;
use decode::decode_block;
use emit::{ChainExit, Stubs, emit_block, emit_stubs};

/// Default executable code arena size (8 MiB).
const DEFAULT_ARENA_BYTES: usize = 8 * 1024 * 1024;
/// Minimum headroom reserved before flushing the arena proactively.
const ARENA_HEADROOM: usize = 16 * 1024;

/// Diagnostics counters for profiling JIT effectiveness.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub blocks_compiled: u64,
    /// The jumps for which the generated code did not find the block in its table.
    pub lookups: u64,
    pub flushes: u64,
    pub smc_hits: u64,
    pub jit_instructions: u64,
    pub soft_instructions: u64,
    pub chain_patches: u64,
}

impl std::iter::Sum for Stats {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::default(), |a, b| Self {
            blocks_compiled: a.blocks_compiled + b.blocks_compiled,
            lookups: a.lookups + b.lookups,
            flushes: a.flushes + b.flushes,
            smc_hits: a.smc_hits + b.smc_hits,
            jit_instructions: a.jit_instructions + b.jit_instructions,
            soft_instructions: a.soft_instructions + b.soft_instructions,
            chain_patches: a.chain_patches + b.chain_patches,
        })
    }
}

struct BlockRecord {
    /// The place of its words in the memory.
    ppc: u32,
    bytes: u32,
    entry: CodeAddr,
    exits: [Option<ChainExit>; 2],
}

/// A [`Bus`] backed by contiguous little-endian 16-bit guest physical RAM.
///
/// For any even address `pa < words_mut().len() * 2`, `Bus::read(pa)` must
/// equal `words_mut()[pa / 2]` and writes must mutate the same backing slice.
pub trait RamBus: Bus {
    fn words_mut(&mut self) -> &mut [u16];
}

/// Zero-cost `Bus` wrapper used around `cpu.step` fallback calls so any
/// write executed by `kb11-core-soft` (an instruction that left the generated code
/// because of such a write, a first write with `PDR_W == 0`, `MTPI`/`MTPD`, or a
/// trap push onto code) detects SMC hits.
struct WatchBus<'a, B> {
    inner: &'a mut B,
    code: &'a CodeMap,
    hit: bool,
}

impl<B> WatchBus<'_, B> {
    #[inline]
    fn check(&mut self, address: u32) {
        self.hit |= self.code.has_word(address);
    }
}

impl<B: Bus> Bus for WatchBus<'_, B> {
    #[inline]
    fn read(&mut self, address: u32) -> Option<u16> {
        self.inner.read(address)
    }
    #[inline]
    fn fetch(&mut self, address: u32) -> Option<u16> {
        self.inner.fetch(address)
    }
    #[inline]
    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        self.check(address);
        self.inner.write(address, word)
    }
    #[inline]
    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        self.check(address);
        self.inner.write_byte(address, byte)
    }
    #[inline]
    fn request(&self) -> u8 {
        self.inner.request()
    }
    fn acknowledge(&mut self, level: u8) -> u16 {
        self.inner.acknowledge(level)
    }
    fn reset(&mut self) {
        self.inner.reset();
    }
    fn unibus_map(&mut self, on: bool) {
        self.inner.unibus_map(on);
    }
    fn internal_read(&mut self, address: u32, word: u16) {
        self.inner.internal_read(address, word);
    }
    fn internal_write(&mut self, address: u32, word: u16, mask: u16) {
        self.inner.internal_write(address, word, mask);
    }
    fn error(&mut self) {
        self.inner.error();
    }
    fn trap(&mut self, cpu: &Cpu) {
        self.inner.trap(cpu);
    }
}

/// Reusable SLJIT translation cache and runner for a PDP-11/70 CPU.
pub struct Jit {
    arena: CodeArena,
    stubs: Stubs,
    dispatch: Box<[DispatchEntry; DISPATCH_SIZE]>,
    code: CodeMap,
    blocks: Vec<BlockRecord>,
    /// The number of a block by its physical PC and its dispatch tag.
    index: HashMap<(u32, u32), u32>,
    /// For each page base with blocks ([`extent_key`]): the first offset of their words, and the end.
    extents: HashMap<u32, (u16, u16)>,
    /// The last open instruction windows that [`Jit::check_pages`] saw, without and with the kernel mode.
    checked: [[Window; 8]; 2],
    ctx: Box<JitContext>,
    pub stats: Stats,
}

impl Jit {
    /// Allocate a JIT engine with the default 8 MiB executable code arena.
    pub fn new() -> io::Result<Self> {
        Self::with_capacity(DEFAULT_ARENA_BYTES)
    }

    /// Allocate a JIT engine with a custom executable code arena size.
    pub fn with_capacity(arena_bytes: usize) -> io::Result<Self> {
        let mut arena = CodeArena::new(arena_bytes)?;
        let stubs = emit_stubs(&mut arena)
            .map_err(|e| io::Error::other(format!("failed to emit SLJIT stubs: {e}")))?;
        let dispatch = vec![DispatchEntry::default(); DISPATCH_SIZE]
            .into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_| unreachable!());
        let mut jit = Self {
            arena,
            stubs,
            dispatch,
            code: CodeMap::new(),
            blocks: Vec::with_capacity(4096),
            index: HashMap::with_capacity(4096),
            extents: HashMap::new(),
            checked: [[Window::default(); 8]; 2],
            ctx: Box::new(JitContext::default()),
            stats: Stats::default(),
        };
        [jit.ctx.areas_ptr, jit.ctx.words_ptr] = jit.code.addresses();
        jit.ctx.dispatch_ptr = jit.dispatch.as_ptr() as usize;
        Ok(jit)
    }

    /// Removes all blocks. The tables are large, and most of them is empty, so this clears only the parts of the blocks.
    pub fn flush(&mut self) {
        self.arena.clear();
        self.stubs = emit_stubs(&mut self.arena).expect("arena too small for stubs");
        for block in self.blocks.drain(..) {
            self.code.clear(block.ppc, block.bytes);
            self.dispatch[slot_of(block.ppc)] = DispatchEntry::default();
        }
        self.index.clear();
        self.extents.clear();
        self.stats.flushes += 1;
    }

    /// Notify the JIT that physical RAM `[pa_start .. pa_start + len)` was written
    /// externally (DMA, syscall `read`/`ptrace`, overlay load, or an interrupt that the caller started). Flushes only if
    /// a word of the range is in a block.
    pub fn invalidate_phys(&mut self, pa_start: u32, len: u32) {
        if !self.blocks.is_empty() && self.code.has(pa_start, len) {
            self.flush();
        }
    }

    /// A page can get shorter and keep its base. Then its blocks behind the new end must go, and so must the chained jumps to
    /// them: the generated code looks only at the window of the first word of a block, and only in `dispatch_stub`.
    /// A closed window needs no check, because nothing gets into its page.
    fn check_pages(&mut self, kernel: bool) {
        for page in 0..8 {
            let window = self.ctx.windows[page];
            let checked = &mut self.checked[usize::from(kernel)][page];
            if window.size == 0 || window == *checked {
                continue;
            }
            *checked = window;
            let key = extent_key(window.base, page, kernel);
            if let Some(&(first, end)) = self.extents.get(&key)
                && (first < window.start || end > window.start + window.size)
            {
                self.flush();
            }
        }
    }

    /// Look up or compile the basic block at `vpc`, whose word is at `ppc`, for the modes of `self.ctx`.
    /// Returns `None` if the first instruction is delegated to `kb11-core-soft`.
    fn get_or_compile(&mut self, ram: &[u16], vpc: u16, ppc: u32) -> Option<CodeAddr> {
        let tag = make_tag(ppc, vpc, self.ctx.mode_tag);
        let entry = match self.index.get(&(ppc, tag)) {
            Some(&id) => self.blocks[id as usize].entry,
            None => self.compile(ram, vpc, ppc, tag)?,
        };
        // Also for a known block: another one can have taken its slot.
        self.dispatch[slot_of(ppc)] = DispatchEntry {
            tag: tag as usize,
            target: entry.raw(),
        };
        Some(entry)
    }

    fn compile(&mut self, ram: &[u16], vpc: u16, ppc: u32, tag: u32) -> Option<CodeAddr> {
        let page = usize::from(vpc >> 13);
        let window = self.ctx.windows[page];
        let kernel = is_kernel(self.ctx.mode_tag);
        let (fp_double, fp_long) = self.ctx.fpp.jit_modes();
        let ir = decode_block(ram, window, vpc, kernel, fp_double, fp_long)?;

        if self.arena.remaining() < ARENA_HEADROOM {
            self.flush();
        }
        let mut compiled = emit_block(&mut self.arena, self.stubs, self.blocks.len() as u32, &ir);
        if let Err(SljitError::ExecAllocFailed) = compiled {
            self.flush();
            compiled = emit_block(&mut self.arena, self.stubs, 0, &ir);
        }
        // Without memory for the compiler, `kb11-core-soft` does the work.
        let compiled = compiled
            .inspect_err(|e| {
                debug_assert!(
                    matches!(e, SljitError::AllocFailed | SljitError::ExecAllocFailed),
                    "the code for {vpc:o} is wrong: {e}"
                );
            })
            .ok()?;

        self.index.insert((ppc, tag), self.blocks.len() as u32);
        self.blocks.push(BlockRecord {
            ppc,
            bytes: ir.byte_len,
            entry: compiled.entry,
            exits: compiled.exits,
        });
        self.code.mark(ppc, ir.byte_len);
        let first = vpc & 0o17777;
        let end = first + ir.byte_len as u16;
        self.extents
            .entry(extent_key(window.base, page, kernel))
            .and_modify(|e| *e = (e.0.min(first), e.1.max(end)))
            .or_insert((first, end));
        self.stats.blocks_compiled += 1;
        Some(compiled.entry)
    }

    /// Run one fallback instruction in `kb11-core-soft` while watching for SMC writes.
    #[inline]
    fn step_soft(&mut self, cpu: &mut Cpu, bus: &mut impl RamBus) {
        let hit = {
            let mut watched = WatchBus {
                inner: bus,
                code: &self.code,
                hit: false,
            };
            cpu.step(&mut watched);
            watched.hit
        };
        self.stats.soft_instructions += 1;
        if hit {
            self.stats.smc_hits += 1;
            self.flush();
        }
    }

    /// Execute up to `limit` instructions on `cpu` backed by `bus`. Stops early
    /// when `cpu.state() != State::Run` or on exact `limit`.
    pub fn run(&mut self, cpu: &mut Cpu, bus: &mut impl RamBus, limit: u64) -> u64 {
        let mut done = 0u64;

        while done < limit && cpu.state() == State::Run {
            // The instructions that `kb11-core-soft` then does.
            let soft = if cpu.jit_can(bus) {
                let (executed, soft) = self.burst(cpu, bus, limit - done);
                done += executed;
                soft
            } else {
                1
            };
            for _ in 0..soft.min(limit - done) {
                if cpu.state() != State::Run {
                    break;
                }
                self.step_soft(cpu, bus);
                done += 1;
            }
        }

        done
    }

    /// Execute generated code for at most `limit` instructions, which is not 0. Returns their number, and that of the
    /// instructions that must follow in `kb11-core-soft`. One of the two is not 0, unless a trap waits.
    fn burst(&mut self, cpu: &mut Cpu, bus: &mut impl RamBus, limit: u64) -> (u64, u64) {
        let kernel = cpu.jit_kernel();
        let ram_bytes = (bus.words_mut().len().saturating_mul(2)).min(u32::MAX as usize) as u32;
        let vpc = cpu.registers()[7];
        self.ctx.windows = cpu.jit_windows(ram_bytes);
        let Some(ppc) = translate_i(&self.ctx.windows, vpc) else {
            return (0, 1);
        };
        self.check_pages(kernel);

        // The context stays in the generated code up to the end of the burst.
        let (fp_double, fp_long) = cpu.fpp.jit_modes();
        self.ctx.mode_tag = mode_tag(kernel, fp_double, fp_long);
        self.ctx.fpp = cpu.fpp.clone();
        let Some(mut entry) = self.get_or_compile(bus.words_mut(), vpc, ppc) else {
            return (0, 1);
        };
        self.ctx.r = cpu.registers();
        self.ctx.cc = u32::from(cpu.ps() & 0o17);
        self.ctx.stack_guard = u32::from(cpu.jit_stack_guard());
        self.ctx.fpp_cc = u32::from(cpu.fpp.status & 0o17);

        let mut done = 0;
        let soft = loop {
            let budget = (limit - done).min(i32::MAX as u64) as i32;
            self.ctx.budget = budget;
            // Again after each use of the memory in this loop: an older pointer is then not valid for Rust.
            self.ctx.ram_ptr = bus.words_mut().as_mut_ptr() as usize;
            let reason = self
                .arena
                .call_trampoline(self.stubs.trampoline, entry, &mut *self.ctx);
            let executed = (budget - self.ctx.budget) as u64;
            done += executed;
            self.stats.jit_instructions += executed;

            match reason {
                // The rest is shorter than the next block, so that the number of the instructions is exact.
                EXIT_BUDGET => break self.ctx.budget as u64,
                EXIT_CHAIN | EXIT_LOOKUP => {
                    let vpc = self.ctx.r[7];
                    if done == limit {
                        break 0;
                    }
                    let Some(ppc) = translate_i(&self.ctx.windows, vpc) else {
                        break 1;
                    };
                    self.stats.lookups += u64::from(reason == EXIT_LOOKUP);
                    let generation = self.arena.generation();
                    let Some(target) = self.get_or_compile(bus.words_mut(), vpc, ppc) else {
                        break 1;
                    };
                    // A flush takes the block away whose jump this is.
                    if reason == EXIT_CHAIN
                        && self.arena.generation() == generation
                        && let Some(exit) = self.blocks[self.ctx.exit_block as usize].exits
                            [self.ctx.exit_slot as usize]
                    {
                        debug_assert_eq!(exit.target_vpc, vpc);
                        self.arena.patch_jump(exit.site, target);
                        self.stats.chain_patches += 1;
                    }
                    entry = target;
                }
                EXIT_SOFT => break 1,
                // The instruction is complete, and its trap comes before the next one.
                EXIT_TRAP => break 0,
                other => unreachable!("JIT exit reason {other}"),
            }
        };
        cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
        cpu.fpp = self.ctx.fpp.clone();
        (done, soft)
    }
}

/// A page base is a multiple of 64.
fn extent_key(base: u32, page: usize, kernel: bool) -> u32 {
    base | (page as u32) << 1 | u32::from(kernel)
}

/// Translate `vpc` via I-read windows (`windows[0..8]`). Returns `None` if odd or closed.
#[inline]
fn translate_i(windows: &[Window; 24], vpc: u16) -> Option<u32> {
    if vpc & 1 != 0 {
        return None;
    }
    let w = windows[usize::from(vpc >> 13)];
    let off = vpc & 0o17777;
    (off.wrapping_sub(w.start) < w.size).then(|| w.base + u32::from(off))
}
