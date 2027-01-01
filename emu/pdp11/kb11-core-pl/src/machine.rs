//! The machine with the core in the PL.
//!
//! `kb11-machine` has the state of the machine. While the core runs, the registers of the
//! processor and the pages are in the core. After a stop, the PS reads them only if it needs
//! them: [`Machine::sync`]. The devices and the time are always complete.

use std::ops::{Deref, DerefMut, RangeInclusive};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kb11_core_soft::{Bus, IO_PAGE};
use kb11_machine::devregs::QUIET;
use kb11_machine::{Changed, Observed, Observer, State, Time, Unibus};
use plio::Regs;
use plio::mmio::barrier;
use plio::place::{self, Place};

use crate::place::{DESIGN, Mapped};
use crate::regmap::core as map;
use crate::state::{
    self, FIXED, FLOATING, NEW_PAGES, ONLY_WRITTEN, PAGES, PDR_W, PS_AND_PC, Page, WRITTEN,
};

/// An error of the core or of its model. The state of the machine is not complete.
pub type Fault = String;
type R<T> = Result<T, Fault>;

/// What the PS did for the core.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// The starts of the core.
    pub starts: u64,
    /// The instructions in the logic.
    pub logic: u64,
    /// The accesses to registers and the interrupts that waited for the PS.
    pub accesses: u64,
    /// The writes to registers that did not wait.
    pub posted: u64,
    /// The instructions that the logic does not have.
    pub alone: u64,
    /// The runs that [`Machine::step_idle`] ended early.
    pub stopped: u64,
}

/// For a run that no other thread ends.
static NEVER: AtomicBool = AtomicBool::new(false);
const RESET: u16 = 5;
/// MMR0. The core does the plain writes itself, and tells them later.
const MMR0: u32 = 0o17_777_572;
/// The bits of MMR0 for an abort, a trap and the maintenance mode: the core leaves them to the PS.
pub const NOT_PLAIN: u16 = 0o170400;
/// The switch register and the display register of the processor.
const SWITCHES: u32 = 0o17_777_570;
/// An access of the core that does not have an answer is an error after this time.
const PATIENCE: Duration = Duration::from_secs(2);
/// The most clocks of one command to a model, and the clocks without an instruction after
/// which a model does not work.
const CLOCKS: u64 = 1 << 20;
/// The most instructions of one start: the registers have this number of bits for them.
const LONGEST: Time = map::limit::INSTRUCTIONS.mask() as Time;
/// The most idle time of one step, if no device has an event: the time of a WAIT has no other end.
const REST: Time = 200_000;
/// The pauses between two looks for a loop that only waits. A look does up to 512 instructions
/// on the PS, which can take 1 ms, and the core does about 60 000 in this time.
const LOOK_PAUSES: RangeInclusive<Time> = 1 << 16..=1 << 24;

/// Bits of a word of CELLS.
const CELL_READ: u32 = 1 << 16;
const CELL_POST: u32 = 1 << 17;

/// What the PS gives to the front panel. The core shows its own state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Panel {
    /// The positions of the two rotary switches, in the order of their lamps.
    pub address_select: usize,
    pub data_select: usize,
    /// For a processor that is halted or waits: the lamps before those of the devices, bit n for
    /// lamp n. The next start of the core ends this.
    pub held: Option<u128>,
    /// The registers PANEL_DEVICES and PANEL_MIPS.
    pub devices: u32,
    pub mips: u32,
}

pub struct Machine {
    m: kb11_machine::Machine,
    regs: Box<dyn Regs + Send>,
    /// The state that the core has, as far as the PS knows: the registers, the floating point, and the pages with their
    /// bit W.
    registers: state::Registers,
    floating: state::Floating,
    pages: [Page; 64],
    /// The bits W of `pages`, as in the words [`WRITTEN`].
    written: u64,
    /// The core has the state of the processor, and `m` an old one. Most instructions that the
    /// PS does need no floating point, so this part of the state stays longer in the core.
    away: bool,
    floating_away: bool,
    /// The last value of STATUS after a stop.
    status: u32,
    /// The words of CELLS for [`QUIET`], and that for the switches.
    cells: [u32; QUIET.len()],
    switches: u32,
    /// The answers for the instruction that the core does now, and its number since the start.
    answers: Vec<Answer>,
    answers_for: u32,
    /// The last values of the registers of the panel: PANEL, the three of PANEL_HOLD, PANEL_DEVICES
    /// and PANEL_MIPS.
    panel: [u32; 6],
    pub counts: Counts,
    clocks_at_start: (u64, u64),
    marks: Marks,
    /// For a test with a model: the next run gets a STOP after this number of clocks.
    pub stop_after: Option<u64>,
    /// The core got a STOP in this run.
    stopping: bool,
    /// The thread that runs the core polls it all the time. It takes a CPU of the board that Linux keeps free.
    takes_cpu: bool,
}

