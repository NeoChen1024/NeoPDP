//! The lamps of the front panel (docs/pdp11/architecture.md, "Front panel"). A sample only reads the
//! machine.
//!
//! "Handbook" is the PDP-11/70 Processor Handbook of 1977-78.

use std::time::Instant;

use front_panel::{Activity, Rate, Sample, Signal};
use kb11_machine::{Bus, Cycle, Machine, Mapping, State};
use kb11_panel::table;

/// The first address of the I/O page.
const IO_PAGE: u32 = 0o17_760_000;

/// The rotary switches and the console address.
pub struct Console {
    /// The position of each rotary switch, in the order of `cmd::ADDRESS`
    /// and `cmd::DATA`.
    pub address_select: usize,
    pub data_select: usize,
    /// The last access of the operator, until the processor runs.
    pub access: Option<Cycle>,
}

impl Default for Console {
    /// PROG PHY and DATA PATHS.
    fn default() -> Self {
        Self {
            address_select: 7,
            data_select: 0,
            access: None,
        }
    }
}

/// The lamps that need more than one look at the machine.
#[derive(Default)]
pub struct Panel {
    work: Activity,
    mips: Rate,
}

impl Panel {
    /// Lamp `k` of a device signal: the device did something.
    pub fn note(&mut self, s: Signal, k: usize) {
        self.work.note(s, k);
    }

    /// The lamps of the devices, and the rate of the instructions, of which `done` are done.
    pub fn show(&mut self, s: &mut Sample, m: &Machine, done: u64, now: Instant) {
        let c = &m.bus.mscp.counts;
        let mscp = [c.all, c.reads, c.writes, c.interrupts];
        for (k, &n) in mscp.iter().chain(&c.units).enumerate() {
            self.work.count(table::MSCP, k, n);
        }
        let all = |counts: &mut dyn Iterator<Item = u32>| counts.fold(0, u32::wrapping_add);
        let mut commands = m.bus.massbus.drives.iter().flatten().map(|d| d.commands);
        self.work.count(table::RH70, 0, all(&mut commands));
        let mut transfers = m.bus.disk.transfers.iter().copied();
        self.work.count(table::RK11, 0, all(&mut transfers));
        self.work.count(table::TAPE, 0, m.bus.tape.functions);
        self.work.count(table::ETHERNET, 1, m.bus.frames_sent);
        if m.bus.tape.rewinding() {
            self.note(table::TAPE, 1);
        }
        let signals = [
            table::MSCP,
            table::RH70,
            table::RK11,
            table::TAPE,
            table::LINES,
            table::SLIP,
            table::ETHERNET,
        ];
        self.work.show(&signals, s, now);
        s.set(table::MIPS, self.mips.show(done, now));
    }
}

/// The lamps for the core in the PL (docs/common/front-panel.md, "In the PL"): it makes those of a
/// processor that runs. It cannot see that the processor waits, because the PS does the wait. The PS
/// always gives the lamps of the devices and the number.
pub fn for_pl(
    m: &mut kb11_core_pl::Machine,
    panel: &mut Panel,
    console: &Console,
    running: bool,
    done: u64,
    now: Instant,
) {
    let mut s = Sample::default();
    panel.show(&mut s, m, done, now);
    let first = table::MSCP.first;
    let devices = Signal {
        first,
        count: table::ETHERNET.first + table::ETHERNET.count - first,
    };
    let held = !running || m.cpu.state() == State::Wait;
    let held = held.then(|| {
        m.sync();
        let s = sample(m, console, running);
        (0..first).fold(0, |v, n| v | u128::from(s.lamp(n)) << n)
    });
    m.set_panel(kb11_core_pl::Panel {
        address_select: console.address_select,
        data_select: console.data_select,
        held,
        devices: s.get(devices) as u32,
        mips: s.get(table::MIPS) as u32,
    });
}

