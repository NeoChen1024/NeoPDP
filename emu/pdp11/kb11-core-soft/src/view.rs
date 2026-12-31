//! The memory as a program sees it, without an effect: no bit of a page descriptor changes, and no device register is read.

use std::fmt;

use crate::{Cpu, IO_PAGE, Mapping};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Kernel = 0,
    Super = 1,
    User = 3,
}

impl Mode {
    pub const ALL: [Self; 3] = [Self::Kernel, Self::Super, Self::User];

    pub fn name(self) -> &'static str {
        match self {
            Self::Kernel => "kernel",
            Self::Super => "super",
            Self::User => "user",
        }
    }

    /// The mode in the bits 15 and 14 of a PS.
    pub fn of(ps: u16) -> Self {
        match ps >> 14 {
            0 => Self::Kernel,
            1 => Self::Super,
            _ => Self::User,
        }
    }
}

/// The fields of a PS: the mode, the previous mode, the priority, the register set, and the bits that are on.
pub fn status_text(ps: u16) -> String {
    let mut text = format!(
        "{}, previous {}, priority {}, set {}",
        Mode::of(ps).name(),
        Mode::of(ps << 2).name(),
        ps >> 5 & 7,
        ps >> 11 & 1
    );
    let flags = ["C", "V", "Z", "N", "T"];
    let on = (0..flags.len()).rev().filter(|n| ps >> n & 1 != 0);
    for (n, flag) in on.map(|n| flags[n]).enumerate() {
        text += if n == 0 { ", " } else { " " };
        text += flag;
    }
    text
}

/// An address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Physical,
    /// Instructions of a mode.
    I(Mode),
    /// Data of a mode.
    D(Mode),
}

impl Space {
    /// The space of a prefix: a mode or its first letter, with `-i`, `-d`, `i` or `d` behind it. `data` selects the space of a
    /// mode alone.
    pub fn parse(text: &str, data: bool) -> Result<Self, String> {
        let both = |mode| if data { Self::D(mode) } else { Self::I(mode) };
        if matches!(text, "p" | "phys") {
            return Ok(Self::Physical);
        }
        for mode in Mode::ALL {
            let name = mode.name();
            for start in [name, &name[..1]] {
                let Some(rest) = text.strip_prefix(start) else {
                    continue;
                };
                match rest {
                    "" => return Ok(both(mode)),
                    "i" | "-i" => return Ok(Self::I(mode)),
                    "d" | "-d" => return Ok(Self::D(mode)),
                    _ => {}
                }
            }
        }
        Err(format!(
            "{text:?}: phys, kernel, super or user expected, or p, k, s or u, with i or d behind it"
        ))
    }

    /// The last address.
    pub fn last(self) -> u32 {
        match self {
            Self::Physical => 0o17_777_777,
            _ => 0o177_777,
        }
    }
}

impl fmt::Display for Space {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Physical => f.write_str("phys"),
            Self::I(mode) => write!(f, "{}-i", mode.name()),
            Self::D(mode) => write!(f, "{}-d", mode.name()),
        }
    }
}

/// A page: the registers and what they permit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub address: u16,
    pub descriptor: u16,
}

impl Page {
    /// "read", "write", or "none", from the access control field (Handbook, chapter 6).
    pub fn access(self) -> &'static str {
        match self.descriptor & 7 {
            1 | 2 => "read",
            4..=6 => "write",
            _ => "none",
        }
    }

    /// The first and the last address in the page, as offsets.
    pub fn limits(self) -> (u16, u16) {
        let blocks = self.descriptor >> 8 & 0o177;
        if self.descriptor & 0o10 == 0 {
            (0, blocks * 0o100 + 0o77)
        } else {
            (blocks * 0o100, 0o17777)
        }
    }

    /// The bit A: an access met the condition for a trap (Handbook, page 6-11). It does not say that a program used the page.
    pub fn trapped(self) -> bool {
        self.descriptor & 0o200 != 0
    }

    pub fn written(self) -> bool {
        self.descriptor & 0o100 != 0
    }
}

