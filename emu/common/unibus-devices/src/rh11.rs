//! The Massbus controllers RH11 and RH70, with RP06 and RP07 disk drives.
//!
//! In the comments, "PH" is the PDP-11 Peripherals Handbook of 1976, "RH70" the RH70
//! Option Description of February 1977, "RH11-AB" the RH11-AB Option Description, and
//! "RP05/06" the RP05/RP06 Maintenance Manual.
//!
//! The rules that are easy to miss:
//!
//! - The end of a data transfer and "special condition" (an error of the controller, or
//!   attention) request an interrupt, but only while the controller is ready. The
//!   interrupt clears IE (RH70, page 4-41).
//! - A positioning command sets attention at its end. A data transfer sets ready, and sets
//!   attention only with an error (RP05/06, table 2-1).
//! - A command clears the attention of its drive, but not if the drive has an error
//!   (RH11-AB, chapter 2). It then accepts only a Drive Clear (PH, page 4-393), and a data
//!   transfer ends with a missed transfer.
//! - A register of a drive that executes a command refuses a write (RP05/06, page 2-21).
//! - The data moves at the end of the transfer: a boot program can read over its own code.
//!
//! There are no parity errors and no errors of the disk surface, so PAT and IPCK do
//! nothing. A transfer takes a word from the memory when the disk needs it: the RH70 is up
//! to 8 words ahead, which a program can see after a write check with an error.

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

use serde::{Deserialize, Serialize};

use crate::devregs::rh11::{self as r, cs1, cs1_cmd as command, cs2, cs3, ds, er1, of};
use crate::devregs::{rp06, rp07};
use crate::{Memory, read_image};

pub const DRIVES: usize = 8;
/// The words of a sector, of 16 or of 18 bits.
const WORDS: usize = 256;
/// The bytes of the largest sector in an image.
const SECTOR_MAX: usize = 4 * WORDS;

/// The function "no operation", with GO.
const NOP: u16 = command::NOP | cs1::GO;
/// The first function code of a data transfer, with GO (PH, page 4-387: "RDY").
const TRANSFER: u16 = 0o51;
/// The errors of CS2 that set TRE (RH70, page 4-41).
const CS2_ERRORS: u16 =
    cs2::DLT | cs2::WCE | cs2::PE | cs2::NED | cs2::NEM | cs2::PGE | cs2::MXF | cs2::MDPE;
const CS3_ERRORS: u16 = cs3::APE | cs3::DPE_ODD | cs3::DPE_EVEN | cs3::WCE_ODD | cs3::WCE_EVEN;

/// The controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    /// On the Unibus: an address has 18 bits.
    Rh11,
    /// In the PDP-11/70: its transfers go to the memory with 22 bits, and it also has the
    /// registers BAE and CS3.
    Rh70,
}

impl Model {
    /// The size of the registers, in bytes from the base address.
    pub const fn size(self) -> u32 {
        match self {
            Model::Rh11 => r::EC2 + 2,
            Model::Rh70 => r::CS3 + 2,
        }
    }

    fn address(self) -> u32 {
        match self {
            Model::Rh11 => 0o777_777,
            Model::Rh70 => 0o17_777_777,
        }
    }

    /// The words of the data buffer: RH11-AB, chapter 4; RH70, page 3-8.
    fn buffer(self) -> usize {
        match self {
            Model::Rh11 => 66,
            Model::Rh70 => 8,
        }
    }
}

/// The size of the words on the disk. It decides the number of the sectors, and the form
/// of an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Words {
    /// The image has 2 bytes for each word, the low byte first.
    Bits16,
    /// The image has 8 bytes for two words: a word of 36 bits, the low byte first.
    Bits18,
}

impl Words {
    pub const fn sector_bytes(self) -> usize {
        match self {
            Words::Bits16 => 2 * WORDS,
            Words::Bits18 => 4 * WORDS,
        }
    }

