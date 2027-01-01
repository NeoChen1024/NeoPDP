//! A process of 2.11BSD.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use kb11_core_soft::Cpu;

use crate::image::Image;
use crate::space::Space;

/// The descriptors of a process.
pub const DESCRIPTORS: usize = 30;
pub const SIGNALS: usize = 32;

pub const SIGINT: usize = 2;
pub const SIGQUIT: usize = 3;
pub const SIGILL: usize = 4;
pub const SIGTRAP: usize = 5;
pub const SIGIOT: usize = 6;
pub const SIGEMT: usize = 7;
pub const SIGFPE: usize = 8;
pub const SIGKILL: usize = 9;
pub const SIGBUS: usize = 10;
pub const SIGSEGV: usize = 11;
pub const SIGPIPE: usize = 13;
pub const SIGALRM: usize = 14;
pub const SIGSTOP: usize = 17;
pub const SIGCHLD: usize = 20;
/// The bit T of a PS.
pub const TRACE: u16 = 0o20;
/// The flag of `sigaction` for a system call that goes on after the signal.
const RESTART: u16 = 2;
/// SIGURG, SIGCONT, SIGCHLD, SIGIO, SIGWINCH and SIGINFO have no effect without a handler. The signals that stop a
/// process have none here.
const NO_EFFECT: [usize; 10] = [16, 17, 18, 19, 20, 21, 22, 23, 28, 29];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Runs,
    /// The system call must wait. The program does it again.
    Waits,
    /// `sigsuspend` waits for a signal, and then sets this mask again.
    Suspended(u32),
    /// `select` waits for this time.
    Sleeps(Instant),
    /// A child of `vfork` has the memory.
    Lent,
    /// This signal came to a traced process, and its parent decides what comes next.
    Stopped(u16),
    /// The end. The parent did not get the status yet.
    Ended(u16),
}

/// What a signal does: 0 the default, 1 nothing, or the address of a function.
#[derive(Clone, Copy, Default)]
pub struct Action {
    pub handler: u16,
    pub mask: u32,
    pub flags: u16,
}

#[derive(Clone, Copy, Default)]
pub struct Descriptor {
    pub file: usize,
    /// `exec` closes it.
    pub closes: bool,
}

/// What `ptrace` needs while the process is stopped.
#[derive(Clone, Copy, Default)]
pub struct Traced {
    /// `wait` told the parent about this stop.
    pub told: bool,
    /// What the process did when the signal came.
    pub before: Option<State>,
    /// The parent gave it this signal, which thus does not stop it again.
    pub given: Option<usize>,
}

#[derive(Clone)]
pub struct Process {
    pub id: u16,
    pub parent: u16,
    pub group: u16,
    pub name: String,
    /// The number of its executable file, for the samples.
    pub program: usize,
    pub cpu: Cpu,
    pub space: Space,
    /// The PC of the last system call.
    pub call: u16,
    pub state: State,
    pub files: [Option<Descriptor>; DESCRIPTORS],
    pub directory: PathBuf,
    pub mask: u16,
    pub actions: [Action; SIGNALS],
    /// The code of the library that calls a handler.
    pub trampoline: u16,
    pub blocked: u32,
    pub pending: u32,
    pub alarm: Option<Instant>,
    pub again: Duration,
    /// It is a child of `vfork`, and has the memory of its parent.
    pub borrows: bool,
    /// The program does its last system call again.
    pub again_call: bool,
    /// The bytes that a write to a pipe gave already, before it had to wait.
    pub given: u16,
    pub instructions: u64,
    /// Its parent traces it with `ptrace`.
    pub traced: Option<Traced>,
    /// The time of the host that it used, and that of its children that ended.
    pub time: Duration,
    pub children: Duration,
}

impl Process {
    pub fn new(id: u16, name: String, image: Image, directory: PathBuf) -> Self {
        Self {
            id,
            parent: 1,
            group: id,
            name,
            program: 0,
            cpu: image.cpu,
            space: image.space,
            call: 0,
            state: State::Runs,
            files: [None; DESCRIPTORS],
            directory,
            mask: 0o022,
            actions: [Action::default(); SIGNALS],
            trampoline: 0,
            blocked: 0,
            pending: 0,
            alarm: None,
            again: Duration::ZERO,
            borrows: false,
            again_call: false,
            given: 0,
            instructions: 0,
            traced: None,
            time: Duration::ZERO,
            children: Duration::ZERO,
        }
    }

    pub fn register(&self, n: usize) -> u16 {
        self.cpu.registers()[n]
    }

    /// The signal comes to the process.
    pub fn signal(&mut self, n: usize) {
        // A parent sees also those without an effect.
        let counts = self.traced.is_some() || self.effect(n.min(SIGNALS - 1)) != Effect::Nothing;
        if (1..SIGNALS).contains(&n) && counts {
            self.pending |= 1 << (n - 1);
        }
    }

    /// The signals that wait. No process can block these two (`sigcantmask` in `/usr/src/sys/h/signalvar.h`).
    pub fn block(&mut self, mask: u32) {
        self.blocked = mask & !(1 << (SIGKILL - 1) | 1 << (SIGSTOP - 1));
    }

    /// The process can go on: it runs, or a signal comes to it.
    pub fn is_ready(&self) -> bool {
        match self.state {
            State::Runs => true,
            State::Waits | State::Suspended(_) | State::Sleeps(_) => {
                self.pending & !self.blocked != 0
            }
            State::Lent | State::Stopped(_) | State::Ended(_) => false,
        }
    }

