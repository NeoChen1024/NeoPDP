//! The machine thread (docs/common/engine.md, "The modules").
//!
//! One thread owns the machine. The terminal, the control socket and
//! the scripts send requests through a channel; the thread does them
//! between two instructions. Each request that changes the guest is an
//! `Input`: it gets the instruction count at which the guest sees it, and
//! `--record` writes it. A replay feeds the recorded inputs at the same
//! counts, so it repeats the run without the terminal or the socket.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use front_panel::Feed;
use serde_json::{Value, json};

use crate::command::{UNITS, Units};
use crate::input::{check_file, file};
use crate::requests::{Inbox, Requests};
use crate::scripts::{Expect, find};
use crate::{
    Call, Command, EXPECT_STEPS, Input, Kind, Lines, Machine, Out, Reply, Request, ScriptRun,
    Stamped, Work, absolute,
};

/// How the run follows the wall clock (docs/pdp10/emulator.md, "Time").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// No wait.
    Fast,
    /// Wait so that the virtual time does not run ahead of the wall
    /// clock.
    Realtime,
    /// The timer ticks come from the wall clock, as in SIMH: full speed
    /// while the guest works, a sleep to the next tick while it is idle.
    /// The run cannot be repeated, so it has no record.
    Normal,
}

pub struct Options {
    pub pace: Pace,
    /// Do the idle time at once ([`Machine::step_idle`]).
    pub idle: bool,
    pub record: Option<PathBuf>,
    pub replay: Option<PathBuf>,
}

/// The images of the units of each [`Kind`], and if they are read-only.
pub type Images = [[Option<(PathBuf, bool)>; UNITS]; Kind::ALL.len()];

/// With `--pace realtime`, a machine that is this much later than the wall clock does not
/// catch up, for example after a sleep of the host.
const LATE: Duration = Duration::from_millis(100);

/// With `--pace realtime`, a machine without a batch waits for the wall clock after this number of instructions.
const AHEAD: u64 = 10_000;

pub struct Engine<M: Machine> {
    pub m: M,
    pub running: bool,
    /// Why the processor stopped last.
    pub stopped: Option<String>,
    pub opts: Options,
    /// The times of the samples of the front panel, and its clients.
    pub feed: Feed,
    pub(crate) record: Option<BufWriter<File>>,
    replay: VecDeque<Stamped<M::Input>>,
    subscribers: Vec<Sender<Out>>,
    /// The output that the subscribers have.
    sent: usize,
    pub(crate) expects: Vec<Expect>,
    /// The clients that wait for a stop of the processor.
    pub(crate) waits: Vec<(usize, Sender<(Reply, usize)>)>,
    /// The connections for which the machine waits.
    holds: usize,
    pub images: Images,
    /// The wall clock and the virtual time in ns of the last start, for `--pace
    /// realtime` and `normal`.
    pub base: (Instant, u64),
    /// `--pace normal`: the ticks done since `base`.
    pub ticks: u64,
    pub lines: Lines,
    /// A sender for the listeners, if the run takes requests.
    pub requests: Option<Requests<M>>,
    pub script: Option<ScriptRun<M::Command>>,
    /// The texts of `cty send --when-quiet` with their quiet times, in
    /// order (`answer_tick`). A `cty send` while texts wait comes after
    /// them, with no quiet time, so that the order stays.
    pub answers: VecDeque<(Vec<u8>, Option<u64>)>,
    /// The count of the idle time done at once.
    pub skipped: u64,
    /// The count at the start of the run: that of the checkpoint, if one was loaded.
    first_count: u64,
    pub quit: bool,
    /// The exit status of the run: 1 after a script error.
    pub exit: i32,
}

/// The virtual time of `n` instructions at `per_ms` instructions for each
/// millisecond.
pub fn virtual_time(n: u64, per_ms: u64) -> Duration {
    let ns = u128::from(n) * 1_000_000 / u128::from(per_ms);
    Duration::from_nanos(u64::try_from(ns).unwrap_or(u64::MAX))
}

/// The instructions in the virtual time `d` (the inverse of
/// [`virtual_time`]).
pub fn instructions_in(d: Duration, per_ms: u64) -> u64 {
    let n = d.as_nanos() * u128::from(per_ms) / 1_000_000;
    u64::try_from(n).unwrap_or(u64::MAX)
}

