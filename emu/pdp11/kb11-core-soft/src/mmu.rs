//! The memory management (Handbook, chapter 6; TM, section IV).

use crate::cpu::IO_PAGE;

// Memory Management Register 0.
const ABORT_NON_RESIDENT: u16 = 0o100000;
const ABORT_LENGTH: u16 = 0o40000;
const ABORT_READ_ONLY: u16 = 0o20000;
const ABORTS: u16 = ABORT_NON_RESIDENT | ABORT_LENGTH | ABORT_READ_ONLY;
const TRAP: u16 = 0o10000;
const TRAP_ENABLE: u16 = 0o1000;
/// Only the final reference of a destination is relocated.
const MAINTENANCE: u16 = 0o400;
const COMPLETE: u16 = 0o200;
const ENABLE: u16 = 1;
const MMR0_WRITE: u16 = ABORTS | TRAP | TRAP_ENABLE | MAINTENANCE | ENABLE;

// Memory Management Register 3.
const MAP_22_BITS: u16 = 0o20;
const UNIBUS_MAP: u16 = 0o40;
const MMR3_WRITE: u16 = MAP_22_BITS | UNIBUS_MAP | 0o7;

// A page descriptor register.
const PDR_ACCESS: u16 = 0o7;
const PDR_DOWN: u16 = 0o10;
const PDR_W: u16 = 0o100;
const PDR_A: u16 = 0o200;
const PDR_WRITE: u16 = 0o77417;

/// The mode 10, which does not exist.
const NO_MODE: usize = 2;
/// The bytes of a page.
const PAGE: u16 = 0o20000;

/// The address space of a reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Space {
    /// Instructions, index words, immediate operands and absolute addresses.
    I,
    /// All other references.
    D,
    /// The final reference of a destination: data.
    Destination,
    /// The operand of MFPI and MTPI, and of MFPD and MTPD.
    PreviousI,
    PreviousD,
    /// A vector: data of the kernel.
    Vector,
}

/// The size of the addresses that the processor makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mapping {
    Bits16,
    Bits18,
    Bits22,
}

/// The part of a page that a reference can use without a look at the registers.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Window {
    /// The physical address of the page.
    pub base: u32,
    /// The first offset in the page, and the number of bytes from there. An empty window
    /// permits nothing.
    pub start: u16,
    pub size: u16,
}

/// The windows of each page, for reads and for writes. [`Mmu::relocate`] opens one if the
/// next reference of the same kind has no other effect than [`Mmu::last`]. A write to a
/// register closes it. An abort closes all, because MMR0 is then frozen.
#[derive(Clone, Debug)]
struct Windows([[Window; 64]; 2]);

impl Windows {
    const CLOSED: Self = Self(
        [[Window {
            base: 0,
            start: 0,
            size: 0,
        }; 64]; 2],
    );

    fn close(&mut self, page: usize) {
        for windows in &mut self.0 {
            windows[page] = Window::default();
        }
    }
}

