//! SLJIT basic-block accelerator for the PDP-11/70 (`kb11-core-soft`).
//!
//! `kb11-core-soft` remains the architectural oracle and fallback for traps,
//! privileged instructions, MMU faults, I/O registers, and floating-point ops.
//! Hot integer and control-flow basic blocks are translated into a contiguous
//! [`sljit::CodeArena`] with:
//! - physical-PC block caching (surviving 2.11BSD overlay switches without flushes),
//! - inline MMU `Window` translation,
//! - 8 KiB (64-byte line) self-modifying-code bitmap with two-stage fast check,
//! - intra-page direct block chaining (`SLJIT_REWRITABLE_JUMP`) and an in-JIT
//!   direct-mapped dispatch table for cross-page calls and indirect jumps (`RTS`).

mod context;
mod decode;
mod emit;

use std::collections::HashMap;
use std::io;

use kb11_core_soft::{Bus, Cpu, State};
use sljit::{CodeAddr, CodeArena, Error as SljitError};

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
    pub flushes: u64,
    pub smc_hits: u64,
    pub jit_instructions: u64,
    pub soft_instructions: u64,
    pub chain_patches: u64,
}

struct BlockRecord {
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
/// write executed by `kb11-core-soft` (such as a first write with `PDR_W == 0`,
/// `MTPI`/`MTPD`, or a trap push onto code) still detects SMC hits.
struct WatchBus<'a, B> {
    inner: &'a mut B,
    smc: &'a [u8; SMC_BYTES],
    hit: bool,
}