pub fn sample(m: &Machine, console: &Console, running: bool) -> Sample {
    let mut s = Sample::default();
    let registers = m.cpu.registers();
    let last = m.bus.last_cycle();
    // After a HALT, the lights have the address after the instruction and R0
    // (Handbook, page 4-79). In a WAIT they have the same: EKBB asks the operator
    // to compare them.
    let idle = !running || m.cpu.state() == State::Wait;
    let (address, data) = match console.access {
        Some(c) if !running => (c.address, c.data),
        _ if idle => {
            let pc = u32::from(registers[7]);
            let page = if pc >= 0o160000 { 0o17_600_000 } else { 0 };
            (page + pc, registers[0])
        }
        _ => (last.address, last.data),
    };
    let (virtual_address, d_space) = m.cpu.last_reference();
    // The six virtual positions, but not CONS PHY and PROG PHY.
    let address = if matches!(console.address_select, 3 | 7) {
        address
    } else if idle || console.access.is_some() {
        address & 0o177777
    } else {
        virtual_address.into()
    };
    s.set(table::ADDRESS, address.into());
    s.set(
        table::DATA,
        u64::from(match console.data_select {
            0 => data,
            1 => last.data,
            // There is no microprogram.
            2 => 0,
            _ => m.cpu.display,
        }),
    );
    let on = |signal: front_panel::Signal, k: usize| 1 << (signal.count - 1 - k);
    s.set(
        table::ADDRESS_SELECT,
        on(table::ADDRESS_SELECT, console.address_select),
    );
    s.set(
        table::DATA_SELECT,
        on(table::DATA_SELECT, console.data_select),
    );
    // PAR, ADRS
    s.set(table::ERRORS, last.no_answer.into());
    // RUN is also on in a WAIT (Handbook, page 11-8). PAUSE is a state inside of
    // an instruction. The processor is the master of the Unibus only when it
    // needs it.
    let master = running && !idle && last.address >= IO_PAGE;
    s.set(table::CPU, u64::from(running) << 2 | u64::from(master));
    // USER, SUPER, KERNEL
    s.set(
        table::MODE,
        match m.cpu.ps() >> 14 {
            0 => 0b001,
            1 => 0b010,
            _ => 0b100,
        },
    );
    s.set(table::D_SPACE, d_space.into());
    s.set(
        table::ADDRESSING,
        match m.cpu.mapping() {
            Mapping::Bits16 => 0b100,
            Mapping::Bits18 => 0b010,
            Mapping::Bits22 => 0b001,
        },
    );
    let ps = m.cpu.ps();
    s.set(table::STATUS, u64::from(ps >> 3 & 0o400 | ps & 0o377));
    s.set(table::PREVIOUS, modes(1 << (ps >> 12 & 3)));
    s.set(table::SPLIT, modes(data_spaces(m)));
    let level = usize::from(m.bus.request());
    if level != 0 {
        s.set(table::REQUEST, 1 << (level - 4));
    }
    let next = m.cpu.next_address().and_then(|a| m.bus.memory.read(a));
    s.set(
        table::FP11,
        u64::from(next.is_some_and(|w| w >> 12 == 0o17)),
    );
    s.set(
        table::WAIT,
        u64::from(running && m.cpu.state() == State::Wait),
    );
    s
}

/// The modes with a D space: bit n is the mode n of the PS.
fn data_spaces(m: &Machine) -> u16 {
    // MMR3 has the user mode in bit 0, the supervisor mode in bit 1 and the kernel mode in bit 2.
    let bits = m.cpu.data_spaces();
    bits >> 2 & 1 | bits & 2 | (bits & 1) << 3
}