impl<M: Machine> Engine<M> {
    pub fn new(mut m: M, opts: Options) -> Result<Self, String> {
        if opts.pace == Pace::Normal && (opts.record.is_some() || opts.replay.is_some()) {
            return Err(
                "--pace normal cannot be repeated: use --pace fast or realtime with --record or --replay"
                    .into(),
            );
        }
        m.set_wall_clock(opts.pace == Pace::Normal)?;
        let record = match &opts.record {
            Some(p) => Some(BufWriter::new(
                File::create(p).map_err(|e| format!("{}: {e}", p.display()))?,
            )),
            None => None,
        };
        let mut replay = VecDeque::new();
        if let Some(p) = &opts.replay {
            let f = File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
            for (n, line) in BufReader::new(f).lines().enumerate() {
                let line = line.map_err(|e| format!("{}: {e}", p.display()))?;
                let mut s: Stamped<M::Input> = serde_json::from_str(&line)
                    .map_err(|e| format!("{}:{}: {e}", p.display(), n + 1))?;
                if let Some((path, ..)) = file::<M>(&mut s.input)
                    && path.is_relative()
                {
                    *path = p.parent().unwrap_or(Path::new("")).join(&*path);
                }
                replay.push_back(s);
            }
            m.prepare(&mut replay, p)?;
        }
        Ok(Engine {
            m,
            running: false,
            stopped: None,
            opts,
            feed: Feed::default(),
            record,
            replay,
            subscribers: Vec::new(),
            sent: 0,
            expects: Vec::new(),
            waits: Vec::new(),
            holds: 0,
            images: Default::default(),
            base: (Instant::now(), 0),
            ticks: 0,
            lines: Lines::default(),
            requests: None,
            script: None,
            answers: VecDeque::new(),
            skipped: 0,
            first_count: 0,
            quit: false,
            exit: 0,
        })
    }

    pub fn replaying(&self) -> bool {
        self.opts.replay.is_some()
    }

    /// The machine has another state, from a checkpoint: its images, and if the
    /// processor ran. The output of the checkpoint goes to the subscribers as new
    /// output: before the output of the run, also to a subscriber that came before the
    /// load (a replay).
    pub fn restored(&mut self, images: Images, running: bool) {
        self.images = images;
        self.sent = 0;
        self.first_count = self.m.count();
        if running {
            self.start_running();
        } else {
            self.running = false;
            self.stopped = Some("stopped in the checkpoint".into());
        }
    }

    pub fn start_running(&mut self) {
        self.running = true;
        self.stopped = None;
        self.base = (Instant::now(), self.m.virtual_ns());
        self.ticks = 0;
    }

    pub(crate) fn note_stop(&mut self, t: String) {
        self.running = false;
        self.notice(format!("processor stopped: {t}"));
        self.stopped = Some(t);
        self.processor_stopped("expect: the processor stopped");
    }

    /// A message for the terminal and the clients.
    pub fn notice(&mut self, t: String) {
        let t = format!("{}: {t}", M::NAME);
        self.subscribers
            .retain(|s| s.send(Out::Notice(t.clone())).is_ok());
    }

    /// The state of the processor, for `cpu show`: "running" or why it stopped.
    pub fn state(&self) -> String {
        if self.running {
            "running".into()
        } else {
            let why = self.stopped.as_deref().unwrap_or("not started");
            format!("stopped ({why})")
        }
    }

    /// The instructions that the processor did in this run, with the idle time, and the
    /// idle time that the engine did at once.
    pub fn counts(&self) -> (u64, u64) {
        (self.m.count() - self.first_count, self.skipped)
    }

    // ---- The requests --------------------------------------------------------------

    /// A command of the console. The reply goes to `reply`, at once or,
    /// for `expect`, when the text appears.
    pub fn command(&mut self, call: Call<M::Command>, from: usize, reply: Sender<(Reply, usize)>) {
        // A command can change the state of the machine (a deposit, a boot).
        self.m.wake();
        if let Some(r) = self.command_now(call, from, &reply) {
            let _ = reply.send(r);
        }
    }