    /// Word `n` of a sector.
    fn word(self, sector: &[u8], n: usize) -> u32 {
        match self {
            Words::Bits16 => u16::from_le_bytes([sector[2 * n], sector[2 * n + 1]]).into(),
            Words::Bits18 => {
                let pair = &sector[n / 2 * 8..][..8];
                let pair = u64::from_le_bytes(pair.try_into().unwrap_or_default());
                (pair >> if n % 2 == 0 { 18 } else { 0 }) as u32 & 0o777_777
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriveType {
    Rp06,
    Rp07,
}

impl DriveType {
    pub const ALL: [DriveType; 2] = [DriveType::Rp06, DriveType::Rp07];

    pub const fn name(self) -> &'static str {
        match self {
            DriveType::Rp06 => "rp06",
            DriveType::Rp07 => "rp07",
        }
    }

    const fn cylinders(self) -> u32 {
        match self {
            DriveType::Rp06 => rp06::CYLINDERS as u32,
            DriveType::Rp07 => rp07::CYLINDERS as u32,
        }
    }

    const fn tracks(self) -> u32 {
        match self {
            DriveType::Rp06 => rp06::TRACKS as u32,
            DriveType::Rp07 => rp07::TRACKS as u32,
        }
    }

    const fn all_sectors(self, words: Words) -> u64 {
        (self.cylinders() * self.tracks() * self.sectors(words)) as u64
    }

    const fn sectors(self, words: Words) -> u32 {
        (match (self, words) {
            (DriveType::Rp06, Words::Bits16) => rp06::SECTORS_16,
            (DriveType::Rp06, Words::Bits18) => rp06::SECTORS_18,
            (DriveType::Rp07, Words::Bits16) => rp07::SECTORS_16,
            (DriveType::Rp07, Words::Bits18) => rp07::SECTORS_18,
        }) as u32
    }

    /// The bytes of a full image. After the end of a shorter one, the words are 0, and a
    /// write makes it longer.
    pub const fn image_bytes(self, words: Words) -> u64 {
        let sectors = self.cylinders() * self.tracks() * self.sectors(words);
        sectors as u64 * words.sector_bytes() as u64
    }

    fn code(self) -> u16 {
        match self {
            DriveType::Rp06 => rp06::TYPE,
            DriveType::Rp07 => rp07::TYPE,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Drive {
    kind: DriveType,
    #[serde(skip)]
    pub file: Option<File>,
    pub read_only: bool,
    /// The function code of CS1, without GO.
    function: u16,
    /// The end of the command: GO is set until then.
    done_at: Option<u64>,
    da: u16,
    er1: u16,
    er2: u16,
    er3: u16,
    of: u16,
    dc: u16,
    cc: u16,
    mr: u16,
    attention: bool,
    volume_valid: bool,
    /// The last sector of the pack was the last one of a transfer.
    last_sector: bool,
    /// The commands so far, for a front panel.
    pub commands: u32,
}

impl Drive {
    fn new(kind: DriveType, file: Option<File>, read_only: bool) -> Self {
        Self {
            kind,
            file,
            read_only,
            function: 0,
            done_at: None,
            da: 0,
            er1: 0,
            er2: 0,
            er3: 0,
            of: 0,
            dc: 0,
            cc: 0,
            mr: 0,
            attention: false,
            volume_valid: false,
            last_sector: false,
            commands: 0,
        }
    }

    fn error(&self) -> bool {
        self.er1 | self.er2 | self.er3 != 0
    }

    fn busy(&self) -> bool {
        self.done_at.is_some()
    }

    /// RP05/06, table 2-1: the commands that move the heads, and set attention at the end.
    fn positions(&self) -> bool {
        matches!(
            self.function | cs1::GO,
            command::UNLOAD
                | command::RECAL
                | command::SEEK
                | command::SEARCH
                | command::OFFSET
                | command::CENTER
        )
    }

    fn status(&self) -> u16 {
        let on = |on: bool, mask: u16| if on { mask } else { 0 };
        let online = self.file.is_some();
        ds::DPR
            | on(self.attention, ds::ATA)
            | on(self.error(), ds::ERR)
            | on(self.busy() && self.positions(), ds::PIP)
            | on(online, ds::MOL)
            | on(self.read_only, ds::WRL)
            | on(self.last_sector, ds::LST)
            | on(!self.busy(), ds::DRY)
            | on(online && self.volume_valid, ds::VV)
    }

    /// Drive Clear and the INIT of the Massbus (RP05/06, page 3-18).
    fn clear(&mut self) {
        (self.er1, self.er2, self.er3, self.mr) = (0, 0, 0, 0);
        self.attention = false;
        self.done_at = None;
    }

    /// The number of the sector at DC and DA.
    fn sector(&self, words: Words) -> Option<u64> {
        let track = u32::from((self.da & r::da::TRK) >> r::da::TRK_LSB);
        let sector = u32::from(self.da & r::da::SEC);
        let (tracks, sectors) = (self.kind.tracks(), self.kind.sectors(words));
        let cylinder = u32::from(self.dc);
        (cylinder < self.kind.cylinders() && track < tracks && sector < sectors)
            .then(|| u64::from((cylinder * tracks + track) * sectors + sector))
    }

    /// DC and DA go to the next sector. After the last one of the pack, DC has the
    /// number of a cylinder that does not exist.
    fn next_sector(&mut self, words: Words) {
        let sector = u32::from(self.da & r::da::SEC) + 1;
        let track = (self.da & r::da::TRK) + (1 << r::da::TRK_LSB);
        if sector < self.kind.sectors(words) {
            self.da += 1;
        } else if u32::from(track >> r::da::TRK_LSB) < self.kind.tracks() {
            self.da = track;
        } else {
            self.da = 0;
            self.dc += 1;
        }
    }

    /// The sectors from byte `place` of the image on. After the end of the image, they have words of 0.
    fn read_sectors(&self, place: u64, data: &mut [u8]) -> io::Result<()> {
        let file = self
            .file
            .as_ref()
            .ok_or_else(|| io::Error::other("no disk"))?;
        read_image(file, place, data)
    }

    fn write_sectors(&self, place: u64, data: &[u8]) -> io::Result<()> {
        let file = self
            .file
            .as_ref()
            .ok_or_else(|| io::Error::other("no disk"))?;
        file.write_all_at(data, place)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Rh11 {
    model: Model,
    words: Words,
    /// The units of the time in one second.
    second: u64,
    /// TRE, MCPE, RDY and IE of CS1.
    cs1: u16,
    wc: u16,
    ba: u16,
    /// The address bits from 16 on: BAE, and A17 and A16 of CS1.
    bae: u16,
    /// CS2 without IR and OR.
    cs2: u16,
    /// The errors, DBL and IPCK of CS3.
    cs3: u16,
    buffer: VecDeque<u16>,
    /// The room for the sectors of a transfer. It has no meaning between two of them.
    #[serde(skip)]
    data: Vec<u8>,
    pub drives: [Option<Drive>; DRIVES],
    /// The flip-flop INTR: the end of a transfer, or RDY and IE from the program.
    interrupt: bool,
    /// The request for an interrupt.
    pub irq: bool,
}

impl Rh11 {
    /// `second`: the units of the time in one second.
    pub fn new(model: Model, words: Words, second: u64) -> Self {
        Self {
            model,
            words,
            second,
            cs1: cs1::RDY,
            wc: 0,
            ba: 0,
            bae: 0,
            cs2: 0,
            cs3: 0,
            buffer: VecDeque::new(),
            data: Vec::new(),
            drives: Default::default(),
            interrupt: false,
            irq: false,
        }
    }

    pub fn attach(&mut self, unit: usize, kind: DriveType, file: File, read_only: bool) {
        self.drives[unit] = Some(Drive::new(kind, Some(file), read_only));
    }

    /// Puts drives without a disk before the last one with a disk, and removes the others. Such a drive answers, but it
    /// is offline.
    pub fn line_up(&mut self) {
        let disk = |d: &Option<Drive>| d.as_ref().is_some_and(|d| d.file.is_some());
        let end = self.drives.iter().rposition(disk).map_or(0, |n| n + 1);
        for (n, drive) in self.drives.iter_mut().enumerate() {
            if n >= end {
                *drive = None;
            } else if drive.is_none() {
                *drive = Some(Drive::new(DriveType::Rp06, None, false));
            }
        }
        self.update();
    }

    /// Takes the drive away.
    pub fn detach(&mut self, unit: usize) {
        if self.drives[unit].take().is_some_and(|d| d.busy()) {
            // The transfer that was in progress never comes to its end.
            self.cs1 |= cs1::RDY;
        }
        self.update();
    }

    // ---- The time ----------------------------------------------------------------------

    /// The time of a command: 0.1 ms. It is much shorter than that of a disk, on purpose
    /// (docs/pdp11/architecture.md, "Time").
    pub fn command_time(&self) -> u64 {
        self.second / 10_000
    }

    pub fn next(&self) -> u64 {
        let drives = self.drives.iter().flatten();
        drives.filter_map(|d| d.done_at).min().unwrap_or(u64::MAX)
    }

    pub fn event(&mut self, now: u64, memory: &mut impl Memory) {
        for unit in 0..DRIVES {
            let Some(d) = &mut self.drives[unit] else {
                continue;
            };
            if d.done_at.is_none_or(|t| now < t) {
                continue;
            }
            d.done_at = None;
            if d.positions() {
                if d.function | cs1::GO == command::RECAL {
                    d.dc = 0;
                }
                if matches!(
                    d.function | cs1::GO,
                    command::RECAL | command::SEEK | command::SEARCH
                ) {
                    d.cc = d.dc;
                }
                d.attention = true;
            } else {
                self.transfer(unit, memory);
                self.cs1 |= cs1::RDY;
                self.interrupt = self.cs1 & cs1::IE != 0;
            }
        }
        self.update();
    }

    /// Moves the times of the device with `shift`.
    pub fn shift_time(&mut self, shift: impl Fn(u64) -> u64) {
        for d in self.drives.iter_mut().flatten() {
            d.done_at = d.done_at.map(&shift);
        }
    }

    // ---- The interrupt -----------------------------------------------------------------

    fn ready(&self) -> bool {
        self.cs1 & cs1::RDY != 0
    }

    /// The bit SC: a drive asks for attention, or the controller has an error.
    pub fn special(&self) -> bool {
        let attention = self.drives.iter().flatten().any(|d| d.attention);
        attention || self.cs1 & (cs1::TRE | cs1::MCPE) != 0
    }

    /// The sums: TRE, and the request.
    fn update(&mut self) {
        if self.cs2 & CS2_ERRORS != 0 {
            self.cs1 |= cs1::TRE;
        }
        let enabled = self.cs1 & cs1::IE != 0;
        self.irq = self.interrupt || enabled && self.ready() && self.special();
    }

    /// The processor takes the interrupt.
    pub fn acknowledge(&mut self) {
        self.enable(false);
        self.update();
    }

    /// IE of CS1 and CS3. Without it, a request that waits is lost (PH, page 4-388).
    fn enable(&mut self, on: bool) {
        self.cs1 = self.cs1 & !cs1::IE | if on { cs1::IE } else { 0 };
        self.interrupt &= on;
    }

    // ---- The registers -----------------------------------------------------------------

    fn unit(&self) -> usize {
        usize::from(self.cs2 & cs2::UNIT)
    }

    /// The selected drive. Without one, the access is an error (PH, page 4-391: "NED").
    fn selected(&mut self) -> Option<&mut Drive> {
        let unit = self.unit();
        if self.drives[unit].is_none() {
            self.cs2 |= cs2::NED;
            self.update();
        }
        self.drives[unit].as_mut()
    }

    /// If a read and a write of a register have no effect on another one now. A register of a
    /// drive needs the drive, and a write needs one that is not busy.
    pub fn quiet(&self, offset: u32) -> (bool, bool) {
        Self::quiet_with(self.drives[self.unit()].as_ref(), offset)
    }

    #[inline]
    fn quiet_with(drive: Option<&Drive>, offset: u32) -> (bool, bool) {
        let controller = matches!(offset, r::WC | r::BA | r::CS2 | r::AS | r::BAE | r::CS3);
        (
            controller || drive.is_some(),
            controller || drive.is_some_and(|d| !d.busy()),
        )
    }

    /// The word of a register other than DB, if a read has no effect, and if a write has none on
    /// another one ([`Rh11::quiet`]). The selected drive is the same for all calls of the function.
    #[inline]
    pub fn look(&self, now: u64) -> impl Fn(u32) -> (Option<u16>, bool) {
        let drive = self.drives[self.unit()].as_ref();
        move |offset| {
            let (reads, writes) = Self::quiet_with(drive, offset);
            (reads.then(|| self.peek(drive, offset, now)), writes)
        }
    }

    /// If a write of `bits` to CS1 has no command, and the drive takes the write.
    pub fn no_command(&self, bits: u16) -> bool {
        let drive = self.drives[self.unit()].as_ref();
        bits & cs1::GO == 0 && drive.is_some_and(|d| !d.busy())
    }

    /// If a write of `bits` to CS1 is the command for a transfer.
    pub fn starts_transfer(&self, bits: u16) -> bool {
        bits & cs1::GO != 0 && bits & cs1::CMD >= TRANSFER
    }

    /// If a write of `bits` to CS2 selects the same drive again, and does nothing else.
    pub fn keeps_unit(&self, bits: u16) -> bool {
        bits & cs2::CLR == 0 && (bits ^ self.cs2) & cs2::UNIT == 0
    }

    /// `offset` is less than [`Model::size`].
    pub fn read(&mut self, offset: u32, now: u64) -> u16 {
        if offset == r::DB {
            return self.buffer.pop_front().unwrap_or_else(|| {
                self.data_late();
                0
            });
        }
        if !self.quiet(offset).0 {
            // The error of a drive that is not there.
            self.selected();
        }
        self.peek(self.drives[self.unit()].as_ref(), offset, now)
    }

    /// A register other than DB, with the selected drive. The state stays the same.
    #[inline]
    fn peek(&self, drive: Option<&Drive>, offset: u32, now: u64) -> u16 {
        match offset {
            r::CS1 => {
                let drive = drive.map_or(0, |d| {
                    cs1::DVA | d.function | if d.busy() { cs1::GO } else { 0 }
                });
                let sum = if self.special() { cs1::SC } else { 0 };
                self.cs1 | sum | (self.bae & 3) << cs1::A16.trailing_zeros() | drive
            }
            r::WC => self.wc,
            r::BA => self.ba,
            r::CS2 => {
                let room = self.buffer.len() < self.model.buffer();
                self.cs2
                    | if room { cs2::IR } else { 0 }
                    | if self.buffer.is_empty() { 0 } else { cs2::OR }
            }
            r::AS => (0..DRIVES)
                .filter(|&n| self.drives[n].as_ref().is_some_and(|d| d.attention))
                .fold(0, |sum, n| sum | 1 << n),
            r::BAE => self.bae,
            r::CS3 => self.cs3 | self.cs1 & cs1::IE,
            _ => drive.map_or(0, |d| d.read(offset, self.words, self.second, now)),
        }
    }

    /// Writes the bits of `mask`: a byte or the word.
    pub fn write(&mut self, offset: u32, word: u16, mask: u16, now: u64) {
        let merge = |old: u16| old & !mask | word & mask;
        let bits = word & mask;
        let ready = self.ready();
        match offset {
            r::CS1 => self.write_cs1(bits, mask, now),
            r::WC => self.wc = merge(self.wc),
            r::BA => self.ba = merge(self.ba) & !1,
            r::CS2 => {
                if bits & cs2::CLR != 0 {
                    self.reset();
                }
                let mut writable = cs2::PE | cs2::MXF | cs2::PAT | cs2::UNIT;
                if ready {
                    writable |= cs2::BAI;
                }
                self.cs2 = self.cs2 & !(writable & mask) | bits & writable;
            }
            r::AS => {
                for (n, d) in self.drives.iter_mut().enumerate() {
                    if let Some(d) = d {
                        d.attention &= bits & 1 << n == 0;
                    }
                }
            }
            r::DB if self.buffer.len() < self.model.buffer() => self.buffer.push_back(bits),
            r::DB => self.data_late(),
            r::BAE => {
                let address = (self.model.address() >> 16) as u16;
                self.bae = merge(self.bae) & address;
            }
            r::CS3 => {
                self.cs3 = self.cs3 & !(cs3::IPCK & mask) | bits & cs3::IPCK;
                if mask & cs3::IE != 0 {
                    self.enable(bits & cs3::IE != 0);
                }
            }
            _ => {
                if let Some(d) = self.selected() {
                    d.write(offset, word, mask);
                }
            }
        }
        self.update();
    }

    /// The program reads an empty data buffer, or writes a full one. For the RH11, that is
    /// an error (PH, page 4-392). For the RH70, only the disk can be too late (RH70, page
    /// 4-40).
    fn data_late(&mut self) {
        if self.model == Model::Rh11 {
            self.cs2 |= cs2::DLT;
            self.update();
        }
    }

    fn write_cs1(&mut self, bits: u16, mask: u16, now: u64) {
        if bits & cs1::TRE != 0 {
            self.clear_errors();
        }
        let ready = self.ready();
        let extension = mask & (cs1::A17 | cs1::A16);
        if ready && extension != 0 {
            let new = (bits & extension) >> cs1::A16.trailing_zeros();
            self.bae = self.bae & !3 | new;
        }
        if mask & cs1::CMD == 0 {
            return;
        }
        self.enable(bits & cs1::IE != 0);
        self.interrupt |= bits & cs1::IE != 0 && bits & cs1::RDY != 0;
        let code = bits & cs1::CMD;
        let transfer = code & cs1::GO != 0 && code >= TRANSFER;
        if transfer && !ready {
            self.cs2 |= cs2::PGE;
            return;
        }
        let Some(d) = self.selected() else { return };
        if d.busy() {
            d.er1 |= er1::RMR;
            return;
        }
        d.function = code & !cs1::GO;
        if code & cs1::GO != 0 {
            d.commands = d.commands.wrapping_add(1);
            if transfer {
                self.clear_errors();
            }
            self.start(code, now);
        }
    }

    fn clear_errors(&mut self) {
        self.cs1 &= !(cs1::TRE | cs1::MCPE);
        self.cs2 &= !CS2_ERRORS;
        self.cs3 &= !(CS3_ERRORS | cs3::DBL);
    }

    /// Controller Clear and the INIT of the bus. The word count stays (PH, page 4-389).
    pub fn reset(&mut self) {
        self.clear_errors();
        self.enable(false);
        self.cs1 |= cs1::RDY;
        (self.ba, self.bae, self.cs2, self.cs3) = (0, 0, 0, 0);
        self.buffer.clear();
        for d in self.drives.iter_mut().flatten() {
            d.clear();
            d.da = 0;
        }
        self.update();
    }

    // ---- The commands ------------------------------------------------------------------

    /// Starts the command `code` on the selected drive, which is not busy.
    fn start(&mut self, code: u16, now: u64) {
        let (words, unit) = (self.words, self.unit());
        let end = now.saturating_add(self.command_time());
        let Some(d) = &mut self.drives[unit] else {
            return;
        };
        if code == command::DCLR {
            d.clear();
            return;
        }
        d.attention = false;
        d.last_sector = false;
        if !d.error() {
            d.er1 |= d.check(code, words);
        }
        if d.error() {
            d.attention = true;
            if code >= TRANSFER {
                self.cs2 |= cs2::MXF;
            }
            return;
        }
        match code {
            command::PRESET => {
                (d.dc, d.da, d.of) = (0, 0, 0);
                d.volume_valid = true;
            }
            command::PACK_ACK => d.volume_valid = true,
            // The drive has one port only.
            command::RELEASE => {}
            _ if d.positions() => d.done_at = Some(end),
            _ if code >= TRANSFER => {
                d.done_at = Some(end);
                self.cs1 &= !cs1::RDY;
                self.buffer.clear();
            }
            _ => {}
        }
    }

    /// The end of a data transfer: moves the words, until the word count is 0.
    fn transfer(&mut self, unit: usize, memory: &mut impl Memory) {
        let words = self.words;
        let Some(d) = &mut self.drives[unit] else {
            return;
        };
        let write = d.function | cs1::GO == command::WRITE;
        let check = d.function | cs1::GO == command::WCHK;
        let step = if self.cs2 & cs2::BAI != 0 { 0 } else { 2 };
        let mask = self.model.address();
        let mut address = u32::from(self.bae) << 16 | u32::from(self.ba);
        // A word count of 0 is 65536 words.
        let mut count = 0x1_0000 - usize::from(self.wc);
        let mut double = false;
        let bytes = words.sector_bytes();
        let mut data = std::mem::take(&mut self.data);
        // The sectors in one access to the image. After an error of the host, each one alone shows
        // which one has it.
        let mut most = if check { 1 } else { usize::MAX };
        loop {
            // The start of the transfer checks the first sector.
            let Some(sector) = d.sector(words) else {
                d.er1 |= er1::AOE;
                break;
            };
            let left = (d.kind.all_sectors(words) - sector) as usize;
            let run = count.div_ceil(WORDS).min(most).min(left);
            let n = count.min(run * WORDS);
            if data.len() < run * bytes {
                data.resize(run * bytes, 0);
            }
            let disk = &mut data[..run * bytes];
            let mut moved;
            if write {
                // The disk gets words of 0 after the last word.
                disk[(run - 1) * bytes..].fill(0);
                moved = memory.load(address, step, disk, n);
                // A sector whose words are not all there stays as it was.
                let whole = if moved == n { run } else { moved / WORDS };
                if d.write_sectors(sector * bytes as u64, &disk[..whole * bytes])
                    .is_err()
                {
                    if run > 1 {
                        most = 1;
                        continue;
                    }
                    d.er1 |= er1::UNS;
                }
            } else if d.read_sectors(sector * bytes as u64, disk).is_err() {
                if run > 1 {
                    most = 1;
                    continue;
                }
                d.er1 |= er1::UNS;
                d.cc = d.dc;
                break;
            } else if check {
                let mut other = [0; SECTOR_MAX];
                moved = memory.load(address, step, &mut other[..bytes], n);
                let differs = |&n: &usize| words.word(disk, n) != words.word(&other, n);
                if let Some(first) = (0..moved).find(differs) {
                    self.cs2 |= cs2::WCE;
                    let odd = (address + step * first as u32) & 2 != 0;
                    self.cs3 |= if odd { cs3::WCE_ODD } else { cs3::WCE_EVEN };
                    self.buffer.push_back(words.word(disk, first) as u16);
                    moved = first + 1;
                }
            } else {
                moved = memory.store(address, step, disk, n);
            }
            if moved < n && self.cs2 & cs2::WCE == 0 {
                self.cs2 |= cs2::NEM;
                // The address is after the word with the error (PH, page 4-391).
                moved += 1;
            }
            // The last cycle of the memory had two words (RH70, page 4-16).
            let last = address + step * (moved as u32).saturating_sub(1);
            let alone = moved % WORDS == 1;
            double = self.model == Model::Rh70 && step != 0 && !alone && last & 2 != 0;
            address = (address + step * moved as u32) & mask;
            count -= moved;
            for _ in 0..moved.div_ceil(WORDS) {
                d.cc = d.dc;
                d.next_sector(words);
            }
            if count == 0 || d.error() || self.cs2 & CS2_ERRORS != 0 {
                break;
            }
        }
        self.data = data;
        d.last_sector = u32::from(d.dc) == d.kind.cylinders();
        self.cs3 |= if double { cs3::DBL } else { 0 };
        self.wc = (0x1_0000 - count) as u16;
        self.ba = address as u16;
        self.bae = (address >> 16) as u16;
        if d.error() {
            d.attention = true;
            self.cs1 |= cs1::TRE;
        }
    }
}

/// The registers in the drive.
impl Drive {
    /// The error of a command before it starts. An image has no headers: READ_HD gives only
    /// the data, and the drive does not know WRITE_HD and WCHK_HD.
    fn check(&self, code: u16, words: Words) -> u16 {
        let transfer = matches!(
            code,
            command::READ | command::READ_HD | command::WRITE | command::WCHK
        );
        let format = match words {
            Words::Bits16 => of::FMT16,
            Words::Bits18 => 0,
        };
        match code {
            NOP | command::RELEASE | command::PRESET | command::PACK_ACK => 0,
            _ if !self.positions() && !transfer => er1::ILF,
            _ if self.file.is_none() => er1::UNS,
            command::SEEK if u32::from(self.dc) >= self.kind.cylinders() => er1::IAE,
            command::SEARCH if self.sector(words).is_none() => er1::IAE,
            _ if transfer && self.sector(words).is_none() => er1::IAE,
            command::WRITE if self.read_only => er1::WLE,
            _ if transfer && self.of & of::FMT16 != format => er1::FER,
            _ => 0,
        }
    }

    fn read(&self, offset: u32, words: Words, second: u64, now: u64) -> u16 {
        match offset {
            r::DA => self.da,
            r::DS => self.status(),
            r::ER1 => self.er1,
            // The disk turns 60 times in a second.
            r::LA => {
                let sectors = u64::from(self.kind.sectors(words));
                ((now % second * 60 * sectors / second % sectors) << 6) as u16
            }
            r::MR => self.mr,
            r::DT => self.kind.code(),
            r::OF => self.of,
            r::DC => self.dc,
            r::CC => self.cc,
            r::ER2 => self.er2,
            r::ER3 => self.er3,
            // SN is not known (docs/pdp10/unknowns.md). EC1 and EC2: no error.
            _ => 0,
        }
    }

    fn write(&mut self, offset: u32, word: u16, mask: u16) {
        if self.busy() && offset != r::MR {
            self.er1 |= er1::RMR;
            return;
        }
        let register = match offset {
            r::DA => &mut self.da,
            r::ER1 => &mut self.er1,
            r::MR => &mut self.mr,
            r::OF => &mut self.of,
            r::DC => &mut self.dc,
            r::ER2 => &mut self.er2,
            r::ER3 => &mut self.er3,
            _ => return,
        };
        *register = *register & !mask | word & mask;
        if matches!(offset, r::ER1 | r::ER2 | r::ER3) && self.error() {
            self.attention = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORD: u16 = 0o177777;
    /// The units of the time in one second, and the time of a command.
    const SECOND: u64 = 1_000_000;
    const TIME: u64 = SECOND / 10_000;

    /// A memory of words of 16 bits, from the address `from` on.
    struct Flat {
        from: u32,
        words: Vec<u16>,
    }

    impl Flat {
        fn place(&self, address: u32) -> Option<usize> {
            let n = address.checked_sub(self.from)? as usize / 2;
            (n < self.words.len()).then_some(n)
        }
    }

    impl Memory for Flat {
        fn load(&mut self, address: u32, step: u32, data: &mut [u8], words: usize) -> usize {
            (0..words)
                .take_while(|&n| {
                    let place = self.place(address + step * n as u32);
                    place.is_some_and(|p| {
                        data[2 * n..][..2].copy_from_slice(&self.words[p].to_le_bytes());
                        true
                    })
                })
                .count()
        }

        fn store(&mut self, address: u32, step: u32, data: &[u8], words: usize) -> usize {
            (0..words)
                .take_while(|&n| {
                    let place = self.place(address + step * n as u32);
                    place.is_some_and(|p| {
                        self.words[p] = u16::from_le_bytes([data[2 * n], data[2 * n + 1]]);
                        true
                    })
                })
                .count()
        }
    }

    struct Bench {
        rh: Rh11,
        memory: Flat,
        now: u64,
    }

    impl Bench {
        /// An RH70 with an RP06 on unit 0, in the 16-bit format. Word n of the image is n.
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("rh-{}-{name}", std::process::id()));
            let image: Vec<u8> = (0..4 * WORDS as u16).flat_map(u16::to_le_bytes).collect();
            std::fs::write(&path, image).unwrap();
            let file = File::options().read(true).write(true).open(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            let mut b = Bench {
                rh: Rh11::new(Model::Rh70, Words::Bits16, SECOND),
                memory: Flat {
                    from: 0,
                    words: vec![0; 0o4000],
                },
                now: 0,
            };
            b.rh.attach(0, DriveType::Rp06, file, false);
            b.put(&[(r::CS1, command::PRESET), (r::OF, of::FMT16)]);
            b
        }

        fn put(&mut self, writes: &[(u32, u16)]) {
            for &(register, word) in writes {
                self.rh.write(register, word, WORD, self.now);
            }
        }

        fn get(&mut self, register: u32) -> u16 {
            self.rh.read(register, self.now)
        }

        fn wait(&mut self) {
            self.now += TIME;
            self.rh.event(self.now, &mut self.memory);
        }

        /// A transfer of `words` words between sector `da` and the address `ba`.
        fn transfer(&mut self, code: u16, da: u16, ba: u16, words: u16) {
            let count = words.wrapping_neg();
            self.put(&[(r::DA, da), (r::BA, ba), (r::WC, count), (r::CS1, code)]);
            self.wait();
        }

        fn errors(&mut self) -> (u16, u16) {
            (self.get(r::CS2) & CS2_ERRORS, self.get(r::ER1))
        }
    }

    // PH, pages 4-389 and 4-390: WC counts to 0, BA counts by 2 and DA goes to the sector
    // after the last one. RP05/06, table 2-1: a transfer sets no attention.
    #[test]
    fn a_read() {
        let mut b = Bench::new("read");
        b.put(&[
            (r::DA, 1),
            (r::BA, 0o1000),
            (r::WC, (300u16).wrapping_neg()),
        ]);
        b.put(&[(r::CS1, command::READ)]);
        assert_eq!(b.get(r::CS1) & (cs1::RDY | cs1::GO), cs1::GO);
        assert_eq!(b.get(r::DS) & (ds::DRY | ds::PIP), 0);
        assert_eq!(b.rh.next(), TIME);
        b.wait();
        assert_eq!(
            b.get(r::CS1) & !cs1::DVA,
            cs1::RDY | command::READ & !cs1::GO
        );
        assert_eq!((b.get(r::WC), b.get(r::BA)), (0, 0o1000 + 600));
        assert_eq!((b.get(r::DA), b.get(r::DC), b.get(r::AS)), (3, 0, 0));
        assert_eq!((b.errors(), b.rh.next()), ((0, 0), u64::MAX));
        let place = 0o1000 / 2;
        let want: Vec<u16> = (256..556).collect();
        assert_eq!(b.memory.words[place..][..300], want);
        assert_eq!(
            (b.memory.words[place - 1], b.memory.words[place + 300]),
            (0, 0)
        );
    }

    // One transfer of many sectors is the same as one for each sector: the memory, the image, the
    // registers and the errors. Some transfers go past the end of the memory or of the pack, and some
    // have an image that the host does not write.
    #[test]
    fn many_sectors_at_once() {
        let mut seed = 7_u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ((seed >> 20) % n) as u16
        };
        let mut errors = [0; 3];
        for trial in 0..600 {
            let mut two = [Bench::new("many"), Bench::new("each")];
            let write = next(2) == 0;
            let (code, stays) = (
                [command::READ, command::WRITE][usize::from(write)],
                next(8) == 0,
            );
            let closed = write && next(10) == 0;
            // The last sector often has only one or two words.
            let words = match next(3) {
                0 => next(7) * WORDS as u16 + 1 + next(2),
                _ => 1 + next(1700),
            };
            let ba = 2 * next(0o3600);
            // The image has 4 sectors, and the last cylinder is far after them.
            let (dc, da) = match next(4) {
                0 => (
                    rp06::CYLINDERS - 1,
                    ((rp06::TRACKS - 1) << r::da::TRK_LSB) + 16 + next(6),
                ),
                _ => (0, next(3)),
            };
            for (n, b) in two.iter_mut().enumerate() {
                for (n, w) in b.memory.words.iter_mut().enumerate() {
                    *w = 0o50000 + n as u16;
                }
                if closed {
                    let path = std::env::temp_dir().join(format!("rh-{}-{n}", std::process::id()));
                    std::fs::write(&path, [1; 4096]).unwrap();
                    b.rh.attach(0, DriveType::Rp06, File::open(&path).unwrap(), false);
                    std::fs::remove_file(&path).unwrap();
                    b.put(&[(r::CS1, command::PRESET), (r::OF, of::FMT16)]);
                }
                let bai = if stays { cs2::BAI } else { 0 };
                b.put(&[(r::CS2, bai), (r::DC, dc), (r::DA, da), (r::BA, ba)]);
            }
            let start = two[0].rh.drives[0]
                .as_ref()
                .unwrap()
                .sector(Words::Bits16)
                .unwrap();
            let [many, each] = &mut two;
            many.put(&[(r::WC, words.wrapping_neg()), (r::CS1, code)]);
            many.wait();
            let mut left = words;
            let mut past = false;
            while left != 0 && each.errors() == (0, 0) {
                past = each.rh.drives[0]
                    .as_ref()
                    .unwrap()
                    .sector(Words::Bits16)
                    .is_none();
                if past {
                    break;
                }
                let n = left.min(WORDS as u16);
                each.put(&[(r::WC, n.wrapping_neg()), (r::CS1, code)]);
                each.wait();
                left -= n - each.get(r::WC).wrapping_neg();
            }
            assert_eq!(many.get(r::WC).wrapping_neg(), left, "trial {trial}");
            // A new command with an address after the pack has another error, so there is none here.
            let end = if past { er1::AOE } else { 0 };
            let (a, b) = (many.errors(), each.errors());
            assert_eq!(a, (b.0, b.1 | end), "trial {trial}");
            for register in [r::BA, r::BAE, r::DA, r::DC, r::CC, r::CS3] {
                assert_eq!(
                    many.get(register),
                    each.get(register),
                    "{trial}: {register:o}"
                );
            }
            assert!(many.memory.words == each.memory.words, "trial {trial}");
            let images = [&*many, &*each].map(|b| {
                let mut data = vec![0; 8 * 2 * WORDS];
                let d = b.rh.drives[0].as_ref().unwrap();
                d.read_sectors(start * 2 * WORDS as u64, &mut data).unwrap();
                data
            });
            assert!(images[0] == images[1], "trial {trial}");
            for (n, e) in [a.0 & cs2::NEM, a.1 & er1::AOE, a.1 & er1::UNS]
                .iter()
                .enumerate()
            {
                errors[n] += u32::from(*e != 0);
            }
        }
        assert!(errors.iter().all(|&n| n > 10), "{errors:?}");
    }

    // RH70, page 4-39, "Zero Filling the Sector": the words after the last one are 0. The
    // image has 4 sectors: a sector after its end is 0, and a write makes it longer.
    #[test]
    fn a_write_fills_the_sector() {
        let mut b = Bench::new("write");
        b.memory.words[..3].copy_from_slice(&[7, 8, 9]);
        b.transfer(command::WRITE, 1, 0, 3);
        b.transfer(command::WRITE, 1 << 8, 2, 1);
        assert_eq!(b.errors(), (0, 0));
        b.transfer(command::READ, 1, 0o1000, 257);
        let got = &b.memory.words[0o400..];
        assert_eq!(got[..5], [7, 8, 9, 0, 0]);
        assert_eq!((got[255], got[256]), (0, 512));
        b.transfer(command::READ, 1 << 8, 0o1000, 2);
        assert_eq!(b.memory.words[0o400..][..2], [8, 0]);
        b.transfer(command::READ, 0o1003, 0o1000, 2);
        assert_eq!((b.errors(), b.memory.words[0o400]), ((0, 0), 0));
        b.memory.words[..257].fill(5);
        b.transfer(command::WRITE, 0, 0, 257);
        b.transfer(command::READ, 1, 0o1000, 2);
        assert_eq!(b.memory.words[0o400..][..2], [5, 0]);
    }

    // RH70, page 4-16: the last cycle of the memory has two words if they are at an address
    // of a multiple of 4, and if the address counts.
    #[test]
    fn a_cycle_of_two_words() {
        let mut b = Bench::new("double");
        for (cs2, ba, words, double) in [
            (0, 0, 2, true),
            (0, 0, 1, false),
            (0, 2, 1, false),
            (0, 0, 3, false),
            (0, 2, 3, true),
            (cs2::BAI, 0, 2, false),
        ] {
            b.put(&[(r::CS2, cs2)]);
            b.transfer(command::READ, 0, ba, words);
            let got = b.get(r::CS3) & cs3::DBL != 0;
            assert_eq!(got, double, "{words} words at {ba}");
        }
    }

    // PH, page 4-390: "The memory address is the address of the word following the one
    // which did not match", and DB has the word of the disk.
    #[test]
    fn a_write_check() {
        let mut b = Bench::new("check");
        for (n, w) in b.memory.words[..600].iter_mut().enumerate() {
            *w = n as u16;
        }
        b.transfer(command::WCHK, 0, 0, 600);
        assert_eq!((b.errors(), b.get(r::WC)), ((0, 0), 0));
        b.memory.words[301] = 0;
        b.transfer(command::WCHK, 0, 0, 600);
        assert_eq!(b.errors(), (cs2::WCE, 0));
        assert_eq!(
            (b.get(r::BA), b.get(r::WC)),
            (604, (600 - 302u16).wrapping_neg())
        );
        assert_eq!((b.get(r::CS2) & cs2::OR, b.get(r::DB)), (cs2::OR, 301));
        assert_eq!(b.get(r::CS3) & CS3_ERRORS, cs3::WCE_ODD);
        assert_ne!(b.get(r::CS1) & cs1::TRE, 0);
        b.memory.words[4] = 0;
        b.transfer(command::WCHK, 0, 0, 600);
        assert_eq!(b.get(r::CS3) & CS3_ERRORS, cs3::WCE_EVEN);
    }

    // RH70, page 4-18: BA counts into BAE, and A17 and A16 of CS1 are its low bits. They
    // do not change during a transfer (page 4-19). An RH11 has 18 bits.
    #[test]
    fn the_address_has_22_bits() {
        let mut b = Bench::new("address");
        b.memory.from = 0o7_777_000;
        b.put(&[(r::BAE, 0o37)]);
        assert_eq!(b.get(r::CS1) & (cs1::A17 | cs1::A16), cs1::A17 | cs1::A16);
        b.transfer(command::READ | cs1::A17 | cs1::A16, 0, 0o177000, 300);
        assert_eq!(b.errors(), (0, 0));
        assert_eq!((b.get(r::BAE), b.get(r::BA)), (0o40, 600 - 512));
        assert_eq!(b.get(r::CS1) & (cs1::A17 | cs1::A16), 0);
        assert_eq!(b.memory.words[299], 299);
        b.put(&[(r::CS1, cs1::A16)]);
        assert_eq!(b.get(r::BAE), 0o41);
        b.put(&[(r::BAE, 0o177777), (r::CS1, command::READ)]);
        assert_eq!(b.get(r::BAE), 0o74);
        b.put(&[(r::CS1, cs1::A17)]);
        assert_eq!(b.get(r::BAE), 0o74, "during the transfer");
        b.rh = Rh11::new(Model::Rh11, Words::Bits16, SECOND);
        b.put(&[(r::BAE, 0o177777)]);
        assert_eq!(b.get(r::BAE), 3);
    }

    // PH, page 4-392: with BAI, all words go to the same location.
    #[test]
    fn the_address_can_stay() {
        let mut b = Bench::new("bai");
        b.put(&[(r::CS2, cs2::BAI)]);
        b.transfer(command::READ, 0, 0o100, 10);
        assert_eq!((b.get(r::BA), b.get(r::WC)), (0o100, 0));
        assert_eq!(b.memory.words[0o40..][..2], [9, 0]);
        // "This bit cannot be modified while the controller is doing a data transfer."
        b.put(&[(r::CS1, command::READ), (r::CS2, 0)]);
        assert_ne!(b.get(r::CS2) & cs2::BAI, 0);
    }

    // PH, page 4-391: "The RPBA contains the address +2 of the memory location causing
    // the error."
    #[test]
    fn the_end_of_the_memory() {
        let mut b = Bench::new("nem");
        b.transfer(command::READ, 0, 0o7770, 10);
        assert_eq!(b.errors(), (cs2::NEM, 0));
        assert_eq!(b.get(r::BA), 0o10002);
        assert_eq!(b.memory.words[0o3774..], [0, 1, 2, 3]);
        // A transfer clears the errors of the controller (page 4-388: "TRE").
        b.transfer(command::READ, 0, 0, 10);
        assert_eq!((b.errors(), b.get(r::CS1) & cs1::SC), ((0, 0), 0));
    }

    // PH, page 4-396: AOE is an address after the last cylinder during a transfer, and
    // IAE one at its start. LST is the last sector of the pack (page 4-394).
    #[test]
    fn the_end_of_the_pack() {
        let mut b = Bench::new("end");
        let last = 18 << 8 | 20;
        b.put(&[(r::DC, 814)]);
        b.transfer(command::READ, last, 0, 512);
        assert_eq!((b.errors(), b.get(r::AS)), ((0, 0), 0));
        assert_eq!((b.get(r::DA), b.get(r::DC), b.get(r::CC)), (0, 815, 814));
        assert_ne!(b.get(r::DS) & ds::LST, 0);
        b.put(&[(r::DC, 0), (r::CS1, command::SEEK)]);
        assert_eq!(b.get(r::DS) & ds::LST, 0, "a new command");
        b.wait();
        b.put(&[(r::DC, 814)]);
        b.transfer(command::READ, last, 0, 513);
        assert_eq!((b.errors(), b.get(r::AS)), ((0, er1::AOE), 1));
        assert_eq!(b.get(r::WC), 0o177777);
        assert_ne!(b.get(r::CS1) & cs1::TRE, 0);
        for (dc, da) in [(815, 0), (0, 19 << 8), (0, 22)] {
            b.put(&[(r::CS2, cs2::CLR), (r::DC, dc)]);
            b.transfer(command::READ, da, 0, 1);
            assert_eq!(b.errors(), (cs2::MXF, er1::IAE), "{dc} {da:o}");
        }
    }

    // PH, page 4-395: "VV". A disk that comes on-line has no valid volume.
    #[test]
    fn a_new_volume() {
        let mut b = Bench::new("volume");
        for code in [command::PRESET, command::PACK_ACK] {
            let file = File::open("/dev/null").unwrap();
            b.rh.attach(0, DriveType::Rp06, file, true);
            assert_eq!(b.get(r::DS) & (ds::VV | ds::MOL), ds::MOL);
            b.put(&[(r::DC, 1), (r::DA, 2), (r::CS1, code)]);
            assert_eq!(b.get(r::DS) & ds::VV, ds::VV);
            let kept = if code == command::PRESET {
                (0, 0)
            } else {
                (1, 2)
            };
            assert_eq!(
                (b.get(r::DC), b.get(r::DA), b.get(r::AS)),
                (kept.0, kept.1, 0)
            );
        }
    }

    // The time base of a checkpoint changes: a command that runs keeps its rest.
    #[test]
    fn the_time_can_shift() {
        let mut b = Bench::new("shift");
        b.put(&[(r::CS1, command::SEEK)]);
        b.rh.shift_time(|t| t + 5000);
        assert_eq!(b.rh.next(), 5000 + TIME);
        b.wait();
        assert_eq!(b.get(r::AS), 0);
        b.now += 5000;
        b.wait();
        assert_eq!((b.get(r::AS), b.rh.next()), (1, u64::MAX));
    }

    // RP05/06, table 2-1: a command that positions sets PIP, then attention.
    #[test]
    fn a_seek() {
        let mut b = Bench::new("seek");
        b.put(&[(r::DC, 0o123), (r::CS1, command::SEEK)]);
        assert_eq!(b.get(r::DS) & (ds::PIP | ds::DRY | ds::ATA), ds::PIP);
        assert_ne!(b.get(r::CS1) & cs1::RDY, 0, "the controller is free");
        b.wait();
        assert_eq!(
            b.get(r::DS) & (ds::PIP | ds::DRY | ds::ATA),
            ds::DRY | ds::ATA
        );
        assert_eq!((b.get(r::CC), b.get(r::AS)), (0o123, 1));
        // RH11-AB, chapter 2: a command clears ATA, and also a 1 in AS.
        b.put(&[(r::CS1, command::RECAL)]);
        assert_eq!(b.get(r::AS), 0);
        b.wait();
        assert_eq!((b.get(r::CC), b.get(r::AS)), (0, 1));
        b.put(&[(r::AS, 2)]);
        assert_eq!(b.get(r::AS), 1);
        b.put(&[(r::AS, 1)]);
        assert_eq!(b.get(r::CS1) & cs1::SC, 0);
    }

    // PH, page 4-393: with an error, a drive accepts only a Drive Clear, and ATA stays. PH,
    // page 4-391: a transfer then gives MXF.
    #[test]
    fn a_drive_with_an_error() {
        let mut b = Bench::new("error");
        b.put(&[(r::DC, 815), (r::CS1, command::SEEK)]);
        assert_eq!((b.errors(), b.get(r::AS)), ((0, er1::IAE), 1));
        assert_ne!(b.get(r::DS) & ds::ERR, 0);
        b.put(&[(r::DC, 0), (r::CS1, command::SEEK)]);
        assert_eq!((b.rh.next(), b.get(r::AS)), (u64::MAX, 1));
        b.put(&[(r::CS1, command::READ)]);
        assert_eq!((b.errors(), b.get(r::AS)), ((cs2::MXF, er1::IAE), 1));
        assert_ne!(b.get(r::CS1) & cs1::RDY, 0);
        b.put(&[(r::CS1, cs1::TRE | command::DCLR)]);
        assert_eq!((b.errors(), b.get(r::AS)), ((0, 0), 0));
        assert_eq!(b.get(r::CS1) & (cs1::SC | cs1::TRE), 0);
    }

    #[test]
    fn the_errors_of_a_command() {
        let mut b = Bench::new("command");
        // PH, page 4-391: a second transfer is a program error, and does not start. RP05/06,
        // page 2-21: a register refuses the write, and the command goes on.
        b.put(&[
            (r::WC, WORD),
            (r::CS1, command::READ),
            (r::CS1, command::WRITE),
        ]);
        assert_eq!(b.errors(), (cs2::PGE, 0));
        b.put(&[(r::DA, 5), (r::MR, 2)]);
        assert_eq!((b.errors(), b.get(r::DA)), ((cs2::PGE, er1::RMR), 0));
        assert_eq!(b.get(r::MR), 2);
        b.wait();
        assert_eq!((b.memory.words[0], b.get(r::DA), b.get(r::WC)), (0, 1, 0));
        b.put(&[(r::CS2, cs2::CLR)]);
        // The other format, a code that no drive has, and a write to a disk that is
        // protected (PH, page 4-396).
        b.put(&[(r::OF, 0), (r::CS1, command::READ)]);
        assert_eq!(b.errors(), (cs2::MXF, er1::FER));
        b.put(&[(r::CS2, cs2::CLR), (r::OF, of::FMT16), (r::CS1, 0o55)]);
        assert_eq!(b.errors(), (cs2::MXF, er1::ILF));
        b.put(&[(r::CS2, cs2::CLR), (r::CS1, 0o33)]);
        assert_eq!(b.errors(), (0, er1::ILF));
        b.put(&[(r::CS2, cs2::CLR)]);
        b.rh.drives[0].as_mut().unwrap().read_only = true;
        b.put(&[(r::CS1, command::WRITE)]);
        assert_eq!(b.errors(), (cs2::MXF, er1::WLE));
        // A search looks at the sector too (PH, page 4-396: "IAE").
        b.put(&[(r::CS2, cs2::CLR), (r::DA, 22), (r::CS1, command::SEARCH)]);
        assert_eq!(b.errors(), (0, er1::IAE));
        // The drive executes a command: a second one is refused (RP05/06, page 2-21).
        b.put(&[(r::CS2, cs2::CLR), (r::DC, 7), (r::CS1, command::SEEK)]);
        b.put(&[(r::CS1, command::RECAL)]);
        assert_eq!(b.errors(), (0, er1::RMR));
        b.wait();
        assert_eq!(b.get(r::CC), 7);
        // A drive without a disk (a checkpoint, until its image comes back).
        b.put(&[(r::CS2, cs2::CLR)]);
        b.rh.drives[0].as_mut().unwrap().file = None;
        b.put(&[(r::CS1, command::SEEK)]);
        assert_eq!((b.errors(), b.get(r::DS) & ds::MOL), ((0, er1::UNS), 0));
        b.put(&[(r::CS2, cs2::CLR), (r::CS1, command::PACK_ACK)]);
        assert_eq!((b.errors(), b.get(r::DS) & ds::VV), ((0, 0), 0));
        b.rh.drives[0].as_mut().unwrap().file = Some(File::open("/dev/null").unwrap());
        assert_ne!(b.get(r::DS) & ds::WRL, 0);
    }

    // PH, page 4-391: "NED". Only the clears take it away.
    #[test]
    fn no_drive() {
        let mut b = Bench::new("none");
        b.put(&[(r::CS2, 3)]);
        assert_eq!((b.get(r::CS2) & cs2::NED, b.get(r::DT)), (0, 0));
        assert_eq!(b.get(r::CS2) & cs2::NED, cs2::NED);
        assert_ne!(b.get(r::CS1) & cs1::TRE, 0);
        b.put(&[(r::CS2, 0)]);
        assert_eq!(
            (b.get(r::CS2) & cs2::NED, b.get(r::DT)),
            (cs2::NED, 0o20022)
        );
        b.put(&[(r::CS1, cs1::TRE)]);
        assert_eq!((b.errors(), b.get(r::CS1) & cs1::SC), ((0, 0), 0));
        // A drive goes away during its transfer: the controller is ready again.
        b.put(&[(r::CS1, command::READ)]);
        b.rh.detach(0);
        assert_ne!(b.rh.cs1 & cs1::RDY, 0);
        assert_eq!(b.rh.next(), u64::MAX);
    }

    // RH70, page 4-41: the three causes of an interrupt, and the interrupt clears IE.
    #[test]
    fn interrupts() {
        let mut b = Bench::new("interrupt");
        b.put(&[(r::CS1, cs1::IE | cs1::RDY)]);
        assert!(b.rh.irq, "the program");
        b.rh.acknowledge();
        assert_eq!(
            (b.rh.irq, b.get(r::CS1) & cs1::IE, b.get(r::CS3)),
            (false, 0, 0)
        );
        // An error of the controller is a special condition.
        b.put(&[(r::CS2, 5), (r::CS1, cs1::IE)]);
        assert!(b.rh.irq && b.get(r::CS1) & (cs1::SC | cs1::TRE) == cs1::SC | cs1::TRE);
        b.put(&[(r::CS2, cs2::CLR)]);
        assert!(!b.rh.irq);
        // The end of a transfer, without a special condition.
        b.put(&[(r::WC, WORD), (r::CS1, command::READ)]);
        b.wait();
        assert!(!b.rh.irq && !b.rh.interrupt);
        b.put(&[(r::WC, WORD), (r::CS1, command::READ | cs1::IE)]);
        assert!(!b.rh.irq && b.get(r::CS3) & cs3::IE != 0);
        b.wait();
        assert!(b.rh.irq && b.get(r::CS1) & cs1::SC == 0);
        // Without IE, the request is lost (PH, page 4-388).
        b.put(&[(r::CS1, 0)]);
        assert!(!b.rh.irq);
        b.put(&[(r::CS1, cs1::IE)]);
        assert!(!b.rh.irq);
        // Attention, also if IE comes after it. The byte with IE has no A17 and A16.
        b.put(&[(r::BAE, 3), (r::CS1, command::SEEK | cs1::A17 | cs1::A16)]);
        b.wait();
        assert!(!b.rh.irq);
        b.rh.write(r::CS1, cs1::IE, 0o377, b.now);
        assert!(b.rh.irq && b.get(r::BAE) == 3);
        b.put(&[(r::AS, 1)]);
        assert!(!b.rh.irq, "no attention, no request");
        // The controller is busy: the attention waits for the end of the transfer.
        b.rh.drives[1] = b.rh.drives[0].take();
        let file = File::open("/dev/null").unwrap();
        b.rh.attach(0, DriveType::Rp07, file, true);
        b.put(&[(r::CS2, 1), (r::CS1, command::READ | cs1::IE)]);
        b.put(&[(r::CS2, 0), (r::DC, 9), (r::CS1, command::SEEK | cs1::IE)]);
        b.rh.drives[1].as_mut().unwrap().done_at = Some(b.now + 2 * TIME);
        b.wait();
        assert_eq!((b.get(r::AS), b.rh.irq), (1, false));
        b.wait();
        assert!(b.rh.irq);
        // IE in CS3 is the same bit.
        b.put(&[(r::CS3, 0)]);
        assert_eq!((b.rh.irq, b.get(r::CS1) & cs1::IE), (false, 0));
    }

    // PH, pages 4-388 to 4-392: Controller Clear and INIT. The word count stays.
    #[test]
    fn a_clear() {
        let mut b = Bench::new("clear");
        b.put(&[(r::WC, 5), (r::BA, 6), (r::BAE, 7), (r::DB, 8), (r::DA, 9)]);
        b.put(&[(r::ER1, er1::DCK), (r::CS1, cs1::IE), (r::CS2, cs2::BAI)]);
        assert_eq!((b.get(r::AS), b.rh.irq), (1, true));
        b.put(&[(r::CS2, cs2::CLR)]);
        assert_eq!(b.get(r::CS1), cs1::DVA | cs1::RDY);
        assert_eq!((b.get(r::CS2), b.get(r::WC)), (cs2::IR, 5));
        for register in [r::BA, r::BAE, r::DA, r::ER1, r::AS, r::CS3] {
            assert_eq!(b.get(register), 0, "{register:o}");
        }
        assert_ne!(b.get(r::DS) & ds::VV, 0);
        // A command that a clear stopped does not end later.
        b.put(&[(r::DC, 5), (r::CS1, command::SEEK), (r::CS2, cs2::CLR)]);
        assert_eq!(b.rh.next(), u64::MAX);
        b.put(&[(r::CS1, command::SEEK)]);
        b.now += TIME - 1;
        b.rh.event(b.now, &mut b.memory);
        assert_ne!(b.get(r::DS) & ds::PIP, 0, "the new seek still runs");
    }

    // RH70, page 3-8: 8 words; RH11-AB, chapter 4: 66 words. PH, page 4-392: an empty or a
    // full buffer is an error, for the RH11 only.
    #[test]
    fn the_data_buffer() {
        let mut b = Bench::new("silo");
        for (model, size) in [(Model::Rh70, 8), (Model::Rh11, 66)] {
            b.rh = Rh11::new(model, Words::Bits16, SECOND);
            let late = if model == Model::Rh11 { cs2::DLT } else { 0 };
            let mut n = 0;
            while b.get(r::CS2) & cs2::IR != 0 {
                b.put(&[(r::DB, n)]);
                n += 1;
            }
            assert_eq!((n, b.errors().0), (size, 0));
            b.put(&[(r::DB, n)]);
            assert_eq!(b.get(r::CS2) & cs2::DLT, late);
            b.put(&[(r::CS1, cs1::TRE)]);
            assert!((0..size).all(|n| b.get(r::DB) == n));
            assert_eq!(b.get(r::CS2), b.rh.cs2 | cs2::IR);
            assert_eq!((b.get(r::DB), b.get(r::CS2) & cs2::DLT), (0, late));
        }
    }

    // RP05/06, pages 1-11, 2-5 and 2-26, and the RP07 Service Manual, page 1-9: 516
    // megabytes. The files of SIMH and of the ITS build have the size of an RP06.
    #[test]
    fn the_sizes() {
        let size = |t: DriveType, w| t.image_bytes(w);
        assert_eq!(size(DriveType::Rp06, Words::Bits16), 174_423_040);
        assert_eq!(size(DriveType::Rp07, Words::Bits16), 516_096_000);
        assert_eq!(size(DriveType::Rp06, Words::Bits18), 815 * 19 * 20 * 1024);
        let mut b = Bench::new("rp07");
        let file = File::open("/dev/null").unwrap();
        b.rh.attach(2, DriveType::Rp07, file, true);
        b.put(&[(r::CS2, 2), (r::OF, of::FMT16), (r::DC, 629)]);
        assert_eq!(b.get(r::DT), 0o20042);
        b.transfer(command::READ, 31 << 8 | 49, 0, 256);
        assert_eq!((b.errors(), b.get(r::DC)), ((0, 0), 630));
    }

    // One turn has all sectors, in bits 6 to 10 (rh11.defs48, %HRLAH) **[its]**.
    #[test]
    fn the_disk_turns() {
        let mut b = Bench::new("look");
        let mut seen = Vec::new();
        for t in 0..SECOND / 60 {
            b.now = t;
            let sector = b.get(r::LA) >> 6;
            if seen.last() != Some(&sector) {
                seen.push(sector);
            }
        }
        assert_eq!(seen, (0..22).collect::<Vec<_>>());
    }
}
