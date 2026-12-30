//! TM11, the controller of the TU10 magnetic tapes (PH, pages 4-501 to 4-513).
//!
//! An image has no reflective strip at its end, so EOT is always 0. The record after the
//! last one is a bad tape (BTE): a TU10 would run on without data.

use std::fs::File;

use unibus_devices::tape::{Record, Tape};

use crate::devregs::tm11::{
    MTBRC, MTC, MTCMA, MTD, MTRD, MTS, VECTOR, mtc, mtc_function as function, mtrd, mts,
};
use unibus_devices::Memory as _;

use crate::memory::UnibusMemory;
use crate::{Memory, Time};

pub const UNITS: usize = 8;

/// The time of a function, and the time of a rewind after it. They are much shorter than
/// those of a TU10, as the times of the disks (docs/pdp11/architecture.md, "Time").
const FUNCTION: Time = 100;
const REWIND: Time = 1000;
/// One half of a period of the timer: 10 kHz.
const TIMER: Time = 50;

/// The bits of MTC that a program writes and reads.
const MTC_WRITE: u16 = mtc::FUNCTION | mtc::XBA | mtc::IE | mtc::UNIT | mtc::PEVN | mtc::DEN;

#[derive(Default)]
struct Unit {
    tape: Tape,
    /// The function "off line" puts the unit off-line, until the operator mounts a tape.
    on_line: bool,
    /// The end of a rewind.
    rewind_at: Option<Time>,
}

#[derive(Default)]
pub struct Tm11 {
    units: [Unit; UNITS],
    /// The bits of MTS from 7 on: those that set ERR.
    errors: u16,
    /// MTC without ERR and CUR.
    command: u16,
    count: u16,
    address: u16,
    data: u16,
    lines: u16,
    /// The end of the function. Without one, the control unit is ready.
    done_at: Option<Time>,
    request: bool,
    /// The functions so far, for the front panel.
    pub functions: u32,
}

impl Tm11 {
    pub fn mount(&mut self, n: usize, file: File, read_only: bool) -> Result<(), String> {
        let unit = self.units.get_mut(n).ok_or("the units are 0 to 7")?;
        *unit = Unit {
            tape: Tape::new(file, read_only),
            on_line: true,
            rewind_at: None,
        };
        Ok(())
    }

    pub fn unmount(&mut self, n: usize) {
        if let Some(unit) = self.units.get_mut(n) {
            *unit = Unit::default();
        }
    }

    /// A tape rewinds.
    pub fn rewinding(&self) -> bool {
        self.units.iter().any(|u| u.rewind_at.is_some())
    }

    // ---- The time and the interrupt ----------------------------------------------------

    pub(crate) fn next(&self) -> Time {
        let rewinds = self.units.iter().filter_map(|u| u.rewind_at);
        rewinds.chain(self.done_at).min().unwrap_or(Time::MAX)
    }

    pub(crate) fn event(&mut self, now: Time, memory: &mut Memory) {
        for unit in &mut self.units {
            if unit.rewind_at.is_some_and(|t| now >= t) {
                unit.rewind_at = None;
                self.request |= self.command & mtc::IE != 0;
            }
        }
        if self.done_at.is_some_and(|t| now >= t) {
            self.done_at = None;
            self.function(now, memory);
            self.request |= self.command & mtc::IE != 0;
        }
    }

    pub(crate) fn request(&self) -> bool {
        self.request
    }

    pub(crate) fn acknowledge(&mut self) -> u16 {
        self.request = false;
        VECTOR
    }

    /// INIT, and the bit "power clear" of MTC. A tape that rewinds goes on.
    pub(crate) fn reset(&mut self) {
        *self = Self {
            units: std::mem::take(&mut self.units),
            ..Self::default()
        };
    }

    // ---- The registers -----------------------------------------------------------------

    fn selected(&self) -> usize {
        usize::from((self.command & mtc::UNIT) >> mtc::UNIT_LSB)
    }

