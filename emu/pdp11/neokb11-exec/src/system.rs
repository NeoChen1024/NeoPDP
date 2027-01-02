//! The processes, and the system calls (`/usr/src/sys/sys/init_sysent.c`).

use std::collections::HashMap;
use std::fs::{self, OpenOptions, Permissions};
use std::io::IsTerminal;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kb11_core_soft::State as Processor;
use kb11_soft_jit::Jit;

use crate::detail::{Recorder, steps};
use crate::error::*;
use crate::files::{Files, Object, Transfer, directory};
use crate::image::{self, Wrong};
use crate::names::Names;
use crate::process::*;
use crate::space::Space;
use crate::terminal::Terminal;

/// The instructions of a process before the next one runs.
const TURN: u64 = 1_000_000;
/// The first process of the program.
const FIRST: u16 = 2;
/// The size of a page of 2.11BSD, for `getpagesize`.
const CLICKS: u16 = 1024;

/// How a system call ends.
pub(crate) enum Done {
    Value(u16),
    /// R0 and R1.
    Two(u16, u16),
    Error(u16),
    /// It must wait, and the program does it again.
    Again,
    /// The program goes on at another place, or not at all.
    Moved,
}

impl From<Result<u16, u16>> for Done {
    fn from(r: Result<u16, u16>) -> Self {
        match r {
            Ok(value) => Done::Value(value),
            Err(error) => Done::Error(error),
        }
    }
}

pub struct System {
    names: Names,
    files: Files,
    pub(crate) processes: Vec<Process>,
    last: u16,
    /// The number of a file of the host for the program, which has 16 bits for it.
    numbers: HashMap<(u64, u64), u16>,
    /// The messages of calls that this program does not have.
    told: Vec<u16>,
    pub instructions: u64,
    /// The samples for the core in the PL.
    pub detail: Option<Recorder>,
    /// Optional SLJIT accelerator (`--jit`).
    pub jit: Option<Jit>,
    /// Space ID currently mirrored in `jit`.
    jit_space_id: u64,
}

fn long(value: u32) -> [u16; 2] {
    [(value >> 16) as u16, value as u16]
}

fn host<T>(result: std::io::Result<T>) -> Result<T, u16> {
    result.map_err(|e| number(&e))
}

/// A standard file of this program, if it is a regular file, or `other`.
fn regular(file: impl AsFd, other: Object) -> Object {
    let file = file.as_fd().try_clone_to_owned().map(fs::File::from);
    match file {
        Ok(file) if file.metadata().is_ok_and(|m| m.is_file()) => Object::File(file),
        _ => other,
    }
}

impl System {
    pub fn new(names: Names) -> Self {
        Self {
            names,
            files: Files::default(),
            processes: Vec::new(),
            last: FIRST - 1,
            numbers: HashMap::new(),
            told: Vec::new(),
            instructions: 0,
            detail: None,
            jit: None,
            jit_space_id: 0,
        }
    }

    /// Runs a program and its children up to its end. The result is its status, as `wait` gives it.
    pub fn run(
        &mut self,
        name: &str,
        arguments: Vec<Vec<u8>>,
        environment: Vec<Vec<u8>>,
        at: &str,
    ) -> Result<u16, String> {
        let error = |e: u16| format!("{name}: error {e} of 2.11BSD");
        let (image, name, program) = self
            .program(Path::new(at), name.as_bytes(), arguments, &environment)
            .map_err(error)?;
        let mut process = Process::new(FIRST, name, image, at.into());
        process.program = program;
        self.last = FIRST;
        self.files.terminal = Terminal::open(FIRST);
        // A standard file that is a terminal is that of the host. The program can seek in a regular file.
        let has = self.files.terminal.is_some();
        let of = |is: bool, other| if has && is { Object::Terminal } else { other };
        let input = of(true, regular(std::io::stdin(), Object::Input));
        let output = of(
            std::io::stdout().is_terminal(),
            regular(std::io::stdout(), Object::Output),
        );
        let error = of(
            std::io::stderr().is_terminal(),
            regular(std::io::stderr(), Object::Error),
        );
        for (n, object) in [input, output, error].into_iter().enumerate() {
            let file = self.files.add(object);
            process.files[n] = Some(Descriptor {
                file,
                closes: false,
            });
        }
        self.processes.push(process);
        let mut turn = 0;
        loop {
            self.alarms();
            let count = self.processes.len();
            let next = (0..count)
                .map(|n| (turn + n) % count)
                .find(|&n| self.processes[n].is_ready());
            match next {
                Some(n) => {
                    self.keys(Some(Duration::ZERO));
                    self.turn(n);
                    turn = n + 1;
                }
                None => {
                    let first = self.processes.iter().find(|p| p.id == FIRST);
                    if let Some(State::Ended(status)) = first.map(|p| p.state) {
                        return Ok(status);
                    }
                    let times = self.processes.iter().flat_map(|p| match p.state {
                        State::Sleeps(until) => [p.alarm, Some(until)],
                        _ => [p.alarm, None],
                    });
                    let next = times.flatten().min();
                    let time = next.map(|at| at.saturating_duration_since(Instant::now()));
                    if self.files.terminal.as_ref().is_some_and(|t| !t.is_closed()) {
                        self.keys(time);
                    } else if let Some(time) = time {
                        std::thread::sleep(time);
                    } else {
                        return Err("all processes wait".into());
                    }
                }
            }
            self.remove();
        }
    }

    /// The new keys of the terminal, and their signals.
    fn keys(&mut self, wait: Option<Duration>) {
        let Some(terminal) = &mut self.files.terminal else {
            return;
        };
        let Some(signals) = terminal.keys(wait) else {
            return;
        };
        let group = terminal.line.modes.group;
        for p in self.processes.iter_mut().filter(|p| p.group == group) {
            signals.iter().for_each(|&signal| p.signal(signal));
        }
        self.wake();
    }

