//! RK11, the controller of the RK05 disks (PH, pages 4-435 to 4-443).

use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

use crate::devregs::rk11::{
    RKBA, RKCS, RKDA, RKDS, RKER, RKWC, VECTOR, rkcs, rkcs_function as function, rkda, rkds, rker,
};
use unibus_devices::Memory as _;

use crate::memory::UnibusMemory;
use crate::{Memory, Time};

pub const DRIVES: usize = 8;
const CYLINDERS: u16 = 203;
const SECTORS: u16 = 12;
/// The words of a sector.
const WORDS: usize = 256;
/// The bytes of a sector and of a disk.
const BLOCK: u64 = 2 * WORDS as u64;
/// The size of the image of a full RK05.
pub const DISK_BYTES: u64 = CYLINDERS as u64 * 2 * SECTORS as u64 * BLOCK;

/// The time of a function. It is much shorter than that of an RK05, on purpose: the
/// interrupt comes before a program can start to wait for it.
///
/// A time near that between the start of a transfer and the wait is bad. Unix V5 looks for
/// a process to run (`swtch` in slp.c), and then it does a WAIT. If the interrupt comes
/// between the two, the process waits for the next tick of the clock. With 500 here, that
/// was so for most transfers **[measured]** (2026-12-27).
const FUNCTION: Time = 100;
/// The time of a seek after the interrupt for its start.
const SEEK: Time = 500;
/// The time of one sector under the heads: 1500 turns each minute.
const SECTOR: Time = 40_000 / SECTORS as Time;

/// The bits of RKCS that a program writes.
const CS_WRITE: u16 = rkcs::INHBA | rkcs::FMT | rkcs::SSE | rkcs::IDE | rkcs::MEX | rkcs::FUNCTION;

#[derive(Default)]
struct Drive {
    file: Option<File>,
    protect: bool,
    /// The end of a seek.
    seek_at: Option<Time>,
}

pub struct Rk11 {
    drives: [Drive; DRIVES],
    /// The drive of the last search complete.
    id: u16,
    er: u16,
    cs: u16,
    wc: u16,
    ba: u16,
    da: u16,
    /// The end of the function.
    done_at: Option<Time>,
    request: bool,
    /// The drives that completed a seek and did not cause an interrupt.
    seeks: u8,
    /// The transfers of each drive so far, for the front panel.
    pub transfers: [u32; DRIVES],
}

impl Default for Rk11 {
    fn default() -> Self {
        Self {
            drives: Default::default(),
            id: 0,
            er: 0,
            cs: rkcs::RDY,
            wc: 0,
            ba: 0,
            da: 0,
            done_at: None,
            request: false,
            seeks: 0,
            transfers: [0; DRIVES],
        }
    }
}

impl Rk11 {
    pub(crate) fn attach(&mut self, n: usize, file: File, protect: bool) -> Result<(), String> {
        let drive = self
            .drives
            .get_mut(n)
            .ok_or("an RK11 has the drives 0 to 7")?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        if size > DISK_BYTES || size % BLOCK != 0 {
            return Err(format!(
                "{size} bytes is not the size of an RK05 image: at most {DISK_BYTES}, in blocks of 512"
            ));
        }
        *drive = Drive {
            file: Some(file),
            protect,
            seek_at: None,
        };
        Ok(())
    }

    pub fn detach(&mut self, n: usize) {
        if let Some(d) = self.drives.get_mut(n) {
            *d = Drive::default();
        }
    }

