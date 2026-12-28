//! The memory, and the registers in the I/O page.

use kb11_core_soft::{Bus, IO_PAGE};
use unibus_devices::deuna::{Address, Deuna};
use unibus_devices::dz11::Dz11;
use unibus_devices::rh11::{Model, Rh11, Words};

use crate::devregs::{QUIET, deuna, dl11, dl11_line, dz11, kw11l, memory, rh11, rk11, tm11};
use crate::memory::UnibusMemory;
use crate::{Dl11, INSTRUCTION, Kw11l, Memory, Rk11, Time, Tm11};

/// From this physical address on, the Unibus answers.
const UNIBUS: u32 = 0o17_000_000;
/// The units of the time in one second.
const ONE_SECOND: Time = 1_000_000_000 / INSTRUCTION.as_nanos() as Time;

/// A register, as a processor in the PL sees it: what an access does without the device
/// (docs/pdp11/core.md, "The registers of the devices").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// The word of a read, if the read has no effect. It stays until something changes the
    /// device ([`Unibus::take_changed`]).
    pub word: Option<u16>,
    /// A write changes only this register, so the device can get it later.
    pub posts: bool,
    /// A write sets all bits, and a read gives them back.
    pub plain: bool,
}

/// The entries of [`QUIET`] whose cell can be another one, a bit for each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed(u64);

impl Changed {
    const NONE: Self = Self(0);
    const ALL: Self = Self(u64::MAX >> (64 - QUIET.len()));

    /// The entry with the register at `address`.
    const fn one(address: u32) -> Self {
        let mut n = 0;
        while n < QUIET.len() {
            if QUIET[n].0 == address & !1 {
                return Self(1 << n);
            }
            n += 1;
        }
        Self::NONE
    }

    /// The entries of each block of 64 bytes of the I/O page. A device has its registers in one.
    const BLOCKS: [Self; 128] = {
        let mut blocks = [Self::NONE; 128];
        let mut n = 0;
        while n < QUIET.len() {
            blocks[(QUIET[n].0 - IO_PAGE) as usize / 64].0 |= 1 << n;
            n += 1;
        }
        blocks
    };

    fn add(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub fn has(self, n: usize) -> bool {
        self.0 >> n & 1 != 0
    }
}

/// The numbers of the entries.
impl Iterator for Changed {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        let n = self.0.trailing_zeros();
        self.0 &= self.0.wrapping_sub(1);
        (n < 64).then_some(n as usize)
    }
}

/// One access of the processor to the bus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cycle {
    pub address: u32,
    pub data: u16,
    /// Nothing answered at the address.
    pub no_answer: bool,
}

pub struct Unibus {
    pub memory: Memory,
    pub(crate) now: Time,
    /// The time of the next event of a device.
    next: Time,
    /// The highest level at which a device requests an interrupt. The devices change it
    /// only in an event, in an access to a register and in an acknowledge.
    request: u8,
    pub console: Dl11,
    /// The second DL11, if the machine has one, with a serial line to another computer.
    pub serial: Option<Dl11>,
    pub clock: Kw11l,
    pub disk: Rk11,
    /// The RH70 with the Massbus disks.
    pub massbus: Rh11,
    pub tape: Tm11,
    /// The interface to an Ethernet, if the machine has one.
    pub ethernet: Option<Deuna>,
    /// The multiplexer for terminals.
    pub multiplexer: Dz11,
    cache_control: u16,
    cache_maintenance: u16,
    /// The last access of the processor, for the front panel.
    last: Cycle,
    /// The devices that can have changed: by an event, or by an access to a register.
    changed: Changed,
}

impl Unibus {
    pub(crate) fn new(memory: usize) -> Self {
        let mut bus = Self {
            memory: Memory::new(memory),
            now: 0,
            next: 0,
            request: 0,
            console: Dl11::default(),
            serial: None,
            clock: Kw11l::default(),
            disk: Rk11::default(),
            massbus: Rh11::new(Model::Rh70, Words::Bits16, ONE_SECOND),
            tape: Tm11::default(),
            ethernet: None,
            multiplexer: Dz11::new(ONE_SECOND),
            cache_control: 0,
            cache_maintenance: 0,
            last: Cycle::default(),
            changed: Changed::ALL,
        };
        bus.plan();
        bus
    }

    pub fn last_cycle(&self) -> Cycle {
        self.last
    }

    /// Types characters on the console terminal.
    pub fn type_text(&mut self, text: &[u8]) {
        self.console.type_text(text, self.now);
        self.touch(dl11::RCSR);
        self.plan();
    }

    /// Puts the second DL11 into the machine.
    pub fn add_serial(&mut self) {
        self.serial = Some(Dl11::default());
    }