    /// Those whose parent ended have no one who waits for them.
    fn remove(&mut self) {
        let ids: Vec<u16> = self
            .processes
            .iter()
            .filter(|p| !matches!(p.state, State::Ended(_)))
            .map(|p| p.id)
            .collect();
        self.processes.retain(|p| {
            !matches!(p.state, State::Ended(_)) || p.id == FIRST || ids.contains(&p.parent)
        });
    }

    fn alarms(&mut self) {
        let now = Instant::now();
        for p in &mut self.processes {
            if p.alarm.is_some_and(|at| at <= now) {
                p.alarm = (!p.again.is_zero()).then(|| now + p.again);
                p.signal(SIGALRM);
            }
            if let State::Sleeps(until) = p.state
                && until <= now
            {
                p.finish(Ok(0));
                p.state = State::Runs;
            }
        }
    }

    /// Something changed for which a system call can wait.
    fn wake(&mut self) {
        for p in &mut self.processes {
            if p.state == State::Waits {
                p.state = State::Runs;
            }
        }
    }

    fn turn(&mut self, n: usize) {
        let mut left = TURN;
        while left != 0 && self.processes[n].is_ready() {
            if let Some(signal) = self.processes[n].deliver() {
                self.end(n, signal as u16);
                return;
            }
            match self.processes[n].state {
                State::Runs => {}
                State::Stopped(_) => {
                    self.tell_parent(n);
                    return;
                }
                // The signals had no effect, so the process still waits.
                _ => return,
            }
            let p = &mut self.processes[n];
            let start = Instant::now();
            let done = match (&mut self.detail, &mut self.jit) {
                (Some(detail), _) => detail.steps(p, left),
                (None, Some(jit)) => {
                    if self.jit_space_id != p.space.id {
                        jit.flush();
                        self.jit_space_id = p.space.id;
                        p.space.clear_dirty();
                    } else {
                        for (pa, len) in p.space.take_dirty() {
                            jit.invalidate_phys(pa, len);
                        }
                    }
                    let n = jit.run(&mut p.cpu, &mut p.space, left);
                    // Match `detail::steps`, which does not count the trap vector's HALT.
                    if p.cpu.state() == Processor::Halt {
                        n.saturating_sub(1)
                    } else {
                        n
                    }
                }
                (None, None) => steps(p, left),
            };
            left -= done;
            p.time += start.elapsed();
            p.instructions += done;
            self.instructions += done;
            if p.cpu.state() == Processor::Halt {
                self.trap(n);
            }
        }
    }

    fn trap(&mut self, n: usize) {
        let p = &mut self.processes[n];
        let trap = p.space.trap(&mut p.cpu);
        let sp = p.cpu.all_registers()[15];
        Space::go(&mut p.cpu, trap.pc, trap.ps);
        p.cpu.set_register(6, sp);
        if trap.vector == 0o250 {
            let pc = p.space.undo(&mut p.cpu);
            // The kernel also takes SP as the instruction left it: a push is below the stack only then.
            let grows = p.space.grow(sp);
            let sp = p.register(6);
            if grows {
                p.space.map(&mut p.cpu);
            }
            Space::go(&mut p.cpu, pc, trap.ps);
            p.cpu.set_register(6, sp);
            if grows {
                return;
            }
        }
        let overlay = p.register(0);
        if trap.vector == 0o30 && (1..=p.space.overlays.count).contains(&overlay) {
            p.space.overlays.now = overlay;
            p.space.map(&mut p.cpu);
            Space::go(&mut p.cpu, trap.pc, trap.ps);
            p.cpu.set_register(6, sp);
            return;
        }
        let signal = match trap.vector {
            0o34 => {
                p.call = trap.pc.wrapping_sub(2);
                let number = p.space.instruction(p.call) & 0o377;
                return self.call(n, number);
            }
            4 => SIGBUS,
            0o10 => SIGILL,
            0o14 => SIGTRAP,
            0o20 => SIGIOT,
            0o30 => SIGEMT,
            0o244 => SIGFPE,
            _ => SIGSEGV,
        };
        if trap.vector == 0o14 {
            // The next instruction has no trap.
            Space::go(&mut p.cpu, trap.pc, trap.ps & !TRACE);
            p.cpu.set_register(6, sp);
        }
        if p.traced.is_some() {
            p.signal(signal);
        } else if p.actions[signal].handler <= 1 || p.blocked & 1 << (signal - 1) != 0 {
            eprintln!(
                "neokb11-exec: {}: signal {signal} at {:06o}",
                p.name, trap.pc
            );
            self.end(n, signal as u16);
        } else {
            p.signal(signal);
        }
    }

    fn call(&mut self, n: usize, number: u16) {
        let sp = self.processes[n].register(6);
        let space = &mut self.processes[n].space;
        let a: [u16; 6] = std::array::from_fn(|k| space.word(sp.wrapping_add(2 + 2 * k as u16)));
        match self.system_call(n, number, a) {
            Done::Value(value) => self.processes[n].finish(Ok(value)),
            Done::Two(r0, r1) => {
                self.processes[n].cpu.set_register(1, r1);
                self.processes[n].finish(Ok(r0));
            }
            Done::Error(error) => self.processes[n].finish(Err(error)),
            Done::Again => {
                let p = &mut self.processes[n];
                let ps = p.cpu.ps();
                Space::go(&mut p.cpu, p.call, ps);
                p.cpu.set_register(6, sp);
                p.state = State::Waits;
                p.again_call = true;
                return;
            }
            Done::Moved => {}
        }
        self.processes[n].again_call = false;
    }