/// The number of instructions since the start of the core, from STATUS and DATA.
fn done(status: u32, data: u32) -> u32 {
    map::status::DONE_HIGH.get(status) << map::data::DONE.width | map::data::DONE.get(data)
}

/// The places at which the core stops for a debugger. The PS then does the instruction, and decides if the program stops
/// there (docs/pdp11/core.md, "The stops of a debugger").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    /// The addresses of instructions, in each mode and overlay.
    pub breaks: [Option<u16>; BREAKS.len()],
    pub watches: [Option<Watch>; WATCHES.len()],
}

/// The physical address of a word, and the references that count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watch {
    pub address: u32,
    pub read: bool,
    pub write: bool,
}

const BREAKS: [plio::Reg; 4] = [map::BREAK0, map::BREAK1, map::BREAK2, map::BREAK3];
const WATCHES: [plio::Reg; 2] = [map::WATCH0, map::WATCH1];

impl Marks {
    fn words(&self) -> impl Iterator<Item = (plio::Reg, u32)> {
        let breaks = self
            .breaks
            .map(|pc| pc.map_or(0, |pc| u32::from(pc & !1) | map::break0::ON.mask()));
        let watches = self.watches.map(|w| {
            w.map_or(0, |w| {
                let word = w.address >> 1 << map::watch0::ADDRESS.lsb;
                word | u32::from(w.read) << map::watch0::READ.lsb
                    | u32::from(w.write) << map::watch0::WRITE.lsb
            })
        });
        BREAKS
            .into_iter()
            .zip(breaks)
            .chain(WATCHES.into_iter().zip(watches))
    }
}

/// An access of the core: the address, true for a write, and the word of a read.
type Answer = (u32, bool, u16);

/// The front panel stays on the screen without this program: its lamps go out.
impl Drop for Machine {
    fn drop(&mut self) {
        self.set_panel(Panel {
            held: Some(0),
            ..Panel::default()
        });
    }
}

impl Deref for Machine {
    type Target = kb11_machine::Machine;
    fn deref(&self) -> &Self::Target {
        &self.m
    }
}

impl DerefMut for Machine {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.m
    }
}

/// The interrupt before an instruction for the PS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Vector {
    /// The core did it.
    Done,
    /// The PS does it, with this vector.
    Waits(u16),
}

/// The bus for an instruction that the core began: the accesses with an answer do not happen
/// again.
struct Again<'a> {
    bus: &'a mut Unibus,
    answers: std::slice::Iter<'a, Answer>,
}

impl Again<'_> {
    fn answer(&mut self, address: u32, write: bool) -> Option<u16> {
        let next = self.answers.as_slice().first()?;
        let same = next.0 == address & !1 && next.1 == write;
        same.then(|| self.answers.next().map(|a| a.2)).flatten()
    }
}

impl Bus for Again<'_> {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.answer(address, false)
            .or_else(|| self.bus.read(address))
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        match self.answer(address, true) {
            Some(_) => Some(()),
            None => self.bus.write(address, word),
        }
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        match self.answer(address, true) {
            Some(_) => Some(()),
            None => self.bus.write_byte(address, byte),
        }
    }

    fn request(&self) -> u8 {
        self.bus.request()
    }

    fn acknowledge(&mut self, level: u8) -> u16 {
        self.bus.acknowledge(level)
    }

    fn reset(&mut self) {
        self.bus.reset();
    }

    fn unibus_map(&mut self, on: bool) {
        self.bus.unibus_map(on);
    }
}

impl Machine {
    /// The core of the board, for a machine that did not run.
    pub fn on_board(m: kb11_machine::Machine) -> R<Machine> {
        let p = place::on_board(&DESIGN, m.bus.memory.bytes())?;
        let mut m = Machine::new(m, p)?;
        m.takes_cpu = true;
        Ok(m)
    }

    /// The Verilator model `program`.
    pub fn on_model(m: kb11_machine::Machine, program: &Path) -> R<Machine> {
        // The model takes words of 64 bits.
        let bytes = m.bus.memory.bytes().next_multiple_of(4096);
        let p = place::on_model(&DESIGN, program, bytes)?;
        Machine::new(m, p)
    }

