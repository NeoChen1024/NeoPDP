//! The memory, and the registers in the I/O page.

use kb11_core_soft::{Bus, IO_PAGE};
use unibus_devices::deuna::{Address, Deuna};
use unibus_devices::dz11::Dz11;
use unibus_devices::rh11::{Model, Rh11, Words};
use unibus_devices::uda50::Uda50;

use crate::devregs::{
    MARKS, Marks, deuna, dl11, dl11_line, dz11, kw11l, memory, rh11, rk11, tm11, uda50,
};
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
    /// The word of a read, if the processor does not need the device for it. It stays until something changes the
    /// device ([`Unibus::take_changed`]).
    pub word: Option<u16>,
    /// The read has an effect, and the device must learn of it before the next instruction.
    pub read_stops: bool,
    /// The device can get a write later.
    pub posts: bool,
    /// The same for a write as `read_stops`. Without it, a write changes only this register.
    pub post_stops: bool,
    /// A write sets all bits, and a read gives them back.
    pub plain: bool,
}

impl Cell {
    /// The cell of a register whose device is there. `word` is that of a read, if the device can tell it now, and
    /// `writes` tells if a write has no effect on another register.
    #[inline]
    fn of(marks: &Marks, word: Option<u16>, writes: bool) -> Self {
        let quiet = marks.quiet_write && writes;
        Self {
            word: word.filter(|_| marks.quiet_read || marks.early_read),
            read_stops: marks.early_read,
            posts: marks.quiet_write || marks.early_write,
            post_stops: !quiet,
            plain: marks.plain && quiet,
        }
    }
}

/// The entries of [`MARKS`] whose cell can be another one, a bit for each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed(u64);

impl Changed {
    const NONE: Self = Self(0);
    const ALL: Self = Self(u64::MAX >> (64 - MARKS.len()));

    /// The entry with the register at `address`.
    const fn one(address: u32) -> Self {
        let mut n = 0;
        while n < MARKS.len() {
            if MARKS[n].address == address & !1 {
                return Self(1 << n);
            }
            n += 1;
        }
        Self::NONE
    }

    /// The entries of the RH70.
    const MASSBUS: Self = Self::BLOCKS[(rh11::CS1 - IO_PAGE) as usize / 64];

    /// The entries of each block of 64 bytes of the I/O page. A device has its registers in one.
    const BLOCKS: [Self; 128] = {
        let mut blocks = [Self::NONE; 128];
        let mut n = 0;
        while n < MARKS.len() {
            blocks[(MARKS[n].address - IO_PAGE) as usize / 64].0 |= 1 << n;
            n += 1;
        }
        blocks
    };

