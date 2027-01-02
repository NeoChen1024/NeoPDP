//! The memory of a process, and its pages. The physical memory has the instruction space, then the data space (the stack
//! is in it), then the page of the kernel mode with the vectors, then the overlays of the text.
//!
//! Each vector goes to a HALT. So the processor stops at each trap of the program, and the caller does the work of the
//! kernel. The address of the HALT tells which trap it was.

use std::sync::atomic::{AtomicU64, Ordering};

use kb11_core_soft::{Bus, Cpu};
use kb11_cosim::machine::Words;
use kb11_soft_jit::RamBus;

static NEXT_SPACE_ID: AtomicU64 = AtomicU64::new(1);

fn next_space_id() -> u64 {
    NEXT_SPACE_ID.fetch_add(1, Ordering::Relaxed)
}

pub const SPACE: u32 = 0o200_000;
const DATA: u32 = SPACE;
const KERNEL: u32 = 2 * SPACE;
/// The unit of the length of a page.
const BLOCK: u32 = 64;
/// The bytes of a page.
pub const PAGE: u32 = 0o20_000;
const OVERLAYS: u32 = KERNEL + PAGE;

/// The HALT of the vector 0. That of another vector is behind it, at the distance of the vector.
const STOPS: u16 = 0o1000;
/// The stack of the kernel mode.
const STACK: u16 = 0o4000;
/// The PS of a program: the user mode, for the current and the previous mode.
pub const USER: u16 = 0o170_000;

const MMR0: u32 = 0o17_777_572;
const MMR1: u32 = 0o17_777_574;
const MMR2: u32 = 0o17_777_576;
const MMR3: u32 = 0o17_772_516;
/// The first descriptors of the instruction pages of each mode. The descriptors of the data pages are 20 later, and the
/// addresses 40 later.
const KERNEL_PAGES: u32 = 0o17_772_300;
const USER_PAGES: u32 = 0o17_777_600;

/// The access of a page for a program.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    None,
    Read,
    Write,
    /// The blocks are at the end of the page.
    Stack,
}

/// The parts of a text that come and go: each one takes the same pages of the instruction space.
#[derive(Clone, Copy, Default)]
pub struct Overlays {
    pub first_page: u32,
    pub pages: u32,
    pub count: u16,
    /// The one that the program has now, from 1 on, or 0.
    pub now: u16,
}

pub struct Space {
    words: Vec<u16>,
    /// Unique identifier for this memory image (changes on new image or clone).
    pub id: u64,
    /// Physical ranges written externally by the host since the last JIT entry.
    dirty: Vec<(u32, u32)>,
    /// The instructions are in their own space.
    pub separate: bool,
    /// The end of the text in the data space, if the text is there and cannot change.
    text: u32,
    /// The end of the data.
    pub end: u32,
    /// The first address of the stack.
    stack: u32,
    pub overlays: Overlays,
}

impl Clone for Space {
    fn clone(&self) -> Self {
        Self {
            words: self.words.clone(),
            id: next_space_id(),
            dirty: Vec::new(),
            separate: self.separate,
            text: self.text,
            end: self.end,
            stack: self.stack,
            overlays: self.overlays,
        }
    }
}

impl Words for Space {
    fn words(&self) -> &[u16] {
        &self.words
    }
}

impl RamBus for Space {
    fn words_mut(&mut self) -> &mut [u16] {
        &mut self.words
    }
}

impl Bus for Space {
    #[inline]
    fn read(&mut self, address: u32) -> Option<u16> {
        self.words.get(address as usize / 2).copied()
    }

    #[inline]
    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        *self.words.get_mut(address as usize / 2)? = word;
        Some(())
    }

    #[inline]
    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        let word = self.words.get_mut(address as usize / 2)?;
        let mut bytes = word.to_le_bytes();
        bytes[address as usize & 1] = byte;
        *word = u16::from_le_bytes(bytes);
        Some(())
    }

    fn request(&self) -> u8 {
        0
    }

    fn acknowledge(&mut self, _level: u8) -> u16 {
        0
    }

    fn reset(&mut self) {}
}

/// Why the processor stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trap {
    pub vector: u16,
    pub pc: u16,
    pub ps: u16,
}

impl Space {
    pub fn new(separate: bool, text: u32, overlays: Overlays) -> Self {
        let memory = OVERLAYS + u32::from(overlays.count) * overlays.pages * PAGE;
        let mut words = vec![0; memory as usize / 2];
        for vector in (0..0o400u16).step_by(4) {
            let at = (KERNEL + u32::from(vector)) as usize / 2;
            words[at] = STOPS + vector;
            words[at + 1] = 0o340;
        }
        Self {
            words,
            id: next_space_id(),
            dirty: Vec::new(),
            separate,
            text,
            end: 0,
            stack: SPACE,
            overlays,
        }
    }