    fn status(&self) -> u16 {
        let unit = &self.units[self.selected()];
        let on = |on: bool, mask: u16| if on && unit.on_line { mask } else { 0 };
        let moves = unit.rewind_at.is_some();
        self.errors
            | on(true, mts::SELR)
            | on(unit.tape.pos == 0 && !moves, mts::BOT)
            | on(unit.tape.read_only, mts::WRL)
            | on(moves, mts::RWS)
            | on(!moves && self.done_at.is_none(), mts::TUR)
    }

    pub(crate) fn read(&self, address: u32, now: Time) -> u16 {
        match address {
            MTS => self.status(),
            MTC => {
                let error = if self.errors != 0 { mtc::ERR } else { 0 };
                let ready = if self.done_at.is_none() { mtc::CUR } else { 0 };
                self.command | error | ready
            }
            MTBRC => self.count,
            MTCMA => self.address & !1,
            MTD => self.data,
            MTRD => {
                let high = now / TIMER % 2 != 0;
                self.lines | if high { mtrd::TIMER } else { 0 }
            }
            _ => 0,
        }
    }

    /// Writes the bits of `mask`: a byte or the word.
    pub(crate) fn write(&mut self, address: u32, word: u16, mask: u16, now: Time) {
        let merge = |old: u16| old & !mask | word & mask;
        match address {
            MTC => self.write_command(word & mask, mask, now),
            MTBRC => self.count = merge(self.count),
            MTCMA => self.address = merge(self.address),
            MTD => self.data = merge(self.data) & 0o377,
            MTRD => self.lines = merge(self.lines) & mtrd::SELECT,
            _ => {}
        }
    }

    fn write_command(&mut self, bits: u16, mask: u16, now: Time) {
        if bits & mtc::PCLR != 0 {
            self.reset();
            return;
        }
        let old = self.command;
        let enable = |c: u16| c & mtc::IE != 0;
        if self.done_at.is_some() {
            // The manual loads the command, and only does not start it. Here the function
            // that runs keeps its command.
            self.errors |= mts::ILC;
            self.request |= enable(old);
            return;
        }
        self.command = old & !(MTC_WRITE & mask) | bits & MTC_WRITE;
        let enabled = enable(self.command);
        self.request &= enabled;
        if bits & mtc::GO == 0 {
            self.request |= enabled && !enable(old);
            return;
        }
        // A new function drops the request that waits.
        self.request = false;
        let unit = &self.units[self.selected()];
        let writes = matches!(
            self.function_code(),
            function::WRITE | function::WRITE_EOF | function::WRITE_GAP
        );
        if !unit.on_line || writes && unit.tape.read_only {
            self.errors = mts::ILC;
            self.request = enabled;
            return;
        }
        self.errors = 0;
        // A unit that rewinds takes the function when it is at the start.
        self.done_at = Some(unit.rewind_at.unwrap_or(now).max(now) + FUNCTION);
        self.functions = self.functions.wrapping_add(1);
    }

    // ---- The functions -----------------------------------------------------------------

    fn function_code(&self) -> u16 {
        (self.command & mtc::FUNCTION) >> mtc::FUNCTION_LSB
    }

    /// The selected function, at the end of its time.
    fn function(&mut self, now: Time, memory: &mut Memory) {
        let code = self.function_code();
        let selected = self.selected();
        let unit = &mut self.units[selected];
        match code {
            function::READ => self.read_record(memory),
            function::WRITE | function::WRITE_GAP => self.write_record(memory),
            function::WRITE_EOF => {
                if !unit.tape.put(&[]) {
                    self.errors |= mts::PAE;
                }
            }
            function::SPACE_FORWARD => self.space(Tape::forward),
            function::SPACE_REVERSE => self.space(Tape::back),
            // Both rewind the tape. "Off line" then waits for the operator.
            _ => {
                if unit.tape.pos != 0 || code == function::REWIND {
                    unit.rewind_at = Some(now + REWIND);
                }
                unit.tape.pos = 0;
                unit.on_line = code == function::REWIND;
            }
        }
    }