    fn new(mut m: kb11_machine::Machine, p: Place) -> R<Machine> {
        let mut regs = p.regs;
        for (name, reg, want) in [
            ("ID", map::ID, map::ID_VALUE),
            ("VERSION", map::VERSION, map::VERSION_VALUE),
        ] {
            let v = regs.read32(reg.offset);
            if v != want {
                return Err(format!("{name} of the PL is {v:08X}, expected {want:08X}"));
            }
        }
        // Whatever ran before: stop it. Its caches are empty after it.
        regs.write32(map::CTRL.offset, map::ctrl::RESET.mask());
        m.bus.memory.move_to(Box::new(Mapped {
            map: p.memory,
            _lock: p.lock,
        }));
        m.set_look_pauses(LOOK_PAUSES);
        let mut m = Machine {
            m,
            regs,
            registers: [!0; _],
            floating: [!0; _],
            pages: [(!0, !0); _],
            written: !0,
            away: false,
            floating_away: false,
            status: 0,
            cells: [0; _],
            switches: 0,
            answers: Vec::new(),
            answers_for: 0,
            // No value of the registers, so the first call writes all.
            panel: [!0; 6],
            counts: Counts::default(),
            clocks_at_start: (0, 0),
            marks: Marks::default(),
            stop_after: None,
            stopping: false,
            takes_cpu: false,
        };
        for (register, word) in Marks::default().words() {
            m.write(register, word);
        }
        m.set_panel(Panel {
            held: Some(0),
            ..Panel::default()
        });
        m.write(map::IRQ_EN, 1);
        m.write(map::GUEST_BASE, map::HP_BASE);
        for n in 0..map::CELLS.depth {
            m.regs.write32(map::CELLS.offset + 4 * n, 0);
        }
        m.write_cell(MMR0, CELL_POST);
        for n in FIXED {
            m.write_state(PAGES + n, state::fixed_page(n));
        }
        // The counters go on from the program before this one.
        m.clocks_at_start = m.clocks();
        match m.regs.fault() {
            Some(f) => Err(f),
            None => Ok(m),
        }
    }

    // ---- The registers ---------------------------------------------------------------

    fn read(&mut self, r: plio::Reg) -> u32 {
        self.regs.read32(r.offset)
    }

    fn write(&mut self, r: plio::Reg, v: u32) {
        self.regs.write32(r.offset, v);
    }

    fn read_state<const N: usize>(&mut self, first: usize) -> [u32; N] {
        let mut words = [0; N];
        let at = map::STATE.offset + 4 * first;
        self.regs.read_many(at, &mut words);
        words
    }

    fn write_state(&mut self, n: usize, word: u32) {
        self.regs.write32(map::STATE.offset + 4 * n, word);
    }

    /// Waits until the core stops or has an access. Returns STATUS and DATA: the board reads them with one
    /// access.
    fn wait(&mut self, waiting: &AtomicBool) -> R<(u32, u32)> {
        const {
            assert!(
                map::DATA.offset == map::STATUS.offset + 4 && map::STATUS.offset.is_multiple_of(8)
            )
        };
        let mut last = None;
        // The clock of the host takes more time than a register.
        let mut since = None;
        let mut polls = 0_u32;
        loop {
            let clocks = self.stop_after.unwrap_or(CLOCKS);
            let model = self.regs.clock_until_stop(clocks);
            let (s, data) = match model {
                Some(s) => (s, None),
                None => {
                    let mut two = [0; 2];
                    self.regs.read_many(map::STATUS.offset, &mut two);
                    (two[0], Some(two[1]))
                }
            };
            if map::status::BUS_ERROR.get(s) != 0 {
                return Err("the memory port of the core gave an error".into());
            }
            if map::status::STATE.get(s) != map::status::state::RUNS {
                return Ok((s, data.unwrap_or_else(|| self.read(map::DATA))));
            }
            if let Some(f) = self.regs.fault() {
                return Err(f);
            }
            let test = model.is_some() && self.stop_after.take().is_some();
            if !self.stopping && (test || waiting.load(Ordering::Relaxed)) {
                self.write(map::CTRL, map::ctrl::STOP.mask());
                self.stopping = true;
            }
            polls = polls.wrapping_add(1);
            if model.is_none() && !polls.is_multiple_of(4096) {
                continue;
            }
            // Each instruction has an end.
            let now = Some(data.unwrap_or_else(|| self.read(map::DATA)));
            if now != last {
                (last, since) = (now, Some(Instant::now()));
            } else if model.is_some() || since.is_some_and(|s| s.elapsed() > PATIENCE) {
                let trace = self.trace();
                return Err(format!("the core does not go on, STATUS {s:08x}; {trace}"));
            }
        }
    }