/// An abort of the memory management, from MMR0, MMR1 and MMR2 (Handbook, chapter 6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Abort {
    pub reasons: Vec<&'static str>,
    pub space: Space,
    pub page: u16,
    /// The registers that the instruction changed before the abort, with the change in bytes.
    pub changes: Vec<(usize, i8)>,
    /// The virtual address of the instruction.
    pub at: u16,
}

impl Abort {
    fn new([status, changes, at]: [u16; 3]) -> Self {
        let reasons = [
            (0o100000, "no access to the page"),
            (0o40000, "outside of the length of the page"),
            (0o20000, "a write to a page only for reads"),
        ];
        let mode = Mode::of(status << 9);
        let change = |byte: u8| (usize::from(byte & 7), byte as i8 >> 3);
        Self {
            reasons: reasons
                .iter()
                .filter(|r| status & r.0 != 0)
                .map(|r| r.1)
                .collect(),
            space: if status & 0o20 != 0 {
                Space::D(mode)
            } else {
                Space::I(mode)
            },
            page: status >> 1 & 7,
            changes: changes
                .to_le_bytes()
                .into_iter()
                .filter(|b| *b != 0)
                .map(change)
                .collect(),
            at,
        }
    }
}

/// The processor and the memory. `memory` gives the word at an even physical address.
pub struct View<'a> {
    pub cpu: &'a Cpu,
    pub memory: &'a dyn Fn(u32) -> Option<u16>,
}

impl View<'_> {
    pub fn mode(&self) -> Mode {
        Mode::of(self.cpu.ps())
    }

    /// The last abort, while the program did not clear it.
    pub fn abort(&self) -> Option<Abort> {
        self.cpu.page_abort().map(Abort::new)
    }

    /// If the mode has a D space of its own (bits 2 to 0 of MMR3).
    pub fn separate(&self, mode: Mode) -> bool {
        let bit = match mode {
            Mode::Kernel => 4,
            Mode::Super => 2,
            Mode::User => 1,
        };
        self.cpu.mapping() != Mapping::Bits16 && self.cpu.data_spaces() & bit != 0
    }

    /// The page with an address.
    pub fn page(&self, mode: Mode, data: bool, address: u16) -> Page {
        let data = data && self.separate(mode);
        let n = (mode as usize) << 4 | usize::from(data) << 3 | usize::from(address >> 13);
        let (address, descriptor) = self.cpu.pages()[n];
        Page {
            address,
            descriptor,
        }
    }

    /// The physical address, or why there is none.
    pub fn physical(&self, space: Space, address: u16) -> Result<u32, String> {
        let (mode, data) = match space {
            Space::Physical => return Ok(address.into()),
            Space::I(mode) => (mode, false),
            Space::D(mode) => (mode, true),
        };
        let top = |address: u32, last: u32| match address & last {
            a if a >= last - 0o17777 => a & 0o17777 | IO_PAGE,
            a => a,
        };
        if self.cpu.mapping() == Mapping::Bits16 {
            return Ok(top(address.into(), 0o177_777));
        }
        let page = self.page(mode, data, address);
        let offset = address & 0o17777;
        let (first, last) = page.limits();
        if page.access() == "none" {
            return Err(format!("{space}:{address:o} has no page"));
        }
        if !(first..=last).contains(&offset) {
            return Err(format!("{space}:{address:o} is past the end of its page"));
        }
        let (blocks, last) = match self.cpu.mapping() {
            Mapping::Bits22 => (page.address, 0o17_777_777),
            _ => (page.address & 0o7777, 0o777_777),
        };
        Ok(top(64 * u32::from(blocks) + u32::from(offset), last))
    }

    /// The word at a physical address.
    pub fn word_at(&self, address: u32) -> Result<u16, String> {
        if address >= IO_PAGE {
            return Err(format!("{address:o} is a register: `mem examine` reads it"));
        }
        (self.memory)(address & !1).ok_or_else(|| format!("{address:o}: no memory"))
    }

    /// The word at an address of a space.
    pub fn word(&self, space: Space, address: u16) -> Result<u16, String> {
        self.word_at(self.physical(space, address & !1)?)
    }
}
