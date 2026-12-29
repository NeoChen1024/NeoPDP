//! The lamps of the front panel (docs/pdp11/architecture.md, "Front panel"). A sample only reads the
//! machine.
//!
//! "Handbook" is the PDP-11/70 Processor Handbook of 1977-78.

use front_panel::Sample;
use kb11_machine::{Cycle, Machine, Mapping, State};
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

/// The lamps for the core in the PL (docs/common/front-panel.md, "In the PL"): it makes those of a
/// processor that runs. It cannot see that the processor waits, because the PS does the wait.
pub fn for_pl(m: &mut kb11_core_pl::Machine, console: &Console, running: bool) {
    let held = !running || m.cpu.state() == State::Wait;
    let held = held.then(|| {
        m.sync();
        let s = sample(m, console, running);
        (0..table::LAMPS).fold(0, |v, n| v | u64::from(s.lamp(n)) << n)
    });
    m.set_panel(kb11_core_pl::Panel {
        address_select: console.address_select,
        data_select: console.data_select,
        held,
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
    s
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
        }
        m.step(m.time() + 1);
        assert_eq!(sample(&m, &Console::default(), true).get(table::D_SPACE), 0);
        m.start(0o1000);
        let s = sample(&m, &Console::default(), true);
        assert_eq!((s.get(table::ADDRESSING), s.get(table::D_SPACE)), (4, 0));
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