    // ---- The front panel -------------------------------------------------------------

    /// Shows this on the front panel, with the display register.
    pub fn set_panel(&mut self, p: Panel) {
        use map::panel as f;
        let [_, low, high, more, ..] = self.panel;
        let held = match p.held {
            Some(v) => [v as u32, (v >> 32) as u32, (v >> 64) as u32],
            None => [low, high, more],
        };
        let v = u32::from(p.held.is_some()) << f::HOLD.lsb
            | (p.address_select as u32) << f::ADDRESS_SELECT.lsb
            | (p.data_select as u32) << f::DATA_SELECT.lsb
            | u32::from(self.m.cpu.display) << f::DISPLAY.lsb;
        // The lamps that are held come before HOLD.
        let new = [v, held[0], held[1], held[2], p.devices, p.mips];
        let old = std::mem::replace(&mut self.panel, new);
        for (n, register) in [
            (1, map::PANEL_HOLD_LO),
            (2, map::PANEL_HOLD_HI),
            (3, map::PANEL_HOLD_MORE),
            (4, map::PANEL_DEVICES),
            (5, map::PANEL_MIPS),
            (0, map::PANEL),
        ] {
            if new[n] != old[n] {
                self.write(register, new[n]);
            }
        }
    }

    /// The brightness of the first lamps of the front panel, from 0 to 255.
    pub fn brightness(&mut self, lamps: &mut [u8]) {
        let mut v = [0; map::PANEL_LAMPS.depth];
        let v = &mut v[..lamps.len()];
        self.regs.read_many(map::PANEL_LAMPS.offset, v);
        for (b, v) in lamps.iter_mut().zip(v) {
            *b = *v as u8;
        }
    }

    // ---- The state -------------------------------------------------------------------

    /// Gives `kb11-machine` the complete state. The caller can then read and change the
    /// machine.
    pub fn sync(&mut self) {
        self.sync_processor();
        self.sync_floating();
    }

    fn sync_floating(&mut self) {
        if std::mem::take(&mut self.floating_away) {
            self.floating = self.read_state(FLOATING);
            state::put_floating(&mut self.m.cpu, &self.floating);
        }
    }

    fn sync_processor(&mut self) {
        if !std::mem::take(&mut self.away) {
            return;
        }
        let mut state: state::Registers = self.read_state(0);
        state[ONLY_WRITTEN].copy_from_slice(&self.registers[ONLY_WRITTEN]);
        self.registers = state;
        let two = |n: usize| u64::from(state[n + 1]) << 32 | u64::from(state[n]);
        let hold = map::status::SPL.get(self.status) != 0;
        state::put_registers(&mut self.m.cpu, &state, hold);
        // The program changed registers of pages, or the bit W of others.
        for n in ones(two(NEW_PAGES)) {
            let [word] = self.read_state(PAGES + n);
            self.set_page(n, state::halves(word));
            self.m.cpu.set_page(n, self.pages[n]);
        }
        // The core also changes the bits of `FIXED`, and the processor has no place for them.
        let fixed = 0xFFFF << FIXED.start;
        self.written = self.written & !fixed | two(WRITTEN) & fixed;
        for n in ones(two(WRITTEN) ^ self.written) {
            let (address, descriptor) = self.pages[n];
            self.set_page(n, (address, descriptor ^ PDR_W));
            self.m.cpu.set_page(n, self.pages[n]);
        }
    }

    /// Notes the registers of a page that the core has.
    fn set_page(&mut self, n: usize, page: Page) {
        self.pages[n] = page;
        self.written = self.written & !(1 << n) | u64::from(page.1 & PDR_W != 0) << n;
    }

    /// Gives the core what changed since its last stop.
    fn push(&mut self) {
        if !self.away {
            self.push_pages();
            let mut new = state::registers(&self.m.cpu, self.m.bus.memory.bytes());
            new[WRITTEN] = self.written as u32;
            new[WRITTEN + 1] = (self.written >> 32) as u32;
            for (n, &word) in new.iter().enumerate() {
                // The write of the PC also tells the core that the last instruction was not SPL.
                if word != self.registers[n] || n == PS_AND_PC {
                    self.write_state(n, word);
                }
            }
            self.registers = new;
        }
        if !self.floating_away {
            let new = state::floating(&self.m.cpu);
            for (n, &word) in new.iter().enumerate() {
                if word != self.floating[n] {
                    self.write_state(FLOATING + n, word);
                }
            }
            self.floating = new;
        }
        self.push_devices();
    }