    /// Puts a DEUNA with the address `address` into the machine.
    pub fn add_ethernet(&mut self, address: Address) {
        self.ethernet = Some(Deuna::new(address, ONE_SECOND));
        self.touch(deuna::PCSR0);
        self.plan();
    }

    /// Sends a frame of the Ethernet to the DEUNA.
    pub fn ethernet_input(&mut self, frame: Vec<u8>) {
        if let Some(d) = &mut self.ethernet {
            d.arrive(frame, self.now);
            self.touch(deuna::PCSR0);
            self.plan();
        }
    }

    /// Sends characters to the second line.
    pub fn serial_input(&mut self, bytes: &[u8]) {
        if let Some(line) = &mut self.serial {
            line.type_text(bytes, self.now);
            self.plan();
        }
    }

    /// The last time before the next event of a device; `Time::MAX` without one.
    pub(crate) fn quiet_until(&self) -> Time {
        if self.next == Time::MAX {
            return Time::MAX;
        }
        self.next.saturating_sub(1)
    }

    /// The last time before the next event, for a processor that does many instructions at
    /// once: none of them needs an event before this time.
    pub fn quiet(&self) -> Time {
        self.quiet_until()
    }

    /// Sets the time, which is not after [`Unibus::quiet`].
    pub fn set_time(&mut self, now: Time) {
        debug_assert!(now <= self.quiet_until());
        self.now = now;
    }

    /// The devices that changed since the last call. Then [`Unibus::cell`] can give another
    /// word for their registers.
    pub fn take_changed(&mut self) -> Changed {
        std::mem::take(&mut self.changed)
    }

    /// The device with the register at `address` can have changed.
    fn touch(&mut self, address: u32) {
        self.changed
            .add(Changed::BLOCKS[(address - IO_PAGE) as usize / 64]);
    }

    /// Before a write to the register at `address`: what it can change.
    fn touch_for_write(&mut self, address: u32, bits: u16) {
        const CS1: Changed = Changed::one(rh11::CS1);
        const CS2: Changed = Changed::one(rh11::CS2);
        const DS: Changed = Changed::one(rh11::DS);
        const BAE: Changed = Changed::one(rh11::BAE);
        match address {
            // The bits A17 and A16, and TRE, which also clears the errors of the others.
            rh11::CS1 if self.massbus.no_command(bits) => {
                self.changed.add(CS1);
                self.changed.add(CS2);
                self.changed.add(BAE);
                self.changed.add(const { Changed::one(rh11::CS3) });
            }
            // MXF is an error, and sets TRE.
            rh11::CS2 if self.massbus.keeps_unit(bits) => {
                self.changed.add(CS1);
                self.changed.add(CS2);
            }
            rh11::AS => {
                self.changed.add(CS1);
                self.changed.add(DS);
                self.changed.add(const { Changed::one(rh11::AS) });
            }
            rh11::BAE => {
                self.changed.add(CS1);
                self.changed.add(BAE);
            }
            _ => self.touch(address),
        }
    }

    /// What a processor can do with entry `n` of [`QUIET`] without the devices.
    pub fn cell(&mut self, n: usize) -> Cell {
        let (address, read, write, plain) = QUIET[n];
        // The conditions of the devices, for a read and for a write.
        let (reads, writes) = match address {
            dl11::RCSR..=dl11::XBUF => (self.console.is_quiet(), false),
            rk11::RKDS..=rk11::RKDB => (true, self.disk.is_ready()),
            rh11::CS1..=rh11::CS3 => self.massbus.quiet(address - rh11::CS1),
            deuna::PCSR0..=deuna::PCSR3 => [self.ethernet.is_some(); 2].into(),
            _ => (true, true),
        };
        let word = match address {
            _ if !(read && reads) => None,
            // Without the plan for the next event.
            dl11::RCSR..=dl11::XBUF => Some(self.console.read(address, self.now)),
            _ => self.read_register(address),
        };
        Cell {
            word,
            posts: write && writes,
            plain: plain && write && writes,
        }
    }

    /// A word of the memory, and not of the I/O page.
    pub(crate) fn memory_word(&mut self, address: u32) -> Option<u16> {
        if address >= IO_PAGE {
            return None;
        }
        self.word(address)
    }

    pub(crate) fn wake(&mut self) {
        self.changed = Changed::ALL;
        self.next = self.now;
    }

    /// A tick of the line clock from outside.
    pub(crate) fn line_tick(&mut self) {
        self.clock.tick();
        self.touch(kw11l::LKS);
        self.request = self.requests();
    }

