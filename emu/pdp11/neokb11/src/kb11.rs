//! The PDP-11/70 as a machine of the engine (`engine::Machine`).

use std::fs::File;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use engine::command::Table;
use engine::config::Interface;
use engine::ethernet::Action;
use engine::nat::{self, Nat, Network};
use engine::program::MAX_PER_MS;
use engine::terminal::ESCAPE;
use engine::{Dz11, Kind, Reply, Requests, Work};
use front_panel::{Layout, MAX_LAMPS};
use kb11_machine::{Cycle, DiskType, LINE, MEMORY_MAX, MscpType, State};
use kb11_panel::table::{ETHERNET, LAMPS, LAYOUT, LINES, SLIP};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cmd::{Cmd, TABLE};
use crate::debug::{self, Debugger};
use crate::panel::{Console, Panel, for_pl, sample};
use crate::processor::{Choice, Processor};
use crate::slip::{self, Decoder, Slip};
use kb11_core_soft::view;

pub type Engine = engine::Engine<Kb11>;
pub type Input = engine::Input<Own>;
pub type Request = engine::Request<Kb11>;

/// The longest datagram on an Ethernet (RFC 894).
const ETHERNET_MTU: usize = 1500;

/// A datagram for the guest, from the NAT of an interface.
pub enum Datagram {
    Slip(Vec<u8>),
    Ethernet(Vec<u8>),
    /// A complete frame for the DEUNA: an answer of the gateway itself.
    Frame(Vec<u8>),
}

/// The most instructions of a step with the stops of a debugger.
const DEBUG_STEP: u64 = 100_000;
/// The characters that can wait at the second DL11. More datagrams are lost.
const LINE_QUEUE: usize = 32 * 1024;

/// An input that only the PDP-11/70 has, as the record file has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Own {
    /// The size of the memory in KiB, before the other inputs.
    Memory { kib: usize },
    /// The instructions in a millisecond of the line clock (`--mips`), before the first instruction.
    Rate { per_ms: u64 },
    /// Start the system on a disk or a tape.
    Boot {
        /// A record of an earlier program has no device: it is a disk.
        #[serde(default = "disk")]
        device: Kind,
        unit: usize,
    },
    /// The switch START.
    Start { addr: u32 },
    /// The switch EXAM, at each word from `first` to `last`: a read of a device register
    /// has its effects.
    Examine { first: u32, last: u32 },
    /// The switch DEP.
    Deposit { addr: u32, word: u16 },
    /// The switch register.
    Switches(u16),
    /// The machine has a second DL11, before the other inputs.
    SerialLine,
    /// An IP datagram on the line to it.
    Slip(Vec<u8>),
    /// The machine has a DEUNA with this address, before the other inputs.
    Deuna([u8; 6]),
    /// A frame on the Ethernet.
    Frame(Vec<u8>),
    /// The unit is an empty disk in the memory of this computer, which ends with the program.
    Scratch { unit: usize },
}

/// The type of the disk in the memory.
const SCRATCH: DiskType = DiskType::Mscp(MscpType::Rd53);

/// A file without a name, in the memory if this computer has the usual place for it. It uses memory only for what the
/// guest writes.
fn scratch_file() -> std::io::Result<File> {
    let memory = Path::new("/dev/shm");
    let directory = match memory.is_dir() {
        true => memory.to_path_buf(),
        false => std::env::temp_dir(),
    };
    let path = directory.join(format!("neokb11-{}.scratch", std::process::id()));
    let mut options = File::options();
    let file = options
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    file.set_len(SCRATCH.image_bytes())?;
    Ok(file)
}

/// The machine with the rotary switches of its front panel.
pub struct Kb11 {
    pub machine: Processor,
    /// Its processor, for a machine with another memory.
    choice: Choice,
    pub console: Console,
    pub debugger: Debugger,
    panel: Panel,
    /// `--pace normal`: the line clock follows the clock of the host.
    clock: Option<LineClock>,
    /// The network on the second DL11.
    slip: Option<Slip>,
    /// The network of the DEUNA.
    ethernet: Option<(Network, Arc<Nat>)>,
}