    pub(crate) fn command_now(
        &mut self,
        call: Call<M::Command>,
        from: usize,
        tx: &Sender<(Reply, usize)>,
    ) -> Option<(Reply, usize)> {
        let steps = match call.command {
            Command::CpuContinue => Some(None),
            Command::CpuStep(n) => Some(Some(n)),
            _ => None,
        };
        // After a stop of the operator, the processor continues as if it
        // had not stopped: no input for the record, also in a replay.
        if let Some(steps) = steps
            && !self.running
            && let Some(r) = M::leave_stop(self, steps)
        {
            return Some((r, from));
        }
        if call.halted && self.running {
            return Some((
                Reply::err("the processor runs: give \"cpu halt\" first"),
                from,
            ));
        }
        if self.replaying() && call.input {
            return Some((Reply::err("a replay takes no inputs"), from));
        }
        let reply = match call.command {
            Command::Help => Reply::ok(M::TABLE.help(), Value::Null),
            Command::Cty => Reply::ok("", Value::Null),
            Command::Panel => Reply::err(format!(
                "only on the control socket: start {}-panel",
                M::NAME
            )),
            Command::Quit => {
                // A replay ends at its recorded quit, not at a command.
                self.quit = true;
                if self.replaying() {
                    Reply::ok("quit", Value::Null)
                } else {
                    self.input(Input::Quit).into()
                }
            }
            Command::CpuShow => M::show(self),
            Command::CpuHalt => self.input(Input::Halt).into(),
            Command::CpuContinue => self.input(Input::Continue).into(),
            Command::CpuStep(n) => self.input(Input::Step(n)).into(),
            Command::Attach {
                kind,
                unit,
                path,
                read_only,
                create,
                model,
            } => self
                .input(Input::Attach {
                    kind,
                    unit,
                    path: absolute(&path),
                    read_only,
                    create,
                    model: model.map(Into::into),
                    sha256: None,
                })
                .into(),
            Command::Detach(kind, unit) => self.input(Input::Detach { kind, unit }).into(),
            Command::CtyAnswer(b, quiet) => {
                let n = b.len();
                self.answers.push_back((b, Some(quiet.unwrap_or(M::QUIET))));
                Reply::ok("", json!({"bytes": n, "waiting": self.answers.len()}))
            }
            Command::CtySend(b) if !self.answers.is_empty() => {
                // After the texts that wait, in order.
                let n = b.len();
                self.answers.push_back((b, None));
                Reply::ok("", json!({"bytes": n, "waiting": self.answers.len()}))
            }
            Command::CtySend(b) => {
                let n = b.len();
                match self.input(Input::Cty(b)) {
                    Ok(_) => Reply::ok("", json!({"bytes": n})),
                    Err(e) => Reply::err(e),
                }
            }
            Command::CtyRead(f) => {
                let out = self.m.output();
                let start = f.map_or(0, |f| f as usize).min(out.len());
                let text: String = out[start..]
                    .iter()
                    .map(|&c| char::from(c & 0o177))
                    .collect();
                Reply::ok(text.clone(), json!({"text": text, "next": out.len()}))
            }
            Command::Expect { text, steps } => {
                let from = from.min(self.m.output().len());
                if let Some(end) = find(&self.m.output()[from..], &text) {
                    let to = from + end;
                    return Some((Reply::ok("", json!({"next": to})), to));
                }
                if !self.running {
                    return Some((Reply::err("expect: the processor does not run"), from));
                }
                // The reply comes when the text appears (`check_expects`).
                self.expects.push(Expect {
                    text,
                    from,
                    until: self.m.count().saturating_add(steps.unwrap_or(EXPECT_STEPS)),
                    reply: tx.clone(),
                });
                return None;
            }
            Command::CpuWait => {
                if self.running {
                    self.waits.push((from, tx.clone()));
                    return None;
                }
                M::show(self)
            }
            // The connection does it (`control.rs`).
            Command::CpuHold(_) => {
                Reply::err("only a connection of the control socket can hold the machine")
            }
            Command::ShowDevices => self.show_devices(),
            Command::DzShow => self.dz_show(),
            Command::DzListen(line, addr) => self.dz_listen(line, &addr).into(),
            Command::DzClose(line) => self.dz_close(line),
            Command::DzDisconnect(line) => self.line_hangup(line).into(),
            Command::RecordMark(t) => self.input(Input::Mark(t)).into(),
            Command::ScriptRun(p) => self.load_script(&p).into(),
            Command::ScriptStop => match self.script.take() {
                Some(s) => Reply::ok(format!("{}: stopped", s.s.name), Value::Null),
                None => Reply::err("no script runs"),
            },
            Command::ScriptShow => self.script_show(),
            Command::Machine(c) => M::command(self, c),
        };
        Some((reply, from))
    }

