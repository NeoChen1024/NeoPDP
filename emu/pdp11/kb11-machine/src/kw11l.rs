//! KW11-L, the line clock (PH, page 4-332).

use crate::Time;
use crate::devregs::kw11l::{VECTOR, lks};

/// The frequency of the line, in Hz.
pub const LINE: u64 = 60;
/// The units of the time in one second.
const SECOND: u64 = 1_000_000;

#[derive(Default)]
pub struct Kw11l {
    /// The ticks so far. Tick `n` comes at `n` / LINE seconds.
    ticks: u64,
    /// The ticks come from outside (`Machine::line_tick`).
    pub(crate) outside: bool,
    monitor: bool,
    enable: bool,
    request: bool,
}

impl Kw11l {
    pub(crate) fn next(&self) -> Time {
        if self.outside {
            return Time::MAX;
        }
        (self.ticks + 1) * SECOND / LINE
    }

    pub(crate) fn event(&mut self, now: Time) {
        while now >= self.next() {
            self.tick();
        }
    }

    pub(crate) fn tick(&mut self) {
        self.ticks += 1;
        self.monitor = true;
        self.request |= self.enable;
    }

    pub(crate) fn read(&self) -> u16 {
        let monitor = if self.monitor { lks::MONITOR } else { 0 };
        monitor | if self.enable { lks::IE } else { 0 }
    }

    pub(crate) fn write(&mut self, word: u16, mask: u16) {
        if mask & lks::IE == 0 {
            return;
        }
        self.enable = word & lks::IE != 0;
        // A program can clear the monitor bit, but not set it. That also takes the
        // request away (ZDLD, test 22, for the same clock on a DL11-W).
        self.monitor &= word & lks::MONITOR != 0;
        self.request &= self.enable && self.monitor;
    }

    pub(crate) fn request(&self) -> bool {
        self.request
    }

    pub(crate) fn acknowledge(&mut self) -> u16 {
        self.request = false;
        VECTOR
    }

    pub(crate) fn reset(&mut self) {
        self.monitor = true;
        self.enable = false;
        self.request = false;
    }
}
