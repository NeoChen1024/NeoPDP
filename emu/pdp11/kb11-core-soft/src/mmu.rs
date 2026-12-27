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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mmu {
    /// Page address and page descriptor: 8 pages for each space of each mode.
    pages: [(u16, u16); 64],
    mmr0: u16,
    mmr1: u16,
    mmr2: u16,
    mmr3: u16,
    /// The page of the last relocated reference: the mode, the space and the
    /// number, as in bits 6 to 1 of MMR0. An abort keeps it.
    last: usize,
    /// A trap waits for the end of the instruction.
    pub(crate) trap: bool,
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
            mmr0: 0,
            mmr1: 0,
            mmr2: 0,
            mmr3: 0,
            last: 0,
            trap: false,
        }
    }

    /// The signal INIT. The page registers do not change.
    pub(crate) fn init(&mut self) {
        (self.mmr0, self.mmr1, self.mmr3) = (0, 0, 0);
        self.last = 0;
        self.trap = false;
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

    /// The physical address, or None for an abort. `write` is also on for the read
    /// of an operand that the instruction changes (TM, page IV-8-3).
    #[inline]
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
        self.relocate(address, space, write, ps)
    }

    fn relocate(&mut self, address: u16, space: Space, write: bool, ps: u16) -> Option<u32> {
        let destination = matches!(
            space,
            Space::Destination | Space::PreviousI | Space::PreviousD
        );
        if self.mmr0 & ENABLE == 0 && !destination {
            return Some(fixed(address));
        }
        let (mode, data) = match space {
            Space::I => (ps >> 14, false),
            Space::D | Space::Destination => (ps >> 14, true),
            Space::PreviousI => (ps >> 12 & 3, false),
            Space::PreviousD => (ps >> 12 & 3, true),
            Space::Vector => (0, true),
        };
        let mode = usize::from(mode);
        // Bits 2, 1 and 0 of MMR3 are for the kernel, the supervisor and the user.
        let data = data && self.mmr3 & [4, 2, 0, 1][mode] != 0;
        let page = mode << 4 | usize::from(data) << 3 | usize::from(address >> 13);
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
        let descriptor = &mut self.pages[page].1;
        if write {
            *descriptor |= PDR_W;
        }
        if access == 4 || access == if write { 5 } else { 1 } {
            *descriptor |= PDR_A;
            // There is no new trap before the program clears the bit. An abort does
            // not keep this bit (Handbook, page 6-11).
            self.trap |= self.mmr0 & (TRAP | TRAP_ENABLE) == TRAP_ENABLE;
            self.mmr0 |= TRAP;
        }
        Some(physical)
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
            }
            Some(Register::Status1 | Register::Status2) => {}
            Some(Register::Status3) => self.mmr3 = merge(self.mmr3) & MMR3_WRITE,
            // A write to one of the two clears A and W.
            Some(Register::Address(page)) => {
                let (base, descriptor) = self.pages[page];
                self.pages[page] = (merge(base), descriptor & PDR_WRITE);
            }
            Some(Register::Descriptor(page)) => {
                let descriptor = &mut self.pages[page].1;
                *descriptor = merge(*descriptor) & PDR_WRITE;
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