/// The windows are no state of the machine: they do not change what a program sees.
impl PartialEq for Windows {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Windows {}

/// The first page of each [`Space`], for the current and the previous mode in the bits 15
/// to 12 of the PS. Bits 2, 1 and 0 of MMR3 give a D space to the kernel, the supervisor
/// and the user.
fn first_pages(mmr3: u16) -> [[u8; 16]; 6] {
    let mut first = [[0; 16]; 6];
    for ps in 0..16 {
        let page = |mode: usize, data: bool| {
            let data = data && mmr3 & [4, 2, 0, 1][mode] != 0;
            (mode << 4 | usize::from(data) << 3) as u8
        };
        let (current, previous) = (ps >> 2, ps & 3);
        first[Space::I as usize][ps] = page(current, false);
        first[Space::D as usize][ps] = page(current, true);
        first[Space::Destination as usize][ps] = page(current, true);
        first[Space::PreviousI as usize][ps] = page(previous, false);
        first[Space::PreviousD as usize][ps] = page(previous, true);
        first[Space::Vector as usize][ps] = page(0, true);
    }
    first
}

/// A bit for each page whose registers can have changed since the last call of `take_changed`. This is not state of the
/// machine: two processors with other marks are equal, and a copy starts with all marks.
#[derive(Debug)]
struct Changed(u64);

impl Clone for Changed {
    fn clone(&self) -> Self {
        Self(!0)
    }
}

impl PartialEq for Changed {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Changed {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mmu {
    /// Page address and page descriptor: 8 pages for each space of each mode.
    pages: [(u16, u16); 64],
    changed: Changed,
    mmr0: u16,
    mmr1: u16,
    mmr2: u16,
    mmr3: u16,
    /// The page of the last relocated reference: the mode, the space and the
    /// number, as in bits 6 to 1 of MMR0. An abort keeps it.
    last: usize,
    /// A trap waits for the end of the instruction.
    pub(crate) trap: bool,
    /// An access used a page with a trap.
    pub(crate) trap_page: bool,
    /// [`first_pages`] of MMR3.
    first: [[u8; 16]; 6],
    windows: Windows,
}

/// The physical address without relocation: the top 4 Ki words are the I/O page.
pub(crate) fn fixed(address: u16) -> u32 {
    if address >= 0o160000 {
        u32::from(address) + 0o17_600_000
    } else {
        u32::from(address)
    }
}

impl Mmu {
    pub(crate) fn new() -> Self {
        Self {
            pages: [(0, 0); 64],
            changed: Changed(!0),
            mmr0: 0,
            mmr1: 0,
            mmr2: 0,
            mmr3: 0,
            last: 0,
            trap: false,
            trap_page: false,
            first: first_pages(0),
            windows: Windows::CLOSED,
        }
    }

    /// The signal INIT. The page registers do not change.
    pub(crate) fn init(&mut self) {
        (self.mmr0, self.mmr1, self.mmr3) = (0, 0, 0);
        self.last = 0;
        self.trap = false;
        self.first = first_pages(0);
        self.windows = Windows::CLOSED;
    }

    /// An abort bit is on: MMR0, MMR1 and MMR2 keep their state (TM, page IV-9-2).
    #[inline]
    fn frozen(&self) -> bool {
        self.mmr0 & ABORTS != 0
    }

    pub(crate) fn mapping(&self) -> Mapping {
        if self.mmr0 & ENABLE == 0 {
            Mapping::Bits16
        } else if self.mmr3 & MAP_22_BITS == 0 {
            Mapping::Bits18
        } else {
            Mapping::Bits22
        }
    }

    pub(crate) fn unibus_map(&self) -> bool {
        self.mmr3 & UNIBUS_MAP != 0
    }

    pub(crate) fn maintenance(&self) -> bool {
        self.mmr0 & MAINTENANCE != 0
    }

    pub(crate) fn status(&self) -> u16 {
        self.mmr0
    }

    /// MMR0, MMR1 and MMR2 while they keep the state of an abort.
    pub(crate) fn abort(&self) -> Option<[u16; 3]> {
        self.frozen()
            .then_some([self.mmr0 | (self.last as u16) << 1, self.mmr1, self.mmr2])
    }

    pub(crate) fn registers(&self) -> [u16; 4] {
        let mmr0 = self.mmr0 | (self.last as u16) << 1;
        [mmr0, self.mmr1, self.mmr2, self.mmr3]
    }

    pub(crate) fn set_registers(&mut self, [mmr0, mmr1, mmr2, mmr3]: [u16; 4]) {
        self.last = usize::from(mmr0 >> 1 & 0o77);
        self.mmr0 = mmr0 & !(0o77 << 1);
        (self.mmr1, self.mmr2, self.mmr3) = (mmr1, mmr2, mmr3);
        self.first = first_pages(mmr3);
        self.windows = Windows::CLOSED;
    }

    pub(crate) fn data_spaces(&self) -> u16 {
        self.mmr3 & 7
    }

    pub(crate) fn pages(&self) -> &[(u16, u16); 64] {
        &self.pages
    }

    /// Takes the marks of the pages that can have changed.
    pub(crate) fn take_changed(&mut self) -> u64 {
        std::mem::take(&mut self.changed.0)
    }