    #[inline]
    pub fn advance(&mut self, time: Time) {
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
        let ethernet = self.ethernet.as_ref().map_or(Time::MAX, Deuna::next);
        for (next, register) in [
            (self.console.next(), dl11::RCSR),
            (self.clock.next(), kw11l::LKS),
            (self.disk.next(), rk11::RKDS),
            (self.massbus.next(), rh11::CS1),
            (self.tape.next(), tm11::MTS),
            (ethernet, deuna::PCSR0),
        ] {
            if next <= self.now {
                self.touch(register);
            }
        }
        self.console.event(self.now);
        if let Some(line) = &mut self.serial {
            line.event(self.now);
        }
        self.clock.event(self.now);
        self.disk.event(self.now, &mut self.memory);
        self.massbus.event(self.now, &mut self.memory);
        self.tape.event(self.now, &mut self.memory);
        if let Some(d) = &mut self.ethernet {
            d.event(self.now, &mut UnibusMemory(&mut self.memory));
        }
        self.multiplexer.event(self.now);
        self.plan();
    }

    fn plan(&mut self) {
        self.next = self
            .console
            .next()
            .min(self.serial.as_ref().map_or(Time::MAX, Dl11::next))
            .min(self.clock.next())
            .min(self.disk.next())
            .min(self.massbus.next())
            .min(self.tape.next())
            .min(self.ethernet.as_ref().map_or(Time::MAX, Deuna::next))
            .min(self.multiplexer.next());
        self.request = self.requests();
    }

    fn read_register(&mut self, address: u32) -> Option<u16> {
        Some(match address {
            dl11::RCSR..=dl11::XBUF => {
                let word = self.console.read(address, self.now);
                // After a read of RBUF, the next character can come.
                self.plan();
                word
            }
            dl11_line::RCSR..=dl11_line::XBUF => {
                let address = address - dl11_line::RCSR + dl11::RCSR;
                let word = self.serial.as_mut()?.read(address, self.now);
                self.plan();
                word
            }
            kw11l::LKS => self.clock.read(),
            rk11::RKDS..=rk11::RKDB => self.disk.read(address, self.now)?,
            rh11::CS1..=rh11::CS3 => self.massbus.read(address - rh11::CS1, self.now),
            tm11::MTS..=tm11::MTRD => self.tape.read(address, self.now),
            deuna::PCSR0..=deuna::PCSR3 => self.ethernet.as_ref()?.read(address - deuna::PCSR0),
            dz11::CSR..=dz11::MSR => self.multiplexer.read(address - dz11::CSR, self.now),
            memory::MAP..memory::MAP_END => self.memory.read_map(address),
            // There is no model of the cache: it always misses, and there is no
            // parity error (Handbook, pages 7-7 to 7-11).
            memory::ERROR_LOW | memory::ERROR_HIGH | memory::ERROR | memory::HIT_MISS => 0,
            memory::CONTROL => self.cache_control,
            memory::MAINTENANCE => self.cache_maintenance,
            _ => return None,
        })
    }

    /// A word of the memory. The top addresses go to the Unibus, and its map gives
    /// them back to the memory (Handbook, page 6-1).
    #[inline]
    fn word(&self, address: u32) -> Option<u16> {
        self.memory.read(self.physical(address)?)
    }

    fn physical(&self, address: u32) -> Option<u32> {
        if address >= UNIBUS {
            self.memory.unibus_address(address)
        } else {
            Some(address)
        }
    }

    /// Writes the bits of `mask`: a byte or the word.
    fn write_register(&mut self, address: u32, word: u16, mask: u16) -> Option<()> {
        let merge = |old: u16| old & !mask | word & mask;
        match address {
            dl11::RCSR..=dl11::XBUF => self.console.write(address, word, mask, self.now),
            dl11_line::RCSR..=dl11_line::XBUF => {
                let address = address - dl11_line::RCSR + dl11::RCSR;
                let line = self.serial.as_mut()?;
                line.write(address, word, mask, self.now);
            }
            kw11l::LKS => self.clock.write(word, mask),
            rk11::RKDS..=rk11::RKDB => self.disk.write(address, word, mask, self.now)?,
            rh11::CS1..=rh11::CS3 => {
                self.massbus
                    .write(address - rh11::CS1, word, mask, self.now);
            }
            tm11::MTS..=tm11::MTRD => self.tape.write(address, word, mask, self.now),
            deuna::PCSR0..=deuna::PCSR3 => {
                let ethernet = self.ethernet.as_mut()?;
                ethernet.write(address - deuna::PCSR0, word, mask, self.now);
            }
            dz11::CSR..=dz11::MSR => {
                let offset = address - dz11::CSR;
                self.multiplexer.write(offset, word, mask, self.now);
            }
            memory::MAP..memory::MAP_END => self.memory.write_map(address, word, mask),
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
            self.touch_for_write(address, word & mask);
            self.write_register(address, word, mask)
        } else {
            let physical = self.physical(address);
            physical.and_then(|a| self.memory.write(a, word, mask))
        };
        self.last = Cycle {
            address,
            data: word & mask,
            no_answer: answer.is_none(),
        };
        answer
    }