    fn system_call(&mut self, n: usize, number: u16, a: [u16; 6]) -> Done {
        let done = |r: Result<(), u16>| Done::from(r.map(|()| 0));
        let id = |s: &Self| s.processes[n].id;
        match number {
            1 => {
                self.end(n, (a[0] & 0o377) << 8);
                Done::Moved
            }
            2 => self.fork(n, false),
            66 => self.fork(n, true),
            3 => self.transfer(n, a[0], &[(a[1], a[2])], false),
            4 => self.transfer(n, a[0], &[(a[1], a[2])], true),
            120 | 121 => {
                let space = &mut self.processes[n].space;
                let parts: Vec<_> = (0..a[2].min(16))
                    .map(|k| a[1].wrapping_add(4 * k))
                    .collect();
                let parts: Vec<_> = parts
                    .iter()
                    .map(|&at| (space.word(at), space.word(at.wrapping_add(2))))
                    .collect();
                self.transfer(n, a[0], &parts, number == 121)
            }
            5 => self.open(n, a[0], a[1], a[2]).into(),
            6 => self.close(n, a[0]).into(),
            7 => self.wait(n, a[0], a[1], a[2], a[3]),
            9 => done(
                self.two(n, a[0], a[1], false)
                    .and_then(|(old, new)| host(fs::hard_link(old, new))),
            ),
            10 => done(
                self.find(n, a[0], false)
                    .and_then(|f| host(fs::remove_file(f))),
            ),
            11 => self.exec(n, a[0], a[1], 0),
            59 => self.exec(n, a[0], a[1], a[2]),
            12 => self.change_directory(n, a[0]).into(),
            13 => self.return_to_directory(n, a[0]).into(),
            93 => self.select(n, a),
            15 => done(self.find(n, a[0], true).and_then(|f| {
                host(fs::set_permissions(
                    f,
                    Permissions::from_mode(u32::from(a[1])),
                ))
            })),
            124 => done(
                self.file(n, a[0])
                    .and_then(|f| host(f.set_permissions(Permissions::from_mode(u32::from(a[1]))))),
            ),
            // The owner and the flags of a file do not change.
            16 | 17 | 18 | 123 => Done::Value(0),
            19 => {
                let offset = (i32::from(a[1] as i16) << 16) | i32::from(a[2]);
                match self
                    .descriptor(n, a[0])
                    .and_then(|file| self.files.seek(file, offset, a[3]))
                {
                    Ok(at) => Done::Two((at >> 16) as u16, at as u16),
                    Err(e) => Done::Error(e),
                }
            }
            20 => Done::Value(id(self)),
            27 => Done::Value(self.processes[n].parent),
            // The user is root.
            24 | 25 | 47 | 48 => Done::Value(0),
            45 | 46 | 49 | 50 | 79 | 80 => Done::Value(0),
            23 => self.information(n, a),
            31 => self.action(n, a),
            32 => {
                let p = &mut self.processes[n];
                let old = p.blocked;
                if a[1] != 0 {
                    let set = p.space.long(a[1]);
                    match a[0] {
                        1 => p.block(old | set),
                        2 => p.block(old & !set),
                        3 => p.block(set),
                        _ => return Done::Error(EINVAL),
                    }
                }
                if a[2] != 0 {
                    p.space.set_long(a[2], old);
                }
                Done::Value(0)
            }
            107 => {
                let p = &mut self.processes[n];
                let mask = p.space.long(a[0]);
                p.state = State::Suspended(p.blocked);
                p.block(mask);
                Done::Moved
            }
            103 => {
                self.processes[n].return_from_handler(a[0]);
                Done::Moved
            }
            35 | 112 => Done::Value(0),
            26 => self.ptrace(n, a),
            37 | 146 => self.kill(n, a[0], a[1], number == 146).into(),
            33 => done(
                self.find(n, a[0], true)
                    .and_then(|f| host(fs::metadata(f)))
                    .and_then(|m| {
                        let executes = m.is_dir() || m.mode() & 0o111 != 0;
                        if a[1] & 1 != 0 && !executes {
                            Err(EACCES)
                        } else {
                            Ok(())
                        }
                    }),
            ),
            36 | 95 | 131 => Done::Value(0),
            38 | 40 => {
                let file = self.find(n, a[0], number == 38);
                let data = file.and_then(|f| {
                    host(if number == 38 {
                        fs::metadata(f)
                    } else {
                        fs::symlink_metadata(f)
                    })
                });
                done(data.and_then(|m| self.status(n, a[1], Some(&m))))
            }
            62 => done(self.descriptor(n, a[0]).and_then(|file| {
                let data = match self.files.object(file) {
                    Object::File(f) => Some(host(f.metadata())?),
                    Object::Directory(_, _, name) => {
                        let (_, path) = self.names.find(name, b".", true)?;
                        Some(host(fs::metadata(path))?)
                    }
                    _ => None,
                };
                self.status(n, a[1], data.as_ref())
            })),
            39 => done(self.give(n, a[0], &b"root\0"[..usize::from(a[1]).min(5)])),
            41 => self
                .descriptor(n, a[0])
                .and_then(|file| self.new_descriptor(n, file, 0))
                .into(),
            90 => self.duplicate(n, a[0], a[1]).into(),
            42 => {
                let (reads, writes) = self.files.pipe();
                let first = self.place(n, reads, 0);
                let second = self.place(n, writes, 0);
                match (first, second) {
                    (Ok(first), Ok(second)) => Done::Two(first, second),
                    (Err(e), _) | (_, Err(e)) => Done::Error(e),
                }
            }
            54 => done(self.request(n, a)),
            57 => done(self.text(n, a[0]).and_then(|target| {
                let link = self.find(n, a[1], false)?;
                host(std::os::unix::fs::symlink(
                    std::ffi::OsStr::from_bytes(&target),
                    link,
                ))
            })),
            58 => match self
                .find(n, a[0], false)
                .and_then(|f| host(fs::read_link(f)))
            {
                Ok(target) => {
                    let bytes = target.as_os_str().as_bytes();
                    let count = bytes.len().min(a[2].into());
                    self.give(n, a[1], &bytes[..count])
                        .map(|()| count as u16)
                        .into()
                }
                Err(e) => Done::Error(e),
            },
            60 => Done::Value(std::mem::replace(&mut self.processes[n].mask, a[0] & 0o777)),
            69 => {
                let p = &mut self.processes[n];
                if !p.space.set_end(a[0].into()) {
                    return Done::Error(ENOMEM);
                }
                p.map();
                Done::Value(0)
            }
            81 => Done::Value(self.processes[n].group),
            82 => {
                let process = if a[0] == 0 { id(self) } else { a[0] };
                match self.processes.iter_mut().find(|p| p.id == process) {
                    Some(p) => {
                        p.group = a[1];
                        Done::Value(0)
                    }
                    None => Done::Error(ESRCH),
                }
            }
            83 => self.timer(n, a),
            86 => done(self.give(n, a[1], &[0; 16])),
            89 => Done::Value(DESCRIPTORS as u16),
            92 => self.control(n, a).into(),
            96 | 100 => Done::Value(0),
            116 => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default();
                done(self.set_time(n, a[0], now).and_then(|()| {
                    if a[1] == 0 {
                        Ok(())
                    } else {
                        self.give(n, a[1], &[0; 4])
                    }
                }))
            }
            117 => {
                let p = &self.processes[n];
                let time = if a[0] == 0 { p.time } else { p.children };
                done(self.set_usage(n, a[1], time))
            }
            128 => done(
                self.two(n, a[0], a[1], false)
                    .and_then(|(old, new)| host(fs::rename(old, new))),
            ),
            129 => done(self.find(n, a[0], true).and_then(|f| {
                let file = host(OpenOptions::new().write(true).open(f))?;
                host(file.set_len(u64::from(a[1]) << 16 | u64::from(a[2])))
            })),
            130 => done(
                self.file(n, a[0])
                    .and_then(|f| host(f.set_len(u64::from(a[1]) << 16 | u64::from(a[2])))),
            ),
            136 => {
                let mode = u32::from(a[1] & !self.processes[n].mask) & 0o777;
                done(self.find(n, a[0], false).and_then(|f| {
                    host(fs::create_dir(&f))?;
                    host(fs::set_permissions(f, Permissions::from_mode(mode)))
                }))
            }
            137 => done(
                self.find(n, a[0], false)
                    .and_then(|f| host(fs::remove_dir(f))),
            ),
            138 => {
                let space = &mut self.processes[n].space;
                let [read, written] = [a[1], a[1].wrapping_add(8)].map(|at| {
                    let (seconds, micro) = (space.long(at), space.long(at.wrapping_add(4)));
                    UNIX_EPOCH + Duration::new(seconds.into(), micro.min(999_999) * 1000)
                });
                done(self.find(n, a[0], true).and_then(|f| {
                    let file = host(OpenOptions::new().append(true).open(f))?;
                    host(
                        file.set_times(
                            fs::FileTimes::new()
                                .set_accessed(read)
                                .set_modified(written),
                        ),
                    )
                }))
            }
            144 => {
                let limit = long(0x7fff_ffff).map(u16::to_le_bytes).concat();
                done(self.give(n, a[1], &[limit.clone(), limit].concat()))
            }
            145 => Done::Value(0),
            _ => {
                if !self.told.contains(&number) {
                    self.told.push(number);
                    eprintln!(
                        "neokb11-exec: {}: no system call {number}",
                        self.processes[n].name
                    );
                }
                Done::Error(EINVAL)
            }
        }
    }

    // ---- The arguments ---------------------------------------------------------------

    fn text(&mut self, n: usize, address: u16) -> Result<Vec<u8>, u16> {
        let space = &mut self.processes[n].space;
        let mut text = Vec::new();
        loop {
            match space.byte(address.wrapping_add(text.len() as u16)) {
                0 => return Ok(text),
                _ if text.len() > 8192 => return Err(EFAULT),
                byte => text.push(byte),
            }
        }
    }

    fn find(&mut self, n: usize, address: u16, last: bool) -> Result<PathBuf, u16> {
        let name = self.text(n, address)?;
        Ok(self
            .names
            .find(&self.processes[n].directory, &name, last)?
            .1)
    }

    fn two(
        &mut self,
        n: usize,
        first: u16,
        second: u16,
        last: bool,
    ) -> Result<(PathBuf, PathBuf), u16> {
        Ok((self.find(n, first, last)?, self.find(n, second, last)?))
    }

    /// Writes bytes into the memory of the process.
    fn give(&mut self, n: usize, address: u16, bytes: &[u8]) -> Result<(), u16> {
        let space = &mut self.processes[n].space;
        if !space.has(address, bytes.len() as u32, true) {
            return Err(EFAULT);
        }
        space.set_bytes(address, bytes);
        Ok(())
    }

    fn set_time(&mut self, n: usize, address: u16, time: Duration) -> Result<(), u16> {
        let words = [long(time.as_secs() as u32), long(time.subsec_micros())].concat();
        self.give(
            n,
            address,
            &words
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect::<Vec<_>>(),
        )
    }

    /// `struct rusage`: only the time of the user mode.
    fn set_usage(&mut self, n: usize, address: u16, time: Duration) -> Result<(), u16> {
        self.give(n, address, &[0; 72])?;
        self.set_time(n, address, time)
    }

    // ---- The files -------------------------------------------------------------------

    fn descriptor(&self, n: usize, number: u16) -> Result<usize, u16> {
        let files = &self.processes[n].files;
        files
            .get(usize::from(number))
            .copied()
            .flatten()
            .map(|d| d.file)
            .ok_or(EBADF)
    }

    fn file(&mut self, n: usize, number: u16) -> Result<&mut fs::File, u16> {
        let file = self.descriptor(n, number)?;
        match self.files.object(file) {
            Object::File(file) => Ok(file),
            _ => Err(EINVAL),
        }
    }

    /// The first free descriptor from `first` on for an open file, which has a count for it already.
    fn place(&mut self, n: usize, file: usize, first: u16) -> Result<u16, u16> {
        let files = &mut self.processes[n].files;
        match (usize::from(first)..DESCRIPTORS).find(|&k| files[k].is_none()) {
            Some(k) => {
                files[k] = Some(Descriptor {
                    file,
                    closes: false,
                });
                Ok(k as u16)
            }
            None => {
                self.files.close(file);
                Err(EMFILE)
            }
        }
    }

    fn new_descriptor(&mut self, n: usize, file: usize, first: u16) -> Result<u16, u16> {
        self.files.share(file);
        self.place(n, file, first)
    }

    fn duplicate(&mut self, n: usize, old: u16, new: u16) -> Result<u16, u16> {
        let file = self.descriptor(n, old)?;
        if usize::from(new) >= DESCRIPTORS {
            return Err(EBADF);
        }
        if old != new {
            self.files.share(file);
            let _ = self.close(n, new);
            self.processes[n].files[usize::from(new)] = Some(Descriptor {
                file,
                closes: false,
            });
        }
        Ok(new)
    }

    fn close(&mut self, n: usize, number: u16) -> Result<u16, u16> {
        let file = self.descriptor(n, number)?;
        self.processes[n].files[usize::from(number)] = None;
        self.files.close(file);
        self.wake();
        Ok(0)
    }

    fn open(&mut self, n: usize, name: u16, flags: u16, mode: u16) -> Result<u16, u16> {
        const APPEND: u16 = 0x8;
        const CREATE: u16 = 0x200;
        const TRUNCATE: u16 = 0x400;
        const NEW: u16 = 0x800;
        let name = self.text(n, name)?;
        let (guest, path) =
            self.names
                .find(&self.processes[n].directory, &name, flags & NEW == 0)?;
        let writes = flags & 3 != 0;
        let object = match guest.as_os_str().as_bytes() {
            b"/dev/null" => Object::Null,
            b"/dev/tty" if self.files.terminal.is_some() => Object::Terminal,
            _ if path.is_dir() => {
                if writes {
                    return Err(EISDIR);
                }
                let list = host(self.names.list(&guest))?;
                let (names, numbers) = (&self.names, &mut self.numbers);
                // `getwd` needs the number that `stat` gives.
                let mut number = |name: &[u8]| {
                    let file = names.find(&guest, name, false).ok();
                    let data = file.and_then(|(_, host)| fs::symlink_metadata(host).ok());
                    data.map_or(0, |m| file_number(numbers, &m))
                };
                Object::Directory(directory(list, &mut number), 0, guest.clone())
            }
            _ => {
                let mode = u32::from(mode & !self.processes[n].mask) & 0o777;
                let file = OpenOptions::new()
                    .read(flags & 3 != 1)
                    .write(writes)
                    .append(writes && flags & APPEND != 0)
                    .create(writes && flags & CREATE != 0)
                    .truncate(writes && flags & TRUNCATE != 0)
                    .create_new(writes && flags & (CREATE | NEW) == CREATE | NEW)
                    .mode(mode)
                    .open(path);
                Object::File(host(file)?)
            }
        };
        let file = self.files.add(object);
        self.place(n, file, 0)
    }

    fn transfer(&mut self, n: usize, number: u16, parts: &[(u16, u16)], writes: bool) -> Done {
        let file = match self.descriptor(n, number) {
            Ok(file) => file,
            Err(e) => return Done::Error(e),
        };
        // The bytes before `given` are in the pipe already.
        let mut given = std::mem::take(&mut self.processes[n].given);
        let mut all = given;
        for &(address, count) in parts {
            let before = given.min(count);
            given -= before;
            let (address, count) = (address.wrapping_add(before), count - before);
            let space = &mut self.processes[n].space;
            if !space.has(address, count.into(), !writes) {
                return Done::Error(EFAULT);
            }
            let result = if writes {
                let bytes = space.bytes(address, count);
                self.files.write(file, &bytes)
            } else {
                match self.files.read(file, count.into()) {
                    Transfer::Done(bytes) => {
                        self.processes[n].space.set_bytes(address, &bytes);
                        Transfer::Done(bytes.len())
                    }
                    Transfer::Waits => Transfer::Waits,
                    Transfer::Error(e) => Transfer::Error(e),
                }
            };
            match result {
                Transfer::Done(done) => {
                    all += done as u16;
                    if done != usize::from(count) {
                        break;
                    }
                }
                Transfer::Waits if all == 0 => return Done::Again,
                Transfer::Waits => break,
                Transfer::Error(e) => {
                    if e == EPIPE {
                        self.processes[n].signal(SIGPIPE);
                    }
                    return Done::Error(e);
                }
            }
        }
        if matches!(self.files.object(file), Object::Pipe(..)) {
            self.wake();
            // The rest of a long write to a pipe waits for the reader.
            if writes && u32::from(all) < parts.iter().map(|p| u32::from(p.1)).sum() {
                self.processes[n].given = all;
                return Done::Again;
            }
        }
        Done::Value(all)
    }

    /// `struct stat`. Without data, it is a pipe or a terminal.
    fn status(&mut self, n: usize, address: u16, data: Option<&fs::Metadata>) -> Result<(), u16> {
        let mut words = vec![1, 0, 0o020_666, 1, 0, 0, 0];
        let (mut size, mut times) = (0, [0; 3]);
        if let Some(m) = data {
            words[1] = file_number(&mut self.numbers, m);
            words[2] = m.mode() as u16;
            words[3] = m.nlink().min(0x7fff) as u16;
            size = m.len().min(0x7fff_ffff) as u32;
            times = [m.atime(), m.mtime(), m.ctime()].map(|t| t as u32);
        }
        words.extend(long(size));
        for time in times {
            words.extend(long(time));
            words.push(0);
        }
        words.extend(long(1024));
        words.extend(long(size.div_ceil(512)));
        words.extend([0; 4]);
        self.give(
            n,
            address,
            &words
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect::<Vec<_>>(),
        )
    }

    fn change_directory(&mut self, n: usize, name: u16) -> Result<u16, u16> {
        let name = self.text(n, name)?;
        let (guest, path) = self.names.find(&self.processes[n].directory, &name, true)?;
        if !host(fs::metadata(path))?.is_dir() {
            return Err(ENOTDIR);
        }
        self.processes[n].directory = guest;
        Ok(0)
    }

    /// `ioctl`: the descriptor, two words of the request, and the address.
    fn request(&mut self, n: usize, a: [u16; 6]) -> Result<(), u16> {
        let file = self.descriptor(n, a[0])?;
        let [number, kind] = a[2].to_le_bytes();
        if kind == b'f' && (1..=2).contains(&number) {
            if let Some(d) = &mut self.processes[n].files[usize::from(a[0])] {
                d.closes = number == 1;
            }
            return Ok(());
        }
        let is_terminal = matches!(self.files.object(file), Object::Terminal);
        let Some(terminal) = self.files.terminal.as_mut().filter(|_| is_terminal) else {
            return Err(ENOTTY);
        };
        let space = &mut self.processes[n].space;
        let line = &mut terminal.line;
        let modes = &mut line.modes;
        let bytes: [u8; 6] = std::array::from_fn(|k| space.byte(a[3].wrapping_add(k as u16)));
        let word = u16::from_le_bytes([bytes[0], bytes[1]]);
        let result = match (kind, number) {
            (b't', 8) => {
                let flags = modes.flags.to_le_bytes();
                vec![
                    modes.speeds[0],
                    modes.speeds[1],
                    modes.erase,
                    modes.kill,
                    flags[0],
                    flags[1],
                ]
            }
            (b't', 9 | 10) => {
                modes.speeds = [bytes[0], bytes[1]];
                (modes.erase, modes.kill) = (bytes[2], bytes[3]);
                modes.flags = u16::from_le_bytes([bytes[4], bytes[5]]);
                line.changed(number == 9);
                vec![]
            }
            (b't', 16) => {
                line.changed(true);
                vec![]
            }
            (b't', 17) => {
                modes.keys = bytes;
                vec![]
            }
            (b't', 18) => modes.keys.to_vec(),
            (b't', 117) => {
                modes.more_keys = bytes;
                vec![]
            }
            (b't', 116) => modes.more_keys.to_vec(),
            (b't', 0) => modes.discipline.to_le_bytes().to_vec(),
            (b't', 124) => modes.local.to_le_bytes().to_vec(),
            (b't', 119) => modes.group.to_le_bytes().to_vec(),
            (b't', 104) => {
                let [lines, columns] = Terminal::size();
                [lines, columns, 0, 0]
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .collect()
            }
            (b'f', 127) => long(line.count() as u32)
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect(),
            (b't', 115) => vec![0; 2],
            (b't', 1 | 118 | 125..=127) => {
                match number {
                    1 => modes.discipline = word,
                    118 => modes.group = word,
                    125 => modes.local = word,
                    126 => modes.local &= !word,
                    _ => modes.local |= word,
                }
                vec![]
            }
            // The lines of a modem, and who can use the terminal.
            (b't', 2 | 13 | 14 | 103 | 110 | 111 | 113 | 120..=123) => vec![],
            _ => return Err(EINVAL),
        };
        self.give(n, a[3], &result)
    }

    /// `fchdir`: `find` and `rm` go back to a directory that they have open.
    fn return_to_directory(&mut self, n: usize, number: u16) -> Result<u16, u16> {
        let file = self.descriptor(n, number)?;
        match self.files.object(file) {
            Object::Directory(_, _, name) => {
                self.processes[n].directory = name.clone();
                Ok(0)
            }
            _ => Err(ENOTDIR),
        }
    }

    /// `select`: all files are ready. Without files, it waits for the time, as `sleep` needs it.
    fn select(&mut self, n: usize, a: [u16; 6]) -> Done {
        let files = (a[1..4].iter()).any(|&set| set != 0 && self.processes[n].space.long(set) != 0);
        let p = &mut self.processes[n];
        if files || a[4] == 0 {
            return Done::Value(1);
        }
        let (seconds, micro) = (p.space.long(a[4]), p.space.long(a[4].wrapping_add(4)));
        let time = Duration::new(seconds.into(), micro.min(999_999) * 1000);
        p.state = State::Sleeps(Instant::now() + time);
        Done::Moved
    }

    fn control(&mut self, n: usize, a: [u16; 6]) -> Result<u16, u16> {
        let file = self.descriptor(n, a[0])?;
        let closes = &mut self.processes[n].files[usize::from(a[0])]
            .as_mut()
            .ok_or(EBADF)?
            .closes;
        match a[1] {
            0 if usize::from(a[2]) >= DESCRIPTORS => Err(EINVAL),
            0 => self.new_descriptor(n, file, a[2]),
            1 => Ok((*closes).into()),
            2 => {
                *closes = a[2] & 1 != 0;
                Ok(0)
            }
            // The mode of the file: reads and writes.
            3 => Ok(2),
            4 => Ok(0),
            _ => Err(EINVAL),
        }
    }

    // ---- The processes ---------------------------------------------------------------

    fn fork(&mut self, n: usize, borrows: bool) -> Done {
        loop {
            self.last = if self.last >= 30_000 {
                FIRST + 1
            } else {
                self.last + 1
            };
            if self
                .processes
                .iter()
                .all(|p| p.id != self.last && p.group != self.last)
            {
                break;
            }
        }
        let id = self.last;
        let parent = self.processes[n].id;
        let mut child = Process {
            id,
            parent,
            borrows,
            alarm: None,
            pending: 0,
            instructions: 0,
            traced: None,
            time: Duration::ZERO,
            children: Duration::ZERO,
            ..self.processes[n].clone()
        };
        for d in child.files.iter().flatten() {
            self.files.share(d.file);
        }
        child.finish(Ok(parent));
        self.processes.push(child);
        // The library has a branch behind the call, which only the child does.
        let p = &mut self.processes[n];
        let (sp, pc, ps) = (p.register(6), p.register(7), p.cpu.ps());
        Space::go(&mut p.cpu, pc.wrapping_add(2), ps);
        p.cpu.set_register(6, sp);
        p.finish(Ok(id));
        if borrows {
            p.state = State::Lent;
        }
        Done::Moved
    }

    /// The parent of a child of `vfork` gets its memory back.
    fn give_back(&mut self, n: usize) {
        if std::mem::take(&mut self.processes[n].borrows) {
            let (parent, space) = (self.processes[n].parent, self.processes[n].space.clone());
            if let Some(p) = self
                .processes
                .iter_mut()
                .find(|p| p.id == parent && p.state == State::Lent)
            {
                // The child can have a longer stack, or more data. Its overlay is not that of the parent.
                let overlay = p.space.overlays.now;
                p.space = space;
                p.space.overlays.now = overlay;
                p.map();
                p.state = State::Runs;
            }
        }
    }

    /// Something happened to a process for which its parent can wait.
    fn tell_parent(&mut self, n: usize) {
        let parent = self.processes[n].parent;
        if let Some(p) = self.processes.iter_mut().find(|p| p.id == parent) {
            p.signal(SIGCHLD);
        }
        self.wake();
    }

    pub(crate) fn end(&mut self, n: usize, status: u16) {
        self.give_back(n);
        for k in 0..DESCRIPTORS as u16 {
            let _ = self.close(n, k);
        }
        let id = self.processes[n].id;
        self.processes[n].state = State::Ended(status);
        self.processes[n].alarm = None;
        let mut alone = Vec::new();
        for (k, p) in self.processes.iter_mut().enumerate() {
            if p.parent == id {
                p.parent = 1;
                if p.traced.take().is_some() && !matches!(p.state, State::Ended(_)) {
                    alone.push(k);
                }
            }
        }
        // Nobody can let a traced process go on any more.
        for k in alone {
            self.end(k, SIGKILL as u16);
        }
        self.tell_parent(n);
    }

    fn wait(&mut self, n: usize, which: u16, status: u16, options: u16, usage: u16) -> Done {
        let (id, group) = (self.processes[n].id, self.processes[n].group);
        let of = |p: &Process| {
            p.parent == id
                && match which as i16 {
                    -1 => true,
                    0 => p.group == group,
                    w @ 1.. => p.id == w as u16,
                    w => p.group == w.unsigned_abs(),
                }
        };
        if !self.processes.iter().any(of) {
            return Done::Error(ECHILD);
        }
        let ended = self
            .processes
            .iter()
            .position(|p| of(p) && matches!(p.state, State::Ended(_)));
        let stopped = self.processes.iter().position(|p| {
            of(p) && matches!(p.state, State::Stopped(_)) && p.traced.is_some_and(|t| !t.told)
        });
        if ended.is_none()
            && let Some(k) = stopped
            && let State::Stopped(signal) = self.processes[k].state
        {
            if let Some(traced) = &mut self.processes[k].traced {
                traced.told = true;
            }
            let word = signal << 8 | 0o177;
            if status != 0
                && let Err(e) = self.give(n, status, &word.to_le_bytes())
            {
                return Done::Error(e);
            }
            return Done::Value(self.processes[k].id);
        }
        let Some(k) = ended else {
            return if options & 1 != 0 {
                Done::Value(0)
            } else {
                Done::Again
            };
        };
        let State::Ended(word) = self.processes[k].state else {
            return Done::Again;
        };
        if status != 0
            && let Err(e) = self.give(n, status, &word.to_le_bytes())
        {
            return Done::Error(e);
        }
        let time = self.processes[k].time + self.processes[k].children;
        self.processes[n].children += time;
        if usage != 0
            && let Err(e) = self.set_usage(n, usage, time)
        {
            return Done::Error(e);
        }
        let child = self.processes[k].id;
        // `remove` takes it away.
        self.processes[k].parent = 1;
        Done::Value(child)
    }

    fn kill(&mut self, n: usize, which: u16, signal: u16, group: bool) -> Result<u16, u16> {
        if usize::from(signal) >= SIGNALS {
            return Err(EINVAL);
        }
        let own = self.processes[n].group;
        let mut found = false;
        for p in &mut self.processes {
            let hit = match which as i16 {
                w if group => p.group == w as u16,
                0 => p.group == own,
                w @ 1.. => p.id == w as u16,
                w => p.group == w.unsigned_abs(),
            };
            if hit && !matches!(p.state, State::Ended(_)) {
                found = true;
                p.signal(signal.into());
            }
        }
        if found { Ok(0) } else { Err(ESRCH) }
    }

    /// `sigaction`: the library gives the address of its code before the arguments.
    fn action(&mut self, n: usize, a: [u16; 6]) -> Done {
        let p = &mut self.processes[n];
        let signal = usize::from(a[1]);
        if !(1..SIGNALS).contains(&signal) || signal == SIGKILL && a[2] != 0 {
            return Done::Error(EINVAL);
        }
        p.trampoline = a[0];
        let old = p.actions[signal];
        if a[2] != 0 {
            p.actions[signal] = Action {
                handler: p.space.word(a[2]),
                mask: p.space.long(a[2].wrapping_add(2)),
                flags: p.space.word(a[2].wrapping_add(6)),
            };
        }
        if a[3] != 0 {
            p.space.set_word(a[3], old.handler);
            p.space.set_long(a[3].wrapping_add(2), old.mask);
            p.space.set_word(a[3].wrapping_add(6), old.flags);
        }
        Done::Value(0)
    }

    /// `setitimer`. Only the timer of the real time exists.
    fn timer(&mut self, n: usize, a: [u16; 6]) -> Done {
        let p = &mut self.processes[n];
        let left = p.alarm.map_or(Duration::ZERO, |at| {
            at.saturating_duration_since(Instant::now())
        });
        let again = p.again;
        if a[1] != 0 && a[0] == 0 {
            let mut time = |at: u16| {
                let (seconds, micro) = (p.space.long(at), p.space.long(at.wrapping_add(4)));
                Duration::new(seconds.into(), micro.min(999_999) * 1000)
            };
            let (next, value) = (time(a[1]), time(a[1].wrapping_add(8)));
            p.again = next;
            p.alarm = (!value.is_zero()).then(|| Instant::now() + value);
        }
        if a[2] != 0 {
            let old = self
                .set_time(n, a[2], again)
                .and_then(|()| self.set_time(n, a[2].wrapping_add(8), left));
            return Done::from(old.map(|()| 0));
        }
        Done::Value(0)
    }

    /// `__sysctl`: the name of the host, and the size of a page.
    fn information(&mut self, n: usize, a: [u16; 6]) -> Done {
        let space = &mut self.processes[n].space;
        let value = match (space.word(a[0]), space.word(a[0].wrapping_add(2))) {
            (1, 10) => b"neokb11\0".to_vec(),
            (6, 7) => CLICKS.to_le_bytes().to_vec(),
            _ => return Done::Error(ENOENT),
        };
        if a[3] != 0 {
            let room = usize::from(space.word(a[3]));
            space.set_word(a[3], value.len() as u16);
            if a[2] != 0 {
                return Done::from(
                    self.give(n, a[2], &value[..room.min(value.len())])
                        .map(|()| 0),
                );
            }
        }
        Done::Value(0)
    }

    // ---- exec ------------------------------------------------------------------------

    /// Loads a program, or the interpreter that the first line of a script names.
    fn program(
        &mut self,
        at: &Path,
        name: &[u8],
        mut arguments: Vec<Vec<u8>>,
        environment: &[Vec<u8>],
    ) -> Result<(image::Image, String, usize), u16> {
        let mut name = name.to_vec();
        for script in [true, false] {
            let (_, path) = self.names.find(at, &name, true)?;
            let data = host(fs::metadata(&path))?;
            if data.is_dir() || data.mode() & 0o111 == 0 {
                return Err(EACCES);
            }
            let file = host(fs::read(&path))?;
            if script && let Some(line) = file.strip_prefix(b"#!") {
                let line = line.split(|&b| b == b'\n').next().unwrap_or_default();
                let mut words = line
                    .splitn(2, |&b| b == b' ' || b == b'\t')
                    .map(<[u8]>::trim_ascii);
                let mut words: Vec<Vec<u8>> = match line.trim_ascii_start() {
                    trimmed if trimmed.len() != line.len() => trimmed
                        .splitn(2, |&b| b == b' ' || b == b'\t')
                        .map(|w| w.trim_ascii().to_vec())
                        .collect(),
                    _ => words.by_ref().map(<[u8]>::to_vec).collect(),
                };
                words.retain(|w| !w.is_empty());
                let interpreter = words.first().cloned().ok_or(ENOEXEC)?;
                words.push(std::mem::replace(&mut name, interpreter));
                words.extend(arguments.drain(..).skip(1));
                arguments = words;
                continue;
            }
            let short = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let program = self.detail.as_mut().map_or(0, |d| d.program(&short, &file));
            return match image::load(&file, &arguments, environment) {
                Ok(image) => Ok((image, short, program)),
                Err(Wrong::Size) => Err(E2BIG),
                Err(Wrong::Format) => Err(ENOEXEC),
            };
        }
        Err(ENOEXEC)
    }

    fn exec(&mut self, n: usize, name: u16, arguments: u16, environment: u16) -> Done {
        let mut list = |mut at: u16| -> Result<Vec<Vec<u8>>, u16> {
            let mut list = Vec::new();
            while at != 0 && list.len() < 4096 {
                let text = self.processes[n].space.word(at);
                if text == 0 {
                    break;
                }
                list.push(self.text(n, text)?);
                at = at.wrapping_add(2);
            }
            Ok(list)
        };
        let lists = list(arguments).and_then(|a| Ok((a, list(environment)?)));
        let result = lists.and_then(|(arguments, environment)| {
            let name = self.text(n, name)?;
            let at = self.processes[n].directory.clone();
            self.program(&at, &name, arguments, &environment)
        });
        let (image, name, program) = match result {
            Ok(result) => result,
            Err(e) => return Done::Error(e),
        };
        self.give_back(n);
        for k in 0..DESCRIPTORS {
            if self.processes[n].files[k].is_some_and(|d| d.closes) {
                let _ = self.close(n, k as u16);
            }
        }
        let p = &mut self.processes[n];
        (p.cpu, p.space, p.name, p.program) = (image.cpu, image.space, name, program);
        for action in &mut p.actions {
            if action.handler > 1 {
                *action = Action::default();
            }
        }
        if p.traced.is_some() {
            p.signal(SIGTRAP);
        }
        Done::Moved
    }
}

/// The number of a file for the program: the files get 3, 4 and so on when it sees them for the first time.
fn file_number(numbers: &mut HashMap<(u64, u64), u16>, m: &fs::Metadata) -> u16 {
    let next = (numbers.len() % 0xfff0) as u16 + 3;
    *numbers.entry((m.dev(), m.ino())).or_insert(next)
}
