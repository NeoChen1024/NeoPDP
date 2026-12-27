//! A memory without devices, and what the tests ask a processor.

use kb11_core_soft::{Bus, Cpu};

pub struct Memory(pub Vec<u16>);

impl Bus for Memory {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.0.get(address as usize / 2).copied()
    }
    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        *self.0.get_mut(address as usize / 2)? = word;
        Some(())
    }
    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        let word = self.0.get_mut(address as usize / 2)?;
        let shift = 8 * (address & 1);
        *word = *word & !(0o377 << shift) | u16::from(byte) << shift;
        Some(())
    }
    fn request(&self) -> u8 {
        0
    }
    fn acknowledge(&mut self, _level: u8) -> u16 {
        unreachable!("no device")
    }
    fn reset(&mut self) {}
}

pub fn pc(cpu: &Cpu) -> u16 {
    cpu.registers()[7]
}

pub fn sp(cpu: &Cpu) -> u16 {
    cpu.registers()[6]
}

pub fn word(memory: &Memory, address: u16) -> u16 {
    memory.0[usize::from(address) / 2]
}