/// The ticks of the line since the processor started.
struct LineClock {
    start: Instant,
    ticks: u128,
}

impl LineClock {
    fn new() -> Self {
        LineClock {
            start: Instant::now(),
            ticks: 0,
        }
    }

    /// A tick that the program does not have is due.
    fn due(&self) -> bool {
        self.start.elapsed().as_micros() * u128::from(LINE) / 1_000_000 > self.ticks
    }
}

impl Kb11 {
    pub fn new(choice: Choice) -> Result<Kb11, String> {
        Ok(Kb11 {
            machine: Processor::new(&choice, MEMORY_MAX)?,
            choice,
            console: Console::default(),
            debugger: Debugger::default(),
            panel: Panel::default(),
            clock: None,
            slip: None,
            ethernet: None,
        })
    }

    /// Connect the second DL11 to the sockets of the host. A replay has no connection:
    /// its record has the datagrams.
    pub fn slip_open(
        &mut self,
        interface: &Interface,
        requests: Requests<Kb11>,
    ) -> Result<String, String> {
        let network = interface.network("slip", slip::ADDRESS, slip::MTU)?;
        let give = move |d| requests.send(Request::Machine(Datagram::Slip(d))).is_ok();
        let nat = Nat::open(network, &interface.forwards(), give)?;
        let t = nat.describe(&network);
        self.slip = Some(Slip {
            network,
            nat,
            decoder: Decoder::default(),
        });
        Ok(t)
    }

    /// The network of `[deuna]`.
    pub fn ethernet_network(interface: &Interface) -> Result<Network, String> {
        interface.network("deuna", slip::ADDRESS, ETHERNET_MTU)
    }

    /// The same as `slip_open` for the DEUNA.
    pub fn ethernet_open(
        &mut self,
        interface: &Interface,
        requests: Requests<Kb11>,
    ) -> Result<String, String> {
        let network = Self::ethernet_network(interface)?;
        let answers = requests.clone();
        let give = move |d| {
            let datagram = Datagram::Ethernet(d);
            requests.send(Request::Machine(datagram)).is_ok()
        };
        let nat = Nat::open(network, &interface.forwards(), give)?;
        let t = nat.describe(&network);
        let nat = Arc::new(nat);
        self.ethernet = Some((network, nat.clone()));
        self.machine.bus.network = Some(Box::new(move |frame| match network.arrives(&frame) {
            Action::Send(datagram) => nat.send(datagram),
            Action::Answer(frame) => {
                let _ = answers.send(Request::Machine(Datagram::Frame(frame)));
            }
            Action::Nothing => {}
        }));
        Ok(t)
    }

    /// As after a stop of the host for the time `d`.
    #[cfg(test)]
    pub fn host_stops(&mut self, d: std::time::Duration) {
        if let Some(c) = &mut self.clock {
            c.start -= d;
        }
    }

    /// An access of the operator, as EXAM and DEP do.
    fn access(&mut self, address: u32, write: Option<u16>) -> Result<u16, String> {
        let word = self
            .machine
            .access(address, write)
            .ok_or_else(|| format!("{address:o}: nothing answers"))?;
        self.console.access = Some(Cycle {
            address,
            data: word,
            no_answer: false,
        });
        Ok(word)
    }

    /// The reason of a stop, if there was one.
    fn stop(&self, state: State) -> Result<(), String> {
        if state == State::Halt {
            let pc = self.machine.cpu.registers()[7];
            return Err(format!("HALT before {pc:06o}"));
        }
        Ok(())
    }
}

fn disk() -> Kind {
    Kind::Disk
}

fn disk_type(name: &str) -> Result<DiskType, String> {
    let mut all = DiskType::ALL.into_iter();
    all.find(|t| t.name() == name)
        .ok_or_else(|| format!("type \"{name}\" is not known"))
}

impl engine::Machine for Kb11 {
    type Command = Cmd;
    type Input = Own;
    type Request = Datagram;