    pub(crate) fn set_page(&mut self, page: usize, value: (u16, u16)) {
        self.pages[page] = value;
        self.changed.0 |= 1 << page;
        self.windows.close(page);
    }

    /// The last reference was to a D space.
    pub(crate) fn last_was_data(&self) -> bool {
        self.last & 0o10 != 0
    }

    // ---- The record of the instruction -----------------------------------------------

    /// The fetch of an instruction at `pc` starts.
    #[inline]
    pub(crate) fn start(&mut self, pc: u16) {
        if !self.frozen() {
            (self.mmr1, self.mmr2) = (0, pc);
            self.mmr0 &= !COMPLETE;
        }
    }

    /// The trap or the interrupt through `vector` starts. EMT, TRAP, BPT, IOT and
    /// the reserved instructions do not come here (TM, page IV-9-7).
    pub(crate) fn start_service(&mut self, vector: u16) {
        if !self.frozen() {
            (self.mmr1, self.mmr2) = (0, vector);
            self.mmr0 |= COMPLETE;
        }
    }

    /// Register `n` changed by `step`: the first change goes to the low byte.
    #[inline]
    pub(crate) fn changed(&mut self, n: usize, step: i8) {
        if !self.frozen() {
            let change = u16::from(step as u8 & 0o37) << 3 | n as u16;
            if self.mmr1 == 0 {
                self.mmr1 = change;
            } else {
                self.mmr1 = self.mmr1 & 0o377 | change << 8;
            }
        }
    }

    // ---- The relocation --------------------------------------------------------------

    /// The physical address of a reference that has no effect other than [`Mmu::last`], and that is not
    /// to the I/O page. None: [`Mmu::physical`] must do it.
    #[inline(always)]
    pub(crate) fn hit(&mut self, address: u16, space: Space, write: bool, ps: u16) -> Option<u32> {
        if self.mmr0 & (ENABLE | MAINTENANCE) == 0 {
            return (address < 0o160000).then_some(u32::from(address));
        }
        let page = self.page(address, space, ps);
        let window = &self.windows.0[usize::from(write)][page];
        let offset = address % PAGE;
        if offset.wrapping_sub(window.start) < window.size {
            self.last = page;
            return Some(window.base + u32::from(offset));
        }
        None
    }

    /// The physical address, or None for an abort. `write` is also on for the read
    /// of an operand that the instruction changes (TM, page IV-8-3).
    #[inline(always)]
    pub(crate) fn physical(
        &mut self,
        address: u16,
        space: Space,
        write: bool,
        ps: u16,
    ) -> Option<u32> {
        if self.mmr0 & (ENABLE | MAINTENANCE) == 0 {
            return Some(fixed(address));
        }
        match self.hit(address, space, write, ps) {
            Some(physical) => Some(physical),
            None => self.relocate(address, space, write, ps),
        }
    }

    /// The physical address of an instruction, if a reference to it has no effect now.
    pub(crate) fn peek(&self, address: u16, ps: u16) -> Option<u32> {
        if self.mmr0 & (ENABLE | MAINTENANCE) == 0 {
            return Some(fixed(address));
        }
        let window = self.windows.0[0][self.page(address, Space::I, ps)];
        let offset = address % PAGE;
        (offset.wrapping_sub(window.start) < window.size).then(|| window.base + u32::from(offset))
    }

