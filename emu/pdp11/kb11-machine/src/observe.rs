//! A run that a debugger observes (docs/pdp11/debugger.md, "Stops"). The processor uses another bus for it, so that a run
//! without a debugger has no work for it.

use kb11_core_soft::{Bus, Cpu, State};

use crate::memory::Memory;
use crate::{Machine, Time};

/// The debugger.
pub trait Observer {
    /// A step starts, or a trap before its instruction: there can be more than one. The references after this are of the trap.
    fn starts(&mut self, cpu: &Cpu);
    /// The processor does the instruction at the PC now. The references after this are of it.
    fn executes(&mut self, cpu: &Cpu, memory: &Memory);
    /// The next instruction is that at the PC, and `time` is before it. True: the machine stops here.
    fn before(&mut self, cpu: &Cpu, memory: &Memory, time: Time) -> bool;
    /// A reference to the memory or to a device, at a physical address. The fetch of an instruction is none.
    fn reference(&mut self, address: u32, write: bool);
}

/// The bus of an observed instruction.
pub struct Observed<'a, B, O> {
    pub bus: &'a mut B,
    pub observer: &'a mut O,
}

impl<B: Bus, O: Observer> Bus for Observed<'_, B, O> {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.observer.reference(address, false);
        self.bus.read(address)
    }

    fn fetch(&mut self, address: u32) -> Option<u16> {
        self.bus.fetch(address)
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        self.observer.reference(address, true);
        self.bus.write(address, word)
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        self.observer.reference(address, true);
        self.bus.write_byte(address, byte)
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

    fn internal_read(&mut self, address: u32, _: u16) {
        self.observer.reference(address, false);
    }

    fn internal_write(&mut self, address: u32, _: u16, _: u16) {
        self.observer.reference(address, true);
    }

    fn error(&mut self) {
        self.bus.error();
    }

    fn trap(&mut self, cpu: &Cpu) {
        self.observer.starts(cpu);
    }
}

impl Machine {
    /// As [`Machine::step`], for a debugger. None: the observer stopped the machine before the next instruction.
    ///
    /// If this instruction is the first one of the handler of a trap, the time and the trap are done already. `split` is then
    /// true, and the next call does only the instruction.
    pub fn step_observed(
        &mut self,
        until: Time,
        split: &mut bool,
        observer: &mut impl Observer,
    ) -> Option<State> {
        let before = self.cpu.state();
        if !std::mem::take(split) {
            let ready = before == State::Run && !self.cpu.trap_waits(&self.bus);
            if ready && observer.before(&self.cpu, &self.bus.memory, self.time()) {
                return None;
            }
            observer.starts(&self.cpu);
            self.advance(until);
            let place = (self.cpu.registers(), self.cpu.ps());
            let bus = &mut self.bus;
            if !self.cpu.service(&mut Observed { bus, observer }) {
                let state = self.cpu.state();
                self.idle.waits = before == State::Wait && state == State::Wait;
                return Some(state);
            }
            self.idle.waits = false;
            let trap = place != (self.cpu.registers(), self.cpu.ps());
            if trap && observer.before(&self.cpu, &self.bus.memory, self.time()) {
                *split = true;
                return None;
            }
        }
        observer.executes(&self.cpu, &self.bus.memory);
        let bus = &mut self.bus;
        self.cpu.execute(&mut Observed { bus, observer });
        Some(self.cpu.state())
    }
}