    const NAME: &'static str = "neokb11";
    const TABLE: &'static Table<Cmd> = &TABLE;
    const PANEL: &'static Layout = &LAYOUT;
    const ESCAPES: &'static [u8] = &[ESCAPE];
    const QUIET: u64 = 200_000;

    fn batch(&self) -> Option<u64> {
        self.machine.batch()
    }

    /// A step that the debugger divided is not done.
    fn count(&self) -> u64 {
        self.machine.time() - u64::from(self.debugger.stops.split)
    }

    fn virtual_ns(&self) -> u64 {
        let ns = u128::from(self.machine.time()) * 1_000_000 / u128::from(self.machine.rate());
        u64::try_from(ns).unwrap_or(u64::MAX)
    }

    fn step(&mut self) -> Result<(), String> {
        if self.machine.cpu.state() == State::Halt {
            self.machine.cpu.resume();
        }
        let state = if self.debugger.stops.on() {
            self.step_with_stops(self.machine.time() + 1)?
        } else {
            self.machine.step()?
        };
        // `cpu step` shows the state after it.
        self.machine.sync();
        self.stop(state)
    }

    #[inline]
    fn step_idle(&mut self, limit: u64, waiting: &AtomicBool) -> Result<u64, String> {
        if self.debugger.stops.on() {
            let (start, waited) = (self.machine.time(), self.machine.cpu.state() == State::Wait);
            // The stops of a debugger do not look at `waiting`, so each step is short.
            let state = self.step_with_stops(limit.min(start + DEBUG_STEP))?;
            let idle = if waited {
                self.machine.time() - start
            } else {
                0
            };
            return self.stop(state).map(|()| idle);
        }
        let (state, idle) = self.machine.step_idle(limit, waiting)?;
        self.stop(state).map(|()| idle)
    }

    fn set_wall_clock(&mut self, on: bool) -> Result<(), String> {
        self.clock = on.then(LineClock::new);
        if on {
            self.machine.set_outside_clock();
        }
        Ok(())
    }

    /// At most one tick of the line: after a stop of the host, the lost ticks come back
    /// one at a time, and the program serves each one.
    fn tick(&mut self) -> bool {
        match &mut self.clock {
            Some(c) if c.due() && self.machine.line_tick() => {
                c.ticks += 1;
                true
            }
            _ => false,
        }
    }

    fn idle(&self) -> bool {
        // After a stop of the host, the ticks that are due come without a wait.
        self.machine.idle() && !self.clock.as_ref().is_some_and(LineClock::due)
    }

    fn wake(&mut self) {
        self.machine.wake();
    }

    fn wake_for(&mut self, input: &Input) {
        match input {
            Input::Machine(Own::Frame(_) | Own::Slip(_)) => self.machine.look_after_event(),
            _ => self.wake(),
        }
    }

    fn output(&self) -> &[u8] {
        &self.machine.bus.console.output
    }

    fn type_text(&mut self, text: &[u8]) {
        self.machine.bus.type_text(text);
    }

    fn input_taken(&self) -> bool {
        self.machine.bus.console.input_done()
    }

    fn quiet_at(&self, quiet: u64) -> Option<u64> {
        // The program can print an echo of the characters that wait.
        self.input_taken().then(|| self.quiet_bound(quiet))
    }

    fn quiet_bound(&self, quiet: u64) -> u64 {
        self.machine.bus.console.output_at + quiet
    }

    fn place(&self) -> String {
        let pc = self.machine.cpu.registers()[7];
        format!("PC {pc:06o}  {}", self.next_instruction())
    }

    fn resume(&mut self) {
        self.machine.cpu.resume();
    }

    /// The record gives each input to the machine between two steps.
    fn check(&self, _: &Input, record: bool) -> Result<(), String> {
        if record && self.debugger.stops.split {
            return Err("the machine is between a trap and its handler: `cpu step` first".into());
        }
        Ok(())
    }

