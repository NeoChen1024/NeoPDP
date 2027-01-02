//! The KS10 as a machine of the engine (`engine::Machine`).

use std::collections::VecDeque;
use std::fs::File;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use engine::command::Table;
use engine::nat::Nat;
use engine::terminal::ESCAPE;
use engine::{Dz11, Images, Kind, Reply, Stamped, Work, absolute};
use front_panel::Layout;
use ks10_machine::console::QUIET;
use ks10_panel::table::{CHAOS, IMP, LAYOUT, LINES};
use serde_json::Value;

use crate::cmd::{Cmd, TABLE};
use crate::cpu::{self, Cpu};
use crate::debug::{self, BUILT_IN};
use crate::input::{self, MODEL_TIME_FIRST, Own, check_model_time};
use crate::panel::{self, Panel};
use crate::{chaos, checkpoint, image};

pub type Engine = engine::Engine<Ks10>;
pub type Input = engine::Input<Own>;
pub type Request = engine::Request<Ks10>;
pub type Requests = engine::Requests<Ks10>;

/// Ctrl-\\: the 8080 program leaves user mode with it and gives its prompt
/// `KS10>` **[its]** (hcore.m80, `USER`, `CNBCK`). The high-level console
/// has no such mode, so this key opens the operator prompt too.
const CONSOLE_ESCAPE: u8 = 0o34;

/// What the network of the host sends.
pub enum Net {
    /// A message from a host of the Chaosnet (`chaos.rs`).
    Chaos(Vec<u16>),
    /// An IP datagram for ITS (`engine::nat`).
    Ip(Vec<u8>),
}

/// The processor with the state of the run that only the KS10 has.
pub struct Ks10 {
    pub cpu: Cpu,
    /// The processor of a replay, if it is not that of the record. The software
    /// processor and the core in the PL do the same at each instruction count.
    pub replay_on: Option<cpu::Kind>,
    /// The Verilator model in place of the board, for the core in the PL.
    pub pl_model: Option<PathBuf>,
    pub panel: Panel,
    pub chaos: Option<chaos::Net>,
    pub nat: Option<Nat>,
    /// Where the control RAM came from (`microcode show`).
    pub microcode: String,
    /// An input other than `Own::Cpu` came: the processor stays.
    pub configured: bool,
    /// An input other than the processor and its time setting came: a
    /// checkpoint cannot load.
    pub started: bool,
    /// The last input was `Own::Cpu` of the model: in a record, the
    /// next input must be `Own::UcycleNs`.
    pub ucycle_due: bool,
}

impl Ks10 {
    /// The software processor, until `Own::Cpu` gives another one.
    pub fn new() -> Result<Ks10, String> {
        Ok(Ks10 {
            cpu: Cpu::new(cpu::Kind::Soft, None)?,
            replay_on: None,
            pl_model: None,
            panel: Panel::default(),
            chaos: None,
            nat: None,
            microcode: BUILT_IN.into(),
            configured: false,
            started: false,
            ucycle_due: false,
        })
    }
}

impl Deref for Ks10 {
    type Target = Cpu;

    fn deref(&self) -> &Cpu {
        &self.cpu
    }
}

impl DerefMut for Ks10 {
    fn deref_mut(&mut self) -> &mut Cpu {
        &mut self.cpu
    }
}

impl engine::Machine for Ks10 {
    type Command = Cmd;
    type Input = Own;
    type Request = Net;

    const NAME: &'static str = "neoks10";
    const TABLE: &'static Table<Cmd> = &TABLE;
    const PANEL: &'static Layout = &LAYOUT;
    const ESCAPES: &'static [u8] = &[ESCAPE, CONSOLE_ESCAPE];
    const QUIET: u64 = QUIET;

    /// The engine can stop the core in the PL at any time.
    fn batch(&self) -> Option<u64> {
        match self.cpu {
            Cpu::Pl(_) => None,
            _ => Some(10_000),
        }
    }

    fn count(&self) -> u64 {
        self.cpu.count()
    }

    fn virtual_ns(&self) -> u64 {
        self.cpu.virtual_ns()
    }

    fn step(&mut self) -> Result<(), String> {
        self.cpu.step()
    }

    fn step_idle(&mut self, limit: u64, waiting: &AtomicBool) -> Result<u64, String> {
        self.cpu.step_idle(limit, waiting)
    }

    fn wake(&mut self) {
        self.cpu.wake();
    }

    fn set_wall_clock(&mut self, on: bool) -> Result<(), String> {
        self.cpu.set_wall_clock(on);
        Ok(())
    }

    fn tick(&mut self) -> bool {
        self.cpu.tick()
    }

    fn rate(&self) -> Option<u64> {
        self.cpu.rate()
    }

    fn idle(&self) -> bool {
        self.cpu.idle()
    }

    fn output(&self) -> &[u8] {
        &self.console().output
    }

    fn type_text(&mut self, text: &[u8]) {
        self.console_mut().input.extend(text);
    }

    fn input_taken(&self) -> bool {
        self.console().input.is_empty()
    }