    fn script_show(&self) -> Reply {
        let Some(s) = &self.script else {
            return Reply::ok("no script runs", Value::Null);
        };
        let state = match (&s.wait, s.s.steps.front()) {
            (Some((t, _, l)), _) => format!(
                "line {l}: waits for \"{}\"",
                String::from_utf8_lossy(t).escape_debug()
            ),
            (None, Some((l, _))) => format!("next: line {l}"),
            (None, None) => "at the end".into(),
        };
        Reply::ok(
            format!("{}: {state}", s.s.name),
            json!({"script": s.s.name, "steps": s.s.steps.len()}),
        )
    }

    fn show_devices(&self) -> Reply {
        let mut text = String::new();
        let mut list = Vec::new();
        for kind in Kind::ALL {
            let name = kind.name();
            for (u, image) in self.images[kind as usize].iter().enumerate() {
                if let Some((p, ro)) = image {
                    let end = if *ro { " (ro)" } else { "" };
                    text += &format!("{name} {u}: {}{end}\n", p.display());
                    list.push(json!({"kind": name, "unit": u, "image": p, "read_only": ro}));
                }
            }
        }
        if text.is_empty() {
            text = "no images\n".into();
        }
        Reply::ok(text, json!({"units": list}))
    }

    /// The units for the completion.
    fn units(&self) -> Units {
        let list = |kind: Kind| {
            let text = |image: &Option<(PathBuf, bool)>| match image {
                Some((p, ro)) => {
                    let name = p.file_name().unwrap_or_default().to_string_lossy();
                    format!("{name}{}", if *ro { " (ro)" } else { "" })
                }
                None => "-".into(),
            };
            let images = self.images[kind as usize].iter();
            images.map(text).enumerate().collect()
        };
        Units {
            disk: list(Kind::Disk),
            tape: list(Kind::Tape),
            line: self.lines.units(),
        }
    }

    /// Send the new output to the subscribers and to the clients of the lines.
    pub fn distribute(&mut self) {
        self.lines_output();
        M::distribute(self);
        let out = self.m.output();
        if out.len() > self.sent {
            let b = out[self.sent..].to_vec();
            self.sent = out.len();
            self.m.note(Work::Console);
            self.subscribers
                .retain(|s| s.send(Out::Cty(b.clone())).is_ok());
        }
    }

    pub fn request(&mut self, r: Request<M>) {
        match r {
            Request::Panel(s, reply) => {
                self.feed.connect(s);
                let _ = reply.send(self.m.own_lamps());
            }
            Request::Command { call, from, reply } => self.command(call, from, reply),
            Request::Hold(on, reply) => {
                self.holds = if on { self.holds + 1 } else { self.holds - 1 };
                let _ = reply.send(());
            }
            Request::Keys(k) => {
                if !self.replaying() {
                    let _ = self.input(Input::Cty(k));
                }
            }
            Request::Subscribe(s) => {
                // The output so far first: a subscriber that comes late
                // (the terminal) loses nothing.
                let old = &self.m.output()[..self.sent];
                if old.is_empty() || s.send(Out::Cty(old.to_vec())).is_ok() {
                    self.subscribers.push(s);
                }
            }
            Request::Units(s) => {
                let _ = s.send(self.units());
            }
            Request::DzConnect {
                line,
                peer,
                out,
                pending,
                reply,
            } => {
                let _ = reply.send(self.line_connect(line, peer, out, pending));
            }
            Request::DzInput { line, id, data } => {
                if self.line_has(line, id) {
                    let _ = self.input(Input::DzData { line, data });
                }
            }
            Request::DzHangup { line, id } => {
                if self.line_has(line, id) {
                    let _ = self.line_hangup(line);
                }
            }
            Request::Machine(r) => M::request(self, r),
        }
    }

    // ---- The lamps -----------------------------------------------------------------

    /// Take a sample if it is due, or in any case with `force`. It only reads the
    /// machine.
    pub fn panel_tick(&mut self, force: bool) {
        if !self.feed.watched() && !self.m.own_lamps() {
            return;
        }
        let fast = self.running && self.opts.pace == Pace::Fast;
        if let Some(now) = self.feed.due(fast, force) {
            M::lamps(self, now);
        }
    }