    fn leave_stop(e: &mut Engine, steps: Option<u64>) -> Option<Reply> {
        let now = e.m.count();
        let stops = &mut e.m.debugger.stops;
        if !stops.stopped {
            return None;
        }
        match steps {
            // The steps of a replay can have inputs between them.
            Some(n) if e.replaying() => e.m.debugger.stops.stop_at(Some(now + n)),
            Some(n) => return Some(debug::step_from_stop(e, n)),
            None => {}
        }
        e.start_running();
        Some(Reply::ok(
            format!("running from {}", e.m.place()),
            Value::Null,
        ))
    }

    fn show(e: &Engine) -> Reply {
        let cpu = &e.m.machine.cpu;
        let registers = cpu.registers();
        let text = debug::NAMES.iter().zip(registers);
        let text: Vec<String> = text.map(|(n, r)| format!("{n} {r:06o}")).collect();
        let state = match cpu.state() {
            State::Wait if e.running => "in a WAIT".into(),
            _ => e.state(),
        };
        let count = e.m.machine.time();
        let octal = |word: u16| format!("{word:06o}");
        Reply::ok(
            format!(
                "{}\nPS {:06o}  {}  CPU error {:06o}\n{state} at {count} instructions\n{}",
                text.join("  "),
                cpu.ps(),
                view::status_text(cpu.ps()),
                cpu.error(),
                e.m.next_instruction(),
            ),
            json!({
                "registers": registers.map(octal),
                "all_registers": cpu.all_registers().map(octal),
                "ps": octal(cpu.ps()),
                "management": cpu.management().map(octal),
                "pages": cpu.pages().iter().map(|p| [octal(p.0), octal(p.1)]).collect::<Vec<_>>(),
                "cpu_error": octal(cpu.error()),
                "running": e.running,
                "stopped": e.stopped,
                "instructions": count,
            }),
        )
    }

    fn attach(
        &mut self,
        kind: Kind,
        unit: usize,
        file: File,
        read_only: bool,
        model: Option<&str>,
    ) -> Result<(), String> {
        match kind {
            Kind::Disk => {
                let model = model.map(disk_type).transpose()?;
                self.machine.attach_disk(unit, file, read_only, model)
            }
            Kind::Tape => self.machine.bus.tape.mount(unit, file, read_only),
        }
    }

    fn detach(&mut self, kind: Kind, unit: usize) -> Result<(), String> {
        match kind {
            Kind::Disk => self.machine.detach_disk(unit),
            Kind::Tape => self.machine.bus.tape.unmount(unit),
        }
        Ok(())
    }

    fn create(kind: Kind, path: &Path, model: Option<&str>) -> Result<(), String> {
        match kind {
            Kind::Disk => {
                let model = model.map_or(Ok(DiskType::Rk05), disk_type)?;
                engine::new_image(path, model.image_bytes())
            }
            Kind::Tape => engine::new_image(path, 0),
        }
    }

    fn lines(&mut self) -> &mut Dz11 {
        self.machine.bus.lines()
    }

    fn command(e: &mut Engine, command: Cmd) -> Reply {
        let ok = || Reply::ok("", Value::Null);
        match command {
            Cmd::Boot(device, unit) => e.own_input(Own::Boot { device, unit }).into(),
            Cmd::Start(addr) => e.own_input(Own::Start { addr }).into(),
            Cmd::Examine(first, last) => e.own_input(Own::Examine { first, last }).into(),
            Cmd::Deposit(addr, words) => {
                for (addr, word) in (addr & !1..).step_by(2).zip(words) {
                    if let Err(t) = e.own_input(Own::Deposit { addr, word }) {
                        return Reply::err(t);
                    }
                }
                ok()
            }
            Cmd::Switches(word) => e.own_input(Own::Switches(word)).into(),
            Cmd::SlipShow => match &e.m.slip {
                Some(s) => s.network.show(Some(&s.nat)),
                None => nat::not_connected("slip"),
            },
            Cmd::DeunaShow => match &e.m.ethernet {
                Some((network, nat)) => network.show(Some(nat)),
                None => nat::not_connected("deuna"),
            },
            Cmd::Disassemble(at, count) => e.m.disassemble(at.as_deref(), count),
            Cmd::Peek(at, count) => e.m.peek(at.as_deref(), count),
            Cmd::Pages(mode) => e.m.pages(mode),
            Cmd::Break {
                at,
                condition,
                label,
                once,
            } => e.m.break_set(&at, condition.as_deref(), label, once),
            Cmd::Turn { watch, number, on } => e.m.turn_stops(watch, number, on).into(),
            Cmd::Watch {
                at,
                read,
                write,
                condition,
                label,
            } => e.m.watch_set(&at, read, write, condition.as_deref(), label),
            Cmd::Stops { watch } => e.m.show_stops(watch),
            Cmd::Clear { watch, number } => e.m.clear_stops(watch, number),
            Cmd::StopAt(time) => e.m.stop_at(time).into(),
            Cmd::Trace(on) => e.m.trace(on),
            Cmd::TraceShow(count) => e.m.show_trace(count),
            Cmd::Next => match e.m.stop_after_call() {
                Ok(true) => debug::run_to_return(e),
                Ok(false) => {
                    Self::leave_stop(e, Some(1)).unwrap_or_else(|| e.input(Input::Step(1)).into())
                }
                Err(t) => Reply::err(t),
            },
            Cmd::AddressSelect(p) => {
                e.m.console.address_select = p;
                ok()
            }
            Cmd::DataSelect(p) => {
                e.m.console.data_select = p;
                ok()
            }
        }
    }

