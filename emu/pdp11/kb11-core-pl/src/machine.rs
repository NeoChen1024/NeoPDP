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
use kb11_machine::devregs::{MARKS, memory};
use kb11_machine::{Changed, Observed, Observer, State, Time};
use plio::Regs;
use plio::mmio::barrier;
use plio::place::{self, Place};

use crate::place::{DESIGN, Mapped};
use crate::regmap::core as map;
use crate::regmap::core::state::{ACCUMULATORS, MODES, NEW_PAGES, PAGES, WRITTEN};
use crate::state::{self, FIXED, PDR_W, Page};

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
    /// The accesses to registers that the devices got after a run.
    pub posted: u64,
    /// The runs that ended because a device had to work after such an access.
    pub works: u64,
    /// The instructions that the logic does not have.
    pub alone: u64,
    /// The runs that [`Machine::step_idle`] ended early.
    pub stopped: u64,
}

/// For a run that no other thread ends.
static NEVER: AtomicBool = AtomicBool::new(false);
const RESET: u16 = 5;
/// MMR0. The core does the plain writes itself.
const MMR0: u32 = 0o17_777_572;
/// The bits of MMR0 for an abort, a trap and the maintenance mode: the core leaves them to the PS.
pub const NOT_PLAIN: u16 = 0o170400;
/// The switch register and the display register of the processor.
const SWITCHES: u32 = 0o17_777_570;
/// The requests of the program for an interrupt. A write changes the level that the core must know.
const PIRQ: u32 = 0o17_777_772;
/// A core that does not end an instruction in this time has an error.
const PATIENCE: Duration = Duration::from_secs(2);
/// The most clocks of one command to a model, and the clocks without an instruction after
/// which a model does not work.
const CLOCKS: u64 = 1 << 20;
/// The most instructions of one start: the registers have this number of bits for them.
const LONGEST: Time = map::cmd::LIMIT.max() as Time;
/// The most idle time of one step, if no device has an event: the time of a WAIT has no other end.
const REST: Time = 200_000;
/// The pauses between two looks for a loop that only waits. A look does up to 512 instructions
/// on the PS, which can take 1 ms, and the core does about 60 000 in this time.
const LOOK_PAUSES: RangeInclusive<Time> = 1 << 16..=1 << 24;

/// The bits of a word of CELLS.
const READ: u32 = map::cells::READ.mask();
const POST: u32 = map::cells::POST.mask();
const READ_STOPS: u32 = map::cells::READ_STOPS.mask();
const POST_STOPS: u32 = map::cells::POST_STOPS.mask();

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
    /// The words of CELLS for [`MARKS`], and that for the switches.
    cells: [u32; MARKS.len()],
    switches: u32,
    /// The last values of the registers of the panel: PANEL, the three of PANEL_HOLD, PANEL_DEVICES
    /// and PANEL_MIPS.
    panel: [u32; 6],
    pub counts: Counts,
    clocks_at_start: u64,
    marks: Marks,
    /// For a test: a run gets one STOP after this number of clocks of a model, or of instructions on the board.
    pub stop_after: Option<u64>,
    /// The core got a STOP in this run.
    stopping: bool,
    /// The thread that runs the core polls it all the time. It takes a CPU of the board that Linux keeps free.
    takes_cpu: bool,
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

/// The PS does what comes next.
struct Stop {
    /// The time of the instruction began: its events are done.
    begun: bool,
    /// An interrupt comes before it.
    interrupt: bool,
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
        regs.write32(map::CMD.offset, map::cmd::OP.of(map::cmd::op::RESET));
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
            cells: [0; _],
            switches: 0,
            // No value of the registers, so the first call writes all.
            panel: [!0; 6],
            counts: Counts::default(),
            clocks_at_start: 0,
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
        // The map tells no device of a write, and each transfer is later.
        for address in (memory::MAP..memory::MAP_END).step_by(2) {
            m.write_cell(address, POST);
        }
        m.write_cell(PIRQ, POST | POST_STOPS);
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