    /// Reads a block of an image. After the end of a short image, the words are 0.
    pub(crate) fn read_block(
        &self,
        n: usize,
        block: u64,
        data: &mut [u8; 2 * WORDS],
    ) -> io::Result<()> {
        let file = self.drives.get(n).and_then(|d| d.file.as_ref());
        let file = file.ok_or_else(|| io::Error::other("no disk"))?;
        match file.read_exact_at(data, block * BLOCK) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => data.fill(0),
            other => other?,
        }
        Ok(())
    }

    fn write_block(&self, n: usize, block: u64, data: &[u8; 2 * WORDS]) -> io::Result<()> {
        let file = self.drives[n].file.as_ref();
        let file = file.ok_or_else(|| io::Error::other("no disk"))?;
        file.write_all_at(data, block * BLOCK)
    }

    // ---- The time ----------------------------------------------------------------------

    pub(crate) fn next(&self) -> Time {
        let seeks = self.drives.iter().filter_map(|d| d.seek_at);
        seeks.chain(self.done_at).min().unwrap_or(Time::MAX)
    }

    pub(crate) fn event(&mut self, now: Time, memory: &mut Memory) {
        for (n, d) in self.drives.iter_mut().enumerate() {
            if d.seek_at.is_some_and(|t| now >= t) {
                d.seek_at = None;
                self.seeks |= 1 << n;
            }
        }
        if self.done_at.is_some_and(|t| now >= t) {
            self.done_at = None;
            self.transfer(memory);
            self.ready();
        }
        self.poll();
    }

    /// The controller is ready again.
    fn ready(&mut self) {
        self.cs |= rkcs::RDY;
        self.request = self.cs & rkcs::IDE != 0;
    }

    /// The hardware poll (PH, page 4-442): one interrupt for each drive that
    /// completed a seek, while the controller is ready.
    fn poll(&mut self) {
        let ready = self.cs & rkcs::RDY != 0 && self.cs & rkcs::IDE != 0;
        if ready && !self.request && self.seeks != 0 {
            let n = self.seeks.trailing_zeros();
            self.seeks &= !(1 << n);
            self.id = (n as u16) << rkds::ID_LSB;
            self.cs |= rkcs::SCP;
            self.request = true;
        }
    }

    // ---- The registers -----------------------------------------------------------------

    fn selected(&self) -> usize {
        usize::from(self.da >> rkda::DRIVE_LSB)
    }

    fn status(&self, now: Time) -> u16 {
        let counter = (now / SECTOR) as u16 % SECTORS;
        let drive = &self.drives[self.selected()];
        let on = |on: bool, mask: u16| if on { mask } else { 0 };
        let ready = drive.file.is_some();
        self.id
            | on(ready, rkds::RK05 | rkds::DRY | rkds::SOK | counter)
            | on(ready && drive.seek_at.is_none(), rkds::RWS)
            | on(ready && drive.protect, rkds::WPS)
            | on(ready && counter == self.da & rkda::SECTOR, rkds::SCSA)
    }

    /// RKCS with the bits that sum the errors.
    fn control(&self) -> u16 {
        let hard = self.er & rker::HARD != 0;
        self.cs | if self.er != 0 { rkcs::ERR } else { 0 } | if hard { rkcs::HE } else { 0 }
    }

    pub(crate) fn read(&self, address: u32, now: Time) -> Option<u16> {
        Some(match address {
            RKDS => self.status(now),
            RKER => self.er,
            RKCS => self.control(),
            RKWC => self.wc,
            RKBA => self.ba,
            RKDA => self.da,
            // RKDB: the data is not kept.
            _ => 0,
        })
    }

    pub(crate) fn write(&mut self, address: u32, word: u16, mask: u16, now: Time) -> Option<()> {
        let merge = |old: u16| old & !mask | word & mask;
        let ready = self.cs & rkcs::RDY != 0;
        match address {
            RKCS => {
                let new = merge(self.cs);
                let enable = new & rkcs::IDE != 0;
                let on = enable && self.cs & rkcs::IDE == 0 && ready;
                self.request = enable && (self.request || on);
                if ready {
                    self.cs = self.cs & !CS_WRITE | new & CS_WRITE;
                    if word & mask & rkcs::GO != 0 {
                        self.go(now);
                    }
                } else {
                    self.cs = self.cs & !rkcs::IDE | new & rkcs::IDE;
                }
                self.poll();
            }
            RKWC => self.wc = merge(self.wc),
            RKBA => self.ba = merge(self.ba) & !1,
            RKDA if ready => self.da = merge(self.da),
            _ => {}
        }
        Some(())
    }

    /// No function is in progress, so a write to a register changes it.
    pub(crate) fn is_ready(&self) -> bool {
        self.cs & rkcs::RDY != 0
    }

    pub(crate) fn request(&self) -> bool {
        self.request
    }

    pub(crate) fn acknowledge(&mut self) -> u16 {
        self.request = false;
        self.poll();
        VECTOR
    }

    pub(crate) fn reset(&mut self) {
        let drives = std::mem::take(&mut self.drives);
        let transfers = self.transfers;
        *self = Self {
            drives,
            transfers,
            ..Self::default()
        };
        for d in &mut self.drives {
            d.seek_at = None;
        }
    }

    // ---- The functions -----------------------------------------------------------------

    fn function(&self) -> u16 {
        (self.cs & rkcs::FUNCTION) >> rkcs::FUNCTION_LSB
    }

    fn go(&mut self, now: Time) {
        let function = self.function();
        if function == function::CONTROL_RESET {
            self.reset();
            return;
        }
        self.request = false;
        self.er &= rker::HARD;
        self.cs &= !(rkcs::SCP | rkcs::RDY);
        self.er |= self.check(function);
        self.done_at = Some(now + FUNCTION);
        if self.er & rker::HARD != 0 {
            return;
        }
        let drive = self.selected();
        match function {
            function::SEEK | function::DRIVE_RESET => {
                self.drives[drive].seek_at = Some(now + FUNCTION + SEEK);
            }
            function::WRITE_LOCK => self.drives[drive].protect = true,
            _ => {}
        }
    }

    /// The errors of a function before it starts.
    fn check(&self, function: u16) -> u16 {
        let drive = &self.drives[self.selected()];
        let transfer = matches!(function, function::READ | function::WRITE);
        let address = !matches!(function, function::DRIVE_RESET | function::WRITE_LOCK);
        if drive.file.is_none() {
            rker::NXD
        } else if drive.seek_at.is_some() {
            rker::DRE
        } else if self.cs & rkcs::FMT != 0 && !transfer {
            rker::PGE
        } else if address && self.da & rkda::SECTOR >= SECTORS {
            rker::NXS
        } else if address && (self.da & rkda::CYLINDER) >> rkda::CYLINDER_LSB >= CYLINDERS {
            rker::NXC
        } else if function == function::WRITE && drive.protect {
            rker::WLO
        } else {
            0
        }
    }

    /// The bus address of the next word.
    fn address(&self) -> u32 {
        u32::from(self.cs & rkcs::MEX) << (16 - rkcs::MEX_LSB) | u32::from(self.ba)
    }

    /// What the address counts for each word.
    fn step(&self) -> u32 {
        if self.cs & rkcs::INHBA == 0 { 2 } else { 0 }
    }

    /// `words` words went to or from the memory.
    fn moved(&mut self, words: usize) {
        let address = self.address() + self.step() * words as u32;
        self.ba = address as u16;
        let mex = (address >> (16 - rkcs::MEX_LSB)) as u16 & rkcs::MEX;
        self.cs = self.cs & !rkcs::MEX | mex;
    }

    /// The next sector. False after the last one.
    fn next_sector(&mut self) -> bool {
        if self.da & rkda::SECTOR < SECTORS - 1 {
            self.da += 1;
            return true;
        }
        self.da = (self.da & !rkda::SECTOR).wrapping_add(rkda::SURFACE);
        (self.da & rkda::CYLINDER) >> rkda::CYLINDER_LSB < CYLINDERS
    }

    /// The transfer of READ, WRITE and the two checks, at the end of its time.
    fn transfer(&mut self, memory: &mut Memory) {
        let function = self.function();
        let transfer = matches!(
            function,
            function::READ | function::WRITE | function::WRITE_CHECK | function::READ_CHECK
        );
        if !transfer || self.er & rker::HARD != 0 {
            return;
        }
        let drive = self.selected();
        self.transfers[drive] = self.transfers[drive].wrapping_add(1);
        let mut more = true;
        // A word count of 0 is 65536 words.
        loop {
            if !more {
                self.er |= rker::OVR;
                return;
            }
            if let Err(error) = self.sector(function, memory) {
                self.er |= error;
                if error & rker::HARD != 0 || self.cs & rkcs::SSE != 0 {
                    return;
                }
            }
            more = self.next_sector();
            if self.wc == 0 {
                return;
            }
        }
    }

    /// One sector. The word count and the bus address count each word.
    fn sector(&mut self, function: u16, memory: &mut Memory) -> Result<(), u16> {
        let drive = self.selected();
        let track = u64::from((self.da & (rkda::CYLINDER | rkda::SURFACE)) >> 4);
        let block = track * u64::from(SECTORS) + u64::from(self.da & rkda::SECTOR);
        let mut data = [0; 2 * WORDS];
        // A word count of 0 is 65536 words.
        let mut count = WORDS.min(0x1_0000 - usize::from(self.wc));
        if self.cs & rkcs::FMT != 0 && function == function::READ {
            // The header of the sector is the only word.
            data[..2].copy_from_slice(&(self.da & rkda::CYLINDER).to_le_bytes());
            count = 1;
        } else if function != function::WRITE {
            self.read_block(drive, block, &mut data)
                .map_err(|_| rker::CSE)?;
        }
        let (address, step) = (self.address(), self.step());
        let mut memory = UnibusMemory(memory);
        let mut result = Ok(());
        let done = match function {
            function::READ => memory.store(address, step, &data, count),
            function::WRITE => memory.load(address, step, &mut data, count),
            function::WRITE_CHECK => {
                let mut other = [0; 2 * WORDS];
                let n = memory.load(address, step, &mut other, count);
                if other[..2 * n] != data[..2 * n] {
                    result = Err(rker::WCE);
                }
                n
            }
            _ => count,
        };
        if function != function::READ_CHECK {
            self.moved(done);
        }
        self.wc = self.wc.wrapping_add(done as u16);
        if done < count {
            return Err(rker::NXM);
        }
        if function == function::WRITE {
            self.write_block(drive, block, &data)
                .map_err(|_| rker::DRE)?;
        }
        result
    }
}