    fn apply(e: &mut Engine, input: Own) -> Result<String, String> {
        match input {
            Own::Memory { kib } => {
                if e.m.machine.time() != 0 || e.images.iter().flatten().any(Option::is_some) {
                    return Err("the memory is set before the other inputs".into());
                }
                if !(8..=MEMORY_MAX / 1024).contains(&kib) {
                    let most = MEMORY_MAX / 1024;
                    return Err(format!("memory of {kib} KiB: 8 to {most} expected"));
                }
                let rate = e.m.machine.rate();
                // Only one program can have the PL, so the old machine goes away first.
                e.m.machine = Processor::new(&Choice::default(), kb11_machine::MEMORY)?;
                e.m.machine = Processor::new(&e.m.choice, kib * 1024)?;
                e.m.machine.set_rate(rate);
                if e.m.clock.is_some() {
                    e.m.machine.set_outside_clock();
                }
                Ok(format!("{kib} KiB of memory"))
            }
            Own::Rate { per_ms } => {
                if e.m.machine.time() != 0 {
                    return Err("the rate is set before the first instruction".into());
                }
                if !(1..=MAX_PER_MS).contains(&per_ms) {
                    let text = format!("rate {per_ms}: 1 to {MAX_PER_MS} instructions in a ms");
                    return Err(text);
                }
                e.m.machine.set_rate(per_ms);
                Ok(format!("{per_ms} instructions in a ms"))
            }
            Own::Boot { device, unit } => {
                e.m.debugger.stops.forget_run();
                match device {
                    Kind::Disk => e.m.machine.boot_disk(unit)?,
                    Kind::Tape => e.m.machine.boot_tape(unit)?,
                }
                e.start_running();
                Ok(format!("booted from {} {unit}", device.name()))
            }
            Own::Start { addr } => {
                let pc = u16::try_from(addr)
                    .map_err(|_| "cpu start: an address up to 177777 expected")?;
                e.m.debugger.stops.forget_run();
                e.m.machine.start(pc);
                e.start_running();
                Ok(format!("running from {}", engine::Machine::place(&e.m)))
            }
            Own::Examine { first, last } => {
                let mut text = String::new();
                for (n, address) in (first & !1..=last).step_by(2).enumerate() {
                    if n % 8 == 0 {
                        let end = if n == 0 { "" } else { "\n" };
                        text += &format!("{end}{address:08o}:");
                    }
                    text += &format!(" {:06o}", e.m.access(address, None)?);
                }
                Ok(text)
            }
            Own::Deposit { addr, word } => e.m.access(addr & !1, Some(word)).map(|_| String::new()),
            Own::Switches(word) => {
                e.m.machine.cpu.switches = word;
                Ok(String::new())
            }
            Own::SerialLine => {
                e.m.machine.bus.add_serial();
                Ok("a second DL11".into())
            }
            Own::Deuna(address) => {
                e.m.machine.bus.add_ethernet(address);
                Ok("a DEUNA".into())
            }
            Own::Scratch { unit } => {
                let file = scratch_file().map_err(|x| format!("the disk in memory: {x}"))?;
                e.m.machine.attach_disk(unit, file, false, Some(SCRATCH))?;
                let text = format!("an empty {} in memory", SCRATCH.name());
                e.images[Kind::Disk as usize][unit] = Some((text.into(), false));
                Ok(String::new())
            }
            Own::Frame(frame) => {
                e.m.panel.note(ETHERNET, 0);
                e.m.machine.bus.ethernet_input(frame);
                Ok(String::new())
            }
            Own::Slip(datagram) => {
                e.m.panel.note(SLIP, 0);
                let bus = &mut e.m.machine.bus;
                if bus
                    .serial
                    .as_ref()
                    .is_some_and(|l| l.waiting() < LINE_QUEUE)
                {
                    bus.serial_input(&slip::encode(&datagram));
                }
                Ok(String::new())
            }
        }
    }

