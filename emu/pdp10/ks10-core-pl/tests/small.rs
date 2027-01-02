//! Short programs on the Verilator model of the logic (`KS10_PL_MODEL`), with
//! `ks10-core-soft` as the reference: the parts of the driver that the ITS boot
//! seldom or never uses.
//!
//! With `KS10_PL_MODEL=board`, they run on the board: then the tests must run one
//! after the other (`--test-threads=1`).

use std::path::Path;
use std::sync::atomic::AtomicBool;

use ks10_core_pl::machine::Counts;
use ks10_core_pl::regmap::core as map;
use ks10_core_pl::{Error, Machine};
use ks10_core_soft::Machine as Soft;
use ks10_core_soft::flags::Flags;
use ks10_machine::debug::{Break, Mode};
use pdp10::{Half, W36};

const NOP: u64 = 0o300000_000000; // CAI
/// No other thread ends a run.
static NEVER: AtomicBool = AtomicBool::new(false);

/// The same machine two times: a program at 1000, words in memory, and the ACs
/// from 1 on.
fn both(program: &[u64], words: &[(usize, u64)], acs: &[u64]) -> Option<(Soft, Machine)> {
    let Ok(model) = std::env::var("KS10_PL_MODEL") else {
        println!("SKIPPED: KS10_PL_MODEL is not set");
        return None;
    };
    let mut a = Soft::new();
    let mut b = match model.as_str() {
        "board" => Machine::on_board().unwrap(),
        _ => Machine::on_model(Path::new(&model)).unwrap(),
    };
    b.sync();
    let set = |m: &mut Soft| {
        for k in 0..64 {
            m.mem.set(0o1000 + k, W36::wrap(NOP));
        }
        for (k, &w) in program.iter().enumerate() {
            m.mem.set(0o1000 + k, W36::wrap(w));
        }
        for &(at, w) in words {
            m.mem.set(at, W36::wrap(w));
        }
        for (k, &w) in acs.iter().enumerate() {
            m.ac[k + 1] = W36::wrap(w);
        }
        // The page fail of an I/O instruction takes its new PC from here.
        for k in 0..8 {
            m.mem.set(0o442 + 3 * k, W36::wrap(0o2000));
        }
        for k in 0..64 {
            m.mem.set(0o2000 + k, W36::wrap(NOP));
        }
        m.pc = Half::wrap(0o1000);
    };
    set(&mut a);
    set(&mut b);
    Some((a, b))
}