    fn push_pages(&mut self) {
        for n in ones(self.m.cpu.take_changed_pages()) {
            let (new, old) = (self.m.cpu.pages()[n], self.pages[n]);
            if !FIXED.contains(&n) && (new.0 != old.0 || (new.1 ^ old.1) & !PDR_W != 0) {
                self.write_state(PAGES + n, state::two(new.0, new.1));
            }
            self.set_page(n, new);
        }
    }

    /// The lines of the memory and the registers of the devices that changed.
    fn push_devices(&mut self) {
        let (cells, regs) = (&mut self.cells, &mut self.regs);
        for (line, count) in self.m.bus.memory.take_lines() {
            for v in forgets(line, count) {
                regs.write32(map::FORGET.offset, v);
            }
        }
        self.m.bus.changed_cells(|n, cell| {
            // Without `plain`, the word after a write is not that of the write. So a read waits for
            // the PS, until the word is here again.
            let new = match cell.word {
                Some(w) if !cell.posts || cell.plain => {
                    let post = if cell.plain { CELL_POST } else { 0 };
                    CELL_READ | post | u32::from(w)
                }
                _ if cell.posts => CELL_POST,
                _ => 0,
            };
            if std::mem::replace(&mut cells[n], new) != new {
                regs.write32(cell_at(QUIET[n].0), new);
            }
        });
        let switches = CELL_READ | u32::from(self.m.cpu.switches);
        if std::mem::replace(&mut self.switches, switches) != switches {
            self.write_cell(SWITCHES, switches);
        }
    }

    fn write_cell(&mut self, address: u32, word: u32) {
        self.regs.write32(cell_at(address), word);
    }

    /// Does the writes that did not wait.
    fn take_posted(&mut self, status: u32) {
        if map::status::POSTED.get(status) == 0 {
            return;
        }
        let mut more = true;
        while more {
            let v = self.read(map::POSTED);
            more = map::posted::MORE.get(v) != 0;
            self.counts.posted += 1;
            let address = IO_PAGE + 2 * map::posted::PLACE.get(v);
            let word = map::posted::WORD.get(v) as u16;
            if address == MMR0 {
                self.write_mmr0(word);
                continue;
            }
            let bytes = map::posted::BYTES.get(v);
            write(&mut self.m.bus, address, word, bytes);
            // The logic did the write in its copy too, if a read does not wait.
            if let Some(n) = Changed::entry(address)
                && self.cells[n] & CELL_READ != 0
            {
                let mask = [0, 0xFF, 0xFF00, 0xFFFF][bytes as usize & 3];
                self.cells[n] = self.cells[n] & !mask | u32::from(word) & mask;
            }
        }
    }

    /// The core made this plain write of MMR0, or does it with the answer.
    fn write_mmr0(&mut self, word: u16) {
        let kb11_machine::Machine { cpu, bus, .. } = &mut self.m;
        cpu.access(bus, MMR0, Some(word));
        self.registers[state::MMR] = state::registers(cpu, bus.memory.bytes())[state::MMR];
    }

    // ---- The run ---------------------------------------------------------------------

    /// As `kb11_machine::Machine::step_idle`: does instructions up to the time `until`, and
    /// returns after one that printed. The second value is the time in which the program only
    /// waited.
    ///
    /// The machine is complete after it only for the devices, the time and the memory.
    /// [`Machine::sync`] completes it.
    ///
    /// It also ends if another thread sets `waiting`: the core stops after its next instruction.
    pub fn step_idle(&mut self, until: Time, waiting: &AtomicBool) -> R<(State, Time)> {
        if std::mem::take(&mut self.takes_cpu) {
            // Without it the program only has less time if the board has other work.
            let _ = plio::mmio::take_isolated_cpu();
        }
        let printed = self.m.bus.console.output.len();
        let mut waited = 0;
        while self.m.time() < until
            && self.m.bus.console.output.len() == printed
            && !waiting.load(Ordering::Relaxed)
        {
            if self.m.look_is_due(until) {
                self.sync();
            }
            if !self.away && (!self.m.cpu.core_can() || self.m.look_is_due(until)) {
                self.sync_floating();
                self.counts.alone += 1;
                // The core can go on after the first instruction that leaves it the rest.
                if self.m.cpu.state() == State::Run && !self.m.cpu.core_can() {
                    if self.m.step(until) == State::Halt {
                        return Ok((State::Halt, waited));
                    }
                    continue;
                }
                let (state, time) = self.m.step_idle(until.min(self.m.time() + REST));
                waited += time;
                // Only an input or a tick goes on with a program that waits.
                if state == State::Halt || self.m.idle() {
                    return Ok((state, waited));
                }
                continue;
            }
            // Up to the next look for a loop. If that one only waits for an event, up to the event.
            let (now, look) = (self.m.time(), self.m.next_look());
            let event = self.m.bus.quiet().max(now).saturating_add(1);
            let end = if look > now { look } else { event };
            self.run(until.min(end), waiting)?;
            if self.state() == State::Halt {
                break;
            }
        }
        Ok((self.state(), waited))
    }