impl<B> WatchBus<'_, B> {
    #[inline]
    fn check(&mut self, address: u32) {
        let line = (address >> 6) as usize;
        let byte_idx = line >> 3;
        if byte_idx < SMC_BYTES && (self.smc[byte_idx] & (1 << (line & 7))) != 0 {
            self.hit = true;
        }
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
    smc: Box<[u8; SMC_BYTES]>,
    blocks: Vec<BlockRecord>,
    index: HashMap<u32, u32>,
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
        let smc = vec![0u8; SMC_BYTES]
            .into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_| unreachable!());
        let mut jit = Self {
            arena,
            stubs,
            dispatch,
            smc,
            blocks: Vec::with_capacity(4096),
            index: HashMap::with_capacity(4096),
            ctx: Box::new(JitContext::default()),
            stats: Stats::default(),
        };
        jit.ctx.smc_ptr = jit.smc.as_ptr() as usize;
        jit.ctx.dispatch_ptr = jit.dispatch.as_ptr() as usize;
        Ok(jit)
    }

    /// Flush all translated blocks in O(1), keeping the arena allocation.
    pub fn flush(&mut self) {
        self.arena.clear();
        self.stubs = emit_stubs(&mut self.arena).expect("arena too small for stubs");
        self.blocks.clear();
        self.index.clear();
        self.dispatch.fill(DispatchEntry::default());
        self.smc.fill(0);
        self.stats.flushes += 1;
    }

    /// Notify the JIT that physical RAM `[pa_start .. pa_start + len)` was written
    /// externally (DMA, syscall `read`/`ptrace`, overlay load). Flushes only if
    /// any 64-byte line in the range holds compiled code.
    pub fn invalidate_phys(&mut self, pa_start: u32, len: u32) {
        if len == 0 || self.blocks.is_empty() {
            return;
        }
        let max_line = (SMC_BYTES * 8 - 1) as u32;
        let first = (pa_start >> 6).min(max_line);
        let last = (pa_start.saturating_add(len - 1) >> 6).min(max_line);
        for line in first..=last {
            let byte = self.smc[(line >> 3) as usize];
            if byte & (1 << (line & 7)) != 0 {
                self.flush();
                return;
            }
        }
    }

    /// Mark physical bytes `[pa_start .. pa_start + len)` as containing translated code.
    fn mark_smc(&mut self, pa_start: u32, len: u32) {
        if len == 0 {
            return;
        }
        let max_line = (SMC_BYTES * 8 - 1) as u32;
        let first = (pa_start >> 6).min(max_line);
        let last = (pa_start.saturating_add(len - 1) >> 6).min(max_line);
        for line in first..=last {
            self.smc[(line >> 3) as usize] |= 1 << (line & 7);
        }
    }

    /// Look up or compile the basic block at `(vpc, ppc, kernel, fp_double, fp_long)`.
    /// Returns `None` if the first instruction is delegated to `kb11-core-soft`.
    fn get_or_compile(
        &mut self,
        ram: &[u16],
        vpc: u16,
        ppc: u32,
        kernel: bool,
        fp_double: bool,
        fp_long: bool,
    ) -> Option<(u32, CodeAddr)> {
        let v_page = (vpc >> 13) as u8;
        let tag = make_tag(ppc, v_page, kernel, fp_double, fp_long);
        if let Some(&id) = self.index.get(&tag) {
            let entry = self.blocks[id as usize].entry;
            // Refresh direct-mapped dispatch slot in case of prior collision.
            let slot = ((ppc >> 1) as usize) & DISPATCH_MASK;
            self.dispatch[slot] = DispatchEntry {
                tag: tag as usize,
                target: entry.raw(),
            };
            return Some((id, entry));
        }

        let i_win = self.ctx.windows[usize::from(v_page)];
        let ir = decode_block(ram, i_win, vpc, kernel, fp_double, fp_long)?;

        if self.arena.remaining() < ARENA_HEADROOM {
            self.flush();
        }
        let block_id = self.blocks.len() as u32;
        let compiled = match emit_block(&mut self.arena, self.stubs, block_id, &ir) {
            Ok(b) => b,
            Err(SljitError::ExecAllocFailed) => {
                self.flush();
                emit_block(&mut self.arena, self.stubs, 0, &ir)
                    .expect("single block exceeded arena capacity")
            }
            Err(e) => panic!("SLJIT compilation error at PC {vpc:o}: {e}"),
        };

        let block_id = self.blocks.len() as u32;
        let entry = compiled.entry;
        let _ = compiled.code_size;
        self.blocks.push(BlockRecord {
            entry,
            exits: compiled.exits,
        });
        self.index.insert(tag, block_id);
        self.mark_smc(ppc, ir.byte_len);
        let slot = ((ppc >> 1) as usize) & DISPATCH_MASK;
        self.dispatch[slot] = DispatchEntry {
            tag: tag as usize,
            target: entry.raw(),
        };
        self.stats.blocks_compiled += 1;
        Some((block_id, entry))
    }

    /// Run one fallback instruction in `kb11-core-soft` while watching for SMC writes.
    #[inline]
    fn step_soft(&mut self, cpu: &mut Cpu, bus: &mut impl RamBus) {
        let hit = {
            let mut watched = WatchBus {
                inner: bus,
                smc: &self.smc,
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
            if !cpu.jit_can(bus) {
                self.step_soft(cpu, bus);
                done += 1;
                continue;
            }

            let (mode, _) = cpu.jit_mode_key();
            let kernel = mode == 0;
            let (fp_double, fp_long) = cpu.fpp.jit_modes();
            let ram_bytes = (bus.words_mut().len().saturating_mul(2)).min(u32::MAX as usize) as u32;
            let windows = cpu.jit_windows(ram_bytes);
            let vpc = cpu.registers()[7];
            let ppc = match translate_i(&windows, vpc) {
                Some(pa) => pa,
                None => {
                    self.step_soft(cpu, bus);
                    done += 1;
                    continue;
                }
            };

            self.ctx.windows = windows;
            let Some((_id, mut entry)) =
                self.get_or_compile(bus.words_mut(), vpc, ppc, kernel, fp_double, fp_long)
            else {
                self.step_soft(cpu, bus);
                done += 1;
                continue;
            };

            // Populate runtime context once for this JIT burst.
            self.ctx.r = cpu.registers();
            self.ctx.cc = u32::from(cpu.ps() & 0o17);
            self.ctx.mode_tag = mode_tag(kernel, fp_double, fp_long);
            self.ctx.stack_guard = u32::from(cpu.jit_stack_guard());
            self.ctx.fpp = cpu.fpp.clone();
            self.ctx.fpp_cc = u32::from(cpu.fpp.status & 0o17);

            // Inner JIT loop: handles `EXIT_CHAIN` and `EXIT_LOOKUP` without
            // syncing back to `Cpu` unless we need `kb11-core-soft` or hit `limit`.
            loop {
                let remaining = limit - done;
                if remaining == 0 {
                    cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                    cpu.fpp = self.ctx.fpp.clone();
                    break;
                }
                let budget = remaining.min(i32::MAX as u64) as i32;
                self.ctx.budget = budget;
                self.ctx.ram_ptr = bus.words_mut().as_mut_ptr() as usize;

                let reason =
                    self.arena
                        .call_trampoline(self.stubs.trampoline, entry, &mut *self.ctx);
                let executed = (budget - self.ctx.budget) as u64;
                done += executed;
                self.stats.jit_instructions += executed;

                match reason {
                    EXIT_BUDGET => {
                        cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                        cpu.fpp = self.ctx.fpp.clone();
                        // Finish the tiny sub-block tail (< MAX_BLOCK_INSNS) in soft
                        // so instruction count matches `limit` to the exact instruction.
                        while done < limit && cpu.state() == State::Run {
                            self.step_soft(cpu, bus);
                            done += 1;
                        }
                        break;
                    }
                    EXIT_CHAIN => {
                        let next_vpc = self.ctx.r[7];
                        let from_block = self.ctx.exit_block as usize;
                        let from_slot = self.ctx.exit_slot as usize;
                        if done >= limit {
                            cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                            cpu.fpp = self.ctx.fpp.clone();
                            break;
                        }
                        let Some(next_ppc) = translate_i(&self.ctx.windows, next_vpc) else {
                            cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                            cpu.fpp = self.ctx.fpp.clone();
                            break;
                        };
                        let (cur_d, cur_l) = self.ctx.fpp.jit_modes();
                        let gen_before = self.arena.generation();
                        if let Some((_tid, target_entry)) = self.get_or_compile(
                            bus.words_mut(),
                            next_vpc,
                            next_ppc,
                            kernel,
                            cur_d,
                            cur_l,
                        ) {
                            // Patch the jump only if compilation did not flush the arena.
                            if self.arena.generation() == gen_before
                                && let Some(ch) = self.blocks[from_block].exits[from_slot]
                            {
                                debug_assert_eq!(ch.target_vpc, next_vpc);
                                self.arena.patch_jump(ch.site, target_entry);
                                self.stats.chain_patches += 1;
                            }
                            entry = target_entry;
                            continue;
                        }
                        cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                        cpu.fpp = self.ctx.fpp.clone();
                        self.step_soft(cpu, bus);
                        done += 1;
                        break;
                    }
                    EXIT_LOOKUP => {
                        let next_vpc = self.ctx.r[7];
                        if done >= limit {
                            cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                            cpu.fpp = self.ctx.fpp.clone();
                            break;
                        }
                        let Some(next_ppc) = translate_i(&self.ctx.windows, next_vpc) else {
                            cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                            cpu.fpp = self.ctx.fpp.clone();
                            break;
                        };
                        let (cur_d, cur_l) = self.ctx.fpp.jit_modes();
                        if let Some((_tid, target_entry)) = self.get_or_compile(
                            bus.words_mut(),
                            next_vpc,
                            next_ppc,
                            kernel,
                            cur_d,
                            cur_l,
                        ) {
                            entry = target_entry;
                            continue;
                        }
                        cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                        cpu.fpp = self.ctx.fpp.clone();
                        self.step_soft(cpu, bus);
                        done += 1;
                        break;
                    }
                    EXIT_SOFT => {
                        cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                        cpu.fpp = self.ctx.fpp.clone();
                        if done < limit && cpu.state() == State::Run {
                            self.step_soft(cpu, bus);
                            done += 1;
                        }
                        break;
                    }
                    EXIT_SMC => {
                        cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                        cpu.fpp = self.ctx.fpp.clone();
                        self.stats.smc_hits += 1;
                        if done < limit && cpu.state() == State::Run {
                            cpu.step(bus);
                            done += 1;
                            self.stats.soft_instructions += 1;
                        }
                        self.flush();
                        break;
                    }
                    EXIT_TRAP => {
                        // Current instruction completed and raised a deferred trap (e.g. FPP 244).
                        cpu.jit_commit(self.ctx.r, self.ctx.cc as u16);
                        cpu.fpp = self.ctx.fpp.clone();
                        break;
                    }
                    other => panic!("unexpected JIT exit reason {other}"),
                }
            }
        }

        done
    }
}

/// Translate `vpc` via I-read windows (`windows[0..8]`). Returns `None` if odd or closed.
#[inline]
fn translate_i(windows: &[kb11_core_soft::Window; 24], vpc: u16) -> Option<u32> {
    if vpc & 1 != 0 {
        return None;
    }
    let w = windows[usize::from(vpc >> 13)];
    let off = vpc & 0o17777;
    (off.wrapping_sub(w.start) < w.size).then(|| w.base + u32::from(off))
}
