//! The machine with the core in the PL.
//!
//! `ks10-core-soft` has the state of the machine. While the core runs, the PC, the
//! flags, the ACs and the executive state are in the core. At a stop, the PS reads
//! only the parts that it needs: [`Machine::sync`] reads all that changed.
//!
//! `known` has the words that the core has, as far as the PS knows. A part in
//! `stale` changed in the core: for it, `known` and `ks10-core-soft` still have the
//! same old words, so [`Machine::push`] does not write it.

use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ks10_core_soft::Stop;
use ks10_core_soft::io;
use ks10_core_soft::machine::OneProc;
use ks10_machine::devregs::MARKS;
use pdp10::W36;
use plio::core::Core;
use plio::place::{Place, on_board, on_model};
use unibus_devices::cells::{Cell, Shadow, byte_mask};

use crate::cells::{address, maps, place};
use crate::place::{DESIGN, Mapped};
use crate::regmap::core as map;
use crate::state::{self, State};

/// Why the machine does not go on.
#[derive(Debug)]
pub enum Error {
    /// As `ks10-core-soft`: a halt, a stop condition of the operator.
    Stop(Stop),
    /// The core or its model does not work. The state of the machine is not
    /// complete.
    Fault(String),
}

impl From<Stop> for Error {
    fn from(s: Stop) -> Self {
        Error::Stop(s)
    }
}

type R<T> = Result<T, Error>;

fn fault<T>(text: impl Into<String>) -> R<T> {
    Err(Error::Fault(text.into()))
}

/// What the PS did for the core.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// The starts of the core.
    pub starts: u64,
    /// The instructions, interrupts and traps in the logic.
    pub logic: u64,
    /// The accesses to registers that the devices got after a run.
    pub posted: u64,
    /// The runs that ended because a device had to work after such an access.
    pub works: u64,
    /// The instructions and events that the logic does not have.
    pub on_the_ps: u64,
}

/// The parts of the state in `stale`: a bit for each AC block, then these.
const SYS: u32 = 1 << 8;
const PC: u32 = 1 << 9;
const BLOCKS: u32 = 0xFF;

/// The lines of the cache.
const LINES: u32 = 1024;
/// The instructions of the first start of the core after the idle loop of ITS.
/// The driver sees the idle loop only at a stop, and most work that ends it is
/// short, for example a tick of the clock. Each next start has twice the number.
const FIRST: u64 = 256;
/// For a run that no other thread ends.
static NEVER: AtomicBool = AtomicBool::new(false);
const _: () =
    assert!(map::cells::READ.mask() == Cell::READ && map::cells::POST.mask() == Cell::POST);
const _: () = assert!(map::cells::READ_STOPS.mask() == Cell::READ_STOPS);
const _: () = assert!(map::cells::POST_STOPS.mask() == Cell::POST_STOPS);

pub struct Machine {
    m: ks10_core_soft::Machine,
    pub core: Core,
    known: State,
    stale: u32,
    /// The page table of the core can have old entries.
    sweep: bool,
    /// APR flags that a device set while the core has the APR.
    apr: u8,
    /// The words of CELLS for [`MARKS`].
    cells: Shadow<{ MARKS.len() }>,
    pub counts: Counts,
    /// The registers PANEL and PANEL_MIPS.
    panel: (u32, u32),
    /// The most instructions of the next start, after the idle loop ([`FIRST`]).
    first: u64,
}

/// The front panel stays on the screen without this program: its lamps must
/// not say that the processor runs.
impl Drop for Machine {
    fn drop(&mut self) {
        self.set_panel(0, 0);
    }
}

impl Deref for Machine {
    type Target = ks10_core_soft::Machine;
    fn deref(&self) -> &Self::Target {
        &self.m
    }
}

impl DerefMut for Machine {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.m
    }
}

impl Machine {
    /// The core of the board.
    pub fn on_board() -> Result<Machine, String> {
        let m = ks10_core_soft::Machine::new();
        let p = on_board(&DESIGN, 8 * m.mem.len())?;
        Machine::new(m, p)
    }

