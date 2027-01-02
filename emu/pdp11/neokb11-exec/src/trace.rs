//! `ptrace` (`/usr/src/sys/sys/sys_process.c`): a debugger sees and changes its child while it is stopped.

use kb11_core_soft::Bus;
use kb11_core_soft::view::{self, Mode, View};

use crate::error::*;
use crate::process::{Process, SIGNALS, State, TRACE, Traced};
use crate::space::Space;
use crate::system::{Done, System};

// The places in `struct user` (`/usr/include/sys/user.h`). The kernel has it at this address.
const USER: u16 = 0o140000;
const SIZE: u16 = 3968;
const STATUS: u16 = 2;
const ACCUMULATORS: u16 = 4;
const AR0: u16 = 60;
const OVERLAY: u16 = 308;
const OVERLAY_PAGE: u16 = 310;
/// The registers that a trap leaves at the end of the stack: R0, the PC and the PS. The others are below them
/// (`/usr/include/machine/reg.h`).
const R0: u16 = SIZE - 6;
const REGISTERS: [i16; 8] = [0, -3, -11, -10, -9, -7, -4, 1];

fn place(register: usize) -> u16 {
    R0.wrapping_add_signed(2 * REGISTERS[register])
}

/// A word of the user structure. This program has only what a debugger needs of it.
fn user_word(p: &Process, at: u16) -> u16 {
    let accumulator = usize::from(at.wrapping_sub(ACCUMULATORS) / 2);
    match at {
        STATUS => p.cpu.fpp.status,
        ACCUMULATORS.. if accumulator < 24 => {
            // The high word comes first.
            (p.cpu.fpp.ac[accumulator / 4] >> (48 - 16 * (accumulator % 4))) as u16
        }
        AR0 => USER + R0,
        OVERLAY => p.space.overlays.now,
        OVERLAY_PAGE if p.space.overlays.count != 0 => p.space.overlays.first_page as u16,
        _ if at == R0 + 4 => p.cpu.ps(),
        _ => (0..8)
            .find(|&r| place(r) == at)
            .map_or(0, |r| p.register(r)),
    }
}

/// The process goes on at another place, so the system call in which it waited does not start again.
fn forget_call(p: &mut Process) {
    p.again_call = false;
    p.given = 0;
}

/// Changes it. Only the registers and the overlay are possible.
fn set_user_word(p: &mut Process, at: u16, word: u16) -> Option<()> {
    let accumulator = usize::from(at.wrapping_sub(ACCUMULATORS) / 2);
    let mut registers = p.cpu.registers();
    let mut ps = p.cpu.ps();
    match at {
        STATUS => p.cpu.fpp.status = word,
        ACCUMULATORS.. if accumulator < 24 => {
            let shift = 48 - 16 * (accumulator % 4);
            let ac = &mut p.cpu.fpp.ac[accumulator / 4];
            *ac = *ac & !(0xffff << shift) | u64::from(word) << shift;
        }
        OVERLAY if p.space.overlays.count != 0 && word <= p.space.overlays.count => {
            p.space.overlays.now = word;
            p.map();
        }
        _ if at == R0 + 4 => ps = word,
        _ => {
            let r = (0..8).find(|&r| place(r) == at)?;
            registers[r] = word;
            if r == 7 {
                forget_call(p);
            }
        }
    }
    for (n, &word) in registers[..6].iter().enumerate() {
        p.cpu.set_register(n, word);
    }
    Space::go(&mut p.cpu, registers[7], ps);
    p.cpu.set_register(6, registers[6]);
    Some(())
}

/// The physical address of a word of the program, if it has this page.
fn physical(p: &Process, instructions: bool, address: u16) -> Option<u32> {
    let space = match instructions {
        true => view::Space::I(Mode::User),
        false => view::Space::D(Mode::User),
    };
    let view = View {
        cpu: &p.cpu,
        memory: &|_| None,
    };
    view.physical(space, address & !1).ok()
}

impl System {
    pub(crate) fn ptrace(&mut self, n: usize, [request, id, address, data, ..]: [u16; 6]) -> Done {
        if request == 0 {
            self.processes[n].traced = Some(Traced::default());
            return Done::Value(0);
        }
        let parent = self.processes[n].id;
        let child = self.processes.iter().position(|p| {
            p.id == id
                && p.parent == parent
                && p.traced.is_some()
                && matches!(p.state, State::Stopped(_))
        });
        let Some(k) = child else {
            return Done::Error(ESRCH);
        };
        let p = &mut self.processes[k];
        let done = match request {
            1 | 2 => physical(p, request == 1, address).and_then(|at| p.space.read(at)),
            3 => (address < SIZE).then(|| user_word(p, address & !1)),
            // The text can only change with request 4.
            5 if !p.space.has(address, 2, true) => None,
            4 | 5 => physical(p, request == 4, address)
                .and_then(|at| {
                    p.space.mark_dirty(at, 2);
                    p.space.write(at, data)
                })
                .map(|()| data),
            6 => set_user_word(p, address & !1, data).map(|()| data),
            7 | 9 if usize::from(data) < SIGNALS => {
                let (sp, pc, ps) = (p.register(6), p.register(7), p.cpu.ps());
                let pc = if address == 1 {
                    pc
                } else {
                    forget_call(p);
                    address
                };
                let trace = if request == 9 { TRACE } else { 0 };
                Space::go(&mut p.cpu, pc, ps | trace);
                p.cpu.set_register(6, sp);
                if let Some(traced) = &mut p.traced {
                    p.state = match traced.before.take() {
                        // What it waited for can be there now, so it does the system call again.
                        None | Some(State::Waits) => State::Runs,
                        Some(state) => state,
                    };
                    // If it is blocked, it comes later as a new one.
                    let now = data != 0 && p.blocked >> (data - 1) & 1 == 0;
                    traced.given = now.then_some(data.into());
                }
                if data != 0 {
                    p.pending |= 1 << (data - 1);
                }
                Some(data)
            }
            8 => {
                let signal = match p.state {
                    State::Stopped(signal) => signal,
                    _ => 0,
                };
                self.end(k, signal);
                Some(data)
            }
            _ => None,
        };
        done.map_or(Done::Error(EIO), Done::Value)
    }
}
