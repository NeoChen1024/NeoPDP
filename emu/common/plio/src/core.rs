//! A processor core in the PL: what the drivers of all machines do in the same way. The
//! instructions, the state and the devices are in the driver of the machine.

use std::fs::File;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::place::Design;
use crate::{Reg, Regs, mmio};

/// The most clocks of one command to a model.
const CLOCKS: u64 = 1 << 20;
/// The time of one clock of a core.
const CLOCK_NS: u128 = 10;

/// The end of a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct End {
    pub status: u32,
    /// The core got a STOP for another thread.
    pub asked: bool,
    /// The core got a STOP because its instruction has no end.
    pub endless: bool,
}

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
    /// After this number of clocks without a new instruction, the core gets a STOP. After the same time again, it has
    /// an error.
    pub patience: u64,
    /// For a test: a run gets one STOP after this number of clocks of a model, or of instructions on the board.
    pub stop_after: Option<u64>,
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
            patience: 20_000_000,
            stop_after: None,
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

    /// Gives the core the command `run`, and waits until it stops. It also ends the run if another thread sets
    /// `waiting`.
    pub fn run(&mut self, run: u32, waiting: &AtomicBool) -> Result<End, String> {
        let link = &self.design.link;
        mmio::barrier();
        self.write(link.command, run);
        let mut end = End::default();
        let mut last = None;
        let mut clocks = 0;
        // The clock of the host takes more time than a register.
        let mut since = Instant::now();
        let mut polls = 0_u32;
        loop {
            let step = CLOCKS.min(self.patience);
            let step = self.stop_after.map_or(step, |n| n.min(step));
            let model = self.regs.clock_until_stop(step);
            let status = model.unwrap_or_else(|| self.read(link.status));
            self.check()?;
            if link.bus_error.get(status) != 0 {
                return Err("the memory port of the core gave an error".into());
            }
            if link.state.get(status) != 0 {
                mmio::barrier();
                end.status = status;
                return Ok(end);
            }
            let done = link.done.get(status);
            // The model ran for these clocks. On the board, the number is one of instructions.
            let now = |n| model.is_some() || u64::from(done) >= n;
            let test = self.stop_after.is_some_and(now);
            if test {
                self.stop_after = None;
            }
            if !end.asked && (test || waiting.load(Ordering::Relaxed)) {
                self.write(link.command, link.stop);
                end.asked = true;
            }
            polls = polls.wrapping_add(1);
            if model.is_none() && !polls.is_multiple_of(4096) {
                continue;
            }
            if last != Some(done) {
                (last, clocks, since) = (Some(done), 0, Instant::now());
                continue;
            }
            clocks = match model {
                Some(_) => clocks + step,
                None => (since.elapsed().as_nanos() / CLOCK_NS) as u64,
            };
            if clocks >= self.patience {
                if end.endless {
                    return Err(format!("the core does not stop, STATUS {status:08x}"));
                }
                self.write(link.command, link.stop);
                end.endless = true;
                (clocks, since) = (0, Instant::now());
            }
        }
    }

    /// The PS changed `count` lines of the memory from `line` on: they go out of the caches, in parts that fit the
    /// field of their number. Two devices can write more in one piece between two runs.
    pub fn forget(&mut self, line: u32, count: u32) {
        let link = &self.design.link;
        let most = link.lines.max();
        for n in (0..count).step_by(most as usize) {
            let part = most.min(count - n);
            self.write(link.forget, link.line.of(line + n) | link.lines.of(part));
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
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::place::Link;
    use crate::{Field, Mem};

    const fn reg(offset: usize) -> Reg {
        Reg { offset, reset: 0 }
    }

    static DESIGN: Design = Design {
        window: 0x100,
        base: 0,
        size: 0,
        id: (reg(0), 0x1234),
        version: (reg(4), 7),
        link: Link {
            command: reg(0x80),
            stop: 2,
            status: reg(0x84),
            state: Field { lsb: 0, width: 2 },
            bus_error: Field { lsb: 3, width: 1 },
            done: Field { lsb: 8, width: 24 },
            forget: reg(0x88),
            line: Field { lsb: 0, width: 17 },
            lines: Field { lsb: 17, width: 13 },
        },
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

    /// A model that gives these values of STATUS, the last one again and again, and keeps the writes.
    struct Model(VecDeque<u32>, Arc<Mutex<Vec<(usize, u32)>>>);

    impl Regs for Model {
        fn read32(&mut self, off: usize) -> u32 {
            [0x1234, 7][off / 4]
        }
        fn write32(&mut self, off: usize, value: u32) {
            self.1.lock().unwrap().push((off, value));
        }
        fn clock_until_stop(&mut self, _: u64) -> Option<u32> {
            let first = self.0[0];
            if self.0.len() > 1 {
                self.0.pop_front();
            }
            Some(first)
        }
    }

    /// The end of a run with these values, and the writes.
    fn run(
        status: &[u32],
        waiting: bool,
        set: impl FnOnce(&mut Core),
    ) -> (Result<End, String>, Vec<u32>) {
        let writes = Arc::default();
        let model = Model(status.iter().copied().collect(), Arc::clone(&writes));
        let mut c = Core::new(Box::new(model), &DESIGN, None).unwrap();
        set(&mut c);
        let end = c.run(1, &AtomicBool::new(waiting));
        let commands = writes
            .lock()
            .unwrap()
            .iter()
            .map(|w| (assert_eq!(w.0, 0x80), w.1).1)
            .collect();
        (end, commands)
    }

    #[test]
    fn a_run_ends_with_its_reason() {
        let end = End {
            status: 0x501,
            ..End::default()
        };
        assert_eq!(run(&[0x100, 0x501], false, |_| ()), (Ok(end), vec![1]));
        // One STOP for the other thread, also if the core needs some time for it.
        let asked = End { asked: true, ..end };
        assert_eq!(
            run(&[0x100, 0x200, 0x501], true, |_| ()),
            (Ok(asked), vec![1, 2])
        );
        let test = |c: &mut Core| c.stop_after = Some(5);
        assert_eq!(
            run(&[0x100, 0x200, 0x501], false, test),
            (Ok(asked), vec![1, 2])
        );
        let (error, _) = run(&[0x108], false, |_| ());
        assert!(error.unwrap_err().contains("memory port"));
    }

    // The first value only starts the time, and each later one without a new instruction has all clocks of `patience`.
    #[test]
    fn an_instruction_without_an_end() {
        let hasty = |c: &mut Core| c.patience = 10;
        let end = End {
            status: 0x101,
            endless: true,
            ..End::default()
        };
        assert_eq!(
            run(&[0x100, 0x100, 0x101], false, hasty),
            (Ok(end), vec![1, 2])
        );
        // It goes on, if slowly.
        let (slow, commands) = run(&[0x100, 0x200, 0x300, 0x301], false, hasty);
        assert_eq!((slow.unwrap().endless, commands), (false, vec![1]));
        let (error, commands) = run(&[0x100], false, hasty);
        assert!(error.unwrap_err().contains("does not stop"));
        assert_eq!(commands, [1, 2]);
    }

    // Each line goes out of the caches one time, also in the whole memory of 4 MiB with lines of 32 bytes.
    #[test]
    fn all_lines_fit_the_register() {
        let link = &DESIGN.link;
        for (line, count) in [
            (5, 1),
            (0, 8191),
            (0, 8192),
            (100_000, 12_032),
            (0, 1 << 17),
        ] {
            let writes: Arc<Mutex<Vec<_>>> = Arc::default();
            let model = Model(VecDeque::new(), Arc::clone(&writes));
            let mut c = Core::new(Box::new(model), &DESIGN, None).unwrap();
            c.forget(line, count);
            let mut next = line;
            for &(register, v) in writes.lock().unwrap().iter() {
                assert_eq!((register, link.line.get(v)), (0x88, next));
                assert_ne!(link.lines.get(v), 0);
                next += link.lines.get(v);
            }
            assert_eq!(next, line + count);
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