    /// The 24 active translation windows (8 I-read, 8 D-read, 8 D-write) for the
    /// current mode, clamped to `ram_bytes` and excluding the I/O page.
    pub(crate) fn jit_windows(&self, ps: u16, ram_bytes: u32) -> [Window; 24] {
        let clamp = |w: Window| -> Window {
            if w.size == 0 {
                return Window::default();
            }
            let first = w.base.saturating_add(u32::from(w.start));
            if first >= ram_bytes {
                return Window::default();
            }
            let avail = (ram_bytes - first).min(u32::from(u16::MAX)) as u16;
            let size = w.size.min(avail) & !1;
            if size == 0 {
                Window::default()
            } else {
                Window {
                    base: w.base,
                    start: w.start,
                    size,
                }
            }
        };
        let mut out = [Window::default(); 24];
        if self.mmr0 & MAINTENANCE != 0 || self.frozen() {
            return out;
        }
        if self.mmr0 & ENABLE == 0 {
            // Unmapped 16-bit mode: pages 0..=6 map 1:1 to low RAM; page 7 is the I/O page.
            for p in 0..7 {
                let w = clamp(Window {
                    base: (p as u32) * u32::from(PAGE),
                    start: 0,
                    size: PAGE,
                });
                out[p] = w;
                out[8 + p] = w;
                out[16 + p] = w;
            }
            return out;
        }
        let ps_hi = usize::from(ps >> 12);
        let i_base = usize::from(self.first[Space::I as usize][ps_hi]);
        let d_base = usize::from(self.first[Space::D as usize][ps_hi]);
        for p in 0..8 {
            out[p] = clamp(self.windows.0[0][(i_base | p) % 64]);
            out[8 + p] = clamp(self.windows.0[0][(d_base | p) % 64]);
            out[16 + p] = clamp(self.windows.0[1][(d_base | p) % 64]);
        }
        out
    }

    /// Whether the current mode uses a separate D space under active relocation.
    pub(crate) fn jit_data_space(&self, ps: u16) -> bool {
        if self.mmr0 & ENABLE == 0 {
            return false;
        }
        let mode = usize::from(ps >> 14);
        self.mmr3 & [4, 2, 0, 1][mode] != 0
    }

    /// The index in `pages`.
    #[inline(always)]
    fn page(&self, address: u16, space: Space, ps: u16) -> usize {
        let first = self.first[space as usize][usize::from(ps >> 12)];
        usize::from(first | (address >> 13) as u8) % 64
    }

    /// As [`Mmu::physical`], with all that a reference does.
    #[inline(never)]
    fn relocate(&mut self, address: u16, space: Space, write: bool, ps: u16) -> Option<u32> {
        let destination = matches!(
            space,
            Space::Destination | Space::PreviousI | Space::PreviousD
        );
        if self.mmr0 & ENABLE == 0 && !destination {
            return Some(fixed(address));
        }
        let page = self.page(address, space, ps);
        let mode = page >> 4;
        let (base, descriptor) = self.pages[page];

        let access = descriptor & PDR_ACCESS;
        let block = address >> 6 & 0o177;
        let length = descriptor >> 8 & 0o177;
        let mut fault = 0;
        if matches!(access, 0 | 3 | 7) || mode == NO_MODE {
            fault |= ABORT_NON_RESIDENT;
        }
        let outside = if descriptor & PDR_DOWN != 0 {
            block < length
        } else {
            block > length
        };
        if outside || mode == NO_MODE {
            fault |= ABORT_LENGTH;
        }
        if write && matches!(access, 1 | 2) {
            fault |= ABORT_READ_ONLY;
        }
        if fault != 0 {
            if !self.frozen() {
                self.last = page;
                self.mmr0 |= fault;
                self.windows = Windows::CLOSED;
            }
            self.trap = false;
            return None;
        }

        let sum = (u32::from(base) << 6) + u32::from(address & 0o17777);
        let physical = if self.mmr3 & MAP_22_BITS != 0 {
            sum & 0o17_777_777
        } else {
            let sum = sum & 0o777_777;
            if sum >= 0o760_000 {
                sum + 0o17_000_000
            } else {
                sum
            }
        };
        // An access to a register of this unit changes neither MMR0 nor A and W,
        // and has no trap (TM, pages IV-6-2 and IV-9-5).
        if physical >= IO_PAGE && Register::at(physical).is_some() {
            return Some(physical);
        }
        if !self.frozen() {
            self.last = page;
        }
        self.changed.0 |= 1 << page;
        let descriptor = &mut self.pages[page].1;
        if write {
            *descriptor |= PDR_W;
        }
        let trap = access == 4 || access == if write { 5 } else { 1 };
        if trap {
            *descriptor |= PDR_A;
            self.trap_page = true;
            // There is no new trap before the program clears the bit. An abort does
            // not keep this bit (Handbook, page 6-11).
            self.trap |= self.mmr0 & (TRAP | TRAP_ENABLE) == TRAP_ENABLE;
            self.mmr0 |= TRAP;
        }
        if self.mmr0 & ENABLE != 0 && !self.frozen() && !trap {
            self.open(page, write);
        }
        Some(physical)
    }