    /// A read of a register, or through the Unibus map, or without an answer.
    fn read_unibus(&mut self, address: u32) -> Option<u16> {
        let answer = if address >= IO_PAGE {
            let word = self.read_register(address);
            // A read of this controller changes only the data buffer, or gives the error of a drive
            // that is not there.
            let quiet = match address {
                rh11::DB => false,
                rh11::CS1..=rh11::CS3 => self.massbus.quiet(address - rh11::CS1).0,
                _ => false,
            };
            if !quiet {
                self.touch(address);
            }
            self.request = self.requests();
            word
        } else {
            self.word(address)
        };
        self.last = Cycle {
            address,
            data: answer.unwrap_or(0),
            no_answer: answer.is_none(),
        };
        answer
    }

    /// The highest level at which a device requests an interrupt.
    fn requests(&self) -> u8 {
        let level = |request: bool, level: u16| if request { level as u8 } else { 0 };
        level(self.clock.request(), kw11l::LEVEL)
            .max(level(self.disk.request(), rk11::LEVEL))
            .max(level(self.massbus.irq, rh11::LEVEL))
            .max(level(self.tape.request(), tm11::LEVEL))
            .max(level(
                self.ethernet.as_ref().is_some_and(|d| d.irq),
                deuna::LEVEL,
            ))
            .max(level(
                self.multiplexer.rx_irq || self.multiplexer.tx_irq,
                dz11::LEVEL,
            ))
            .max(level(
                self.console.request() || self.serial.as_ref().is_some_and(Dl11::request),
                dl11::LEVEL,
            ))
    }
}

impl Bus for Unibus {
    #[inline]
    fn read(&mut self, address: u32) -> Option<u16> {
        // The memory ends below the addresses of the Unibus.
        if let Some(data) = self.memory.read(address) {
            self.last = Cycle {
                address,
                data,
                no_answer: false,
            };
            return Some(data);
        }
        self.read_unibus(address)
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        self.write_masked(address, word, 0o177777)
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        let shift = 8 * (address & 1);
        self.write_masked(address & !1, u16::from(byte) << shift, 0o377 << shift)
    }

    #[inline]
    fn request(&self) -> u8 {
        debug_assert_eq!(self.request, self.requests());
        self.request
    }

    fn acknowledge(&mut self, level: u8) -> u16 {
        let vector = match u16::from(level) {
            kw11l::LEVEL => self.clock.acknowledge(),
            // On level 5, the disks and then the tapes are nearer to the processor.
            // An acknowledge can clear bits of these devices.
            rk11::LEVEL if self.disk.request() => {
                self.touch(rk11::RKDS);
                self.disk.acknowledge()
            }
            rh11::LEVEL if self.massbus.irq => {
                self.changed.add(const { Changed::one(rh11::CS1) });
                self.changed.add(const { Changed::one(rh11::CS3) });
                self.massbus.acknowledge();
                rh11::VECTOR
            }
            tm11::LEVEL if self.tape.request() => {
                self.touch(tm11::MTS);
                self.tape.acknowledge()
            }
            deuna::LEVEL if self.ethernet.as_ref().is_some_and(|d| d.irq) => {
                self.touch(deuna::PCSR0);
                if let Some(d) = &mut self.ethernet {
                    d.acknowledge();
                }
                deuna::VECTOR
            }
            dz11::LEVEL if std::mem::take(&mut self.multiplexer.rx_irq) => dz11::VECTOR_RECEIVE,
            dz11::LEVEL => {
                self.multiplexer.tx_irq = false;
                dz11::VECTOR_TRANSMIT
            }
            // On level 4, the console is nearer.
            _ => match &mut self.serial {
                Some(line) if !self.console.request() => {
                    line.acknowledge() - dl11::VECTOR_RECEIVE + dl11_line::VECTOR_RECEIVE
                }
                _ => self.console.acknowledge(),
            },
        };
        self.request = self.requests();
        vector
    }

    fn reset(&mut self) {
        self.console.reset();
        if let Some(line) = &mut self.serial {
            line.reset();
        }
        self.clock.reset();
        self.disk.reset();
        self.massbus.reset();
        self.tape.reset();
        if let Some(d) = &mut self.ethernet {
            d.reset(self.now);
        }
        self.multiplexer.reset();
        self.changed = Changed::ALL;
        self.plan();
    }

    fn unibus_map(&mut self, on: bool) {
        self.memory.set_map(on);
    }
}