/// The lamps USER, SUPER and KERN for a bit for each mode of the PS.
fn modes(bits: u16) -> u64 {
    u64::from(bits >> 3 & 1) << 2 | u64::from(bits & 2) | u64::from(bits & 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The operator test of EKBB (test 14 and later, at 32140 and 32314): R0 has
    /// 166667, and in a WAIT the data lights must have it, and the address
    /// lights the address after the WAIT.
    #[test]
    fn a_wait_shows_r0_and_the_next_address() {
        let mut m = Machine::new(0o100000);
        // MOV #166667,R0; WAIT
        m.bus.memory.words_mut()[0o32310 / 2..][..3]
            .copy_from_slice(&[0o012700, 0o166667, 0o000001]);
        m.start(0o32310);
        m.run(10);
        let s = sample(&m, &Console::default(), true);
        assert_eq!(
            (s.get(table::DATA), s.get(table::ADDRESS)),
            (0o166667, 0o32316)
        );
        assert_eq!((s.get(table::CPU), s.get(table::MODE)), (0b100, 0b001));
        assert_eq!((s.get(table::WAIT), s.get(table::FP11)), (1, 0));
    }

    /// The kernel D space is on, and its page 2 is at 60000.
    #[test]
    fn the_lamps_of_the_memory_management() {
        let mut m = Machine::new(0o100000);
        // MOV @#40100,R1; NOP
        m.bus.memory.words_mut()[0o1000 / 2..][..3].copy_from_slice(&[0o013701, 0o40100, 0o240]);
        m.bus.memory.words_mut()[0o60100 / 2] = 0o1234;
        m.start(0o1000);
        for (address, word) in [
            (0o17_772_300, 0o77406),
            (0o17_772_324, 0o77406),
            (0o17_772_364, 0o600),
            (0o17_772_516, 0o24),
            (0o17_777_572, 1),
        ] {
            m.access(address, Some(word));
        }
        for (address_select, address) in [(7, 0o60100), (2, 0o40100)] {
            m.cpu.start(0o1000, 0);
            m.access(0o17_772_516, Some(0o24));
            m.access(0o17_777_572, Some(1));
            m.step(m.time() + 1);
            let console = Console {
                address_select,
                ..Console::default()
            };
            let s = sample(&m, &console, true);
            assert_eq!(
                (s.get(table::ADDRESS), s.get(table::DATA)),
                (address, 0o1234)
            );
            assert_eq!((s.get(table::ADDRESSING), s.get(table::D_SPACE)), (1, 1));
            assert_eq!(s.get(table::SPLIT), 0b001);
        }
        m.step(m.time() + 1);
        assert_eq!(sample(&m, &Console::default(), true).get(table::D_SPACE), 0);
        m.start(0o1000);
        let s = sample(&m, &Console::default(), true);
        assert_eq!((s.get(table::ADDRESSING), s.get(table::D_SPACE)), (4, 0));
    }

    /// The PS 034357: the second register set, the priority 7, N Z V C, and the user mode as the
    /// previous one. The line clock requests the level 6. The next instruction is MULF AC0,AC0.
    #[test]
    fn the_rest_of_the_processor_status() {
        let mut m = Machine::new(0o100000);
        m.bus.memory.words_mut()[0o1000 / 2..][..2].copy_from_slice(&[0o000240, 0o171000]);
        m.start(0o1000);
        m.access(0o17_777_776, Some(0o034357));
        m.access(0o17_777_546, Some(0o100));
        m.line_tick();
        m.step(1);
        let s = sample(&m, &Console::default(), true);
        let got = [
            table::STATUS,
            table::PREVIOUS,
            table::SPLIT,
            table::REQUEST,
            table::FP11,
            table::WAIT,
        ];
        assert_eq!(got.map(|x| s.get(x)), [0o757, 0b100, 0, 0b0100, 1, 0]);
    }

    #[test]
    fn the_display_register_and_the_i_o_page() {
        let mut m = Machine::new(0o100000);
        // MOV #1234,@#177570; TST @#177560; TST @#164000
        let code = [
            0o012737, 0o1234, 0o177570, 0o005737, 0o177560, 0o005737, 0o164000,
        ];
        m.bus.memory.words_mut()[0o1000 / 2..][..7].copy_from_slice(&code);
        m.start(0o1000);
        m.cpu.set_register(6, 0o1000);
        m.run(2);
        let console = Console {
            address_select: 7,
            data_select: 3,
            access: None,
        };
        let s = sample(&m, &console, true);
        assert_eq!(
            (s.get(table::DATA), s.get(table::ADDRESS)),
            (0o1234, 0o17777560)
        );
        assert_eq!((s.get(table::CPU), s.get(table::ERRORS)), (0b101, 0));
        assert_eq!(
            (s.get(table::ADDRESS_SELECT), s.get(table::DATA_SELECT)),
            (1, 1)
        );
        m.step(3);
        // The trap pushed the PC and the PS after the error.
        assert_eq!(m.cpu.registers()[6], 0o774);
    }
}