    fn quiet_at(&self, quiet: u64) -> Option<u64> {
        self.console().quiet_for(quiet)
    }

    fn quiet_bound(&self, quiet: u64) -> u64 {
        self.console().quiet_bound_for(quiet)
    }

    fn place(&self) -> String {
        format!("PC {}", self.pc())
    }

    fn halt(&mut self) -> Result<(), String> {
        self.cpu.halt()
    }

    fn resume(&mut self) {
        self.cpu.resume();
    }

    fn show(e: &Engine) -> Reply {
        debug::cpu_show(e)
    }

    fn leave_stop(e: &mut Engine, steps: Option<u64>) -> Option<Reply> {
        let count = e.m.count();
        let d = e.m.debug();
        d.hit.take()?;
        if let Some(n) = steps {
            d.set_stop_at(Some(count.saturating_add(n)));
        }
        e.start_running();
        Some(Reply::ok(
            format!("running from {}", e.m.place()),
            Value::Null,
        ))
    }

    fn attach(
        &mut self,
        kind: Kind,
        unit: usize,
        file: File,
        read_only: bool,
        _model: Option<&str>,
    ) -> Result<(), String> {
        match kind {
            Kind::Disk => self.io().attach_disk(unit, file, read_only),
            Kind::Tape => self.io().tape.mount(unit, file, read_only),
        }
        Ok(())
    }

    fn detach(&mut self, kind: Kind, unit: usize) -> Result<(), String> {
        match kind {
            Kind::Disk => self.io().disk.detach(unit),
            Kind::Tape => self.io().tape.unmount(unit),
        }
        Ok(())
    }

    fn create(kind: Kind, path: &Path, _model: Option<&str>) -> Result<(), String> {
        image::create(kind, path)
    }

    fn lines(&mut self) -> &mut Dz11 {
        &mut self.io().dz
    }

    fn command(e: &mut Engine, command: Cmd) -> Reply {
        let ok = |t: &str| Reply::ok(t, Value::Null);
        match command {
            Cmd::Start(space, addr) => e.own_input(Own::Start { space, addr }).into(),
            Cmd::StopAt(n) => e.m.stop_at(n).into(),
            Cmd::BreakSet(space, addr) => e.m.break_set(space, addr).into(),
            Cmd::BreakClear => {
                e.m.debug().set_break(None);
                ok("no breakpoint")
            }
            Cmd::WatchSet {
                space,
                addr,
                read,
                write,
            } => e.m.watch_set(space, addr, read, write).into(),
            Cmd::WatchClear => {
                e.m.debug().set_watch(None);
                ok("no watch address")
            }
            Cmd::Boot {
                kind,
                unit,
                diag,
                keep_microcode,
            } => e
                .own_input(Own::Boot {
                    kind,
                    unit,
                    diag,
                    keep_microcode,
                })
                .into(),
            Cmd::MicrocodeLoad(p) => e
                .own_input(Own::Microcode {
                    path: absolute(&p),
                    sha256: None,
                })
                .into(),
            Cmd::MicrocodeVerify(p) => e.m.microcode_verify(&absolute(&p)),
            Cmd::MicrocodeShow => e.m.microcode_show(),
            Cmd::Examine(space, a, b) => e.m.examine(space, a, b),
            Cmd::Deposit(space, addr, words) => {
                let mut text = Vec::new();
                for (addr, word) in (addr..).zip(words) {
                    match e.own_input(Own::Deposit { space, addr, word }) {
                        Ok(t) => text.push(t),
                        Err(e) => return Reply::err(e),
                    }
                }
                ok(&text.join("\n"))
            }
            Cmd::Inject {
                space,
                addr,
                data,
                check,
            } => e
                .own_input(Own::Inject {
                    space,
                    addr,
                    data,
                    check,
                })
                .into(),
            Cmd::CheckpointSave(p) => checkpoint_save(e, Path::new(&p)).into(),
            Cmd::ChaosShow => e.m.chaos_show(),
            Cmd::ImpShow => e.m.imp_show(),
        }
    }

    fn apply(e: &mut Engine, input: Own) -> Result<String, String> {
        input::apply(e, input)
    }

    fn check(&self, input: &Input, recorded: bool) -> Result<(), String> {
        if recorded && self.ucycle_due && !matches!(input, Input::Machine(Own::UcycleNs(_))) {
            return Err(MODEL_TIME_FIRST.into());
        }
        Ok(())
    }

    fn before(&mut self, input: &Input) {
        self.configured |= !matches!(input, Input::Machine(Own::Cpu(_)));
        // `Own::Load` looks at `started` itself.
        self.started |= !matches!(
            input,
            Input::Machine(Own::Cpu(_) | Own::Rate { .. } | Own::UcycleNs(_) | Own::Load { .. })
        );
        // An input that starts or stops the processor ends a stop of the
        // operator: `cpu continue` after it is the 8080 CO again.
        if matches!(
            input,
            Input::Halt
                | Input::Continue
                | Input::Step(_)
                | Input::Machine(Own::Start { .. } | Own::Boot { .. })
        ) {
            self.debug().hit = None;
        }
    }