    /// The core itself stops at each instruction that changes this state.
    fn state(&self) -> State {
        if self.away {
            State::Run
        } else {
            self.m.cpu.state()
        }
    }

    /// Does one instruction.
    pub fn step(&mut self) -> R<State> {
        let until = self.m.time() + 1;
        if !self.away && !self.m.cpu.core_can() {
            self.counts.alone += 1;
            self.sync_floating();
            return Ok(self.m.step(until));
        }
        self.run(until, &NEVER)?;
        Ok(self.state())
    }

    /// The places for a debugger from now on.
    pub fn set_marks(&mut self, marks: Marks) {
        if marks == self.marks {
            return;
        }
        let old = std::mem::replace(&mut self.marks, marks);
        for ((register, word), (_, old)) in marks.words().zip(old.words()) {
            if word != old {
                self.write(register, word);
            }
        }
    }

    /// As `kb11_machine::Machine::step_observed`, for one instruction or for many. The observer sees the instructions and
    /// the interrupts that the PS does. These are all with a place of [`Machine::set_marks`].
    pub fn step_observed(
        &mut self,
        until: Time,
        split: &mut bool,
        observer: &mut impl Observer,
    ) -> R<Option<State>> {
        // The observer needs the state also before the core starts. So the PS does an instruction with a place at once.
        self.sync_processor();
        let pc = self.m.cpu.registers()[7];
        // A device can write a marked word before the next instruction, and only the PS sees that.
        let device = self.marks.watches.iter().flatten().any(|w| w.write)
            && self.m.bus.quiet() <= self.m.time();
        if *split || device || !self.m.cpu.core_can() || self.marks.breaks.contains(&Some(pc)) {
            self.sync_floating();
            self.counts.alone += 1;
            return Ok(self.m.step_observed(until, split, observer));
        }
        let Some((begun, vector)) = self.go(until, &NEVER)? else {
            return Ok(Some(self.state()));
        };
        self.sync_floating();
        self.counts.alone += 1;
        let kb11_machine::Machine { cpu, bus, .. } = &mut self.m;
        // The core did an interrupt, and this is the first instruction of its handler. Or an event came with it.
        let mut started = begun || vector.is_some();
        if !started && !cpu.trap_waits(bus) && observer.before(cpu, &bus.memory, bus.now()) {
            return Ok(None);
        }
        observer.starts(cpu);
        if !begun {
            bus.advance(1);
        }
        if let Some(Vector::Waits(vector)) = vector {
            cpu.interrupt(&mut Observed { bus, observer }, vector);
        }
        let place = (cpu.registers(), cpu.ps());
        if !cpu.service(&mut Observed { bus, observer }) {
            return Ok(Some(cpu.state()));
        }
        started |= place != (cpu.registers(), cpu.ps());
        if started && observer.before(cpu, &bus.memory, bus.now()) {
            *split = true;
            return Ok(None);
        }
        observer.executes(cpu, &bus.memory);
        let answers = std::mem::take(&mut self.answers);
        let mut bus = Again {
            bus,
            answers: answers.iter(),
        };
        cpu.execute(&mut Observed {
            bus: &mut bus,
            observer,
        });
        Ok(Some(cpu.state()))
    }

    /// Runs the core up to the next event of a device, but not after the time `until`. If it
    /// stops for the PS, the PS does that instruction too.
    fn run(&mut self, until: Time, waiting: &AtomicBool) -> R<()> {
        let Some((begun, vector)) = self.go(until, waiting)? else {
            return Ok(());
        };
        // If the PS does the interrupt, the next instruction is another one.
        let waits = match vector {
            Some(Vector::Waits(vector)) => Some(vector),
            _ => None,
        };
        if waits.is_some() || self.floating_is_next() {
            self.sync_floating();
        }
        self.counts.alone += 1;
        if !begun {
            self.m.bus.advance(1);
        }
        let kb11_machine::Machine { cpu, bus, .. } = &mut self.m;
        match waits {
            Some(vector) => {
                cpu.step_after_interrupt(bus, vector);
            }
            None => {
                let answers = self.answers.iter();
                cpu.step(&mut Again { bus, answers });
            }
        }
        Ok(())
    }