    fn add(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// The number of the entry with the register at `address`.
    pub fn entry(address: u32) -> Option<usize> {
        let block = (address.checked_sub(IO_PAGE)? / 64) as usize;
        let mut entries = *Self::BLOCKS.get(block)?;
        entries.find(|&n| MARKS[n].address == address)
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

/// The devices with events or interrupts, for [`Plan`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Device {
    Console,
    Serial,
    Clock,
    Disk,
    Massbus,
    Mscp,
    Tape,
    Ethernet,
    Multiplexer,
}

impl Device {
    const ALL: [Self; 9] = [
        Self::Console,
        Self::Serial,
        Self::Clock,
        Self::Disk,
        Self::Massbus,
        Self::Mscp,
        Self::Tape,
        Self::Ethernet,
        Self::Multiplexer,
    ];

    /// The device with the register at `address`.
    fn at(address: u32) -> Option<Self> {
        Some(match address {
            rh11::CS1..=rh11::CS3 => Self::Massbus,
            dl11::RCSR..=dl11::XBUF => Self::Console,
            kw11l::LKS => Self::Clock,
            rk11::RKDS..=rk11::RKDB => Self::Disk,
            uda50::IP..=uda50::SA => Self::Mscp,
            tm11::MTS..=tm11::MTRD => Self::Tape,
            dl11_line::RCSR..=dl11_line::XBUF => Self::Serial,
            deuna::PCSR0..=deuna::PCSR3 => Self::Ethernet,
            dz11::CSR..=dz11::MSR => Self::Multiplexer,
            _ => return None,
        })
    }
}

/// What each device needs next: the time of its event, and the level of its interrupt or 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plan {
    next: [Time; Device::ALL.len()],
    level: [u8; Device::ALL.len()],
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
    /// The devices change it only in an event, in an access to a register and in an acknowledge.
    plan: Plan,
    /// The time of the next event of a device.
    next: Time,
    /// The highest level at which a device requests an interrupt.
    request: u8,
    pub console: Dl11,
    /// The second DL11, if the machine has one, with a serial line to another computer.
    pub serial: Option<Dl11>,
    pub clock: Kw11l,
    pub disk: Rk11,
    /// The RH70 with the Massbus disks.
    pub massbus: Rh11,
    /// The UDA50 with the MSCP disks.
    pub mscp: Uda50,
    pub tape: Tm11,
    /// The interface to an Ethernet, if the machine has one.
    pub ethernet: Option<Deuna>,
    /// Takes each frame of the DEUNA at once, while the processor still waits for the device.
    pub network: Option<Box<dyn FnMut(Vec<u8>) + Send>>,
    /// The frames that the DEUNA sent, for the front panel.
    pub frames_sent: u32,
    /// The multiplexer for terminals.
    multiplexer: Dz11,
    /// The caller of [`Unibus::lines`] can have changed it since the last event.
    lines_changed: bool,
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
            plan: Plan {
                next: [0; _],
                level: [0; _],
            },
            next: 0,
            request: 0,
            console: Dl11::default(),
            serial: None,
            clock: Kw11l::default(),
            disk: Rk11::default(),
            massbus: Rh11::new(Model::Rh70, Words::Bits16, ONE_SECOND),
            mscp: Uda50::new(ONE_SECOND),
            tape: Tm11::default(),
            ethernet: None,
            network: None,
            frames_sent: 0,
            multiplexer: Dz11::new(ONE_SECOND),
            lines_changed: false,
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

    /// The multiplexer, for the other end of its lines. The next event looks at what changed there.
    pub fn lines(&mut self) -> &mut Dz11 {
        self.lines_changed = true;
        &mut self.multiplexer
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
        self.touch(dl11_line::RCSR);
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

    pub fn now(&self) -> Time {
        self.now
    }

    /// Sets the time, which is not after [`Unibus::quiet`]. It can stay the same after that: the first access of an
    /// instruction can make an event due, and the same instruction then has another access.
    pub fn set_time(&mut self, now: Time) {
        debug_assert!(now <= self.quiet_until() || now == self.now);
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

    /// Before a write to the register at `address`: what it can change. False if that is only the register, and
    /// no event and no interrupt.
    fn touch_for_write(&mut self, address: u32, bits: u16) -> bool {
        const CS1: Changed = Changed::one(rh11::CS1);
        const CS2: Changed = Changed::one(rh11::CS2);
        const DS: Changed = Changed::one(rh11::DS);
        const BAE: Changed = Changed::one(rh11::BAE);
        const CS3: Changed = Changed::one(rh11::CS3);
        match address {
            // The start of a transfer: also the errors, and if the drive takes a write.
            rh11::CS1 if self.massbus.starts_transfer(bits) => {
                const START: Changed = {
                    let drive = Changed::one(rh11::DS).0
                        | Changed::one(rh11::ER1).0
                        | Changed::one(rh11::AS).0
                        | Changed::one(rh11::DA).0
                        | Changed::one(rh11::OF).0
                        | Changed::one(rh11::DC).0;
                    Changed(CS1.0 | CS2.0 | CS3.0 | BAE.0 | drive)
                };
                self.changed.add(START);
            }
            // The bits A17 and A16, and TRE, which also clears the errors of the others.
            rh11::CS1 if self.massbus.no_command(bits) => {
                self.changed.add(CS1);
                self.changed.add(CS2);
                self.changed.add(BAE);
                self.changed.add(CS3);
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
            rh11::WC | rh11::BA | rh11::DA | rh11::OF | rh11::DC
                if self.massbus.quiet(address - rh11::CS1).1 =>
            {
                let entry = Changed::entry(address).map_or(0, |n| 1 << n);
                self.changed.add(Changed(entry));
                return false;
            }
            _ => self.touch(address),
        }
        true
    }

    /// The cells of the devices that changed since the last call. Most of them are those of the RH70.
    pub fn changed_cells(&mut self, mut tell: impl FnMut(usize, Cell)) {
        let changed = self.take_changed();
        let massbus = Changed(changed.0 & Changed::MASSBUS.0);
        if massbus != Changed::NONE {
            let look = self.massbus.look(self.now);
            for n in massbus {
                let marks = &MARKS[n];
                let (word, writes) = look(marks.address - rh11::CS1);
                tell(n, Cell::of(marks, word, writes));
            }
        }
        for n in Changed(changed.0 & !Changed::MASSBUS.0) {
            tell(n, self.cell(n));
        }
    }

    /// After an event of the RH70: without an error, a transfer changes these registers.
    fn touch_after_transfer(&mut self) {
        const DONE: Changed = {
            let not = Changed::one(rh11::ER1).0
                | Changed::one(rh11::ER2).0
                | Changed::one(rh11::ER3).0
                | Changed::one(rh11::AS).0
                | Changed::one(rh11::DT).0;
            Changed(Changed::MASSBUS.0 & !not)
        };
        match self.massbus.special() {
            true => self.touch(rh11::CS1),
            false => self.changed.add(DONE),
        }
    }

    /// What a processor can do with entry `n` of [`MARKS`] without the devices.
    pub fn cell(&mut self, n: usize) -> Cell {
        let marks = &MARKS[n];
        let address = marks.address;
        // The words that depend on the time only because of an event are not here: the event changes them.
        let (word, writes) = match address {
            dl11::RBUF => (Some(self.console.peek_data()), false),
            dl11::RCSR..=dl11::XBUF => {
                let quiet = marks.quiet_read && self.console.is_quiet();
                (quiet.then(|| self.console.read(address, self.now)), false)
            }
            dl11_line::RCSR..=dl11_line::XBUF if self.serial.is_none() => return Cell::default(),
            deuna::PCSR0..=deuna::PCSR3 if self.ethernet.is_none() => return Cell::default(),
            uda50::IP..=uda50::SA => (Some(self.mscp.peek(address - uda50::IP)), false),
            rk11::RKDS..=rk11::RKDB => (self.read_register(address), self.disk.is_ready()),
            rh11::CS1..=rh11::CS3 => {
                let (reads, writes) = self.massbus.quiet(address - rh11::CS1);
                let word = (marks.quiet_read && reads).then(|| self.read_register(address));
                (word.flatten(), writes)
            }
            _ if marks.quiet_read => (self.read_register(address), true),
            _ => (None, true),
        };
        Cell::of(marks, word, writes)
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
        self.plan();
        self.next = self.now;
    }

    /// Gives the frames of the DEUNA to the network. Without one, they are lost.
    pub fn send_frames(&mut self) {
        let Some(d) = &mut self.ethernet else { return };
        for frame in d.output.drain(..) {
            self.frames_sent = self.frames_sent.wrapping_add(1);
            if let Some(send) = &mut self.network {
                send(frame);
            }
        }
    }

    /// A tick of the line clock from outside.
    pub(crate) fn line_tick(&mut self) {
        self.clock.tick();
        self.touch(kw11l::LKS);
        self.plan_level(Device::Clock);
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
        let now = self.now;
        if std::mem::take(&mut self.lines_changed) {
            self.ask(Device::Multiplexer);
        }
        for device in Device::ALL {
            if self.plan.next[device as usize] > now {
                continue;
            }
            match device {
                Device::Console => {
                    self.touch(dl11::RCSR);
                    self.console.event(now);
                }
                Device::Serial => {
                    if let Some(line) = &mut self.serial {
                        line.event(now);
                    }
                }
                Device::Clock => {
                    self.touch(kw11l::LKS);
                    self.clock.event(now);
                }
                Device::Disk => {
                    self.touch(rk11::RKDS);
                    self.disk.event(now, &mut self.memory);
                }
                Device::Massbus => {
                    self.massbus.event(now, &mut self.memory);
                    self.touch_after_transfer();
                }
                Device::Mscp => {
                    self.touch(uda50::SA);
                    self.mscp.event(now, &mut UnibusMemory(&mut self.memory));
                }
                Device::Tape => {
                    self.touch(tm11::MTS);
                    self.tape.event(now, &mut self.memory);
                }
                Device::Ethernet => {
                    self.touch(deuna::PCSR0);
                    if let Some(d) = &mut self.ethernet {
                        d.event(now, &mut UnibusMemory(&mut self.memory));
                    }
                    self.send_frames();
                }
                Device::Multiplexer => self.multiplexer.event(now),
            }
            self.ask(device);
        }
        self.add_up();
        debug_assert!(self.plan_is_right());
    }

    /// Asks all devices for their next events and their interrupts.
    fn plan(&mut self) {
        for device in Device::ALL {
            self.ask(device);
        }
        self.add_up();
    }

    /// Asks one device, after an access to it.
    fn plan_one(&mut self, device: Device) {
        self.ask(device);
        self.add_up();
        debug_assert!(self.plan_is_right());
    }

    fn plan_is_right(&self) -> bool {
        Device::ALL.iter().all(|&d| {
            let n = d as usize;
            let old = d == Device::Multiplexer && self.lines_changed;
            old || self.plan_of(d) == (self.plan.next[n], self.plan.level[n])
        })
    }

    /// Asks one device, after work that can change its interrupt. The next event of the machine stays as it
    /// is until the next plan.
    fn plan_level(&mut self, device: Device) {
        self.ask(device);
        self.request = self.requests();
    }

    fn ask(&mut self, device: Device) {
        let n = device as usize;
        (self.plan.next[n], self.plan.level[n]) = self.plan_of(device);
    }

    fn add_up(&mut self) {
        self.next = self.plan.next.iter().copied().min().unwrap_or(Time::MAX);
        self.request = self.requests();
    }

    /// The highest level at which a device requests an interrupt.
    fn requests(&self) -> u8 {
        self.plan.level.iter().copied().max().unwrap_or(0)
    }

    /// The time of the next event of a device, and the level at which it requests an interrupt.
    fn plan_of(&self, device: Device) -> (Time, u8) {
        let (next, request, level) = match device {
            Device::Console => (self.console.next(), self.console.request(), dl11::LEVEL),
            Device::Serial => match &self.serial {
                Some(line) => (line.next(), line.request(), dl11::LEVEL),
                None => (Time::MAX, false, 0),
            },
            Device::Clock => (self.clock.next(), self.clock.request(), kw11l::LEVEL),
            Device::Disk => (self.disk.next(), self.disk.request(), rk11::LEVEL),
            Device::Massbus => (self.massbus.next(), self.massbus.irq, rh11::LEVEL),
            Device::Mscp => (self.mscp.next(), self.mscp.irq, uda50::LEVEL),
            Device::Tape => (self.tape.next(), self.tape.request(), tm11::LEVEL),
            Device::Ethernet => match &self.ethernet {
                Some(d) => (d.next(), d.irq, deuna::LEVEL),
                None => (Time::MAX, false, 0),
            },
            Device::Multiplexer => (
                self.multiplexer.next(),
                self.multiplexer.rx_irq || self.multiplexer.tx_irq,
                dz11::LEVEL,
            ),
        };
        (next, if request { level as u8 } else { 0 })
    }

    fn read_register(&mut self, address: u32) -> Option<u16> {
        Some(match address {
            dl11::RCSR..=dl11::XBUF => {
                let word = self.console.read(address, self.now);
                // After a read of RBUF, the next character can come.
                self.plan_one(Device::Console);
                word
            }
            dl11_line::RCSR..=dl11_line::XBUF => {
                let address = address - dl11_line::RCSR + dl11::RCSR;
                let word = self.serial.as_mut()?.read(address, self.now);
                self.plan_one(Device::Serial);
                word
            }
            kw11l::LKS => self.clock.read(),
            rk11::RKDS..=rk11::RKDB => self.disk.read(address, self.now)?,
            rh11::CS1..=rh11::CS3 => self.massbus.read(address - rh11::CS1, self.now),
            uda50::IP..=uda50::SA => {
                let word = self.mscp.read(address - uda50::IP, self.now);
                // After a read of IP, the controller works before the next instruction.
                self.plan_one(Device::Mscp);
                word
            }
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
            uda50::IP..=uda50::SA => {
                self.mscp.write(address - uda50::IP, word & mask, self.now);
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
        Some(())
    }

    /// Writes the bits of `mask`: a byte or the word.
    #[inline]
    fn write_masked(&mut self, address: u32, word: u16, mask: u16) -> Option<()> {
        // The memory ends below the addresses of the Unibus.
        if let Some(old) = self.memory.words_mut().get_mut(address as usize / 2) {
            *old = *old & !mask | word & mask;
            self.last = Cycle {
                address,
                data: word & mask,
                no_answer: false,
            };
            return Some(());
        }
        self.write_unibus(address, word, mask)
    }

    /// A write of a register, or through the Unibus map, or without an answer, or of a memory
    /// that is not in this process.
    fn write_unibus(&mut self, address: u32, word: u16, mask: u16) -> Option<()> {
        let answer = if address >= IO_PAGE {
            let plans = self.touch_for_write(address, word & mask);
            let answer = self.write_register(address, word, mask);
            match Device::at(address) {
                _ if answer.is_none() => {}
                Some(device) if plans => self.plan_one(device),
                Some(_) => debug_assert!(self.plan_is_right()),
                None => self.add_up(),
            }
            answer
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
            if let Some(device) = Device::at(address) {
                self.plan_level(device);
            }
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

    #[inline]
    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        self.write_masked(address, word, 0o177777)
    }

    #[inline]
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
            uda50::LEVEL if self.mscp.irq => {
                self.mscp.acknowledge();
                self.mscp.vector()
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
        // One of the devices with this level took it.
        for device in Device::ALL {
            if self.plan.level[device as usize] == level {
                self.ask(device);
            }
        }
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
        self.mscp.reset(self.now);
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