    /// Waits until the core stops. Returns STATUS.
    fn wait(&mut self, waiting: &AtomicBool) -> R<u32> {
        let mut last = None;
        // The clock of the host takes more time than a register.
        let mut since = None;
        let mut polls = 0_u32;
        loop {
            let clocks = self.stop_after.unwrap_or(CLOCKS);
            let model = self.regs.clock_until_stop(clocks);
            let s = model.unwrap_or_else(|| self.read(map::STATUS));
            if map::status::BUS_ERROR.get(s) != 0 {
                return Err("the memory port of the core gave an error".into());
            }
            if map::status::STATE.get(s) != map::status::state::RUNS {
                return Ok(s);
            }
            if let Some(f) = self.regs.fault() {
                return Err(f);
            }
            // The model ran for these clocks. On the board, the number is one of instructions.
            let now = |n| model.is_some() || u64::from(map::status::DONE.get(s)) >= n;
            let test = self.stop_after.is_some_and(now);
            if test {
                self.stop_after = None;
            }
            if !self.stopping && (test || waiting.load(Ordering::Relaxed)) {
                self.write(map::CMD, map::cmd::OP.of(map::cmd::op::STOP));
                self.stopping = true;
            }
            polls = polls.wrapping_add(1);
            if model.is_none() && !polls.is_multiple_of(4096) {
                continue;
            }
            // Each instruction has an end.
            if last != Some(s) {
                (last, since) = (Some(s), Some(Instant::now()));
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
            self.floating = self.read_state(ACCUMULATORS);
            state::put_floating(&mut self.m.cpu, &self.floating);
        }
    }

    fn sync_processor(&mut self) {
        if !std::mem::take(&mut self.away) {
            return;
        }
        let state: state::Registers = self.read_state(0);
        let old = std::mem::replace(&mut self.registers, state);
        let two = |n: usize| u64::from(state[n + 1]) << 32 | u64::from(state[n]);
        let kb11_machine::Machine { cpu, bus, .. } = &mut self.m;
        state::put_registers(cpu, &state);
        if let Some(word) = state::mmr0(old[MODES], state[MODES]) {
            cpu.access(bus, MMR0, Some(word));
        }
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
                if word != self.registers[n] {
                    self.write_state(n, word);
                }
            }
            self.registers = new;
        }
        if !self.floating_away {
            let new = state::floating(&self.m.cpu);
            for (n, &word) in new.iter().enumerate() {
                if word != self.floating[n] {
                    self.write_state(ACCUMULATORS + n, word);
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
            let flag = |on: bool, bit: u32| if on { bit } else { 0 };
            let quiet = cell.posts && !cell.post_stops;
            let new = match cell.word {
                // Without `plain`, the word after a quiet write is not that of the write.
                Some(w) if !quiet || cell.plain => {
                    READ | flag(cell.read_stops, READ_STOPS) | u32::from(w)
                }
                _ => 0,
            } | flag(cell.posts, POST)
                | flag(cell.posts && cell.post_stops, POST_STOPS);
            if std::mem::replace(&mut cells[n], new) != new {
                regs.write32(cell_at(MARKS[n].address), new);
            }
        });
        let switches = READ | POST | POST_STOPS | u32::from(self.m.cpu.switches);
        if std::mem::replace(&mut self.switches, switches) != switches {
            self.write_cell(SWITCHES, switches);
        }
    }

    fn write_cell(&mut self, address: u32, word: u32) {
        self.regs.write32(cell_at(address), word);
    }