/// The machine of [`both`] for a test of the panel. On the board, the lamps of the
/// test before it need the time to go out: 10 time constants.
fn with_dark_lamps(program: &[u64], words: &[(usize, u64)], acs: &[u64]) -> Option<Machine> {
    let (_, b) = both(program, words, acs)?;
    if std::env::var("KS10_PL_MODEL").is_ok_and(|m| m == "board") {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    Some(b)
}

/// Run the program at 1000 for `count` instructions from the state of `set`, and
/// give the brightness of the lamps of the front panel. The time constant of the
/// filter is 3 million clocks, so the lamps are not at their end.
fn lamps_after(
    b: &mut Machine,
    count: u64,
    set: impl Fn(&mut Machine),
) -> [u8; ks10_panel::table::LAMPS] {
    set(b);
    let end = b.count + count;
    while b.count < end {
        b.step_idle(end, &NEVER).unwrap();
    }
    let mut lamps = [0; ks10_panel::table::LAMPS];
    b.brightness(&mut lamps);
    lamps
}

/// The lamps of a signal that are on for at least a third of the time of RUN.
fn on(lamps: &[u8], s: front_panel::Signal) -> u64 {
    let least = lamps[ks10_panel::table::RUN.first] / 3;
    assert!(least > 5, "{lamps:?}");
    lamps[s.first..s.first + s.count]
        .iter()
        .fold(0, |v, &l| v << 1 | u64::from(l > least))
}

// The front panel. The values are those of the program and of the state, worked out
// by hand.
#[test]
fn the_lamps_of_the_panel() {
    use ks10_core_pl::regmap::core::panel;
    use ks10_panel::table::*;
    // MOVE 3,@100(2) and JRST 1000: C(105) is 200.
    let program = [0o200162_000100, 0o254000_001000];
    let words = [(0o105, 0o200), (0o200, 0o123456_765432)];
    let Some(mut b) = with_dark_lamps(&program, &words, &[0, 5]) else {
        return;
    };
    let ps = [
        (RUN, panel::RUN, 1),
        (DISK, panel::DISK, 0x81),
        (TAPE, panel::TAPE, 2),
        (LINES, panel::LINES, 0o403),
        (CHAOS, panel::CHAOS, 1),
        (IMP, panel::IMP, 2),
        (STOP, panel::STOP, 1),
    ];
    let v = ps.iter().fold(0, |v, &(_, f, x)| v | x << f.lsb);
    let mips = 0o25_170_426;
    let first = lamps_after(&mut b, 1_000_000, |b| {
        b.set_panel(v, mips);
        b.flags = Flags(Flags::CRY0 | Flags::FXU | Flags::USERIO | Flags::USER);
        // Flag 30 is that of the interval timer, which comes on by itself.
        b.apr.flags = 0o203;
        b.pi.active = 0o123;
        b.pi.requested = 0o41;
    });
    for (s, _, x) in ps {
        assert_eq!(on(&first, s), u64::from(x));
    }
    assert_eq!(on(&first, MIPS), u64::from(mips));
    // OV CRY0 CRY1 FOV FXU DCK FPD UIO TR2 TR1
    assert_eq!(on(&first, FLAGS), 0b01_0010_0100);
    let got = [MODE, APR_FLAGS, AC_BLOCK, PAGING, POWER].map(|s| on(&first, s));
    assert_eq!(got, [0b01, 0o203, 0, 0, 1]);
    let pi = [PI_ACTIVE, PI_IN_PROGRESS, PI_ON, PI_REQUEST, BUS_PI_REQUEST];
    assert_eq!(pi.map(|s| on(&first, s)), [0o123, 0, 0, 0o41, 0]);
    assert!(!pi_ok(&first));
    // The MOVE has two references of the memory, so it has most of the time of the core.
    // While the PS works, the lamps show the last one of the two.
    let got = [PC, ACCUMULATOR, INDIRECT, INDEX].map(|s| on(&first, s));
    assert_eq!(got, [0o1000, 3, 1, 2]);
    assert_eq!(on(&first, INSTRUCTION) & !0o254, 0);
    assert_eq!(on(&first, MEMORY_DATA), 0o123456_765432);
    // Bit 3 is only in the JRST. The address has 1000 of the JRST and 200 of the MOVE.
    let (both, jrst) = (first[INSTRUCTION.first + 1], first[INSTRUCTION.first + 3]);
    assert!(0 < jrst && jrst < both, "JRST {jrst}, both {both}");
    let e = |k| first[ADDRESS.first + k - 18];
    assert!(e(26) > 0 && e(28) > 0 && e(18) == 0, "the address");
    // The lamps go out slowly.
    let later = lamps_after(&mut b, 500_000, |b| b.set_panel(0, 0));
    assert!(later[RUN.first] < first[RUN.first] && later[RUN.first] > 0);
    assert!(later[POWER.first] >= first[POWER.first]);
}

/// PI OK is on since the reset, as POWER.
fn pi_ok(lamps: &[u8]) -> bool {
    use ks10_panel::table::{PI_OK, POWER};
    lamps[PI_OK.first] >= lamps[POWER.first].saturating_sub(1)
}

// PI OK needs no level in progress and no request, and the block is that of UBR.
#[test]
fn the_pi_lamps_of_the_panel() {
    use ks10_core_pl::regmap::core::panel;
    use ks10_panel::table::*;
    for (in_progress, block) in [(0o24, 0), (0, 5)] {
        let Some(mut b) = with_dark_lamps(&[0o254000_001000], &[], &[]) else {
            return;
        };
        let lamps = lamps_after(&mut b, 1_000_000, |b| {
            b.set_panel(panel::RUN.mask(), 0);
            b.pi.in_progress = in_progress;
            b.ubr = W36::wrap(block << 27);
        });
        let got = [PI_IN_PROGRESS, AC_BLOCK, MODE].map(|s| on(&lamps, s));
        assert_eq!(got, [u64::from(in_progress), block, 0b10]);
        assert_eq!(pi_ok(&lamps), in_progress == 0);
    }
}

fn same(a: &mut Soft, b: &mut Machine, count: u64) {
    while b.count < count {
        b.step_idle(count, &NEVER).unwrap();
    }
    while a.count < count {
        a.step_idle(count).unwrap();
    }
    b.sync();
    assert_eq!((a.count, a.pc), (b.count, b.pc));
    assert_eq!(a.processor_state(), b.processor_state());
    assert!(a.mem == b.mem, "the memory");
}

#[test]
fn io_instructions() {
    let program = [
        0o714040_763001, // IOWRI 1,763001: the page RAM of adapter 3
        0o710100_763001, // IORDI 2,763001
        0o201140_000005, // MOVEI 3,5
        0o202140_003000, // MOVEM 3,3000
        0o710200_760012, // IORDI 4,760012: the DZ11
        0o713040_003001, // IOWR 1,@3001
        0o712240_003001, // IORD 5,@3001
        0o713340_003002, // IOWR 7,@3002: PAR ERR (bit 3) of the memory status register
        0o712300_003002, // IORD 6,@3002
        0o725040_760014, // IOWRBQ 1,760014, no device there
    ];
    let words = [(0o3001, 1 << 18 | 0o763002), (0o3002, 0o100000)];
    let Some((mut a, mut b)) = both(&program, &words, &[0o40123, 0, 0, 0, 0, 0, 1 << 32]) else {
        return;
    };
    same(&mut a, &mut b, 9);
    // The write of 1 and that of @3001 wait for the next stop, and the read of the DZ11 stops the core. The reads of the
    // page RAM and the memory status register have no cells.
    assert_eq!(
        (b.counts.posted, b.counts.works, b.counts.on_the_ps),
        (3, 1, 4)
    );
    assert_ne!(b.ac[2], W36::ZERO);
    assert_ne!(b.ac[6].get() >> 32, 0);
    // A word with bits 0 to 3 clear, after the answer with them.
    for m in [&mut a, &mut *b] {
        m.blocks[4][4] = W36::wrap(3);
    }
    same(&mut a, &mut b, 14);
    assert_eq!(
        (b.counts.posted, b.counts.on_the_ps),
        (3, 5),
        "the page fail"
    );
}

// The trace has the PC words after the last instructions.
#[test]
fn the_trace() {
    let program = [
        0o120100_003000, // DMOVE 2,3000: more than one pass
        0o254000_001010, // JRST 1010
    ];
    let Some((mut a, mut b)) = both(&program, &[], &[]) else {
        return;
    };
    same(&mut a, &mut b, 4);
    let t: Vec<_> = b.trace().iter().map(|x| x.1).collect();
    assert_eq!(t[t.len() - 4..], [0o1001, 0o1010, 0o1011, 0o1012]);
}

// An address without an end, and an XCT of itself: the core stops for the
// request, and `ks10-core-soft` decides.
#[test]
fn an_instruction_without_an_end() {
    for w in [0o200060_001000, 0o256000_001000] {
        let Some((mut a, mut b)) = both(&[w], &[], &[]) else {
            return;
        };
        b.core.patience = 20_000;
        same(&mut a, &mut b, 2);
        assert_eq!(b.counts.on_the_ps, 2);
    }
}

// `ks10-core-soft` does the instructions while a breakpoint, a force check bit
// or ECC OFF is active, and the core goes on after it.
#[test]
fn the_ps_takes_over() {
    let program = [
        0o201040_000001, // MOVEI 1,1
        0o350000_003000, // AOS 3000
        0o254000_001000, // JRST 1000
    ];
    let Some((mut a, mut b)) = both(&program, &[], &[]) else {
        return;
    };
    same(&mut a, &mut b, 30);
    let logic = b.counts.logic;
    assert_eq!(logic, 30);
    b.debug.brk = Some(Break::Pc {
        pc: 0o1001,
        mode: Mode::Exec,
    });
    b.debug.on = true;
    let stop = loop {
        if let Err(e) = b.step_idle(1000, &NEVER) {
            break e;
        }
    };
    assert!(matches!(stop, Error::Stop(_)), "{stop:?}");
    b.sync();
    assert_eq!(b.pc, Half::wrap(0o1001));
    b.debug.brk = None;
    b.debug.on = false;
    same(&mut a, &mut b, 60);
    assert!(b.counts.logic > logic);
    let logic = b.counts.logic;
    for m in [&mut a, &mut *b] {
        m.mem.write_status(0o2); // one force check bit
    }
    same(&mut a, &mut b, 90);
    assert_eq!(b.counts.logic, logic);
    assert_eq!(a.mem.wrong_words().count(), 1);
    for m in [&mut a, &mut *b] {
        m.mem.write_status(0);
    }
    // The core reads the word with the wrong check bit: the PS does this
    // instruction, which corrects the word and stores it.
    same(&mut a, &mut b, 120);
    assert!(b.counts.logic > logic);
    assert_eq!(b.mem.wrong_words().count(), 0);
}

// The stop at an instruction count is exact, for each distance.
#[test]
fn each_limit() {
    let program = [
        0o271040_000001, // ADDI 1,1
        0o302040_000003, // CAIE 1,3
        0o254000_001000, // JRST 1000
        0o251100_003010, // BLT 2,3010
        0o400040_000000, // SETZ 1,
        0o201100_003000, // MOVEI 2,3000
        0o254000_001000, // JRST 1000
    ];
    let Some((mut a, mut b)) = both(&program, &[], &[0, 0o1000 << 18 | 0o3000]) else {
        return;
    };
    let mut count = 0;
    for n in (1..24).chain([1, 1, 2, 9, 40]) {
        count += n;
        same(&mut a, &mut b, count);
    }
}

// The operator changes a word that the cache of the core has, the PC, the flags
// and an AC of another block.
#[test]
fn changes_at_a_stop() {
    let program = [
        0o200040_003000, // MOVE 1,3000
        0o254000_001000, // JRST 1000
    ];
    let Some((mut a, mut b)) = both(&program, &[(0o3000, 5)], &[]) else {
        return;
    };
    same(&mut a, &mut b, 20);
    for m in [&mut a, &mut *b] {
        m.mem.set(0o3000, W36::wrap(0o123456_654321));
        m.mem.set(0o1002, W36::wrap(0o202040_003001)); // MOVEM 1,3001
        m.mem.set(0o1001, W36::wrap(NOP));
        m.blocks[3][7] = W36::wrap(0o777777_000001);
        m.ac[0] = W36::wrap(0o707070_123123);
        m.flags.set(Flags::AROV);
        m.pc = Half::wrap(0o1000);
    }
    same(&mut a, &mut b, 25);
    assert_eq!(b.mem.get(0o3001), Some(W36::wrap(0o123456_654321)));
}

/// The PS writes a word that the core has in its cache. The core must see the new
/// word at the next start, in each way of the cache and with each tag.
#[test]
fn writes_of_the_ps() {
    for at in [0o3000, 0o23000, 0o5000, 0o43000] {
        let program = [
            0o200040_000000 | at, // MOVE 1,at
            0o254000_001000,      // JRST 1000
        ];
        let Some((_, mut b)) = both(&program, &[(at as _, 5)], &[]) else {
            return;
        };
        for n in 100..120 {
            b.sync();
            b.pc = Half::wrap(0o1000);
            b.mem.set(at as usize, W36::wrap(n));
            let c = b.count;
            b.step_idle(c + 2, &NEVER).unwrap();
            b.sync();
            assert_eq!(b.ac[1].get(), n, "the word at {at:o}");
        }
    }
}

/// The logic keeps its counters when a program ends. The next one starts from 0.
#[test]
fn clocks_of_this_machine() {
    let Some((_, mut b)) = both(&[0o254000_001000], &[], &[]) else {
        return;
    };
    assert_eq!(b.clocks(), 0);
    b.sync();
    b.pc = Half::wrap(0o1000);
    let c = b.count;
    b.step_idle(c + 1000, &NEVER).unwrap();
    let clocks = b.clocks();
    assert!((1000..10_000).contains(&clocks), "{clocks} clocks");
}

/// Without input and I/O, the core stops only at the ticks of the 1 ms clock.
#[test]
fn starts_without_work_of_the_ps() {
    let Some((_, mut b)) = both(&[0o254000_001000], &[], &[]) else {
        return;
    };
    b.sync();
    b.pc = Half::wrap(0o1000);
    b.timer.per_ms = 25_000;
    let (c, starts) = (b.count, b.counts.starts);
    b.step_idle(c + 250_000, &NEVER).unwrap();
    let starts = b.counts.starts - starts;
    assert!((10..=12).contains(&starts), "{starts} starts");
}

/// After a short work, the processor comes back to the idle loop of ITS. The core
/// does not do the passes of the loop up to the next tick.
#[test]
fn the_idle_loop_after_a_short_work() {
    const AOJA: u64 = 0o344040_000003; // AOJA 1,3 in AC 3
    let program = [0o201100_000005, 0o254000_000003]; // MOVEI 2,5 / JRST 3
    let Some((_, mut b)) = both(&program, &[], &[]) else {
        return;
    };
    b.timer.per_ms = 25_000;
    for _ in 0..3 {
        b.sync();
        b.ac[3] = W36::wrap(AOJA);
        b.pc = Half::wrap(3);
        let c = b.count;
        assert!(b.step_idle(c + 1000, &NEVER).unwrap() > 900);
        b.sync();
        b.pc = Half::wrap(0o1000);
        let (c, logic) = (b.count, b.counts.logic);
        b.step_idle(c + 20_000, &NEVER).unwrap();
        let logic = b.counts.logic - logic;
        assert!(
            (2..=256).contains(&logic),
            "{logic} instructions in the logic"
        );
        b.sync();
        assert_eq!((b.count, b.ac[2].get()), (c + 20_000, 5));
    }
}

/// What the core says about itself.
#[test]
fn the_description_of_the_core() {
    let Some((_, mut b)) = both(&[], &[], &[]) else {
        return;
    };
    let v = b.core.read(map::CAPS);
    let all = [
        map::caps::CLK_MHZ,
        map::caps::CACHE_LOG2,
        map::caps::TRACE_LOG2,
    ];
    assert_eq!(all.map(|f| f.get(v)), [100, 14, 9], "{v:08x}");
}

/// Addresses without a word in CELLS: the PS does the instruction, also where the bits of the address are those of a
/// register with a word.
#[test]
fn addresses_without_a_cell() {
    let (word, byte) = (0o712100_003000, 0o722100_003000); // IORD and IORDB 2,@3000
    for (instruction, address) in [
        (word, 3 << 18 | 0o763300), // as the status register 763100 of the adapter
        (word, 3 << 18 | 0o763500),
        (word, 3 << 18 | 0o763700),
        (byte, 3 << 18 | 0o763100), // the adapter has an address for each word, and no bytes
        (byte, 3 << 18 | 0o763101),
        (word, 2 << 18 | 0o776700), // as the disk
        (word, 5 << 18 | 0o776700),
        (word, 1 << 18 | 0o756700),
        (word, 1 << 18 | 0o736700),
        (word, 0o100000), // the memory status register
    ] {
        let Some((mut a, mut b)) = both(&[instruction], &[(0o3000, address)], &[]) else {
            return;
        };
        same(&mut a, &mut b, 1);
        let c = b.counts;
        assert_eq!((c.posted, c.on_the_ps), (0, 1), "{address:o}");
        same(&mut a, &mut b, 4);
    }
}

/// A program of random I/O instructions, xorshift.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) % n
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len() as u64) as usize]
    }

    /// The words for an access to a register: the AC gets a word that gives the device work, and then the I/O
    /// instruction comes, in one of its forms. `at` is the place of these words in memory.
    fn access(&mut self, registers: &[u32], at: u64) -> Vec<u64> {
        use ks10_machine::devregs::{CHAOS, DISK, DZ0, TAPE, ch11, dz11, rh11, tm03, uba};
        let ac = 1 + self.below(7);
        let mut word = self.below(1 << 18);
        let mut a = self.pick(registers);
        let adapter = self.pick(&[1, 3]) << 18;
        match self.below(12) {
            0 | 1 => {
                a = DISK.at(rh11::CS1);
                word = self.pick(&[0o171, 0o161, 0o105, 0o111, 0o121, 0o100, 0o40100]);
            }
            2 => (a, word) = (DISK.at(rh11::CS2), if self.one_in(8) { word } else { 0 }),
            3 => {
                a = TAPE.at(tm03::CS1);
                word = self.pick(&[0o161, 0o171, 0o107, 0o111, 0o127, 0o131]);
            }
            // The adapter gets its PI levels, and seldom INIT.
            4 => {
                let init = if self.one_in(8) { uba::sta::INI } else { 0 };
                (a, word) = (adapter | uba::STA, word & 0o600077 | init);
            }
            // The buffers are in the pages 20 to 27.
            5 | 6 => {
                a = adapter | (uba::PAGE + self.below(4) as u32);
                word = uba::page::W_VAL | 0o20 | word & 7;
            }
            7 => (a, word) = (DZ0.at(dz11::CSR), 0o40140 | word & 0o10020),
            8 => (a, word) = (DZ0.at(dz11::TCR), word & 0o377),
            9 => (a, word) = (CHAOS.at(ch11::CSR), word & 0o765),
            _ => {}
        }
        let own = a & 0o777000 == 0o763000;
        let byte = !own && self.one_in(4);
        let a = u64::from(a) + if byte { self.below(2) } else { 0 };
        let read = self.one_in(2);
        let op = match (read, a >> 18, self.one_in(3)) {
            (true, _, true) => 0o712,
            (false, _, true) => 0o713,
            (true, 3, _) => 0o710,
            (true, ..) => 0o711,
            (false, 3, _) => 0o714,
            (false, ..) => 0o715,
        };
        let (indirect, op) = (op & 7 == 2 || op & 7 == 3, op + if byte { 0o10 } else { 0 });
        let instruction = |op: u64, ac: u64, e: u64| op << 27 | ac << 23 | e & 0o777777;
        let mut code = vec![instruction(0o201, ac, word)]; // MOVEI
        if word >> 16 != 0 || self.one_in(4) {
            code.push(instruction(0o505, ac, self.below(1 << 18))); // HRLI: the devices do not see it
        }
        // The address is the word after a JRST around it.
        if indirect {
            let here = at + code.len() as u64;
            code.extend([instruction(0o254, 0, here + 2), a]);
            code.push(instruction(op, ac, here + 1));
        } else {
            code.push(instruction(op, ac, a));
        }
        code
    }
}

