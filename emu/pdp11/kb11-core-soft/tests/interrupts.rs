//! When a request of a device interrupts the program (Processor Handbook, 1977-78, chapters
//! 2 and 4).

mod common;

use common::{Memory, pc, sp, word};
use kb11_core_soft::{Bus, Cpu, State};

const CODE: u16 = 0o1000;
const HANDLER: u16 = 0o2000;
const VECTOR: u16 = 0o60;
const NOP: u16 = 0o240;
const INC_R0: u16 = 0o5200;

/// A device that requests an interrupt at the level `request` until it is served.
struct Device {
    memory: Memory,
    request: u8,
}

impl Bus for Device {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.memory.read(address)
    }
    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        self.memory.write(address, word)
    }
    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        self.memory.write_byte(address, byte)
    }
    fn request(&self) -> u8 {
        self.request
    }
    fn acknowledge(&mut self, level: u8) -> u16 {
        assert_eq!(level, std::mem::take(&mut self.request));
        VECTOR
    }
    fn reset(&mut self) {}
}

/// The program `code`, at the priority of `ps`. The handler has the priority 7.
fn machine(code: &[u16], ps: u16) -> (Cpu, Device) {
    let mut memory = Memory(vec![NOP; 0o4000]);
    memory.0[usize::from(VECTOR) / 2..][..2].copy_from_slice(&[HANDLER, 0o340]);
    memory.0[usize::from(CODE) / 2..][..code.len()].copy_from_slice(code);
    let mut cpu = Cpu::new(0o10000);
    cpu.start(CODE, ps);
    cpu.set_register(6, 0o1000);
    (cpu, Device { memory, request: 0 })
}

#[test]
fn a_request_needs_a_higher_level_than_the_processor() {
    for priority in 0..=7 {
        for level in 0..=7 {
            let (mut cpu, mut bus) = machine(&[], priority << 5);
            bus.request = level;
            cpu.step(&mut bus);
            // The step does the interrupt and the first instruction of the handler.
            if u16::from(level) > priority {
                assert_eq!((pc(&cpu), sp(&cpu)), (HANDLER + 2, 0o774));
                let saved = [0o774, 0o776].map(|a| word(&bus.memory, a));
                assert_eq!(saved, [CODE, priority << 5], "level {level}");
            } else {
                assert_eq!(pc(&cpu), CODE + 2, "priority {priority}, level {level}");
            }
        }
    }
}

#[test]
fn only_an_interrupt_ends_a_wait() {
    let (mut cpu, mut bus) = machine(&[0o1, INC_R0], 0);
    for _ in 0..5 {
        assert_eq!(cpu.step(&mut bus), State::Wait);
        assert_eq!((pc(&cpu), cpu.registers()[0]), (CODE + 2, 0));
    }
    bus.request = 4;
    assert_eq!(cpu.step(&mut bus), State::Run);
    assert_eq!(pc(&cpu), HANDLER + 2);
}

/// SPL delays an interrupt by one instruction (KB11-C manual, page II-3-8), and only if it
/// comes just before.
#[test]
fn an_old_spl_delays_nothing() {
    // SPL 0; INC R0; INC R0
    let (mut cpu, mut bus) = machine(&[0o230, INC_R0, INC_R0], 0o340);
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    bus.request = 4;
    cpu.step(&mut bus);
    assert_eq!((pc(&cpu), cpu.registers()[0]), (HANDLER + 2, 1));
}