    /// The Verilator model `program`.
    pub fn on_model(program: &Path) -> Result<Machine, String> {
        let m = ks10_core_soft::Machine::new();
        let p = on_model(&DESIGN, program, 8 * m.mem.len())?;
        Machine::new(m, p)
    }

    fn new(mut m: ks10_core_soft::Machine, p: Place) -> Result<Machine, String> {
        let Place { mut core, memory } = p;
        m.mem.move_to(Box::new(Mapped(memory)));
        // Whatever ran before: stop it. The memory is new, and the cache is old.
        core.write(map::CMD, map::cmd::OP.of(map::cmd::op::RESET));
        let mut m = Machine {
            known: State::of(&m),
            m,
            core,
            stale: 0,
            sweep: true,
            apr: 0,
            cells: Shadow::default(),
            counts: Counts::default(),
            panel: (0, 0),
            first: u64::MAX,
        };
        m.write(map::IRQ_EN, 1);
        m.write(map::PANEL, 0);
        m.write(map::PANEL_MIPS, 0);
        m.write(map::GUEST_BASE, map::HP_BASE);
        m.write(map::GUEST_PAGES, (m.m.mem.len() / 512) as u32);
        m.core.forget(0, LINES);
        for n in 0..map::CELLS.depth {
            m.core.write32(map::CELLS.offset + 4 * n, 0);
        }
        for address in maps() {
            m.write_cell(address, Cell::POST);
        }
        m.m.io.touch_all();
        for (k, w) in m.known.clone().words().enumerate() {
            m.write_state(k, w);
        }
        m.m.mem.take_lines();
        m.core.restart_clocks();
        m.core.check()?;
        Ok(m)
    }

    // ------------------------------------------------------- the registers
    fn read(&mut self, r: plio::Reg) -> u32 {
        self.core.read(r)
    }

    fn write(&mut self, r: plio::Reg, v: u32) {
        self.core.write(r, v);
    }

    fn write_state(&mut self, k: usize, w: W36) {
        let hi = (w.get() >> 32) as u32;
        if hi != 0 {
            self.write(map::WORD_HI, hi);
        }
        self.core.write32(map::STATE.offset + 8 * k, w.get() as u32);
    }

    /// Read the words of the state from `k` on into `known`.
    fn read_state(&mut self, k: usize, n: usize) {
        let mut v = [0; 32];
        let v = &mut v[..2 * n];
        self.core.read_many(map::STATE.offset + 8 * k, v);
        for (j, w) in v.as_chunks::<2>().0.iter().enumerate() {
            let w = u64::from(w[1]) << 32 | u64::from(w[0]);
            self.known.set(k + j, W36::wrap(w));
        }
    }

    // ----------------------------------------------------------- the state
    /// Read the executive state, if it changed in the core.
    fn sync_sys(&mut self) {
        if self.stale & SYS != 0 {
            self.stale &= !SYS;
            self.read_state(state::SYS, state::SYS_WORDS);
            self.known.put_sys(&mut self.m);
        }
        self.m.apr.flags |= std::mem::take(&mut self.apr);
    }

    fn sync_pc(&mut self) {
        if self.stale & PC != 0 {
            self.stale &= !PC;
            let v = self.read(map::PC_FLAGS);
            self.known.pc = pdp10::Half::wrap(map::pc_flags::PC.get(v).into());
            self.known.flags = map::pc_flags::FLAGS.get(v) << 5;
            self.known.put_pc(&mut self.m);
        }
    }

    /// Give `ks10-core-soft` the complete state. The caller can then read and
    /// change the machine, or go on with `ks10-core-soft`.
    pub fn sync(&mut self) {
        self.sync_pc();
        self.sync_sys();
        for b in 0..8 {
            if self.stale & 1 << b != 0 {
                self.read_state(16 * b, 16);
                self.known.put_block(&mut self.m, b);
            }
        }
        self.stale &= !BLOCKS;
        // The caller can change the page tables in memory, and the devices.
        self.sweep = true;
        self.m.io.touch_all();
    }