    /// Record a host-side write to physical range `[pa .. pa + len)` for JIT coherence.
    #[inline]
    pub fn mark_dirty(&mut self, pa: u32, len: u32) {
        if len != 0 {
            self.dirty.push((pa, len));
        }
    }

    /// Drain host-written physical ranges since the last call.
    pub fn take_dirty(&mut self) -> std::vec::Drain<'_, (u32, u32)> {
        self.dirty.drain(..)
    }

    pub fn clear_dirty(&mut self) {
        self.dirty.clear();
    }

    /// Where the bytes of a segment go.
    pub fn load(&mut self, instructions: bool, address: u32, bytes: &[u8]) {
        let base = if instructions { 0 } else { DATA };
        for (address, &byte) in (base + address..).zip(bytes) {
            self.write_byte(address, byte);
        }
    }

    /// Where overlay `n` is, from 1 on.
    fn overlay(&self, n: u16) -> u32 {
        OVERLAYS + u32::from(n - 1) * self.overlays.pages * PAGE
    }

    pub fn load_overlay(&mut self, n: u16, bytes: &[u8]) {
        for (address, &byte) in (self.overlay(n)..).zip(bytes) {
            self.write_byte(address, byte);
        }
    }

    /// Changes a word by its number.
    pub fn change(&mut self, at: u32, word: u16) {
        self.write(2 * at, word);
    }

    /// The place of a data address.
    fn at(address: u16) -> u32 {
        DATA + u32::from(address)
    }

    pub fn byte(&mut self, address: u16) -> u8 {
        let word = self.read(Self::at(address)).unwrap_or(0);
        word.to_le_bytes()[usize::from(address & 1)]
    }

    pub fn word(&mut self, address: u16) -> u16 {
        self.read(Self::at(address & !1)).unwrap_or(0)
    }

    /// The word of the instruction space at an address.
    pub fn instruction(&mut self, address: u16) -> u16 {
        let address = u32::from(address & !1);
        let overlay = self.overlays.first_page * PAGE;
        let inside = overlay..overlay + self.overlays.pages * PAGE;
        let base = match self.overlays.now {
            1.. if inside.contains(&address) => self.overlay(self.overlays.now) - overlay,
            _ if self.separate => 0,
            _ => DATA,
        };
        self.read(base + address).unwrap_or(0)
    }

    pub fn set_word(&mut self, address: u16, word: u16) {
        let pa = Self::at(address & !1);
        self.write(pa, word);
        self.mark_dirty(pa, 2);
    }

    /// Two words, the high one first.
    pub fn long(&mut self, address: u16) -> u32 {
        u32::from(self.word(address)) << 16 | u32::from(self.word(address.wrapping_add(2)))
    }

    pub fn set_long(&mut self, address: u16, value: u32) {
        self.set_word(address, (value >> 16) as u16);
        self.set_word(address.wrapping_add(2), value as u16);
    }

    pub fn bytes(&mut self, address: u16, count: u16) -> Vec<u8> {
        (0..count)
            .map(|n| self.byte(address.wrapping_add(n)))
            .collect()
    }

    pub fn set_bytes(&mut self, address: u16, bytes: &[u8]) {
        for (n, &byte) in (0..=u16::MAX).zip(bytes) {
            self.write_byte(Self::at(address.wrapping_add(n)), byte);
        }
        if !bytes.is_empty() {
            let start = u32::from(address);
            let len = bytes.len().min(u16::MAX as usize + 1) as u32;
            if start + len <= SPACE {
                self.mark_dirty(DATA + start, len);
            } else {
                // Wrapped around 64 KiB boundary.
                self.mark_dirty(DATA + start, SPACE - start);
                self.mark_dirty(DATA, start + len - SPACE);
            }
        }
    }

    /// The program can read or write these bytes: they are not between the data and the stack.
    pub fn has(&self, address: u16, count: u32, write: bool) -> bool {
        let (first, last) = (u32::from(address), u32::from(address) + count);
        let low = if write { self.text } else { 0 };
        count == 0 || last <= SPACE && (first >= low && last <= self.end || first >= self.stack)
    }

    /// Makes the stack longer, if SP is below it. The kernel does this after a wrong access, and the program then does the
    /// instruction again.
    pub fn grow(&mut self, sp: u16) -> bool {
        // As `SSIZE` and `SINCR` in `/usr/src/sys/pdp/vmparam.h`.
        const MORE: u32 = 20 * BLOCK;
        let sp = u32::from(sp);
        if sp >= self.stack {
            return false;
        }
        // What it gives in addition stays in the page of SP.
        let new = (sp & !(BLOCK - 1))
            .saturating_sub(MORE)
            .max(sp / PAGE * PAGE);
        if self.end.next_multiple_of(PAGE) > new / PAGE * PAGE {
            return false;
        }
        self.stack = new;
        true
    }

    /// Changes the end of the data. It cannot go into a page of the stack. The new blocks are 0. The program can use the last block up to
    /// its end, so its bytes stay.
    pub fn set_end(&mut self, end: u32) -> bool {
        let end = end.next_multiple_of(BLOCK);
        if end < self.text || end.next_multiple_of(PAGE) > self.stack / PAGE * PAGE {
            return false;
        }
        let lo = self.end.min(end);
        let hi = self.end.max(end);
        for address in (lo..hi).map(|a| a as u16) {
            self.write_byte(Self::at(address), 0);
        }
        if hi > lo {
            self.mark_dirty(DATA + lo, hi - lo);
        }
        self.end = end;
        true
    }

    fn set_page(
        &mut self,
        cpu: &mut Cpu,
        first: u32,
        page: u32,
        base: u32,
        access: Access,
        blocks: u32,
    ) {
        let mode = match access {
            Access::None => 0,
            Access::Read => 2,
            Access::Write => 6,
            Access::Stack => 0o16,
        };
        let length = match access {
            Access::Stack => (128 - blocks) << 8,
            _ => blocks.saturating_sub(1) << 8,
        };
        cpu.access(
            self,
            first + 0o40 + 2 * page,
            Some(((base + page * PAGE) / 64) as u16),
        );
        cpu.access(self, first + 2 * page, Some((length | mode) as u16));
    }

    /// Gives the processor the pages.
    pub fn map(&mut self, cpu: &mut Cpu) {
        self.set_page(cpu, KERNEL_PAGES, 0, KERNEL, Access::Write, 128);
        for page in 0..8 {
            let first = page * PAGE;
            let (access, blocks) = if first + PAGE > self.stack {
                (
                    Access::Stack,
                    ((first + PAGE - self.stack) / BLOCK).min(128),
                )
            } else if first < self.text {
                (Access::Read, (self.text - first).div_ceil(BLOCK).min(128))
            } else {
                let blocks = self.end.saturating_sub(first).div_ceil(BLOCK).min(128);
                (
                    if blocks == 0 {
                        Access::None
                    } else {
                        Access::Write
                    },
                    blocks,
                )
            };
            self.set_page(cpu, USER_PAGES + 0o20, page, DATA, access, blocks);
            let overlays = self.overlays;
            if (overlays.first_page..overlays.first_page + overlays.pages).contains(&page) {
                if overlays.now != 0 {
                    let base = self.overlay(overlays.now) - overlays.first_page * PAGE;
                    self.set_page(cpu, USER_PAGES, page, base, Access::Read, 128);
                } else {
                    self.set_page(cpu, USER_PAGES, page, 0, Access::None, 0);
                }
            } else if self.separate {
                self.set_page(cpu, USER_PAGES, page, 0, Access::Read, 128);
            } else {
                self.set_page(cpu, USER_PAGES, page, DATA, access, blocks);
            }
        }
        // The data space of the user mode, and 22 bits for the addresses.
        cpu.access(self, MMR3, Some(0o21));
        cpu.access(self, MMR0, Some(1));
    }

    /// The trap at which the processor stopped.
    pub fn trap(&mut self, cpu: &mut Cpu) -> Trap {
        let registers = cpu.registers();
        let stack = KERNEL + u32::from(registers[6]);
        Trap {
            vector: registers[7].wrapping_sub(STOPS + 2),
            pc: self.read(stack).unwrap_or(0),
            ps: self.read(stack + 2).unwrap_or(0),
        }
    }

    /// After an access that the pages do not permit: the registers as they were before the instruction, so that the
    /// program can do it again. The Bourne shell gets more memory in this way: its function for the signal calls `sbrk`.
    pub fn undo(&mut self, cpu: &mut Cpu) -> u16 {
        let changes = cpu.access(self, MMR1, None).unwrap_or(0);
        let pc = cpu.access(self, MMR2, None).unwrap_or(0);
        for change in changes.to_le_bytes() {
            let register = usize::from(change & 7);
            // The other bits are a number with a sign.
            let amount = i16::from(change as i8 >> 3);
            if register != 7 {
                let old = cpu.registers()[register];
                cpu.set_register(register, old.wrapping_add_signed(-amount));
            }
        }
        // MMR1 and MMR2 follow the instructions again.
        cpu.access(self, MMR0, Some(1));
        pc
    }

    /// The program goes on.
    pub fn go(cpu: &mut Cpu, pc: u16, ps: u16) {
        cpu.set_register(6, STACK);
        cpu.start(pc, ps & 0o37 | USER);
    }
}