    fn before(&mut self, input: &Input) {
        if !matches!(
            input,
            Input::Halt
                | Input::Continue
                | Input::Step(_)
                | Input::Machine(Own::Start { .. } | Own::Boot { .. })
        ) {
            return;
        }
        // The lights show an access of the operator until the processor runs.
        self.console.access = None;
        // The program gets no ticks for the time in which it did not run.
        if let Some(c) = &mut self.clock {
            *c = LineClock::new();
        }
    }

    fn request(e: &mut Engine, datagram: Datagram) {
        if e.replaying() {
            return;
        }
        let input = match datagram {
            Datagram::Slip(d) => Own::Slip(d),
            Datagram::Ethernet(d) => {
                let (Some((network, _)), Some(deuna)) = (&e.m.ethernet, &e.m.machine.bus.ethernet)
                else {
                    return;
                };
                Own::Frame(network.frame(deuna.address(), &d))
            }
            Datagram::Frame(frame) => Own::Frame(frame),
        };
        let _ = e.own_input(input);
    }

    fn distribute(e: &mut Engine) {
        if let (Some(line), Some(s)) = (&mut e.m.machine.bus.serial, &mut e.m.slip) {
            let output = std::mem::take(&mut line.output);
            for d in output.into_iter().filter_map(|c| s.decoder.take(c)) {
                e.m.panel.note(SLIP, 1);
                s.nat.send(d);
            }
        }
    }

    /// The hash of the memory and of the registers, which a replay must give too.
    fn report(&mut self) -> Vec<String> {
        self.machine.wake();
        let m = &self.machine;
        let words = m.cpu.registers().into_iter().chain([m.cpu.ps()]);
        let mut bytes: Vec<u8> = words.flat_map(u16::to_le_bytes).collect();
        bytes.extend(m.bus.memory.copy());
        let hash = engine::sha256(&bytes);
        let state = format!("state {} at {}", &hash[..16], m.time());
        [state].into_iter().chain(self.machine.pl_stats()).collect()
    }

    fn note(&mut self, work: Work) {
        self.panel.note(
            LINES,
            match work {
                Work::Console => 0,
                Work::Line(n) => n + 1,
            },
        );
    }

    fn own_lamps(&self) -> bool {
        matches!(self.machine, Processor::Pl(_))
    }

    fn lamps(e: &mut Engine, now: Instant) {
        let (count, skipped) = e.counts();
        let done = count - skipped;
        if let Processor::Pl(m) = &mut e.m.machine {
            for_pl(m, &mut e.m.panel, &e.m.console, e.running, done, now);
            if e.feed.frame_due(now) {
                let mut f = [0; MAX_LAMPS];
                m.brightness(&mut f[..LAMPS]);
                e.feed.send(f);
            }
            return;
        }
        let mut s = sample(&e.m.machine, &e.m.console, e.running);
        e.m.panel.show(&mut s, &e.m.machine, done, now);
        e.feed.sample(s, now);
    }
}
