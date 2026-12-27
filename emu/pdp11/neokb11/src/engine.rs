//! The loop of the machine: pace, output, commands, scripts and lamps.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::time::{Duration, Instant};

use front_panel::{Feed, Shares};
use kb11_machine::{Cycle, INSTRUCTION, Machine, State, Time};

use crate::command::{Command, HELP};
use crate::panel::{Console, sample};

/// The time between two looks at the requests and at the script.
const BATCH: Time = 1000;
/// A script types when the terminal had no output for this time.
const QUIET: Time = 200_000;
/// The limit of an `expect` without `--steps`.
const EXPECT: Time = 1_000_000_000;
/// A host that is later than this does not catch up.
const LATE: Duration = Duration::from_millis(100);
/// The time between two looks at the requests while the processor stops.
const STOPPED: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// An instruction takes `kb11_machine::INSTRUCTION`.
    Realtime,
    /// As fast as possible. The time of the machine is not that of the wall.
    Fast,
}

/// What the terminal and the control socket ask.
pub enum Request {
    Keys(Vec<u8>),
    Command(Command, Sender<Result<String, String>>),
    /// The operator has the terminal: keep the output.
    Hold(bool),
    Panel(SyncSender<Shares>),
}

#[derive(Default)]
struct Script {
    name: String,
    steps: VecDeque<(usize, Command)>,
    /// The place in the output after the last match.
    from: usize,
    /// The time of the last step.
    at: Time,
    /// The limit of the `expect` at the front.
    until: Option<Time>,
}

pub struct Engine {
    pub m: Machine,
    pace: Pace,
    running: bool,
    script: Script,
    console: Console,
    feed: Feed,
    /// The time of the wall at the time 0 of the machine.
    start: Instant,
    /// The output that the terminal has.
    printed: usize,
    held: bool,
    exit: Option<u8>,
}

impl Engine {
    pub fn new(m: Machine, pace: Pace) -> Self {
        Self {
            m,
            pace,
            running: false,
            script: Script::default(),
            console: Console::default(),
            feed: Feed::default(),
            start: Instant::now(),
            printed: 0,
            held: false,
            exit: None,
        }
    }

    pub fn set_script(&mut self, name: String, steps: Vec<(usize, Command)>) {
        self.script = Script {
            name,
            steps: steps.into(),
            ..Script::default()
        };
    }