    /// Runs the core. `Some` says that the next instruction is for the PS, with true if the time of it began, and the
    /// interrupt before it.
    fn go(&mut self, until: Time, waiting: &AtomicBool) -> R<Option<(bool, Option<Vector>)>> {
        let start = self.m.time();
        self.answers.clear();
        // The events of the next instruction come before it.
        let mut begun = self.m.bus.quiet() <= start;
        if begun {
            self.m.bus.advance(1);
        }
        self.push();
        let end = until.min(self.m.bus.quiet()).min(start + LONGEST);
        let mut limit = (end.max(start + 1) - start) as u32;
        barrier();
        let level = u32::from(self.m.cpu.request(&self.m.bus)) << map::ctrl::LEVEL.lsb;
        let most = limit << map::ctrl::LIMIT.lsb;
        self.write(map::CTRL, map::ctrl::RUN.mask() | level | most);
        self.panel[0] &= !map::panel::HOLD.mask();
        self.counts.starts += 1;
        self.stopping = false;
        let mut vector = None;
        let (s, data) = loop {
            let (s, data) = self.wait(waiting)?;
            barrier();
            if map::status::STATE.get(s) != map::status::state::ACCESS {
                break (s, data);
            }
            self.access(start, &mut limit, s, data, &mut vector);
        };
        self.status = s;
        (self.away, self.floating_away) = (true, true);
        let done = done(s, data);
        if let Some(f) = self.regs.fault() {
            return Err(f);
        }
        if done > limit {
            return Err(format!("{done} instructions, and the limit is {limit}"));
        }
        self.counts.logic += u64::from(done);
        self.take_posted(s);
        // An access set the time of its instruction.
        begun &= done == 0;
        self.m
            .bus
            .set_time(start + Time::from(done) + Time::from(begun));
        if map::status::STATE.get(s) == map::status::state::LIMIT {
            let early = done < limit;
            self.counts.stopped += u64::from(early);
            return match early && !(self.stopping && done != 0) {
                false => Ok(None),
                true => Err(format!("a stop after {done} of {limit} instructions")),
            };
        }
        self.sync_processor();
        if self.answers_for != done {
            self.answers.clear();
        }
        let interrupt = map::status::STATE.get(s) == map::status::state::INTERRUPT;
        let vector = match interrupt {
            true => vector.map(|v| Vector::Waits(v.1)),
            false => vector.filter(|v| v.0 == done).map(|_| Vector::Done),
        };
        Ok(Some((begun, vector)))
    }

    /// The next instruction can use the state of the floating point. RESET clears the FPS.
    fn floating_is_next(&self) -> bool {
        let next = self.m.cpu.next_address();
        let word = next.and_then(|a| self.m.bus.memory.read(a));
        word.is_none_or(|w| w >> 12 == 0o17 || w == RESET)
    }

    /// The access that waits, with STATUS and DATA. `start` is the time of the start of the core.
    fn access(
        &mut self,
        start: Time,
        limit: &mut u32,
        s: u32,
        data: u32,
        vector: &mut Option<(u32, u16)>,
    ) {
        use map::status as st;
        self.counts.accesses += 1;
        let done = done(s, data);
        let now = start + Time::from(done) + 1;
        self.m.bus.set_time(now);
        self.take_posted(s);
        if self.answers_for != done {
            self.answers_for = done;
            self.answers.clear();
        }
        let printed = self.m.bus.console.output.len();
        let address = IO_PAGE + st::ADDRESS.get(s);
        let answer = match st::KIND.get(s) {
            st::kind::VECTOR => {
                let level = self.m.bus.request();
                // The program takes its own request away, and until then the interrupt can come again before each
                // instruction. `kb11-core-soft` has a limit for that, so it does this interrupt. The core can have done
                // one of a device just before it.
                *vector = None;
                if level > self.m.cpu.program_level() {
                    *vector = Some((done, self.m.bus.acknowledge(level)));
                }
                vector.map(|v| v.1)
            }
            st::kind::WRITE => {
                let word = map::data::WORD.get(data) as u16;
                let bytes = st::BYTES.get(s);
                if address == SWITCHES && bytes == 3 {
                    self.m.cpu.display = word;
                    Some(0)
                } else if address == MMR0 && bytes == 3 && word & NOT_PLAIN == 0 {
                    // The queue of the writes was full.
                    self.write_mmr0(word);
                    Some(0)
                } else {
                    write(&mut self.m.bus, address, word, bytes).map(|()| 0)
                }
            }
            _ => self.m.bus.read(address),
        };
        if let (Some(word), false) = (answer, st::KIND.get(s) == st::kind::VECTOR) {
            let write = st::KIND.get(s) == st::kind::WRITE;
            self.answers.push((address, write, word));
        }
        let wrote = self.m.bus.memory.has_lines();
        self.push_devices();
        // An event can come earlier than before. As `kb11-machine`, the core stops after an
        // instruction that printed, and for a debugger if the device wrote into the memory.
        let quiet = self.m.bus.quiet();
        let prints = self.m.bus.console.output.len() != printed;
        let watches = self.marks.watches.iter().flatten().any(|w| w.write);
        let stops = prints || wrote && watches;
        let end = if stops { now } else { quiet.max(now) };
        let new = (*limit).min((end - start).min(LONGEST) as u32);
        if new != *limit {
            *limit = new;
            self.write(map::LIMIT, new);
        }
        barrier();
        let level = u32::from(self.m.cpu.request(&self.m.bus)) << map::reply::LEVEL.lsb;
        self.write(
            map::REPLY,
            match answer {
                Some(word) => level | u32::from(word),
                // Nothing is there, or the register is one of the processor.
                None => level | map::reply::ERROR.mask(),
            },
        );
    }