    /// Gives the devices the accesses of the run. Returns true if one of them was the reason of the stop. With
    /// `dropped`, the last instruction did not end, and a read is part of it.
    fn take_posted(&mut self, status: u32, dropped: bool) -> bool {
        let mut works = false;
        let mut more = map::status::POSTED.get(status) != 0;
        while more {
            let v = self.read(map::POSTED);
            more = map::posted::MORE.get(v) != 0;
            let address = IO_PAGE + 2 * map::posted::PLACE.get(v);
            let (word, bytes) = (map::posted::WORD.get(v) as u16, map::posted::BYTES.get(v));
            let kb11_machine::Machine { cpu, bus, .. } = &mut self.m;
            if bytes == 0 {
                if dropped {
                    debug_assert!(!more);
                    break;
                }
                bus.read(address);
                works = true;
            } else {
                cpu.write_io(bus, address, word, bytes);
                works |= match Changed::entry(address) {
                    Some(n) if self.cells[n] & POST_STOPS != 0 => true,
                    Some(n) => {
                        // The logic did the write in its copy too, if a read takes the word from there.
                        if self.cells[n] & READ != 0 {
                            let mask = [0, 0xFF, 0xFF00, 0xFFFF][bytes as usize & 3];
                            self.cells[n] = self.cells[n] & !mask | u32::from(word) & mask;
                        }
                        false
                    }
                    None => matches!(address, PIRQ | SWITCHES),
                };
            }
            self.counts.posted += 1;
        }
        works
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
        let Some(Stop { begun, .. }) = self.go(until, &NEVER, false)? else {
            return Ok(Some(self.state()));
        };
        self.sync_floating();
        self.counts.alone += 1;
        let kb11_machine::Machine { cpu, bus, .. } = &mut self.m;
        let mut started = begun;
        if !started && !cpu.trap_waits(bus) && observer.before(cpu, &bus.memory, bus.now()) {
            return Ok(None);
        }
        observer.starts(cpu);
        if !begun {
            bus.advance(1);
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
        cpu.execute(&mut Observed { bus, observer });
        Ok(Some(cpu.state()))
    }

    /// Runs the core up to the next event of a device, but not after the time `until`. If it
    /// stops for the PS, the PS does that instruction too.
    fn run(&mut self, until: Time, waiting: &AtomicBool) -> R<()> {
        let mut begun = false;
        while let Some(stop) = self.go(until, waiting, begun)? {
            self.counts.alone += 1;
            let kb11_machine::Machine { cpu, bus, .. } = &mut self.m;
            if !stop.begun {
                bus.advance(1);
            }
            if !cpu.service(bus) {
                break;
            }
            // The core does the first instruction of the handler. Its time began.
            begun = stop.interrupt && cpu.core_can();
            if begun {
                continue;
            }
            if self.floating_is_next() {
                self.sync_floating();
            }
            let kb11_machine::Machine { cpu, bus, .. } = &mut self.m;
            cpu.execute(bus);
            break;
        }
        Ok(())
    }

    /// Runs the core. `Some` says that the next interrupt or instruction is for the PS. With `begun`, the time of the
    /// first instruction began already, and its events are done.
    fn go(&mut self, until: Time, waiting: &AtomicBool, mut begun: bool) -> R<Option<Stop>> {
        let start = self.m.time() - Time::from(begun);
        // The events of the next instruction come before it.
        if !begun && self.m.bus.quiet() <= start {
            begun = true;
            self.m.bus.advance(1);
        }
        self.push();
        let end = until.min(self.m.bus.quiet()).min(start + LONGEST);
        let limit = (end.max(start + 1) - start) as u32;
        barrier();
        let level = self.m.cpu.request(&self.m.bus).into();
        self.write(
            map::CMD,
            map::cmd::OP.of(map::cmd::op::RUN)
                | map::cmd::IRQ_LEVEL.of(level)
                | map::cmd::LIMIT.of(limit),
        );
        self.panel[0] &= !map::panel::HOLD.mask();
        self.counts.starts += 1;
        self.stopping = false;
        let s = self.wait(waiting)?;
        barrier();
        (self.away, self.floating_away) = (true, true);
        if let Some(f) = self.regs.fault() {
            return Err(f);
        }
        let done = map::status::DONE.get(s);
        if done > limit {
            return Err(format!("{done} instructions, and the limit is {limit}"));
        }
        self.counts.logic += u64::from(done);
        begun &= done == 0;
        // The devices get the accesses at the time of the last instruction.
        let time = start + Time::from(done) + Time::from(begun);
        self.m.bus.set_time(time);
        let state = map::status::STATE.get(s);
        let works = self.take_posted(s, state == map::status::state::INSTRUCTION);
        self.counts.works += u64::from(works);
        if state == map::status::state::END {
            let early = done < limit && !works;
            self.counts.stopped += u64::from(early);
            return match early && !self.stopping || done == 0 {
                false => Ok(None),
                true => Err(format!("a stop after {done} of {limit} instructions")),
            };
        }
        if works {
            return Err(format!("an access before a stop in the state {state}"));
        }
        self.sync_processor();
        Ok(Some(Stop {
            begun,
            interrupt: state == map::status::state::INTERRUPT,
        }))
    }

    /// The next instruction can use the state of the floating point. RESET clears the FPS.
    fn floating_is_next(&self) -> bool {
        let next = self.m.cpu.next_address();
        let word = next.and_then(|a| self.m.bus.memory.read(a));
        word.is_none_or(|w| w >> 12 == 0o17 || w == RESET)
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

    /// The clocks in which the core ran.
    pub fn clocks(&mut self) -> u64 {
        let (low, high) = (self.read(map::CLOCKS_LO), self.read(map::CLOCKS_HI));
        (u64::from(low) | u64::from(high) << 32) - self.clocks_at_start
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