    fn file(input: &mut Own) -> Option<(&mut PathBuf, &mut Option<String>)> {
        match input {
            Own::Load { path, sha256 } | Own::Microcode { path, sha256 } => Some((path, sha256)),
            _ => None,
        }
    }

    fn prepare(
        &mut self,
        replay: &mut VecDeque<Stamped<Own>>,
        record: &Path,
    ) -> Result<(), String> {
        for s in replay.iter_mut() {
            if let (Input::Machine(Own::Cpu(kind)), Some(on)) = (&mut s.input, self.replay_on) {
                let same = |k| matches!(k, cpu::Kind::Soft | cpu::Kind::Pl);
                if on != *kind && !(same(on) && same(*kind)) {
                    return Err(format!(
                        "--cpu {}: the record is of --cpu {}",
                        on.name(),
                        kind.name()
                    ));
                }
                *kind = on;
            }
        }
        check_model_time(replay).map_err(|e| format!("{}: {e}", record.display()))
    }

    fn request(e: &mut Engine, request: Net) {
        if !e.replaying() {
            let _ = e.own_input(match request {
                Net::Chaos(msg) => Own::Chaos(msg),
                Net::Ip(d) => Own::Ip(d),
            });
        }
    }

    fn distribute(e: &mut Engine) {
        for msg in std::mem::take(&mut e.m.io().chaos.output) {
            e.m.panel.note(CHAOS, 1);
            if let Some(answer) = e.m.chaos.as_ref().and_then(|net| net.send(&msg)) {
                let _ = e.own_input(Own::Chaos(answer));
            }
        }
        for d in std::mem::take(&mut e.m.io().imp.output) {
            e.m.panel.note(IMP, 1);
            if let Some(nat) = &e.m.nat {
                nat.send(d);
            }
        }
    }

    /// The hash of the state and of the memory, which a replay must give too, and what
    /// the core in the PL did.
    fn report(&mut self) -> Vec<String> {
        self.cpu.wake();
        let mut v = Vec::new();
        if let Ok((p, mem, _, _)) = self.machine_state() {
            let h = checkpoint::hash_text(p.hash(&mem.data()));
            v.push(format!("state {h} at {}", self.cpu.count()));
        }
        v.extend(self.pl_stats());
        v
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
        matches!(self.cpu, Cpu::Pl(_))
    }

    fn lamps(e: &mut Engine, now: Instant) {
        panel::lamps(e, now);
    }
}

/// `checkpoint save FILE`: the state at this instruction boundary.
fn checkpoint_save(e: &Engine, file: &Path) -> Result<String, String> {
    let (processor, mem, console, io) = e.m.machine_state()?;
    let mut images = Vec::new();
    for kind in Kind::ALL {
        for (unit, img) in e.images[kind as usize].iter().enumerate() {
            if let Some((path, ro)) = img {
                images.push((kind, unit, path.as_path(), *ro));
            }
        }
    }
    let count = processor.count;
    let hash = checkpoint::save(
        file,
        &checkpoint::Save {
            cpu: e.m.kind(),
            running: e.running,
            processor,
            mem,
            console,
            io,
            images,
        },
    )?;
    Ok(format!(
        "{}: instruction {count}, state hash {}",
        file.display(),
        checkpoint::hash_text(hash)
    ))
}

/// `Own::Load`: set the state of the checkpoint `file`.
pub fn load(e: &mut Engine, file: &Path) -> Result<String, String> {
    let c = checkpoint::read(file)?;
    let h = &c.header;
    let mut files = Vec::new();
    for m in &h.media {
        if m.unit >= 8 {
            return Err(format!("{}: unit {}: no such unit", file.display(), m.unit));
        }
        let present = match m.kind {
            Kind::Disk => c.io.disk.drives[m.unit].is_some(),
            Kind::Tape => true,
        };
        if !present {
            return Err(format!(
                "{}: disk {}: an image without a drive",
                file.display(),
                m.unit
            ));
        }
        files.push((m.clone(), checkpoint::open_medium(file, m)?));
    }
    if c.io
        .disk
        .drives
        .iter()
        .enumerate()
        .any(|(u, d)| d.is_some() && !h.media.iter().any(|m| m.kind == Kind::Disk && m.unit == u))
    {
        return Err(format!("{}: a disk drive without an image", file.display()));
    }
    e.m.set_machine_state(
        &h.processor,
        &c.mem,
        &c.controller,
        c.console,
        c.io,
        h.running,
    )?;
    let mut images = Images::default();
    for (m, (path, f)) in files {
        match m.kind {
            Kind::Disk => {
                if let Some(d) = &mut e.m.io().disk.drives[m.unit] {
                    d.file = Some(f);
                }
            }
            Kind::Tape => e.m.io().tape.slaves[m.unit].tape.file = Some(f),
        }
        images[m.kind as usize][m.unit] = Some((path, m.read_only));
    }
    e.restored(images, h.running);
    Ok(format!(
        "{}: instruction {}, state hash {}",
        file.display(),
        h.processor.count,
        h.state_hash
    ))
}