    // ---- The loop ------------------------------------------------------------------

    /// The count at which a batch must stop.
    pub fn batch_end(&self) -> u64 {
        let count = self.m.count();
        let batch = match self.opts.pace {
            Pace::Realtime => Some(self.m.batch().unwrap_or(AHEAD)),
            _ => self.m.batch(),
        };
        let mut end = count.saturating_add(batch.unwrap_or(u64::MAX));
        if let Some(r) = &self.script {
            match (&r.wait, r.s.steps.front()) {
                (Some((_, until, _)), _) => end = end.min(*until),
                (None, Some((_, call))) if matches!(call.command, Command::CtySend(_)) => {
                    let limit = r.at.saturating_add(EXPECT_STEPS);
                    let bound = self.m.quiet_bound(M::QUIET).max(r.at).min(limit);
                    // While the machine has work for the terminal, the bound can be
                    // in the past: the guest must go on to this work.
                    end = end.min(bound.max(count + 1));
                }
                _ => {}
            }
        }
        if let Some(&(_, Some(quiet))) = self.answers.front() {
            end = end.min(self.m.quiet_bound(quiet).max(count + 1));
        }
        if let Some(r) = self.replay.front() {
            end = end.min(r.count);
        }
        for e in &self.expects {
            end = end.min(e.until);
        }
        end
    }

    /// `--pace normal`: the ticks of the wall clock since the last call,
    /// up to the first one at which the interval expires. After a stop of
    /// the host (a sleep of the host, a long stop of the thread), the
    /// ticks thus come back one interval at a time, and the guest gets
    /// each interval interrupt.
    /// A machine without a rate takes the time of the host itself; here it
    /// only takes it now.
    pub fn wall_ticks(&mut self) {
        let ms = self.base.0.elapsed().as_millis() as u64;
        if self.m.rate().is_none() {
            self.m.tick();
            self.ticks = self.ticks.max(ms);
            return;
        }
        while self.ticks < ms {
            self.ticks += 1;
            if self.m.tick() {
                break;
            }
        }
    }

    fn next_tick(&self) -> Instant {
        self.base.0 + Duration::from_millis(self.ticks + 1)
    }