/// Random programs with the devices: accesses to all registers, transfers to the memory, interrupts, input from the
/// host, and stops at random times. `ks10-core-soft` must have the same state at the same counts.
#[test]
fn random_programs_with_devices() {
    use ks10_machine::devregs::{DISK, MARKS, rh11};
    const TABLE: usize = 0o3000;
    const HANDLERS: usize = 0o4000;
    let there = |a: u32| a >> 18 != DISK.adapter || a < DISK.at(rh11::BAE) || a >= DISK.at(0o100);
    let registers: Vec<u32> = MARKS
        .iter()
        .map(|m| m.address)
        .filter(|&a| there(a))
        .collect();
    let run = |seed: u64| -> Option<Counts> {
        let mut rng = Random(seed * 0x9E37_79B9);
        let mut words = vec![(0o101, TABLE as u64), (0o103, TABLE as u64)];
        for n in 0..0o100 {
            // JSR to the handler: it can look at a register, and JRST 12,@ dismisses the interrupt.
            let at = HANDLERS + 0o20 * n;
            words.push((TABLE + n, 0o264 << 27 | at as u64));
            let mut code = vec![0o350000_002500 | n as u64]; // AOS
            if rng.one_in(2) {
                code.extend(rng.access(&registers, at as u64 + 2));
            }
            code.push(0o254520_000000 | at as u64);
            words.extend((at + 1..).zip(code));
        }
        let mut program = Vec::new();
        while program.len() < 0o600 {
            match rng.below(4) {
                0 => program.push(0o350000_002400 | rng.below(64)), // AOS
                1 => program.push(0o270000_020000 | rng.below(8) << 23 | rng.below(0o4000)), // ADD from a buffer
                _ => program.extend(rng.access(&registers, 0o1000 + program.len() as u64)),
            }
        }
        program.push(0o254000_001000);
        let (mut a, mut b) = both(&[], &words, &[])?;
        let on = !rng.one_in(4);
        // With all levels, a request that nothing ends takes most of the time of some programs.
        let active = 0o177
            & if rng.one_in(3) {
                0o177
            } else {
                rng.below(128) as u8
            };
        for m in [&mut a, &mut *b] {
            for (at, &w) in (0o1000..).zip(&program) {
                m.mem.set(at, W36::wrap(w));
            }
            for (name, tape) in [("disk", false), ("tape", true)] {
                let path = std::env::temp_dir()
                    .join(format!("ks10-pl-{name}-{seed}-{}", std::process::id()));
                let mut options = std::fs::File::options();
                let file = options
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .unwrap();
                std::fs::remove_file(path).unwrap();
                match tape {
                    true => m.io.tape.attach(0, file, false),
                    false => m.io.attach_disk(0, file, false),
                }
            }
            (m.pi.on, m.pi.active) = (on, active);
            m.timer.per_ms = 1700;
            m.wake();
        }
        let mut count = 0;
        while count < 12_000 {
            count += 1 + rng.below(400);
            b.core.stop_after = rng.one_in(3).then(|| 1 + rng.below(2000));
            same(&mut a, &mut b, count);
            let cells = |m: &Soft| {
                (0..MARKS.len())
                    .map(|n| m.io.cell(n, m.now_ns()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(cells(&a), cells(&b), "seed {seed} at {count}");
            assert_eq!(
                a.device_deadline(),
                b.device_deadline(),
                "seed {seed} at {count}"
            );
            // The host: characters for a terminal line, or a message.
            let (line, byte) = (rng.below(8) as usize, rng.below(256) as u8);
            let what = rng.below(6);
            for m in [&mut a, &mut *b] {
                match what {
                    0 => {
                        let l = &mut m.io.dz.lines[line];
                        (l.carrier, l.lpr) = (true, l.lpr | 0o10000);
                        l.input.push_back(byte);
                    }
                    1 => m.io.chaos.arrive(vec![byte.into(), 0, 0, 0]),
                    _ => continue,
                }
                m.wake();
            }
        }
        println!("seed {seed}: {:?}", b.counts);
        Some(b.counts)
    };
    // The board has one core, and a comparison of its memory is slow.
    let board = std::env::var("KS10_PL_MODEL").is_ok_and(|m| m == "board");
    let (threads, seeds) = if board { (1, 4) } else { (6, 24) };
    let all: Vec<_> = std::thread::scope(|s| {
        let parts = (0..threads).map(|k| {
            let seeds = (1..=seeds).filter(move |seed| seed % threads == k);
            s.spawn(move || seeds.map(run).collect::<Vec<_>>())
        });
        let parts: Vec<_> = parts.collect();
        parts
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .flatten()
            .collect()
    });
    if all.is_empty() {
        return;
    }
    // The programs must use what they test.
    let sum = |f: fn(&Counts) -> u64| all.iter().map(f).sum::<u64>();
    let (posted, works) = (sum(|c| c.posted), sum(|c| c.works));
    assert!(
        works > 200 * seeds && posted > works + 200 * seeds,
        "{posted} accesses, {works} stops"
    );
}

/// The queue of the accesses has 16 places. Of 40 writes of the page RAM without a stop between them, the PS does those
/// that find it full, and none is lost.
#[test]
fn more_writes_than_places() {
    let writes: Vec<u64> = (0..0o40).map(|n| 0o715040_763000 + n).collect(); // IOWRQ 1,763000+n
    let Some((mut a, mut b)) = both(&writes, &[], &[0o40123]) else {
        return;
    };
    same(&mut a, &mut b, 0o50);
    assert!(a.io.uba[1].page[..0o40].iter().all(|&w| w == 0o40123));
    assert_eq!(a.io.uba[1].page, b.io.uba[1].page);
    // 16 in the queue, one on the PS, and the rest in the queue.
    assert_eq!((b.counts.posted, b.counts.on_the_ps), (31, 1));
}

/// [`Machine::step_idle`], and another thread asks for a stop after some time.
fn step_with_a_stop(b: &mut Machine, limit: u64) {
    let waiting = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            waiting.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        b.step_idle(limit, &waiting).unwrap();
    });
}

/// Another thread asks for a stop: the run ends soon, at the boundary of an instruction, and goes on later.
#[test]
fn a_stop_from_outside() {
    // ADDI 1,1 and JRST 1000
    let Some((mut a, mut b)) = both(&[0o271040_000001, 0o254000_001000], &[], &[]) else {
        return;
    };
    for m in [&mut a, &mut *b] {
        m.timer.per_ms = 1 << 40;
        m.wake();
    }
    step_with_a_stop(&mut b, 1 << 39);
    let count = b.count;
    assert!((1..1 << 39).contains(&count), "{count} instructions");
    // No run starts while the request waits.
    let starts = b.counts.starts;
    b.step_idle(1 << 39, &AtomicBool::new(true)).unwrap();
    assert_eq!((b.count, b.counts.starts), (count, starts));
    same(&mut a, &mut b, count);
    same(&mut a, &mut b, count + 11);
}

/// The requests of other threads come more often than the patience of the driver ends. An instruction without an end
/// then gives the PS the next step, so that the count of the guest goes on.
#[test]
fn a_stop_in_an_instruction_without_an_end() {
    // CAI and MOVE 1,@1001
    let Some((mut a, mut b)) = both(&[NOP, 0o200060_001001], &[], &[]) else {
        return;
    };
    b.core.patience = u64::MAX;
    step_with_a_stop(&mut b, 100);
    assert_eq!((b.count, b.counts.on_the_ps), (1, 0));
    step_with_a_stop(&mut b, 100);
    assert_eq!((b.count, b.counts.on_the_ps), (2, 1));
    same(&mut a, &mut b, 2);
}