    /// Show the lamps of the front panel that the PS knows. `v` is the register
    /// PANEL, and `mips` the register PANEL_MIPS.
    pub fn set_panel(&mut self, v: u32, mips: u32) {
        let old = std::mem::replace(&mut self.panel, (v, mips));
        if v != old.0 {
            self.write(map::PANEL, v);
        }
        if mips != old.1 {
            self.write(map::PANEL_MIPS, mips);
        }
    }

    /// The brightness of the first lamps of the front panel, from 0 to 255.
    pub fn brightness(&mut self, lamps: &mut [u8]) {
        self.core.brightness(lamps);
    }

    /// Give the core what changed since its last stop.
    fn push(&mut self) {
        let new = State::of(&self.m);
        let old = std::mem::replace(&mut self.known, new);
        if old != self.known {
            let new: Vec<_> = self.known.words().collect();
            for (k, (o, n)) in old.words().zip(new).enumerate() {
                if o != n {
                    self.write_state(k, n);
                }
            }
        }
        if std::mem::take(&mut self.sweep) {
            self.write_state(state::SWEEP, W36::ZERO);
        }
        self.push_devices();
        let lines = self.m.mem.take_lines();
        if lines.len() >= LINES as usize / 2 {
            self.core.forget(0, LINES);
            return;
        }
        for run in lines.chunk_by(|a, b| a + 1 == *b) {
            self.core.forget(run[0], run.len() as u32);
        }
    }

    /// The registers of the devices that changed.
    fn push_devices(&mut self) {
        let now = self.m.now_ns();
        for n in self.m.io.take_changed() {
            let bits = self.m.io.cell(n, now).bits();
            if self.cells.update(n, bits) {
                self.write_cell(MARKS[n].address, bits);
            }
        }
    }

    fn write_cell(&mut self, address: u32, bits: u32) {
        if let Some(place) = place(address) {
            self.core.write32(map::CELLS.offset + 4 * place, bits);
        }
    }

    /// Give the devices the accesses of the run, at the count of its last instruction. Returns true if one of them was
    /// the reason of the stop.
    fn take_posted(&mut self, status: u32) -> bool {
        let mut works = false;
        let mut more = map::status::POSTED.get(status) != 0;
        let flags = self.m.apr.flags;
        while more {
            let mut two = [0; 2];
            self.core.read_many(map::POSTED.offset, &mut two);
            let [v, word] = two;
            more = map::posted::MORE.get(v) != 0;
            let a = address(map::posted::PLACE.get(v));
            let bytes = map::posted::BYTES.get(v);
            let mask = byte_mask(bytes);
            let write = (bytes != 0).then_some((word.into(), mask));
            io::posted(&mut self.m, a, write);
            works |= match (write, MARKS.iter().position(|m| m.address == a)) {
                (Some(_), Some(n)) => self.cells.wrote(n, word as u16, mask),
                // The page RAM of an adapter.
                (Some(_), None) => false,
                (None, _) => true,
            };
            self.counts.posted += 1;
        }
        // The core has the APR.
        self.apr |= self.m.apr.flags & !flags;
        self.m.apr.flags = flags;
        works
    }

    // ------------------------------------------------------------- the run
    /// The core cannot do instructions now (docs/pdp10/core.md, "PS integration").
    fn soft_only(&self) -> bool {
        let s = self.m.mem.status();
        self.m.oneproc != OneProc::Off
            || self.m.debug.brk.is_some()
            || self.m.debug.watch.is_some()
            || s.ecc_off
            || s.force != 0
    }