    /// Opens the window of a page without a trap after a reference of this kind. The next one has
    /// no other effect: W is on until a write to a register. The window stays closed if a part of the page is in the I/O page.
    fn open(&mut self, page: usize, write: bool) {
        let (base, descriptor) = self.pages[page];
        let (bits, end) = if self.mmr3 & MAP_22_BITS != 0 {
            (0o17_777_777, IO_PAGE)
        } else {
            (0o777_777, 0o760_000)
        };
        let base = u32::from(base) << 6 & bits;
        if base + u32::from(PAGE) > end {
            return;
        }
        let blocks = (descriptor >> 8 & 0o177) * 64;
        let (start, size) = if descriptor & PDR_DOWN != 0 {
            (blocks, PAGE - blocks)
        } else {
            (0, blocks + 64)
        };
        self.windows.0[usize::from(write)][page] = Window { base, start, size };
    }

    // ---- The registers ---------------------------------------------------------------

    pub(crate) fn read(&self, address: u32) -> Option<u16> {
        Some(match Register::at(address)? {
            Register::Status0 => self.mmr0 | (self.last as u16) << 1,
            Register::Status1 => self.mmr1,
            Register::Status2 => self.mmr2,
            Register::Status3 => self.mmr3,
            Register::Address(page) => self.pages[page].0,
            Register::Descriptor(page) => self.pages[page].1,
        })
    }

    /// Writes the bits of `mask`. Returns false if the address is not a register of
    /// this unit.
    pub(crate) fn write(&mut self, address: u32, word: u16, mask: u16) -> bool {
        let merge = |old: u16| old & !mask | word & mask;
        match Register::at(address) {
            Some(Register::Status0) => {
                self.mmr0 = merge(self.mmr0) & MMR0_WRITE | self.mmr0 & !MMR0_WRITE;
                self.windows = Windows::CLOSED;
            }
            Some(Register::Status1 | Register::Status2) => {}
            Some(Register::Status3) => {
                self.mmr3 = merge(self.mmr3) & MMR3_WRITE;
                self.first = first_pages(self.mmr3);
                self.windows = Windows::CLOSED;
            }
            // A write to one of the two clears A and W.
            Some(Register::Address(page)) => {
                let (base, descriptor) = self.pages[page];
                self.pages[page] = (merge(base), descriptor & PDR_WRITE);
                self.changed.0 |= 1 << page;
                self.windows.close(page);
            }
            Some(Register::Descriptor(page)) => {
                let descriptor = &mut self.pages[page].1;
                *descriptor = merge(*descriptor) & PDR_WRITE;
                self.changed.0 |= 1 << page;
                self.windows.close(page);
            }
            None => return false,
        }
        true
    }
}

enum Register {
    Status0,
    Status1,
    Status2,
    Status3,
    /// A register of a page: the index in `Mmu::pages`.
    Address(usize),
    Descriptor(usize),
}

impl Register {
    /// The register at an address of the I/O page (Handbook, page 6-19).
    fn at(address: u32) -> Option<Self> {
        let offset = address & 0o17776;
        let mode = match offset & !0o77 {
            0o12200 => 1,
            0o12300 => 0,
            0o17600 => 3,
            _ => {
                return match offset {
                    0o17572 => Some(Self::Status0),
                    0o17574 => Some(Self::Status1),
                    0o17576 => Some(Self::Status2),
                    0o12516 => Some(Self::Status3),
                    _ => None,
                };
            }
        };
        let page = mode << 4 | (offset as usize >> 1 & 0o17);
        Some(if offset & 0o40 != 0 {
            Self::Address(page)
        } else {
            Self::Descriptor(page)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The addresses of the registers: MMR0, MMR3, and those of the pages.
    const MMR0: u32 = 0o17_777_572;
    const MMR3: u32 = 0o17_772_516;
    const PAGES: [u32; 3] = [0o17_772_300, 0o17_772_200, 0o17_777_600];
    /// A page of 4 Ki words, which a program can read and write.
    const FULL: u16 = 0o77406;
    const SPACES: [Space; 6] = [
        Space::I,
        Space::D,
        Space::Destination,
        Space::PreviousI,
        Space::PreviousD,
        Space::Vector,
    ];

    /// xorshift64.
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 20) % n
        }

        fn of<T: Copy>(&mut self, list: &[T]) -> T {
            list[self.below(list.len() as u64) as usize]
        }

        fn word(&mut self) -> u16 {
            self.below(0x1_0000) as u16
        }

        /// A register and a word for it. The usual values come often, so that most
        /// references have no fault and MMR0 is not always frozen.
        fn register(&mut self) -> (u32, u16) {
            match self.below(40) {
                0..4 => {
                    let words = [1, 1, 1, 1, TRAP_ENABLE | 1, MAINTENANCE, 0, self.word()];
                    (MMR0, self.of(&words))
                }
                4..6 => (MMR3, self.word()),
                n => {
                    let page = self.of(&PAGES) + 2 * self.below(16) as u32;
                    if n < 20 {
                        // Also the pages at the end of the memory and at the I/O page.
                        let end = self.of(&[0o177400, 0o7400]) + self.of(&[0, 1, 0o200]);
                        let word = self.word();
                        (page + 0o40, self.of(&[word, word, word & 0o7777, end]))
                    } else {
                        let access = self.of(&[6, 6, 6, 2, 5, 4, 1, 0]);
                        let size = self.word() & (0o77400 | PDR_DOWN);
                        (
                            page,
                            self.of(&[FULL, FULL, FULL, FULL, FULL, size | access]),
                        )
                    }
                }
            }
        }
    }

