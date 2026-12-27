//! The memory, and the registers in the I/O page.

use kb11_core_soft::{Bus, IO_PAGE};

use crate::Time;
use crate::devregs::{dl11, kw11l, memory, rk11};
use crate::{Dl11, Kw11l, Rk11};

/// One access of the processor to the bus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cycle {
    pub address: u32,
    pub data: u16,
    /// Nothing answered at the address.
    pub no_answer: bool,
}

pub struct Unibus {
    words: Vec<u16>,
    pub(crate) now: Time,
    /// The time of the next event of a device.
    next: Time,
    pub console: Dl11,
    pub clock: Kw11l,
    pub disk: Rk11,
    /// The registers of the Unibus map. They are only storage: without
    /// memory management, the map is off.
    map: [u16; ((memory::MAP_END - memory::MAP) / 2) as usize],
    cache_control: u16,
    cache_maintenance: u16,
    /// The last access of the processor, for the front panel.
    last: Cycle,
}

impl Unibus {
    pub(crate) fn new(memory: usize) -> Self {
        let mut bus = Self {
            words: vec![0; memory / 2],
            now: 0,
            next: 0,
            console: Dl11::default(),
            clock: Kw11l::default(),
            disk: Rk11::default(),
            map: [0; _],
            cache_control: 0,
            cache_maintenance: 0,
            last: Cycle::default(),
        };
        bus.plan();
        bus
    }

    pub fn memory(&self) -> &[u16] {
        &self.words
    }

    pub fn memory_mut(&mut self) -> &mut [u16] {
        &mut self.words
    }

    pub fn last_cycle(&self) -> Cycle {
        self.last
    }

    /// Types characters on the console terminal.
    pub fn type_text(&mut self, text: &[u8]) {
        self.console.type_text(text, self.now);
        self.plan();
    }

    #[inline]
    pub(crate) fn advance(&mut self, time: Time) {
        self.now += time;
        if self.now >= self.next {
            self.events();
        }
    }

    pub(crate) fn advance_to_event(&mut self, until: Time) {
        let time = self.next.min(until).saturating_sub(self.now);
        self.advance(time.max(1));
    }

    #[cold]
    fn events(&mut self) {
        self.console.event(self.now);
        self.clock.event(self.now);
        self.disk.event(self.now, &mut self.words);
        self.plan();
    }

    fn plan(&mut self) {
        self.next = self
            .console
            .next()
            .min(self.clock.next())
            .min(self.disk.next());
    }

    fn read_register(&mut self, address: u32) -> Option<u16> {
        Some(match address {
            dl11::RCSR..=dl11::XBUF => {
                let word = self.console.read(address, self.now);
                // After a read of RBUF, the next character can come.
                self.plan();
                word
            }
            kw11l::LKS => self.clock.read(),
            rk11::RKDS..=rk11::RKDB => self.disk.read(address, self.now)?,
            memory::MAP..memory::MAP_END => self.map[((address - memory::MAP) / 2) as usize],
            // There is no model of the cache: it always misses, and there is no
            // parity error (Handbook, pages 7-7 to 7-11).
            memory::ERROR_LOW | memory::ERROR_HIGH | memory::ERROR | memory::HIT_MISS => 0,
            memory::CONTROL => self.cache_control,
            memory::MAINTENANCE => self.cache_maintenance,
            _ => return None,
        })
    }

    /// Writes the bits of `mask`: a byte or the word.
    fn write_register(&mut self, address: u32, word: u16, mask: u16) -> Option<()> {
        let merge = |old: u16| old & !mask | word & mask;
        match address {
            dl11::RCSR..=dl11::XBUF => self.console.write(address, word, mask, self.now),
            kw11l::LKS => self.clock.write(word, mask),
            rk11::RKDS..=rk11::RKDB => self.disk.write(address, word, mask, self.now)?,
            memory::MAP..memory::MAP_END => {
                let entry = &mut self.map[((address - memory::MAP) / 2) as usize];
                *entry = merge(*entry);
            }
            memory::ERROR_LOW | memory::ERROR_HIGH | memory::ERROR | memory::HIT_MISS => {}
            memory::CONTROL => self.cache_control = merge(self.cache_control) & 0o77,
            memory::MAINTENANCE => self.cache_maintenance = merge(self.cache_maintenance) & !1,
            _ => return None,
        }
        self.plan();
        Some(())
    }

    fn write_masked(&mut self, address: u32, word: u16, mask: u16) -> Option<()> {
        let answer = if address >= IO_PAGE {
            self.write_register(address, word, mask)
        } else {
            self.words.get_mut(address as usize / 2).map(|old| {
                *old = *old & !mask | word & mask;
            })
        };
        self.last = Cycle {
            address,
            data: word & mask,
            no_answer: answer.is_none(),
        };
        answer
    }
}

impl Bus for Unibus {
    fn read(&mut self, address: u32) -> Option<u16> {
        let answer = if address >= IO_PAGE {
            self.read_register(address)
        } else {
            self.words.get(address as usize / 2).copied()
        };
        self.last = Cycle {
            address,
            data: answer.unwrap_or(0),
            no_answer: answer.is_none(),
        };
        answer
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        self.write_masked(address, word, 0o177777)
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        let shift = 8 * (address & 1);
        self.write_masked(address & !1, u16::from(byte) << shift, 0o377 << shift)
    }

    fn request(&self) -> u8 {
        let level = |request: bool, level: u16| if request { level as u8 } else { 0 };
        level(self.clock.request(), kw11l::LEVEL)
            .max(level(self.disk.request(), rk11::LEVEL))
            .max(level(self.console.request(), dl11::LEVEL))
    }

    fn acknowledge(&mut self, level: u8) -> u16 {
        match u16::from(level) {
            kw11l::LEVEL => self.clock.acknowledge(),
            rk11::LEVEL => self.disk.acknowledge(),
            _ => self.console.acknowledge(),
        }
    }

    fn reset(&mut self) {
        self.console.reset();
        self.clock.reset();
        self.disk.reset();
        self.plan();
    }
}