    /// The state of the devices or of the processor changes from outside of a step.
    pub fn wake(&mut self) {
        self.sync();
        self.m.wake();
    }

    /// The PC and the PS after the last instructions in the logic, the last one at the end. One entry is for one or two
    /// instructions. Those of the PS are not here.
    pub fn last(&mut self) -> Vec<(u16, u16)> {
        let mut v = vec![0; map::TRACE.depth];
        self.regs.read_many(map::TRACE.offset, &mut v);
        let at = self.read(map::TRACE_POS) as usize % v.len();
        v.rotate_left(at);
        v.iter().map(|w| (*w as u16, (w >> 16) as u16)).collect()
    }

    /// The end of [`Machine::last`] as text.
    pub fn trace(&mut self) -> String {
        let last = self.last();
        let last = last[last.len() - 16..].iter();
        let last: Vec<_> = last
            .map(|(pc, ps)| format!("{pc:06o} ({ps:06o})"))
            .collect();
        format!("the last PCs, with the PS: {}", last.join(" "))
    }

    /// The clocks in which the core ran, and the part of them in which an access waited for the
    /// PS.
    pub fn clocks(&mut self) -> (u64, u64) {
        let mut two = |lo, hi| u64::from(self.read(lo)) | u64::from(self.read(hi)) << 32;
        let (run, wait) = (
            two(map::CLOCKS_LO, map::CLOCKS_HI),
            two(map::WAIT_CLOCKS_LO, map::WAIT_CLOCKS_HI),
        );
        let (run_0, wait_0) = self.clocks_at_start;
        (run - run_0, wait - wait_0)
    }
}

/// The offset of the word of CELLS for the register at `address`.
fn cell_at(address: u32) -> usize {
    map::CELLS.offset + 4 * ((address - IO_PAGE) as usize / 2)
}

/// The words for FORGET: these lines, in parts that fit its field. Two devices can write more than 256 KiB in one piece
/// between two starts of the core.
fn forgets(line: u32, count: u32) -> impl Iterator<Item = u32> {
    let most = map::forget::LINES.max();
    (0..count).step_by(most as usize).map(move |n| {
        let part = most.min(count - n);
        (line + n) << map::forget::LINE.lsb | part << map::forget::LINES.lsb
    })
}

/// The numbers of the bits that are on.
fn ones(mut bits: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let n = bits.trailing_zeros() as usize;
        bits &= bits.wrapping_sub(1);
        (n < 64).then_some(n)
    })
}

/// A write of some bytes of a register.
fn write(bus: &mut Unibus, address: u32, word: u16, bytes: u32) -> Option<()> {
    match bytes {
        1 => bus.write_byte(address, word as u8),
        2 => bus.write_byte(address + 1, (word >> 8) as u8),
        _ => bus.write(address, word),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each line goes out of the caches one time, also in the whole memory of 4 MiB.
    #[test]
    fn all_lines_fit_the_register() {
        for (line, count) in [
            (5, 1),
            (0, 8191),
            (0, 8192),
            (100_000, 12_032),
            (0, 1 << 17),
        ] {
            let mut next = line;
            for v in forgets(line, count) {
                assert_eq!(map::forget::LINE.get(v), next);
                assert_ne!(map::forget::LINES.get(v), 0);
                next += map::forget::LINES.get(v);
            }
            assert_eq!(next, line + count);
        }
    }
}
