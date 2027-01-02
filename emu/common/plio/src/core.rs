//! A processor core in the PL: what the drivers of all machines do in the same way. The
//! instructions, the state and the devices are in the driver of the machine.

use std::fs::File;
use std::ops::{Deref, DerefMut};

use crate::place::Design;
use crate::{Reg, Regs, mmio};

/// The registers of a core, on the board or in its Verilator model.
pub struct Core {
    regs: Box<dyn Regs + Send>,
    design: &'static Design,
    /// The PL of the board is for this program as long as this file is open.
    _lock: Option<File>,
    /// The thread that runs the core polls it all the time, and did not take its CPU yet.
    takes_cpu: bool,
    /// The clocks of the programs before this one.
    clocks_before: u64,
}

impl Core {
    /// Checks that the PL has this design, with the same version of the register map.
    /// `lock` is that of the board.
    pub(crate) fn new(
        mut regs: Box<dyn Regs + Send>,
        design: &'static Design,
        lock: Option<File>,
    ) -> Result<Self, String> {
        for (name, (register, want)) in [("ID", design.id), ("VERSION", design.version)] {
            let v = regs.read32(register.offset);
            if let Some(f) = regs.fault() {
                return Err(f);
            }
            if v != want {
                return Err(format!("{name} of the PL is {v:08X}, expected {want:08X}"));
            }
        }
        Ok(Core {
            regs,
            design,
            takes_cpu: lock.is_some(),
            _lock: lock,
            clocks_before: 0,
        })
    }

    pub fn read(&mut self, r: Reg) -> u32 {
        self.regs.read32(r.offset)
    }

    pub fn write(&mut self, r: Reg, v: u32) {
        self.regs.write32(r.offset, v);
    }

    /// An error if an access failed since the start.
    pub fn check(&self) -> Result<(), String> {
        self.regs.fault().map_or(Ok(()), Err)
    }

    /// The thread that runs the core calls it before each run. The first call gives it the CPU of
    /// the board that Linux keeps free. Without one, the program only has less time if the board
    /// has other work.
    pub fn take_cpu(&mut self) {
        if std::mem::take(&mut self.takes_cpu) {
            let _ = mmio::take_isolated_cpu();
        }
    }

    /// A counter of 64 bits. The read of the low half keeps the high one.
    pub fn counter(&mut self, [low, high]: [Reg; 2]) -> u64 {
        u64::from(self.read(low)) | u64::from(self.read(high)) << 32
    }

    /// The counters of the PL go on from the program before this one. Only while the core is
    /// stopped.
    pub fn restart_clocks(&mut self) {
        self.clocks_before = self.counter(self.design.clocks);
    }

    /// The clocks in which the core ran.
    pub fn clocks(&mut self) -> u64 {
        self.counter(self.design.clocks) - self.clocks_before
    }

    /// The words of the trace, the last one at the end.
    pub fn trace(&mut self) -> Vec<u32> {
        let mut v = vec![0; self.design.trace.depth];
        self.regs.read_many(self.design.trace.offset, &mut v);
        let at = self.read(self.design.trace_position) as usize % v.len();
        v.rotate_left(at);
        v
    }

    /// The brightness of the first lamps of the front panel, from 0 to 255.
    pub fn brightness(&mut self, lamps: &mut [u8]) {
        let mut v = vec![0; lamps.len().min(self.design.lamps.depth)];
        self.regs.read_many(self.design.lamps.offset, &mut v);
        for (lamp, v) in lamps.iter_mut().zip(v) {
            *lamp = v as u8;
        }
    }
}

/// The accesses by offset, for the memories of a design.
impl Deref for Core {
    type Target = dyn Regs + Send;
    fn deref(&self) -> &Self::Target {
        &*self.regs
    }
}

impl DerefMut for Core {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut *self.regs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mem;

    const fn reg(offset: usize) -> Reg {
        Reg { offset, reset: 0 }
    }

    static DESIGN: Design = Design {
        window: 0x100,
        base: 0,
        size: 0,
        id: (reg(0), 0x1234),
        version: (reg(4), 7),
        clocks: [reg(8), reg(12)],
        trace: Mem {
            offset: 0x20,
            depth: 4,
        },
        trace_position: reg(16),
        lamps: Mem {
            offset: 0x40,
            depth: 4,
        },
    };

    struct Words(Vec<u32>);

    impl Regs for Words {
        fn read32(&mut self, off: usize) -> u32 {
            self.0[off / 4]
        }
        fn write32(&mut self, off: usize, value: u32) {
            self.0[off / 4] = value;
        }
    }

    fn core(change: impl FnOnce(&mut [u32])) -> Result<Core, String> {
        let mut words = vec![0; 64];
        (words[0], words[1]) = (0x1234, 7);
        change(&mut words);
        Core::new(Box::new(Words(words)), &DESIGN, None)
    }

    #[test]
    fn another_design_or_version_is_an_error() {
        assert!(core(|_| ()).is_ok());
        let error = |n: usize| core(|w| w[n] = 9).err().unwrap();
        assert_eq!(error(0), "ID of the PL is 00000009, expected 00001234");
        assert_eq!(error(1), "VERSION of the PL is 00000009, expected 00000007");
    }

    #[test]
    fn the_clocks_start_again() {
        let mut c = core(|w| (w[2], w[3]) = (u32::MAX, 1)).unwrap();
        assert_eq!(c.clocks(), 0x1_FFFF_FFFF);
        c.restart_clocks();
        assert_eq!(c.clocks(), 0);
        c.write(reg(8), 2);
        c.write(reg(12), 2);
        assert_eq!(c.clocks(), 3);
    }

    // The position is that of the next word, so the word there is the oldest one.
    #[test]
    fn the_trace_ends_with_the_last_word() {
        let mut c = core(|w| {
            w[8..12].copy_from_slice(&[50, 20, 30, 40]);
            w[4] = 1;
        })
        .unwrap();
        assert_eq!(c.trace(), [20, 30, 40, 50]);
    }

    #[test]
    fn some_lamps() {
        let mut c = core(|w| w[16..20].copy_from_slice(&[1, 255, 3, 4])).unwrap();
        let mut lamps = [0; 3];
        c.brightness(&mut lamps);
        assert_eq!(lamps, [1, 255, 3]);
    }
}
