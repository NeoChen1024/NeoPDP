//! The samples of the front panel (docs/common/front-panel.md, "On the host").
//!
//! The machine thread takes a sample between two instructions, about one
//! each millisecond, and only reads the machine for it. The engine has the times
//! of the samples and sends the frames.
//!
//! The core in the PL computes the brightness of its lamps for the panel on
//! HDMI. It gets the lamps that only the PS knows, and the connections get its
//! brightness.

use std::time::{Duration, Instant};

use front_panel::{MAX_LAMPS, Sample, Signal};
use ks10_core_soft::flags::Flags;
use ks10_core_soft::pager;
use ks10_machine::memory::Memory;
use ks10_machine::state::ProcState;
use ks10_machine::unibus::Io;
use ks10_panel::table::{self, LAMPS};
use pdp10::{Half, W36};

use crate::cpu;
use crate::ks10::Engine;

/// A lamp of a device is on for this time after its last work, so that one
/// short command shows.
const DEVICE_ON: Duration = Duration::from_millis(40);
/// The longest chain of indirect words that a sample follows.
const INDIRECT_WORDS: usize = 8;

pub struct Panel {
    /// The last work of the device of each lamp.
    work: [Option<Instant>; LAMPS],
    /// The numbers of the last commands: 8 drives, the tape formatter.
    serials: Option<[u32; 9]>,
}

impl Default for Panel {
    fn default() -> Self {
        Panel {
            work: [None; LAMPS],
            serials: None,
        }
    }
}

impl Panel {
    /// Lamp `k` of a device signal: the device did something.
    pub fn note(&mut self, s: Signal, k: usize) {
        self.work[s.first + k] = Some(Instant::now());
    }

    /// The lamps of the devices.
    fn devices(&mut self, s: &mut Sample, io: &Io, now: Instant) {
        // A command is a new number. The first look has only the numbers.
        let mut n = [io.tape.serial; 9];
        for (n, d) in n.iter_mut().zip(&io.disk.drives) {
            *n = d.as_ref().map_or(0, |d| d.commands);
        }
        let old = self.serials.replace(n).unwrap_or(n);
        for k in (0..9).filter(|&k| n[k] != old[k]) {
            match k {
                8 => self.note(table::TAPE, 0),
                _ => self.note(table::DISK, k),
            }
        }
        if io.tape.slaves.iter().any(|s| s.rewinding) {
            self.note(table::TAPE, 1);
        }
        for d in [
            table::DISK,
            table::TAPE,
            table::LINES,
            table::CHAOS,
            table::IMP,
        ] {
            let on = (d.first..d.first + d.count).fold(0, |v, n| {
                let on = self.work[n].is_some_and(|t| now.duration_since(t) < DEVICE_ON);
                v << 1 | u64::from(on)
            });
            s.set(d, on);
        }
    }
}

/// The register PANEL of the core in the PL.
fn register(s: &Sample) -> u32 {
    use ks10_core_pl::regmap::core::panel;
    let fields = [
        (table::RUN, panel::RUN),
        (table::STOP, panel::STOP),
        (table::DISK, panel::DISK),
        (table::TAPE, panel::TAPE),
        (table::LINES, panel::LINES),
        (table::CHAOS, panel::CHAOS),
        (table::IMP, panel::IMP),
    ];
    let bits = fields.map(|(signal, f)| (s.get(signal) as u32) << f.lsb);
    bits.iter().fold(0, |v, b| v | b)
}