    /// As `ks10_core_soft::Machine::step_idle`: do instructions, at most to the
    /// count `limit`, and return after a step that printed. Returns the passes of
    /// the idle loop that were done at once.
    ///
    /// The machine is complete after it only for the count, the console, the
    /// devices, the timer and the memory. [`Machine::sync`] completes it.
    ///
    /// It also ends if another thread sets `waiting`.
    pub fn step_idle(&mut self, limit: u64, waiting: &AtomicBool) -> R<u64> {
        self.core.take_cpu();
        let mut passes = 0;
        let limit = limit.min(self.m.debug.stop_at.unwrap_or(u64::MAX));
        if self.soft_only() || limit <= self.m.count {
            self.sync();
            self.counts.on_the_ps += 1;
            return Ok(self.m.step_idle(limit)?);
        }
        while self.m.count < limit && !waiting.load(Ordering::Relaxed) {
            let printed = self.m.console.output.len();
            self.sync_pc();
            if self.m.pc.get() < 16 {
                self.sync();
                if self.m.idle() {
                    passes += self.m.step_idle(limit)?;
                    self.first = FIRST;
                    if self.m.console.output.len() != printed {
                        break;
                    }
                    continue;
                }
            }
            if self.m.plain_until().is_none() {
                self.sync_sys();
                self.m.service();
            }
            let mut until = self.m.plain_until().unwrap_or(0).min(limit);
            let prints = self.m.console.output.len() != printed;
            if prints || until <= self.m.count {
                until = self.m.count + 1;
            }
            self.go(until.min(self.m.count.saturating_add(self.first)), waiting)?;
            self.first = self.first.saturating_mul(2);
            if prints || self.soft_only() {
                break;
            }
        }
        Ok(passes)
    }

    /// One tick of the 1 ms clock of the host (`ks10_core_soft::Machine::tick`).
    pub fn tick(&mut self) -> bool {
        self.sync_pc();
        self.sync_sys();
        self.m.tick()
    }

    /// Do one instruction.
    pub fn step(&mut self) -> R<()> {
        self.step_idle(self.m.count + 1, &NEVER).map(|_| ())
    }

    /// Run the core, at most to the count `until`, before which no device has
    /// work. If it stops for the PS, do that instruction too.
    fn go(&mut self, until: u64, waiting: &AtomicBool) -> R<()> {
        self.push();
        let start = self.m.count;
        let limit = (until - start).min(map::cmd::LIMIT.max().into()) as u32;
        self.counts.starts += 1;
        let run = map::cmd::OP.of(map::cmd::op::RUN)
            | map::cmd::REQUESTS.of(self.m.io.requests().into())
            | map::cmd::LIMIT.of(limit);
        let end = self.core.run(run, waiting).map_err(Error::Fault)?;
        if self.m.mem.format_errors() != 0 {
            return fault("a word of the guest memory has a format error");
        }
        let s = end.status;
        let done = map::status::DONE.get(s);
        self.stale |= map::status::BLOCKS.get(s) | map::status::SYS.get(s) << 8 | PC;
        self.m.count = start + u64::from(done);
        self.m.pager.clear_all();
        self.counts.logic += u64::from(done);
        let works = self.take_posted(s);
        self.counts.works += u64::from(works);
        let state = map::status::STATE.get(s);
        let early = done < limit;
        let right = match state {
            map::status::state::END => !early || works || end.asked || end.endless,
            _ => early && !works,
        };
        if done > limit || !right {
            return fault(format!(
                "the core stopped after {done} instructions with STATUS {s:08x}, the limit is {limit}"
            ));
        }
        // An instruction without an end goes on for ever, also if the engine asks for a stop before the patience of
        // the driver is over. Then the PS does it, so that the time of the guest goes on.
        let stuck = early && (end.endless || end.asked && done == 0);
        if state != map::status::state::END || stuck && !works {
            self.sync();
            self.counts.on_the_ps += 1;
            self.m.step()?;
        } else if works {
            // If the machine has no more work than new requests, the executive state stays in the core.
            if self.apr != 0 || !self.m.service_requests() {
                self.m.wake();
            }
        }
        Ok(())
    }

    /// The PC words after the last instructions in the logic, the last one at the
    /// end: the left half, the PC, and true for an interrupt or a trap.
    pub fn trace(&mut self) -> Vec<(u32, u32, bool)> {
        let words = self.core.trace();
        words
            .iter()
            .map(|w| (w >> 18 << 5 & 0o777777, w & 0o777777, w >> 31 != 0))
            .collect()
    }

    /// The clocks in which the core ran.
    pub fn clocks(&mut self) -> u64 {
        self.core.clocks()
    }
}