    /// The errors of a record that has no data.
    fn no_data(record: Record) -> u16 {
        match record {
            Record::Mark => mts::EOF,
            Record::End => mts::BTE,
            Record::Bad => mts::PAE,
            // BOT is not an error (page 4-508).
            Record::Start | Record::Data(_) => 0,
        }
    }

    /// The counter counts each record and the tape mark that ends the function.
    fn space(&mut self, step: fn(&mut Tape) -> Record) {
        let selected = self.selected();
        loop {
            let record = step(&mut self.units[selected].tape);
            self.errors |= Self::no_data(record);
            if matches!(record, Record::Data(_) | Record::Mark) {
                self.count = self.count.wrapping_add(1);
            }
            if self.count == 0 || !matches!(record, Record::Data(_)) {
                return;
            }
        }
    }

    /// The bus address: bits 17 and 16 are in MTC.
    fn bus_address(&self) -> u32 {
        u32::from(self.command & mtc::XBA) << (16 - mtc::XBA_LSB) | u32::from(self.address)
    }

    /// `bytes` bytes from the bus address on went to or from the memory.
    fn moved(&mut self, bytes: usize) {
        self.count = self.count.wrapping_add(bytes as u16);
        let address = self.bus_address() + bytes as u32;
        self.address = address as u16;
        let high = (address >> (16 - mtc::XBA_LSB)) as u16 & mtc::XBA;
        self.command = self.command & !mtc::XBA | high;
    }

    fn read_record(&mut self, memory: &mut Memory) {
        let selected = self.selected();
        let tape = &mut self.units[selected].tape;
        // A counter of 0 is 65536 bytes.
        let most = 0x1_0000 - usize::from(self.count);
        let record = tape.next();
        let data = match record {
            Record::Data(frames) => tape.data(frames, most),
            _ => None,
        };
        tape.forward();
        let (Record::Data(frames), Some(data)) = (record, data) else {
            // A record that the host cannot read has a parity error.
            let bad = matches!(record, Record::Data(_));
            self.errors |= if bad { mts::PAE } else { Self::no_data(record) };
            return;
        };
        if frames as usize > most {
            self.errors |= mts::RLE;
        }
        // Whole words together, and a byte alone at each end.
        let mut left = &data[..];
        while let [byte, ..] = left {
            let address = self.bus_address();
            let words = left.len() / 2;
            let (done, all) = if address & 1 == 0 && words != 0 {
                let words = UnibusMemory(memory).store(address, 2, left, words);
                (2 * words, left.len() & !1)
            } else {
                let shift = 8 * (address & 1);
                let word = u16::from(*byte) << shift;
                let done = memory.write_unibus(address, word, 0o377 << shift);
                (usize::from(done.is_some()), 1)
            };
            self.moved(done);
            if done < all {
                self.errors |= mts::NXM;
                return;
            }
            left = &left[done..];
        }
    }

    fn write_record(&mut self, memory: &mut Memory) {
        let bytes = 0x1_0000 - usize::from(self.count);
        // The words with these bytes, and the first byte can be the second one of its word.
        let address = self.bus_address();
        let odd = (address & 1) as usize;
        let words = (odd + bytes).div_ceil(2);
        let mut data = vec![0; 2 * words];
        let done = UnibusMemory(memory).load(address & !1, 2, &mut data, words);
        let bytes = (2 * done).saturating_sub(odd).min(bytes);
        if done < words {
            self.errors |= mts::NXM;
        }
        self.moved(bytes);
        let data = &data[odd..][..bytes];
        let selected = self.selected();
        if !data.is_empty() && !self.units[selected].tape.put(data) {
            self.errors |= mts::PAE;
        }
    }
}