    fn effect(&self, n: usize) -> Effect {
        match self.actions[n].handler {
            0 if NO_EFFECT.contains(&n) => Effect::Nothing,
            0 => Effect::Ends,
            1 => Effect::Nothing,
            handler => Effect::Calls(handler),
        }
    }

    /// Does the signals that wait, before the program goes on. The result is the signal that ends the process.
    pub fn deliver(&mut self) -> Option<usize> {
        while let ready @ 1.. = self.pending & !self.blocked {
            // The signal that the parent of a traced process gave it comes before the others.
            let given = self.traced.as_mut().and_then(|t| t.given.take());
            let given = given.filter(|n| ready >> (n - 1) & 1 != 0);
            let n = given.unwrap_or(ready.trailing_zeros() as usize + 1);
            self.pending &= !(1 << (n - 1));
            // As `SVFORK` in the kernel: a process with the memory of its parent does not stop, because the parent waits for it.
            if let Some(traced) = &mut self.traced
                && given.is_none()
                && !self.borrows
            {
                *traced = Traced {
                    before: Some(self.state),
                    ..Traced::default()
                };
                self.state = State::Stopped(n as u16);
                return None;
            }
            match self.effect(n) {
                Effect::Nothing => {}
                Effect::Ends => return Some(n),
                Effect::Calls(handler) => {
                    let mut mask = self.blocked;
                    if let State::Suspended(old) = self.state {
                        mask = old;
                    }
                    if matches!(self.state, State::Suspended(_) | State::Sleeps(_)) {
                        self.finish(Err(crate::error::EINTR));
                    } else if self.again_call && self.actions[n].flags & RESTART == 0 {
                        let sp = self.register(6);
                        let ps = self.cpu.ps();
                        Space::go(&mut self.cpu, self.call.wrapping_add(2), ps);
                        self.cpu.set_register(6, sp);
                        // A write that gave a part of its bytes ends with their number.
                        let given = std::mem::take(&mut self.given);
                        self.finish(if given == 0 {
                            Err(crate::error::EINTR)
                        } else {
                            Ok(given)
                        });
                    }
                    self.state = State::Runs;
                    self.again_call = false;
                    if !self.call_handler(n, handler, mask) {
                        return Some(SIGILL);
                    }
                }
            }
        }
        None
    }

    /// The end of a system call: R0 has the result or the error, and C is on for an error.
    pub fn finish(&mut self, result: Result<u16, u16>) {
        let (word, carry) = match result {
            Ok(word) => (word, 0),
            Err(error) => (error, 1),
        };
        self.cpu.set_register(0, word);
        let (sp, pc, ps) = (self.register(6), self.register(7), self.cpu.ps());
        Space::go(&mut self.cpu, pc, ps & !1 | carry);
        self.cpu.set_register(6, sp);
    }

    /// Gives the processor the pages, after a change of the memory. The registers stay.
    pub fn map(&mut self) {
        let (sp, pc, ps) = (self.register(6), self.register(7), self.cpu.ps());
        self.space.map(&mut self.cpu);
        Space::go(&mut self.cpu, pc, ps);
        self.cpu.set_register(6, sp);
    }

    /// The frame of the function for a signal (`sendsig` in `/usr/src/sys/pdp/machdep.c`): the number, a code, the address
    /// of the context, and the context itself. Without a place for it on the stack, the process ends.
    fn call_handler(&mut self, n: usize, handler: u16, mask: u32) -> bool {
        let r = self.cpu.registers();
        let frame = r[6].wrapping_sub(26);
        if self.space.grow(frame) {
            self.space.map(&mut self.cpu);
        }
        if !self.space.has(frame, 26, true) {
            return false;
        }
        let context = [
            0,
            (mask >> 16) as u16,
            mask as u16,
            r[6],
            r[5],
            r[1],
            r[0],
            r[7],
            self.cpu.ps(),
            0,
        ];
        let head = [n as u16, 0, frame.wrapping_add(6)];
        for (k, &word) in (0u16..).zip(head.iter().chain(&context)) {
            self.space.set_word(frame.wrapping_add(2 * k), word);
        }
        self.block(self.blocked | self.actions[n].mask | 1 << (n - 1));
        self.cpu.set_register(0, handler);
        // No step of a debugger goes on in the handler, but it does after its end.
        let ps = self.cpu.ps() & !TRACE;
        Space::go(&mut self.cpu, self.trampoline, ps);
        self.cpu.set_register(6, frame);
        true
    }

    /// `sigreturn`: the context of the frame.
    pub fn return_from_handler(&mut self, context: u16) {
        let mut word = |n: u16| self.space.word(context.wrapping_add(2 * n));
        let mask = u32::from(word(1)) << 16 | u32::from(word(2));
        let [sp, r5, r1, r0, pc, ps] = [3, 4, 5, 6, 7, 8].map(&mut word);
        self.block(mask);
        for (n, word) in [(5, r5), (1, r1), (0, r0)] {
            self.cpu.set_register(n, word);
        }
        Space::go(&mut self.cpu, pc, ps);
        self.cpu.set_register(6, sp);
    }
}

#[derive(PartialEq, Eq)]
enum Effect {
    Nothing,
    Ends,
    Calls(u16),
}