    /// The next request. `None` if none waits; then `connected` is false if none can
    /// come.
    fn next_request(&self, rx: &Inbox<M>, connected: &mut bool) -> Option<Request<M>> {
        let closed = if self.running && self.holds == 0 || !*connected {
            match rx.try_recv() {
                Ok(r) => return Some(r),
                Err(e) => e == TryRecvError::Disconnected,
            }
        } else {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(r) => return Some(r),
                Err(e) => e == RecvTimeoutError::Disconnected,
            }
        };
        *connected &= !closed;
        None
    }

    /// The recorded inputs that are due. An image that is not the recorded one gives
    /// another run: the replay ends.
    fn replay_inputs(&mut self) {
        while !self.quit
            && self
                .replay
                .front()
                .is_some_and(|r| r.count <= self.m.count())
            && let Some(mut s) = self.replay.pop_front()
        {
            let result = check_file::<M>(&mut s.input);
            if result.is_err() {
                self.exit = 1;
                self.quit = true;
            }
            if let Err(e) = result.and_then(|()| self.apply(s.input)) {
                self.notice(format!("replay: {e}"));
            }
        }
    }

    /// The main loop: requests, recorded inputs, instructions. Returns when
    /// a `quit` comes, when all senders are gone, or at the end of a replay
    /// with the processor stopped.
    pub fn serve(&mut self, rx: &Inbox<M>) {
        let mut connected = true;
        while !self.quit {
            rx.clear();
            while let Some(r) = self.next_request(rx, &mut connected) {
                self.request(r);
                if self.quit {
                    return;
                }
            }
            if self.holds != 0 {
                self.distribute();
                continue;
            }
            self.replay_inputs();
            if self.quit {
                return;
            }
            self.script_tick();
            self.answer_tick();
            if self.quit {
                return;
            }
            if !self.running {
                if self.script.is_some() {
                    // Commands of the script before a boot; a script that
                    // waits for a stopped processor has failed.
                    self.script_tick();
                    if self.quit {
                        return;
                    }
                }
                if !connected
                    && (self.replay.is_empty() || self.replaying() && self.stopped.is_some())
                {
                    return;
                }
                self.distribute();
                self.check_expects();
                self.panel_tick(false);
                continue;
            }
            let skipped = self.skipped;
            self.batch(rx.waiting());
            self.distribute();
            self.check_expects();
            self.panel_tick(false);
            if let Some(due) = self.due(skipped) {
                // The panel shows the state of now during the wait.
                self.panel_tick(true);
                self.wait(due, rx, &mut connected);
            }
        }
    }

    /// The instructions up to the next work of the engine, or until a request waits.
    fn batch(&mut self, waiting: &AtomicBool) {
        let mut end = self.batch_end();
        if self.opts.pace == Pace::Normal {
            // The batch ends at the next tick, so that a tick comes
            // within one batch, and the idle passes count at the
            // rate of the time base.
            // If the ticks are behind the wall clock, a batch is 1 ms
            // of instructions. A machine without a rate takes the host time at each
            // instruction, and its batch has `Machine::batch` instructions.
            self.wall_ticks();
            if let Some(per_ms) = self.m.rate() {
                let mut left = self.next_tick().saturating_duration_since(Instant::now());
                if left.is_zero() {
                    left = Duration::from_millis(1);
                }
                // The panel needs its samples at times that do not
                // follow the ticks.
                if !self.m.own_lamps() {
                    left = left.min(self.feed.wait());
                }
                let n = instructions_in(left, per_ms);
                end = end.min(self.m.count() + n.max(1));
            }
        }
        if (self.opts.pace != Pace::Normal || self.m.rate().is_none())
            && self.feed.watched()
            && !self.m.own_lamps()
            && let Some(batch) = self.m.batch()
        {
            // The sample after the batch is at a random place: a guest can have a loop
            // whose length divides the batch. The place does not change what the guest
            // does.
            end = end.min(self.m.count() + batch - self.feed.random(batch));
        }
        let watch = self.script.as_ref().is_some_and(|r| r.wait.is_some());
        while self.m.count() < end {
            let before = self.m.output().len();
            let r = if self.opts.idle {
                self.m.step_idle(end, waiting).map(|n| self.skipped += n)
            } else {
                self.m.step()
            };
            if let Err(s) = r {
                self.note_stop(s);
                break;
            }
            // Without a batch, the machine has no other end when it only waits for the clock or for a request.
            if self.m.batch().is_none() && self.m.idle() {
                break;
            }
            if watch && self.m.output().len() != before && self.script_match(before) {
                break;
            }
            if waiting.load(Ordering::Relaxed) {
                break;
            }
        }
    }

    /// The time of the wall clock at which the next batch starts, if it must wait.
    /// `skipped` is the idle time before the last batch.
    fn due(&mut self, skipped: u64) -> Option<Instant> {
        match self.opts.pace {
            Pace::Fast => None,
            Pace::Realtime => {
                let ns = self.m.virtual_ns().saturating_sub(self.base.1);
                let due = self.base.0 + Duration::from_nanos(ns);
                let now = Instant::now();
                if now > due + LATE {
                    self.base = (now, self.m.virtual_ns());
                }
                Some(due)
            }
            Pace::Normal => {
                if self.skipped == skipped || !self.m.idle() {
                    return None;
                }
                // With a rate, the idle passes count at it. Without one they take no
                // time, and the host sleeps to the next tick.
                Some(match self.m.rate() {
                    Some(per_ms) => (Instant::now() + virtual_time(self.skipped - skipped, per_ms))
                        .min(self.next_tick()),
                    None => self.next_tick(),
                })
            }
        }
    }

    /// Wait for the wall clock. Requests come in during the wait.
    fn wait(&mut self, due: Instant, rx: &Inbox<M>, connected: &mut bool) {
        while self.running && !self.quit {
            let now = Instant::now();
            if due <= now {
                break;
            }
            if !*connected {
                std::thread::sleep(due - now);
                break;
            }
            match rx.recv_timeout(due - now) {
                Ok(r) => {
                    self.request(r);
                    // A datagram or a character gives the guest work at once, and not at the next tick.
                    if self.opts.pace == Pace::Normal && !self.m.idle() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => *connected = false,
            }
        }
    }
}