    /// Runs to the end of the program, and gives its exit status.
    pub fn run(&mut self, requests: &Receiver<Request>) -> u8 {
        loop {
            let wait = self.ahead();
            match requests.recv_timeout(wait) {
                Ok(r) => {
                    self.request(r);
                    // Another request can wait: the machine does not.
                    while let Ok(r) = requests.try_recv() {
                        self.request(r);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                // Without a terminal and a socket, only the script can go on.
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(wait),
            }
            self.script_steps();
            if let Some(status) = self.exit {
                self.print();
                return status;
            }
            if self.running {
                self.batch();
            } else {
                self.lamps(true);
            }
            self.print();
        }
    }

    /// The time that the machine is before the wall.
    fn ahead(&mut self) -> Duration {
        if !self.running {
            return STOPPED;
        }
        if self.pace == Pace::Fast {
            return Duration::ZERO;
        }
        let machine = self.start + self.elapsed();
        let now = Instant::now();
        if now > machine + LATE {
            self.synchronize();
        }
        machine.saturating_duration_since(now)
    }

    /// The time of the machine, in the units of the wall.
    fn elapsed(&self) -> Duration {
        Duration::from_nanos(self.m.time() * INSTRUCTION.as_nanos() as u64)
    }

    /// The time of the machine is that of the wall now.
    fn synchronize(&mut self) {
        let now = Instant::now();
        self.start = now.checked_sub(self.elapsed()).unwrap_or(now);
    }

    fn set_running(&mut self, running: bool) {
        self.running = running;
        self.console.access = None;
        self.synchronize();
    }

    /// One batch. It ends at the same instruction with a panel and without one.
    fn batch(&mut self) {
        let end = self.m.time() + BATCH;
        let state = if self.feed.watched() {
            // The sample is at a random place: a program can have a loop whose
            // length divides the batch.
            self.m.run(end - self.feed.random(BATCH));
            self.lamps(false);
            self.m.run(end)
        } else {
            self.m.run(end)
        };
        if state == State::Halt {
            self.set_running(false);
            self.notice(&format!("HALT before {:06o}", self.m.cpu.registers()[7]));
        }
    }

    fn lamps(&mut self, force: bool) {
        if !self.feed.watched() {
            return;
        }
        if let Some(now) = self.feed.due(self.pace == Pace::Fast, force) {
            let s = sample(&self.m, &self.console, self.running);
            self.feed.sample(s, now);
        }
    }

    // ---- The terminal ------------------------------------------------------------------

    fn print(&mut self) {
        let output = &self.m.bus.console.output[self.printed..];
        if self.held || output.is_empty() {
            return;
        }
        self.printed += output.len();
        let text: Vec<u8> = output
            .iter()
            .map(|c| c & 0o177)
            .filter(|c| *c != 0)
            .collect();
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&text).and_then(|()| out.flush());
    }

    /// A message of the program. The terminal is in raw mode.
    fn notice(&mut self, text: &str) {
        self.print();
        eprint!("\r\nneokb11: {text}\r\n");
    }

    fn request(&mut self, r: Request) {
        match r {
            Request::Keys(keys) => self.m.bus.type_text(&keys),
            Request::Hold(held) => self.held = held,
            Request::Panel(client) => self.feed.connect(client),
            Request::Command(c, reply) => {
                let _ = reply.send(self.command(c));
            }
        }
    }

    // ---- The scripts -------------------------------------------------------------------

    /// The steps that can go on now.
    fn script_steps(&mut self) {
        while self.exit.is_none()
            && let Some((line, command)) = self.script.steps.front().cloned()
        {
            let now = self.m.time();
            let output = &self.m.bus.console;
            let result = match &command {
                Command::Expect(text, limit) => {
                    let until = *self
                        .script
                        .until
                        .get_or_insert(now + limit.unwrap_or(EXPECT));
                    let new = output.output[self.script.from..].iter();
                    let new: Vec<u8> = new.map(|c| c & 0o177).collect();
                    let found = new.windows(text.len().max(1)).position(|w| w == text);
                    match found {
                        Some(place) => {
                            self.script.from += place + text.len();
                            Ok(String::new())
                        }
                        None if !self.running => Err("expect: the processor stopped".into()),
                        None if now >= until => Err("expect: the text did not come".into()),
                        None => return,
                    }
                }
                Command::Send(_) => {
                    let quiet = now >= output.output_at.max(self.script.at) + QUIET;
                    if self.running && !(quiet && output.input_done()) {
                        return;
                    }
                    self.command(command)
                }
                _ => self.command(command),
            };
            self.script.steps.pop_front();
            (self.script.at, self.script.until) = (now, None);
            match result {
                Ok(text) if text.is_empty() => {}
                Ok(text) => self.notice(&text),
                Err(e) => {
                    self.notice(&format!("{}:{line}: {e}", self.script.name));
                    self.exit = Some(1);
                }
            }
        }
    }

    // ---- The commands ------------------------------------------------------------------

    pub fn command(&mut self, command: Command) -> Result<String, String> {
        match command {
            Command::Help => return Ok(HELP.into()),
            Command::Quit => self.exit = Some(0),
            Command::Boot(unit) => {
                self.m.boot_disk(unit)?;
                self.set_running(true);
            }
            Command::Attach(unit, path, read_only) => {
                let file = File::options().read(true).write(!read_only).open(&path);
                let file = file.map_err(|e| format!("{}: {e}", path.display()))?;
                self.m
                    .attach_disk(unit, file, read_only)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
            }
            Command::Detach(unit) => self.m.bus.disk.detach(unit),
            Command::Show => return Ok(self.show()),
            Command::Halt => self.set_running(false),
            Command::Continue => {
                self.m.cpu.resume();
                self.set_running(true);
            }
            Command::Step(n) => {
                self.set_running(false);
                self.m.cpu.resume();
                for _ in 0..n {
                    let next = self.m.time() + 1;
                    if self.m.step(next) == State::Halt {
                        break;
                    }
                }
                return Ok(self.show());
            }
            Command::Start(pc) => {
                self.m.start(pc);
                self.set_running(true);
            }
            Command::Examine(address, n) => return self.examine(address, n),
            Command::Deposit(address, words) => {
                for (n, word) in words.into_iter().enumerate() {
                    let address = (address & !1) + 2 * n as u32;
                    self.access(address, Some(word))?;
                }
            }
            Command::AddressSelect(p) => self.console.address_select = p,
            Command::DataSelect(p) => self.console.data_select = p,
            Command::Switches(word) => self.m.cpu.switches = word,
            Command::Send(text) => self.m.bus.type_text(&text),
            Command::Expect(..) => return Err("expect is for scripts".into()),
        }
        Ok(String::new())
    }

    fn show(&self) -> String {
        let r = self.m.cpu.registers();
        let names = ["R0", "R1", "R2", "R3", "R4", "R5", "SP", "PC"];
        let registers: Vec<String> = names
            .iter()
            .zip(r)
            .map(|(name, value)| format!("{name} {value:06o}"))
            .collect();
        let state = match self.m.cpu.state() {
            _ if !self.running => "stopped",
            State::Wait => "in a WAIT",
            _ => "running",
        };
        format!(
            "{}\nPS {:06o}  CPU error {:06o}  {state} at {} instructions",
            registers.join("  "),
            self.m.cpu.ps(),
            self.m.cpu.error(),
            self.m.time()
        )
    }

    /// An access of the operator, as EXAM and DEP do.
    fn access(&mut self, address: u32, write: Option<u16>) -> Result<u16, String> {
        let word = self
            .m
            .access(address, write)
            .ok_or_else(|| format!("{address:o}: nothing answers"))?;
        self.console.access = Some(Cycle {
            address,
            data: word,
            no_answer: false,
        });
        Ok(word)
    }

    fn examine(&mut self, address: u32, n: u32) -> Result<String, String> {
        let mut text = String::new();
        for n in 0..n.min(0o10000) {
            let address = (address & !1) + 2 * n;
            if n % 8 == 0 {
                let end = if n == 0 { "" } else { "\n" };
                text += &format!("{end}{address:08o}:");
            }
            text += &format!(" {:06o}", self.access(address, None)?);
        }
        Ok(text)
    }
}