    /// A reference through a window has the same address, and leaves the same state, as
    /// one that looks at all registers.
    #[test]
    fn a_window_changes_nothing() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let (mut mmu, mut other) = (Mmu::new(), Mmu::new());
        let mut hits = 0;
        let mut pages = mmu.pages;
        for n in 0..2_000_000 {
            match random.below(200) {
                0..5 => {
                    let (address, word) = random.register();
                    let mask = random.of(&[0o177777, 0o177777, 0o377, 0o177400]);
                    assert!(mmu.write(address, word, mask) && other.write(address, word, mask));
                }
                5 => {
                    let pc = random.word();
                    mmu.start(pc);
                    other.start(pc);
                }
                6 if random.below(200) == 0 => {
                    mmu.init();
                    other.init();
                }
                7 if random.below(200) == 0 => {
                    let (page, value) = (random.below(64) as usize, (random.word(), FULL));
                    mmu.set_page(page, value);
                    other.set_page(page, value);
                }
                _ => {
                    let address = random.word();
                    let space = random.of(&SPACES);
                    let write = random.below(3) == 0;
                    // The mode 10 always aborts, so it comes only sometimes.
                    let modes = if random.below(50) == 0 {
                        [0, 1, 2, 3]
                    } else {
                        [0, 1, 3, 3]
                    };
                    let ps = (random.of(&modes) << 2 | random.of(&modes)) << 12;
                    let window = mmu.windows.0[usize::from(write)][mmu.page(address, space, ps)];
                    hits += u32::from(window.size != 0);
                    other.windows = Windows::CLOSED;
                    assert_eq!(
                        mmu.physical(address, space, write, ps),
                        other.physical(address, space, write, ps),
                        "reference {n}: {address:o} {space:?} write {write} PS {ps:o}"
                    );
                    if mmu.frozen() && random.below(4) == 0 {
                        assert!(mmu.write(MMR0, 1, 0o177777) && other.write(MMR0, 1, 0o177777));
                    }
                }
            }
            assert_eq!(mmu, other, "after step {n}");
            let marks = mmu.take_changed();
            for (page, old) in pages.iter_mut().enumerate() {
                let new = mmu.pages[page];
                assert!(
                    new == *old || marks >> page & 1 != 0,
                    "page {page} changed without a mark in step {n}"
                );
                *old = new;
            }
            assert_eq!(mmu.first, first_pages(mmu.mmr3), "after step {n}");
        }
        assert!(hits > 50_000, "only {hits} references had a window");
    }
}