/// Give a sample to the feed, or for the core in the PL the brightness of its lamps.
pub fn lamps(e: &mut Engine, now: Instant) {
    let pl = e.m.pl().is_some();
    let mut s = Sample::default();
    if !pl {
        // The model has no complete state between two microinstructions of
        // an instruction, for example at a stop there: the lamps stay.
        match e.m.machine_state() {
            Ok((p, mem, _, io)) => processor(&mut s, &p, mem, io.requests()),
            Err(_) => s = e.feed.last(),
        }
    }
    e.m.panel.devices(&mut s, e.m.cpu.io_ref(), now);
    let halt = e.stopped.as_deref().map(cpu::is_halt);
    s.set(
        table::STOP,
        match halt {
            Some(true) if !e.running => 0b10,
            Some(false) if !e.running => 0b01,
            _ => 0,
        },
    );
    s.set(table::RUN, u64::from(e.running));
    s.set(table::POWER, 1);
    if let Some(m) = e.m.pl() {
        m.set_panel(register(&s));
        if e.feed.frame_due(now) {
            let mut f = [0; MAX_LAMPS];
            m.brightness(&mut f[..LAMPS]);
            e.feed.send(f);
        }
        return;
    }
    e.feed.sample(s, now);
}

/// The lamps of the processor: its state before the instruction at the PC.
/// `bus` is the mask of the PI levels that the adapters request.
fn processor(s: &mut Sample, p: &ProcState, mem: &Memory, bus: u8) {
    let f = p.flags.get() as u32;
    let user = f & Flags::USER != 0;
    let flags = [
        Flags::AROV,
        Flags::CRY0,
        Flags::CRY1,
        Flags::FOV,
        Flags::FXU,
        Flags::NODIV,
        Flags::FPD,
        Flags::USERIO,
        Flags::TRAP2,
        Flags::TRAP1,
    ];
    let bits = flags.iter().fold(0, |v, b| v << 1 | u64::from(f & b != 0));
    let block = p.ubr.field(6, 8);
    s.set(table::FLAGS, bits);
    s.set(table::MODE, if user { 0b01 } else { 0b10 });
    s.set(table::APR_FLAGS, p.apr_flags.into());
    s.set(table::AC_BLOCK, block);
    s.set(table::PAGING, p.paging.into());
    s.set(table::PI_ON, p.pi_on.into());
    s.set(table::PI_ACTIVE, p.pi_active.into());
    s.set(table::PI_IN_PROGRESS, p.pi_in_progress.into());
    s.set(table::PI_REQUEST, p.pi_requested.into());
    s.set(table::BUS_PI_REQUEST, bus.into());
    s.set(
        table::PI_OK,
        u64::from(p.pi_in_progress | p.pi_requested | bus == 0),
    );
    s.set(table::PC, p.pc.get());

    let ac = |k: u64| p.ac.get((16 * block + k) as usize).copied();
    let read = |a: Half| -> Option<W36> {
        if a.get() < 16 {
            return ac(a.get());
        }
        let phys = if p.paging {
            pager::walk(&p.dbr, mem, a, user)?
        } else {
            a.get() as u32
        };
        mem.get(phys as usize)
    };
    let Some(word) = read(p.pc) else { return };
    s.set(table::INSTRUCTION, word.field(0, 8));
    s.set(table::ACCUMULATOR, word.field(9, 12));
    s.set(table::INDIRECT, word.field(13, 13));
    s.set(table::INDEX, word.field(14, 17));
    let address = |w: W36| {
        let x = w.field(14, 17);
        let x = if x == 0 {
            0
        } else {
            ac(x).map_or(0, |w| w.rh().get())
        };
        Half::wrap(w.rh().get() + x)
    };
    let (mut e, mut w) = (address(word), word);
    for _ in 0..INDIRECT_WORDS {
        if w.field(13, 13) == 0 {
            break;
        }
        let Some(next) = read(e) else { break };
        (w, e) = (next, address(next));
    }
    s.set(table::ADDRESS, e.get());
    s.set(table::MEMORY_DATA, read(e).map_or(0, W36::get));
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, sync_channel};

    use engine::{Machine, Options, Pace};
    use front_panel::Shares;
    use ks10_panel::table::*;

    use super::*;
    use crate::cmd::Space;
    use crate::input::Own;
    use crate::ks10::{Input, Ks10, Request};

    fn engine(kind: cpu::Kind, program: &[(u32, u64)]) -> Engine {
        let options = Options {
            pace: Pace::Fast,
            idle: true,
            record: None,
            replay: None,
        };
        let mut e = Engine::new(Ks10::new().unwrap(), options).unwrap();
        e.own_input(Own::Cpu(kind)).unwrap();
        for &(addr, word) in program {
            let space = Space::Phys;
            e.own_input(Own::Deposit { space, addr, word }).unwrap();
        }
        let (space, addr) = (Space::Phys, 0o1000);
        e.own_input(Own::Start { space, addr }).unwrap();
        e
    }

    fn connect(e: &mut Engine) -> Receiver<Shares> {
        let (tx, rx) = sync_channel(4);
        e.feed.connect(tx);
        rx
    }

    /// MOVEI 2,5; MOVE 3,@100(2); JRST 4,1002 with 105/ 200 and
    /// 200/ 123456,,765432.
    const PROGRAM: [(u32, u64); 5] = [
        (0o1000, 0o201100_000005),
        (0o1001, 0o200162_000100),
        (0o1002, 0o254200_001002),
        (0o105, 0o200),
        (0o200, 0o123456_765432),
    ];

    // The values are those of the program, worked out by hand.
    #[test]
    fn a_sample_shows_the_instruction_at_the_pc() {
        for kind in [cpu::Kind::Soft, cpu::Kind::Uop] {
            let mut e = engine(kind, &PROGRAM);
            let _rx = connect(&mut e);
            e.m.step().unwrap();
            e.panel_tick(true);
            let s = e.feed.last();
            let got = [
                PC,
                INSTRUCTION,
                ACCUMULATOR,
                INDIRECT,
                INDEX,
                ADDRESS,
                MEMORY_DATA,
            ];
            assert_eq!(
                got.map(|x| s.get(x)),
                [0o1001, 0o200, 3, 1, 2, 0o200, 0o123456_765432],
                "{}",
                kind.name()
            );
            let got = [RUN, STOP, POWER, MODE, PAGING, PI_ON, PI_OK, DISK];
            assert_eq!(
                got.map(|x| s.get(x)),
                [1, 0, 1, 0b10, 0, 0, 1, 0],
                "{}",
                kind.name()
            );
        }
    }

    #[test]
    fn a_halt_instruction_lights_stop_prog() {
        let mut e = engine(cpu::Kind::Soft, &PROGRAM);
        let _rx = connect(&mut e);
        let (tx, requests) = std::sync::mpsc::channel::<Request>();
        drop(tx);
        // Returns at the halt: no sender is left.
        e.serve(&requests);
        e.panel_tick(true);
        assert_eq!((e.feed.last().get(STOP), e.feed.last().get(RUN)), (0b10, 0));
    }

    // The panel only reads: the state of the machine is the same with it.
    // Its lamps show work of a device, and a connection that does not read
    // does not hold the machine.
    #[test]
    fn the_panel_does_not_change_the_machine() {
        let program = [(0o1000, 0o350000_002000), (0o1001, 0o254000_001000)];
        for kind in [cpu::Kind::Soft, cpu::Kind::Uop] {
            let run = |panel: bool| {
                let mut e = engine(kind, &program);
                let rx = panel.then(|| connect(&mut e));
                for k in 0..200 {
                    for _ in 0..50 {
                        e.m.step().unwrap();
                    }
                    if k == 100 {
                        e.input(Input::Cty(b"x".to_vec())).unwrap();
                    }
                    e.feed.next_frame = Instant::now();
                    e.panel_tick(true);
                    if panel && k == 100 {
                        assert_ne!(e.feed.last().get(LINES) & 0o400, 0, "the CTY lamp");
                    }
                }
                if let Some(rx) = rx {
                    assert_eq!(rx.try_iter().count(), 4, "the frames that fit");
                    drop(rx);
                    e.feed.next_frame = Instant::now();
                    e.panel_tick(true);
                    assert!(!e.feed.watched(), "the connection ended");
                }
                e.m.report()
            };
            assert_eq!(run(false), run(true), "{}", kind.name());
        }
    }
}
