//! Random programs that use the devices, on the core in the PL and on `kb11-core-soft`: the
//! registers of the devices, transfers to memory that is in the caches, interrupts, WAIT, the
//! registers of the processor, and instructions that the PS does (`make cosim-pl-pdp11`).
//!
//! With PL_RANDOM=1, the model has random times of the memory. KB11_PL_SEEDS are the numbers of the programs, "FIRST LAST". With KB11_PL_GRAIN, there are no
//! more instructions than this between two comparisons.

mod pair;

use std::fs::File;
use std::sync::atomic::AtomicBool;

use kb11_core_pl::regmap::core as map;
use kb11_core_pl::{DESIGN, Marks, Panel, Watch};
use kb11_machine::devregs::{MARKS, dl11, dl11_line, dz11, kw11l, rh11, rk11, tm11, uda50};
use kb11_machine::{Cpu, DiskType, DriveType, Memory, MscpType, Observer, State};
use kb11_panel::table;
use pair::Pair;

const SAVE: u16 = 0o1200;
const HANDLERS: u16 = 0o2000;
const MAIN: u16 = 0o3000;
/// The two rings of the UDA50 with one entry each, a response and a command.
const RINGS: u16 = 0o7010;
const RESPONSE: u16 = 0o7104;
const COMMAND: u16 = 0o7204;
const BUFFER: u16 = 0o20000;
const BUFFER_BYTES: u16 = 0o20000;

struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 24) % n
    }

    fn word(&mut self) -> u16 {
        self.below(0x1_0000) as u16
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len() as u64) as usize]
    }

    /// An even address in the buffer, with room for 512 bytes.
    fn buffer(&mut self) -> u16 {
        BUFFER + 2 * self.below(u64::from(BUFFER_BYTES - 0o1000) / 2) as u16
    }
}

/// The low 16 bits of an address.
fn io(address: u32) -> u16 {
    address as u16
}

/// The words of the memory from 0 on.
/// MOV #word,@#address.
fn put(code: &mut Vec<u16>, address: u32, word: u16) {
    code.extend([0o012737, word, io(address)]);
}

/// The kernel pages for the same addresses, with the I/O page.
fn identity(code: &mut Vec<u16>) {
    for page in 0..8 {
        let base = if page == 7 {
            0o177600
        } else {
            page as u16 * 0o200
        };
        put(code, 0o17_772_340 + 2 * page, base);
        put(code, 0o17_772_300 + 2 * page, 0o77406);
    }
}

/// A command for the UDA50. Its work is done after the read of IP.
fn mscp(code: &mut Vec<u16>, opcode: u16, count: u16, buffer: u16, block: u16) {
    for (at, word) in [(8, opcode), (12, count), (16, buffer), (28, block)] {
        put(code, u32::from(COMMAND + at), word);
    }
    for at in [RINGS + 2, RINGS + 6] {
        put(code, u32::from(at), 0o140000);
    }
    code.extend([0o005737, io(uda50::IP)]);
}

/// The initialization of the UDA50, with the vector 154, and its unit 2 goes online.
fn mscp_start(code: &mut Vec<u16>) {
    put(code, uda50::IP, 0);
    let words = [0o100000 | (0o154 / 4), RINGS, 0, 1];
    for (step, word) in words.into_iter().enumerate() {
        // BIT #step,@#SA; BEQ .-6
        code.extend([0o032737, 0o4000 << step, io(uda50::SA), 0o001774]);
        put(code, uda50::SA, word);
    }
    for (at, word) in [(RINGS, RESPONSE), (RINGS + 4, COMMAND), (COMMAND - 4, 60)] {
        put(code, u32::from(at), word);
    }
    put(code, u32::from(COMMAND + 4), 2);
    mscp(code, 0o11, 0, 0, 0);
}

fn program(rng: &mut Random) -> Vec<u16> {
    let mut memory = vec![0; 0o100000 / 2];
    for word in &mut memory[usize::from(BUFFER) / 2..] {
        *word = rng.word();
    }
    // The vectors: each handler counts, looks at some registers, and returns.
    let mut at = HANDLERS;
    let vectors = [
        0o4, 0o10, 0o14, 0o20, 0o24, 0o30, 0o34, 0o60, 0o64, 0o100, 0o120, 0o154, 0o220, 0o224,
        0o240, 0o244, 0o250, 0o254,
    ];
    for (n, vector) in vectors.into_iter().enumerate() {
        let mut code = vec![0o005237, SAVE + 0o100 + 2 * n as u16];
        for _ in 0..rng.below(4) {
            let from = rng.pick(&MARKS).address;
            code.extend([0o013737, io(from), SAVE]);
        }
        if vector == 0o60 {
            code.extend([0o013737, io(dl11::RBUF), SAVE + 2]);
        }
        if vector == 0o240 {
            code.extend([0o005037, 0o177772]);
        }
        code.push(0o000002);
        memory[vector / 2] = at;
        // A trap that waits comes again before the handler, if this does not mask it.
        let ps = rng.pick(&[0o340, 0o340, 0o300, 0o200, 0]);
        memory[vector / 2 + 1] = if vector == 0o240 { 0o340 } else { ps };
        memory[usize::from(at) / 2..][..code.len()].copy_from_slice(&code);
        at += 2 * code.len() as u16;
    }
    assert!(at <= MAIN);

    let mut code = vec![0o012706, 0o1776];
    if rng.one_in(2) {
        identity(&mut code);
        put(&mut code, 0o17_772_516, rng.pick(&[0, 0o20]));
        put(&mut code, 0o17_777_572, 1);
    }
    put(&mut code, rh11::CS2, 1);
    put(&mut code, rh11::CS1, 0o21);
    put(&mut code, rh11::OF, 0o10000);
    mscp_start(&mut code);
    let first = MAIN + 2 * code.len() as u16;
    while code.len() < 700 {
        let quiet = rng.pick(&MARKS).address;
        let word = rng.word();
        match rng.below(37) {
            0..=2 => code.extend([0o013737, io(quiet), SAVE + 4]),
            3 => code.extend([0o123737, io(quiet) + 1, SAVE + 4]),
            // A transfer uses these registers at its end, and must not go into the program.
            4..=6 if [rk11::RKBA, rh11::BA].contains(&quiet) => {
                put(&mut code, quiet, rng.buffer());
            }
            4..=6 if [rk11::RKWC, rh11::WC].contains(&quiet) => {
                put(&mut code, quiet, 0o177400 | word);
            }
            // A word for SA in step 1 selects a vector, and the program has no handler there. The same is true for an
            // interrupt of the lines.
            4..=6 | 34..=36
                if [
                    rk11::RKCS,
                    tm11::MTC,
                    rh11::CS1,
                    rh11::BAE,
                    uda50::SA,
                    uda50::IP,
                ]
                .contains(&quiet)
                    || (dz11::CSR..=dz11::MSR).contains(&quiet)
                    || (dl11_line::RCSR..=dl11_line::XBUF).contains(&quiet) => {}
            // Two registers in one instruction, also after a read with an effect, or a register and the memory.
            34 | 35 if [rk11::RKBA, rh11::BA, rk11::RKWC, rh11::WC].contains(&quiet) => {}
            34 => {
                let (any, buffer) = (rng.pick(&MARKS).address, rng.buffer());
                let from = rng.pick(&[dl11::RBUF, uda50::IP, any]);
                let to = rng.pick(&[dl11::XBUF, dl11::RCSR, rh11::OF, quiet]);
                let second = rng.pick(&[dl11::RCSR, uda50::SA, quiet]);
                let place = rng.pick(&[RESPONSE + 10, RINGS + 2, buffer]);
                code.extend(match rng.below(3) {
                    0 => [0o013737, io(from), io(to)],
                    1 => [0o023737, io(from), io(second)],
                    _ => [0o023737, io(from), place],
                });
                code.extend([0o013737, 0o177776, SAVE + 6]);
            }
            35 => code.extend([rng.pick(&[0o005237, 0o005137, 0o005037]), io(quiet)]),
            36 => code.extend([0o013746, io(quiet), 0o012637, SAVE + 4]),
            4..=5 => {
                let op = rng.pick(&[0o012737, 0o052737, 0o042737]);
                code.extend([op, word, io(quiet)]);
            }
            6 => code.extend([0o112737, word, io(quiet) + rng.below(2) as u16]),
            7 => {
                put(
                    &mut code,
                    rk11::RKWC,
                    u16::wrapping_neg(1 + rng.below(256) as u16),
                );
                put(&mut code, rk11::RKBA, rng.buffer());
                put(&mut code, rk11::RKDA, rng.below(64) as u16);
                put(&mut code, rk11::RKCS, rng.pick(&[0o105, 0o105, 0o103, 0o5]));
            }
            8..=9 => {
                put(&mut code, rh11::CS2, 1);
                put(
                    &mut code,
                    rh11::WC,
                    u16::wrapping_neg(1 + rng.below(256) as u16),
                );
                put(&mut code, rh11::BA, rng.buffer());
                put(&mut code, rh11::BAE, 0);
                put(&mut code, rh11::DA, rng.below(16) as u16);
                put(&mut code, rh11::DC, rng.below(4) as u16);
                put(&mut code, rh11::CS1, rng.pick(&[0o171, 0o171, 0o161, 0o71]));
            }
            30..=32 => {
                let opcode = rng.pick(&[0o41, 0o41, 0o42, 0o40]);
                let (count, buffer) = (2 * (1 + rng.below(256)) as u16, rng.buffer());
                mscp(&mut code, opcode, count, buffer, rng.below(64) as u16);
                // The words of the transfer, with no instruction between, and the status.
                code.extend([0o063703, buffer, 0o063703, buffer + count - 2]);
                code.extend([0o063703, RESPONSE + 10]);
            }
            33 if rng.one_in(8) => mscp_start(&mut code),
            // The sum of a part of the buffer, a copy, and a write.
            10..=12 => code.extend([
                0o012700,
                rng.buffer(),
                0o012702,
                1 + rng.below(200) as u16,
                0o062003,
                0o077202,
            ]),
            13 => code.extend([
                0o012700,
                rng.buffer(),
                0o012701,
                rng.buffer(),
                0o012702,
                1 + rng.below(100) as u16,
                0o012021,
                0o077202,
            ]),
            14 => code.extend([
                0o012700,
                rng.buffer(),
                0o012702,
                1 + rng.below(100) as u16,
                0o010320,
                0o077202,
            ]),
            15 => put(&mut code, dl11::XBUF, 0o40 + rng.below(64) as u16),
            16 => put(
                &mut code,
                rng.pick(&[dl11::XCSR, dl11::RCSR]),
                rng.pick(&[0o100, 0]),
            ),
            17 => put(&mut code, kw11l::LKS, rng.pick(&[0o100, 0o100, 0])),
            18..=19 => code.push(0o000230 | rng.below(8) as u16),
            20 => {
                put(&mut code, kw11l::LKS, 0o100);
                code.extend([0o000230, 0o000001]);
            }
            // Floating point with the modes, the traps and the numbers that come.
            21 => code.extend(rng.pick(&[
                &[0o170011][..],
                &[0o170001],
                &[0o170000],
                &[0o172427, 0o40200],
                &[0o170127, 0o7700],
                &[0o170127, 0o240],
                &[0o170337, SAVE + 8],
                &[0o175037, SAVE + 8],
            ])),
            26..=28 => {
                let op = rng.pick(&[
                    0o172437, 0o172037, 0o173037, 0o171037, 0o174037, 0o174037, 0o171437, 0o177437,
                    0o176037, 0o177037, 0o175437, 0o173437,
                ]);
                code.extend([op | (rng.below(4) as u16) << 6, rng.buffer()]);
            }
            // CLRF (R0)+ clears a part of the buffer.
            29 => code.extend([
                0o012700,
                rng.buffer(),
                0o012702,
                1 + rng.below(30) as u16,
                0o170420,
                0o077202,
            ]),
            // PIRQ, the display and the switches, MMR0, an address without an answer.
            22 => put(&mut code, 0o17_777_772, rng.pick(&[0, 0, 0o1000, 0o40000])),
            23 => {
                put(&mut code, 0o17_777_570, word);
                code.extend([0o013737, 0o177570, SAVE + 6]);
            }
            24 if rng.one_in(4) => code.extend([0o005737, 0o160000]),
            24 => code.extend([
                0o013737,
                rng.pick(&[0o177572, 0o172300, 0o172302]),
                SAVE + 6,
            ]),
            _ if rng.one_in(6) => code.push(0o000005),
            _ => code.extend([0o005237, SAVE + 10]),
        }
    }
    code.extend([0o000137, first]);
    memory[usize::from(MAIN) / 2..][..code.len()].copy_from_slice(&code);
    memory
}

/// An image with some words, without a name.
fn image(rng: &mut Random) -> [File; 2] {
    use std::io::Write;
    let words: Vec<u8> = (0..0x2_0000).map(|_| rng.below(256) as u8).collect();
    [0, 1].map(|n| {
        let path = std::env::temp_dir().join(format!("kb11-small-{}-{n}", std::process::id()));
        let mut file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        file.write_all(&words).unwrap();
        file
    })
}

/// Returns the writes to registers that did not wait for the PS.
/// Two machines with the program of a seed and two disks.
fn pair_of(model: &std::ffi::OsString, seed: u64) -> Result<(Pair, Random), String> {
    let mut rng = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let memory = program(&mut rng);
    let mut p = Pair::new(model, || {
        let mut m = kb11_machine::Machine::new(0o1_000_000);
        m.bus.memory.words_mut()[..memory.len()].copy_from_slice(&memory);
        m
    });
    let kinds = [
        DiskType::Rk05,
        DiskType::Massbus(DriveType::Rp06),
        DiskType::Mscp(MscpType::Ra92),
    ];
    for (unit, kind) in kinds.into_iter().enumerate() {
        let [a, b] = image(&mut rng);
        p.pl.attach_disk(unit, a, false, Some(kind))?;
        p.soft.attach_disk(unit, b, false, Some(kind))?;
    }
    p.both(|m| {
        // An address without an answer ends an instruction in its middle.
        m.bus.add_ethernet([2, 0, 0, 0, 0, 1]);
        m.bus.add_serial();
        m.cpu.switches = 0o123456;
        m.start(MAIN);
    });
    Ok((p, rng))
}

fn run(model: &std::ffi::OsString, seed: u64) -> Result<[u64; 2], String> {
    let (mut p, mut rng) = pair_of(model, seed)?;
    // Not from `rng`, so that the programs stay the same.
    let mut stops = Random(seed.wrapping_mul(0xD6E8_FEB8_6659_FD93) | 1);
    let grain = std::env::var("KB11_PL_GRAIN").ok();
    let grain = grain.map_or(u64::MAX, |n| n.parse().unwrap());
    // A WAIT for the clock takes much of the time.
    let mut passes = 0..400;
    while (p.pl.counts.logic < 20_000 || passes.start < 60) && passes.next().is_some() {
        let time = match rng.below(3) {
            0 => 1 + rng.below(20),
            _ => 1 + rng.below(3000),
        };
        let mut state = State::Run;
        let end = p.soft.time() + time;
        while p.soft.time() < end && state != State::Halt {
            p.pl.core.stop_after = (!stops.one_in(4)).then(|| stops.below(300));
            state = p.run(grain.min(end - p.soft.time()))?;
            p.compare_memory()?;
        }
        if state == State::Halt {
            return Err(format!(
                "a HALT: PC {:06o}, {}",
                p.pl.cpu.registers()[7],
                p.pl.trace()
            ));
        }
        if rng.one_in(8) {
            p.both(|m| m.bus.type_text(b"x"));
        }
    }
    // The clocks count only in a run, and at most two instructions end in one.
    let clocks = p.pl.clocks();
    assert_eq!(clocks, p.pl.clocks());
    assert!(2 * clocks >= p.pl.counts.logic, "{clocks} clocks");
    println!("{seed}: {} instructions, {:?}", p.pl.time(), p.pl.counts);
    Ok([p.pl.counts.posted, p.pl.counts.stopped])
}

/// What a debugger sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    /// Before an instruction with a mark: the time, the PC and the PS.
    Before(u64, u16, u16),
    /// A reference to a marked word, by the instruction at this PC.
    Reference(u32, bool, u16),
    /// The machine stopped, and if it was between a trap and its handler.
    Stop(u64, bool),
}

/// A debugger that stops at some of the places. It decides only from what it saw.
#[derive(Default)]
struct Debugger {
    marks: Marks,
    events: Vec<Event>,
    places: usize,
    skip: Option<u64>,
    split: bool,
    pc: u16,
    /// The last instructions, if there is one step for each.
    last: std::collections::VecDeque<u16>,
}

impl Observer for Debugger {
    fn starts(&mut self, cpu: &Cpu) {
        self.pc = cpu.registers()[7];
    }

    fn executes(&mut self, cpu: &Cpu, _: &Memory) {
        self.pc = cpu.registers()[7];
        self.last.push_back(self.pc);
        if self.last.len() > 40 {
            self.last.pop_front();
        }
    }

    fn before(&mut self, cpu: &Cpu, _: &Memory, time: u64) -> bool {
        let pc = cpu.registers()[7];
        if self.skip.take() == Some(time) || !self.marks.breaks.contains(&Some(pc)) {
            return false;
        }
        self.events.push(Event::Before(time, pc, cpu.ps()));
        self.places += 1;
        self.places.is_multiple_of(3)
    }

    fn reference(&mut self, address: u32, write: bool) {
        let address = address & !1;
        let mut watches = self.marks.watches.iter().flatten();
        if watches.any(|w| w.address == address && if write { w.write } else { w.read }) {
            self.events.push(Event::Reference(address, write, self.pc));
        }
    }
}

impl Debugger {
    fn stopped(&mut self, time: u64) {
        self.skip = (!self.split).then_some(time);
        self.events.push(Event::Stop(time, self.split));
    }
}

/// Marks at the last instructions, and at words that the program uses.
fn marks(rng: &mut Random, last: &std::collections::VecDeque<u16>) -> Marks {
    let mut marks = Marks::default();
    for pc in &mut marks.breaks {
        if rng.one_in(2) && !last.is_empty() {
            *pc = Some(last[rng.below(last.len() as u64) as usize]);
        }
    }
    for watch in &mut marks.watches {
        if rng.one_in(2) {
            let address = match rng.below(6) {
                0 => u32::from(SAVE) + 2 * rng.below(3) as u32,
                1 => u32::from(SAVE) + 0o100 + 2 * rng.below(17) as u32,
                // The stack, and a vector.
                2 => 0o1776 - 2 * rng.below(6) as u32,
                3 => rng.pick(&[0o60, 0o64, 0o100, 0o102, 0o220, 0o254]),
                4 => rng.pick(&[0o17_777_776, 0o17_772_340, kw11l::LKS]),
                _ => rng.pick(&MARKS).address,
            };
            // `kb11-core-soft` reads the operand of CLR, and the core does not. So there is no mark only for reads.
            let read = rng.one_in(2);
            *watch = Some(Watch {
                address,
                read,
                write: true,
            });
        }
    }
    marks
}

/// A machine that a debugger can look at.
trait Observable {
    fn now(&self) -> u64;
    fn observe(&mut self, end: u64, d: &mut Debugger) -> Result<Option<State>, String>;

    /// Steps up to the time `end`, with the stops of the debugger.
    fn go(&mut self, end: u64, d: &mut Debugger) -> Result<(), String> {
        while self.now() < end || d.split {
            match self.observe(end.max(self.now() + 1), d)? {
                None => d.stopped(self.now()),
                Some(State::Halt) => return Err("a HALT".into()),
                Some(_) => d.skip = None,
            }
        }
        Ok(())
    }
}

impl Observable for kb11_machine::Machine {
    fn now(&self) -> u64 {
        self.time()
    }

    fn observe(&mut self, end: u64, d: &mut Debugger) -> Result<Option<State>, String> {
        let mut split = std::mem::take(&mut d.split);
        let state = self.step_observed(end, &mut split, d);
        d.split = split;
        Ok(state)
    }
}

impl Observable for kb11_core_pl::Machine {
    fn now(&self) -> u64 {
        self.time()
    }

    fn observe(&mut self, end: u64, d: &mut Debugger) -> Result<Option<State>, String> {
        let mut split = std::mem::take(&mut d.split);
        let state = self.step_observed(end, &mut split, d);
        d.split = split;
        state
    }
}

/// A debugger sees the same on both machines, and the machines do the same. The result is the number of the events.
fn observed(model: &std::ffi::OsString, seed: u64) -> Result<usize, String> {
    let (mut p, mut rng) = pair_of(model, seed)?;
    let (mut a, mut b) = (Debugger::default(), Debugger::default());
    let mut all = 0;
    for _ in 0..60 {
        let end = p.soft.time() + 1 + rng.below(1500);
        a.marks = marks(&mut rng, &b.last);
        b.marks = a.marks;
        p.pl.set_marks(a.marks);
        p.soft.go(end, &mut b)?;
        p.pl.go(end, &mut a)?;
        let same = a
            .events
            .iter()
            .zip(&b.events)
            .take_while(|(a, b)| a == b)
            .count();
        if a.events != b.events {
            return Err(format!(
                "event {same} is {:?}, and must be {:?}, with {:x?}",
                a.events.get(same),
                b.events.get(same),
                a.marks
            ));
        }
        p.pl.sync();
        p.compare()?;
        p.compare_memory()?;
        all += a.events.len();
        a.events.clear();
        b.events.clear();
        if rng.one_in(8) {
            p.both(|m| m.bus.type_text(b"x"));
        }
    }
    println!("{seed}: {all} events, {:?}", p.pl.counts);
    Ok(all)
}

/// The first and the last program.
fn seeds() -> Vec<u64> {
    let seeds = std::env::var("KB11_PL_SEEDS").unwrap_or("1 24".into());
    seeds.split(' ').map(|n| n.parse().unwrap()).collect()
}

#[test]
fn stops_for_a_debugger() {
    let Some(model) = pair::model() else { return };
    if std::env::var_os("PL_ERRORS").is_some() {
        return;
    }
    let seeds = seeds();
    let mut events = 0;
    for seed in seeds[0]..=seeds[1] {
        match observed(&model, seed) {
            Ok(n) => events += n,
            Err(e) => panic!("program {seed}: {e}"),
        }
    }
    let programs = (seeds[1] - seeds[0] + 1) as usize;
    assert!(events > 20 * programs, "only {events} events");
}

#[test]
fn small() {
    let Some(model) = pair::model() else { return };
    let seeds = seeds();
    // The model gives an error for one of about 1000 reads of the memory, so a program can have none.
    // The driver must tell the first one.
    if std::env::var_os("PL_ERRORS").is_some() {
        let e = (seeds[0]..=seeds[1]).find_map(|seed| run(&model, seed).err());
        let e = e.expect("no error");
        assert!(e.contains("memory port"), "{e}");
        return;
    }
    memory_management(&model);
    flags_after_status(&model);
    other_code_at_a_branch(&model);
    numbers_that_count(&model);
    a_long_run(&model);
    a_request_that_comes_again(&model);
    jumps_to_a_sum(&model);
    panel_registers(&model);
    panel(&model);
    let (mut posted, mut stopped) = (0, 0);
    for seed in seeds[0]..=seeds[1] {
        match run(&model, seed) {
            Ok([p, s]) => (posted, stopped) = (posted + p, stopped + s),
            Err(e) => panic!("program {seed}: {e}"),
        }
    }
    // An access that waits without a reason is right, but slow.
    let programs = seeds[1] - seeds[0] + 1;
    assert!(
        programs < 10 || posted > 50 * programs,
        "{posted} writes did not wait"
    );
    assert!(
        programs < 10 || stopped > 5 * programs,
        "only {stopped} stops from outside"
    );
}

/// What the systems do with MMR0 to MMR2 at each trap: the core does not wait for the PS, and it
/// does not stop.
fn memory_management(model: &std::ffi::OsString) {
    const PASSES: u16 = 100;
    let mut code = vec![0o012706, 0o1776];
    identity(&mut code);
    put(&mut code, 0o17_777_572, 1);
    code.extend([0o012702, PASSES]);
    // The instructions up to here: the SP, 16 registers of pages, MMR0, and the number of passes.
    let first = 1 + 16 + 1 + 1;
    let top = code.len();
    code.extend([0o013737, 0o177572, SAVE]);
    // The same as @#177574, relative to the PC.
    let after = MAIN + 2 * (code.len() as u16 + 2);
    code.extend([0o016737, 0o177574_u16.wrapping_sub(after), SAVE + 2]);
    code.extend([0o013737, 0o177576, SAVE + 4, 0o013704, 0o177574]);
    put(&mut code, 0o17_777_572, 0o1001);
    code.extend([0o013703, 0o177572]);
    put(&mut code, 0o17_777_572, 1);
    code.push(0o077200 | (code.len() + 1 - top) as u16);
    // The last word that the processor reads before MMR0 is in the next page.
    const CROSS: u16 = 0o17776;
    code.extend([0o000137, CROSS]);
    // Page 2 is in the memory of page 1, and there the relocation goes off. The next instruction is
    // the one at the same address of page 2 itself.
    const OTHER: u16 = 0o30000;
    let mut cross = vec![0o013705, 0o177572];
    put(&mut cross, 0o17_772_344, OTHER >> 6);
    cross.extend([0o000137, 0o40000]);
    let mut other = Vec::new();
    put(&mut other, 0o17_777_572, 0);
    let here = other.len();
    other.extend([0o005200, 0o005200, 0o005200, 0o000777]);
    let mut p = Pair::new(model, || {
        let mut m = kb11_machine::Machine::new(0o1_000_000);
        m.bus.memory.words_mut()[usize::from(MAIN) / 2..][..code.len()].copy_from_slice(&code);
        let words = m.bus.memory.words_mut();
        words[usize::from(CROSS) / 2..][..cross.len()].copy_from_slice(&cross);
        words[usize::from(OTHER) / 2..][..other.len()].copy_from_slice(&other);
        words[0o40000 / 2 + here..][..4].copy_from_slice(&[0o005201, 0o005204, 0o005204, 0o000777]);
        m
    });
    p.both(|m| m.start(MAIN));
    let mut to = |time: u64| {
        while p.pl.time() < time {
            p.run(time - p.pl.time()).unwrap();
            p.compare_memory().unwrap();
        }
        p.pl.counts
    };
    let before = to(first);
    let some = to(first + 8 * 8);
    assert_eq!([some.posted, some.alone], [before.posted, before.alone]);
    let passes = 8 * u64::from(PASSES);
    // The driver looks one time if the loop only waits.
    assert!(to(first + passes).alone <= before.alone + 1);
    to(first + passes + 20);
}

/// A write of the PS, and then an instruction that needs C or N, from 0 to 23 instructions later. The
/// flags of the MOV itself are others than those of the word.
fn flags_after_status(model: &std::ffi::OsString) {
    const PS: u32 = 0o17_777_776;
    // The driver starts with a look for a loop that only waits, of 512 instructions on the PS.
    let mut code = vec![0o012706, 0o1776, 0o012702, 1000, 0o077201];
    code.extend([0o012737, 3, SAVE + 0o100]);
    let top = MAIN + 2 * code.len() as u16;
    for n in 0..24 {
        for (word, user) in [(0o1, 0o005504), (0o10, 0o006705)] {
            code.push(0o000257);
            put(&mut code, PS, word);
            code.extend(vec![0o000240; n]);
            // ADC R4, or SXT R5; then the sum.
            code.extend([user, 0o060503]);
        }
    }
    // BIS @-(R3),-(R2), with the PS at -(R2): the pointer, the number and the write are three places.
    for n in 0..8 {
        code.extend([0o012737, SAVE + 2, SAVE, 0o012737, 0o13, SAVE + 2]);
        code.extend([0o012703, SAVE + 2, 0o005002, 0o000257]);
        code.extend(vec![0o000240; n]);
        code.extend([0o055342, 0o013700, 0o177776, 0o060001, 0o005504]);
    }
    // The caches have the code from the second pass on.
    code.extend([0o005337, SAVE + 0o100, 0o001402, 0o000137, top, 0o000777]);
    let mut p = Pair::new(model, || {
        let mut m = kb11_machine::Machine::new(0o1_000_000);
        m.bus.memory.words_mut()[usize::from(MAIN) / 2..][..code.len()].copy_from_slice(&code);
        m
    });
    p.both(|m| m.start(MAIN));
    let end = 1000 + 3 * 1100;
    while p.pl.time() < end {
        p.run(end - p.pl.time()).unwrap();
    }
    assert!(p.pl.counts.logic > 2000);
    // The last instruction is a loop.
    assert_eq!(
        p.soft.cpu.registers()[7],
        MAIN + 2 * (code.len() as u16 - 1)
    );
}

/// A loop, and then another program at the same addresses, as after an `exec` of Unix. The front end must
/// forget the branch of the first program, or it goes the wrong way in each pass.
fn other_code_at_a_branch(model: &std::ffi::OsString) {
    const LOOP: u16 = 0o4000;
    const OTHER: u16 = 0o4100;
    const PASSES: u16 = 3000;
    // DEC R1; NOP; BR to the next block of 8 bytes, which has BNE to the DEC; RTS PC. The BR is the third
    // word, and the only branch of its block, so the table of targets has room for the next one.
    let first = [0o005301, 0o000240, 0o000401, 0, 0o001373, 0o000207];
    // MOV @#1200,R3; NOP; SOB to the MOV; RTS PC. The third word is a complete instruction.
    let complete = [0o013703, SAVE, 0o000240, 0o077104, 0o000207, 0];
    // NOP; NOP; MOV @#1200,R3; SOB to the first NOP; RTS PC. It is the start of an instruction.
    let start = [0o000240, 0o000240, 0o013703, SAVE, 0o077105, 0o000207];
    for other in [complete, start] {
        let mut code = vec![0o012706, 0o1776, 0o012701, PASSES, 0o004737, LOOP];
        code.extend([
            0o012702,
            LOOP,
            0o012704,
            OTHER,
            0o012701,
            other.len() as u16,
        ]);
        // MOV (R4)+,(R2)+ and SOB.
        code.extend([0o012422, 0o077102]);
        code.extend([0o012701, PASSES, 0o004737, LOOP, 0o000777]);
        let mut p = Pair::new(model, || {
            let mut m = kb11_machine::Machine::new(0o1_000_000);
            let words = m.bus.memory.words_mut();
            words[usize::from(MAIN) / 2..][..code.len()].copy_from_slice(&code);
            words[usize::from(LOOP) / 2..][..first.len()].copy_from_slice(&first);
            words[usize::from(OTHER) / 2..][..other.len()].copy_from_slice(&other);
            m
        });
        p.both(|m| m.start(MAIN));
        // The PS does some hundred instructions of each loop itself, to look for an idle loop.
        let end = 100 + (4 + 3) * u64::from(PASSES);
        while p.pl.time() < end {
            p.run(end - p.pl.time()).unwrap();
        }
        // A new start in each pass of the second loop costs about 5 clocks.
        let clocks = p.pl.clocks();
        assert!(clocks < 5 * u64::from(PASSES), "{clocks} clocks");
    }
}

/// RT-11 has counters in its instructions: INC #n. The core does them itself, and it sees the new number in the
/// next pass.
fn numbers_that_count(model: &std::ffi::OsString) {
    // INC #0; DEC #0; ADD #3,#0; MOVB R1,#0; MOV @#(the first number),R0; SOB.
    const PASSES: u16 = 2000;
    let mut code = vec![0o012706, 0o1776, 0o012701, PASSES];
    let top = code.len();
    code.extend([0o005227, 0, 0o005327, 0, 0o062727, 3, 0, 0o110127, 0o1400]);
    code.extend([0o013700, MAIN + 2 * (top as u16 + 1)]);
    code.extend([0o077100 | (code.len() + 1 - top) as u16, 0o000777]);
    let mut p = Pair::new(model, || {
        let mut m = kb11_machine::Machine::new(0o1_000_000);
        let words = m.bus.memory.words_mut();
        words[usize::from(MAIN) / 2..][..code.len()].copy_from_slice(&code);
        m
    });
    p.both(|m| m.start(MAIN));
    let end = 2 + 6 * u64::from(PASSES);
    while p.pl.time() < end {
        p.run(end - p.pl.time()).unwrap();
    }
    p.compare_memory().unwrap();
    assert_eq!(p.pl.cpu.registers()[0], PASSES);
    let c = &p.pl.counts;
    assert!(c.starts < 10, "{c:?}");
}

/// The vector of PIRQ does not raise the priority, so the interrupt comes again before the first instruction of its
/// handler. A core that takes it alone never comes to the end of an instruction.
fn a_request_that_comes_again(model: &std::ffi::OsString) {
    let mut p = Pair::new(model, || {
        let mut m = kb11_machine::Machine::new(0o1_000_000);
        let words = m.bus.memory.words_mut();
        // MOV #1000,@#PIRQ; BR to itself. The handler: CLR @#PIRQ; RTI.
        words[usize::from(MAIN) / 2..][..4]
            .copy_from_slice(&[0o012737, 0o1000, 0o177772, 0o000777]);
        words[0o4000 / 2..][..3].copy_from_slice(&[0o005037, 0o177772, 0o000002]);
        words[0o240 / 2..][..2].copy_from_slice(&[0o4000, 0]);
        m
    });
    p.both(|m| {
        m.start(MAIN);
        m.cpu.set_register(6, 0o1776);
    });
    for _ in 0..40 {
        if p.run(5).unwrap() == State::Halt {
            break;
        }
    }
    p.compare_memory().unwrap();
}

/// More instructions in one run than 16 bits can count, then an access to a register whose time both machines must
/// have, and a stop from outside after more instructions than that.
fn a_long_run(model: &std::ffi::OsString) {
    const LOOP: u64 = 1 << 16;
    // CLR R1; SOB R1,.; INC R2; SOB R1,.; MOV @#(the status of the RK11),R3; BR to the first SOB.
    let code = [
        0o005001,
        0o077101,
        0o005202,
        0o077101,
        0o013703,
        io(rk11::RKDS),
        0o000772,
    ];
    let mut p = Pair::new(model, || {
        let mut m = kb11_machine::Machine::new(0o1_000_000);
        m.bus.memory.words_mut()[usize::from(MAIN) / 2..][..code.len()].copy_from_slice(&code);
        m
    });
    p.both(|m| {
        // Its own line clock would have an event after each 16,667 instructions.
        m.set_outside_clock();
        m.start(MAIN);
    });
    // The pauses between the looks for a loop become longer than 65,536 instructions.
    p.run(16 * LOOP).unwrap();
    assert_eq!(p.pl.time(), 16 * LOOP);
    // The status of the RK11 has no mark, so the PS does that instruction: one time in two loops.
    assert!(p.pl.counts.starts <= 16, "{:?}", p.pl.counts);
    p.pl.core.stop_after = Some(LOOP + LOOP / 2);
    p.run(8 * LOOP).unwrap();
    assert_eq!(p.pl.counts.stopped, 1, "{:?}", p.pl.counts);
}

/// ADD x,PC with a table of distances, as in RT-11.
fn jumps_to_a_sum(model: &std::ffi::OsString) {
    // MOV R1,R2; BIC #177771,R2; ADD TABLE(R2),PC; four times INC R3 and SOB to the MOV; BR to itself.
    const PASSES: u16 = 2000;
    let mut code = vec![0o012706, 0o1776, 0o012701, PASSES];
    let top = code.len();
    let table = MAIN + 0o200;
    code.extend([0o010102, 0o042702, 0o177771, 0o066207, table]);
    let after = code.len();
    let mut distances = Vec::new();
    for n in 0..4 {
        distances.push(2 * (code.len() - after) as u16);
        code.push(0o005203);
        code.push(0o077100 | (code.len() + 1 - top) as u16);
        // Only the last pass comes here.
        code.push(0o000400 | (3 * (3 - n)) as u16);
    }
    code.push(0o000777);
    let mut p = Pair::new(model, || {
        let mut m = kb11_machine::Machine::new(0o1_000_000);
        let words = m.bus.memory.words_mut();
        words[usize::from(MAIN) / 2..][..code.len()].copy_from_slice(&code);
        words[usize::from(table) / 2..][..4].copy_from_slice(&distances);
        m
    });
    p.both(|m| m.start(MAIN));
    let end = 2 + 5 * u64::from(PASSES);
    while p.pl.time() < end {
        p.run(end - p.pl.time()).unwrap();
    }
    assert_eq!(p.pl.cpu.registers()[3], PASSES);
    let c = &p.pl.counts;
    assert!(c.starts < 10, "{c:?}");
}

/// The registers of the front panel without the driver, which only writes them.
fn panel_registers(model: &std::ffi::OsString) {
    let on_board = model == "board";
    let p = match on_board {
        true => plio::place::on_board(&DESIGN, 0o1_000_000),
        false => plio::place::on_model(&DESIGN, model.as_ref(), 0o1_000_000),
    };
    let mut regs = p.unwrap().core;
    let all = [
        map::PANEL,
        map::PANEL_HOLD_LO,
        map::PANEL_HOLD_HI,
        map::PANEL_HOLD_MORE,
        map::PANEL_DEVICES,
        map::PANEL_MIPS,
    ]
    .map(|r| r.offset);
    let off = [map::panel::HOLD.mask(), 0, 0, 0, 0, 0];
    // Before the first program, all lamps are off. The board had other programs before.
    if !on_board {
        assert_eq!(all.map(|r| regs.read32(r)), off);
    }
    // One bit at a time, in all of them.
    for bit in 0..32 {
        let v = 1 << bit;
        for r in all {
            regs.write32(r, v);
        }
        let fields = [
            map::panel::HOLD,
            map::panel::ADDRESS_SELECT,
            map::panel::DATA_SELECT,
            map::panel::DISPLAY,
        ];
        let panel = fields.iter().fold(0, |all, f| all | f.mask()) & v;
        let more = map::panel_hold_more::LAMPS.mask() & v;
        let all_devices = (1 << 25) - 1;
        let (devices, mips) = (v & all_devices, map::panel_mips::LAMPS.mask() & v);
        assert_eq!(
            all.map(|r| regs.read32(r)),
            [panel, v, v, more, devices, mips]
        );
    }
    for (r, v) in all.into_iter().zip(off) {
        regs.write32(r, v);
    }
}

/// The front panel, with values that are worked out by hand. Each program is a loop in one block of 8
/// bytes with one load, so the addresses and the data are those of the block and those of the load.
fn panel(model: &std::ffi::OsString) {
    type Lamps = [u8; table::LAMPS];
    /// The lamps of a signal that are on for at least an eighth of the time of RUN. While the PS works, the
    /// lamps show the last reference, and before the first start it is that of the program before.
    fn on(lamps: &Lamps, s: front_panel::Signal) -> u64 {
        let all = lamps[s.first..s.first + s.count].iter();
        all.fold(0, |v, &l| {
            v << 1 | u64::from(l > lamps[table::CPU.first] / 8)
        })
    }
    // The lamps of the devices, a bit pattern for each signal, and those of the number.
    const DEVICES: u32 = 0xb1 << 17 | 1 << 16 | 2 << 13 | 0o403 << 4 | 1 << 2 | 2;
    const MIPS: u32 = 0o25_170_426;
    // The time constant of the filter is 3 million clocks. On the board, the work of the PS takes clocks.
    let count = if model == "board" { 6_000_000 } else { 300_000 };
    let lamps_of =
        |code: &[u16], switches: (usize, usize), set: &dyn Fn(&mut kb11_machine::Machine)| {
            let mut p = Pair::new(model, || {
                let mut m = kb11_machine::Machine::new(0o1_000_000);
                let words = m.bus.memory.words_mut();
                words[usize::from(MAIN) / 2..][..code.len()].copy_from_slice(code);
                words[0o54320 / 2] = 0o123456;
                words[0o60100 / 2] = 0o4040;
                m
            });
            p.both(|m| {
                m.start(MAIN);
                m.cpu.set_register(2, 0o54320);
                set(m);
            });
            // On the board, the lamps of the program before need 10 time constants to go out.
            if model == "board" {
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            p.pl.set_panel(Panel {
                address_select: switches.0,
                data_select: switches.1,
                held: None,
                devices: DEVICES,
                mips: MIPS,
            });
            // Without `kb11-core-soft`: on the board, its work takes longer than the lamps are on.
            while p.pl.time() < count {
                p.pl.step_idle(count, &AtomicBool::new(false)).unwrap();
            }
            let mut lamps = [0; table::LAMPS];
            p.pl.brightness(&mut lamps);
            assert_eq!(on(&lamps, table::ADDRESS_SELECT), 1 << (7 - switches.0));
            assert_eq!(on(&lamps, table::DATA_SELECT), 1 << (3 - switches.1));
            assert_eq!(
                (on(&lamps, table::ERRORS), on(&lamps, table::PARITY)),
                (0, 0)
            );
            let devices = [
                (table::MSCP, 0xb1),
                (table::RH70, 1),
                (table::RK11, 0),
                (table::TAPE, 0b10),
                (table::LINES, 0o403),
                (table::SLIP, 0b01),
                (table::ETHERNET, 0b10),
                (table::MIPS, MIPS.into()),
                (table::WAIT, 0),
            ];
            for (s, v) in devices {
                assert_eq!(on(&lamps, s), v);
            }
            // The window has 8 places only if it has 4, and an instruction is the second one only after a
            // first one.
            for s in [table::WINDOW, table::RETIRED] {
                assert!(lamps[s.first..s.first + s.count].is_sorted_by(|a, b| a >= b));
            }
            (p, lamps)
        };
    let state =
        |l: &Lamps| [table::CPU, table::MODE, table::D_SPACE, table::ADDRESSING].map(|s| on(l, s));

    // MOV (R2),R3; ADD R3,R4; BR to the MOV; in the user mode. PROG PHY, DATA PATHS.
    let code = [0o011203, 0o060304, 0o000775, 0];
    let (_, l) = lamps_of(&code, (7, 0), &|m| {
        m.access(0o17_777_776, Some(0o170000));
    });
    assert_eq!(on(&l, table::ADDRESS), 0o3000 | 0o54320);
    assert_eq!(on(&l, table::DATA), 0o011203 | 0o123456);
    assert_eq!(state(&l), [0b100, 0b100, 0, 0b100]);
    // SET 1, the priority, T; USER; no D space, no request and no floating point.
    let more =
        |l: &Lamps| [table::PREVIOUS, table::SPLIT, table::REQUEST, table::FP11].map(|s| on(l, s));
    assert_eq!(
        (on(&l, table::STATUS) >> 4, more(&l)),
        (0, [0b100, 0, 0, 0])
    );
    // An ALU and a load. After the first round, all is in the caches.
    const ALU: u64 = 0b1100_0000;
    let units = |l: &Lamps| on(l, table::UNITS);
    assert_eq!(units(&l) & !ALU, 0b0010_0000);
    assert_ne!(units(&l) & ALU, 0);
    assert_eq!((on(&l, table::MISS), on(&l, table::RETIRED) >> 1), (0, 1));

    // MOV R3,(R2), two times; BR to the first one.
    let (_, l) = lamps_of(&[0o010312, 0o010312, 0o000775, 0], (7, 0), &|_| ());
    assert_eq!(units(&l) & 0b0011_1111, 0b0001_0000);
    // MUL R3,R4 and MUL R3,R0: each one has another unit.
    let (_, l) = lamps_of(&[0o070403, 0o070003, 0o000775, 0], (7, 0), &|_| ());
    assert_eq!(units(&l) & 0b0011_1111, 0b0000_1100);
    // MULF AC0,AC0, two times.
    let (_, l) = lamps_of(&[0o171000, 0o171000, 0o000775, 0], (7, 0), &|_| ());
    assert_eq!((units(&l) & 0b11, on(&l, table::FP11)), (0b10, 1));
    // TST of the same place in the pages 2, 3 and 4, which are 32 KiB apart. The cache has them all in one
    // set with two lines, so no word is there when the program comes back to it.
    // After each one, 38 NOP fill all 32 places of the window while the load waits. The BR has 121 words.
    let mut code = Vec::new();
    for address in [0o40000, 0o60000, 0o100000] {
        code.extend([0o005737, address]);
        code.extend([0o240; 38]);
    }
    code.push(0o000400 | (0o400 - 121));
    let (_, l) = lamps_of(&code, (7, 0), &|m| {
        for (page, base) in [(0, 0), (2, 0o600), (3, 0o1600), (4, 0o2600)] {
            m.access(0o17_772_300 + 2 * page, Some(0o77406));
            m.access(0o17_772_340 + 2 * page, Some(base));
        }
        m.access(0o17_777_572, Some(1));
    });
    assert_eq!((on(&l, table::MISS), on(&l, table::WINDOW)), (0b01, 0xff));
    // MOV R3,(R2) into the line of the program, so the cache of the instructions loses it.
    let (_, l) = lamps_of(&[0o010312, 0o000776], (7, 0), &|m| {
        m.cpu.set_register(2, MAIN + 0o20);
    });
    assert_eq!(on(&l, table::MISS), 0b10);
    // NOP, three times, and BR.
    let (_, l) = lamps_of(&[0o240, 0o240, 0o240, 0o000774], (7, 0), &|_| ());
    assert_eq!(on(&l, table::RETIRED), 0b11);

    // MOV @#177546,R3; ADD R3,R4; BR to the MOV: a register of a device, which the core has.
    let code = [0o013703, 0o177546, 0o060304, 0o000774];
    let (_, l) = lamps_of(&code, (3, 1), &|_| ());
    assert_eq!(on(&l, table::ADDRESS), 0o3000 | 0o17_777_546);
    assert_eq!(state(&l), [0b101, 0b001, 0, 0b100]);

    // MOV @#40100,R3 with 22 bits and a D space for the kernel: its page 2 is at 60000.
    let mapped = |m: &mut kb11_machine::Machine| {
        for (address, word) in [
            (0o17_772_300, 0o77406),
            (0o17_772_324, 0o77406),
            (0o17_772_364, 0o600),
            (0o17_772_516, 0o24),
            (0o17_777_572, 1),
            // The second register set, the user mode as the previous one, and the priority 7. So the request
            // of the line clock waits.
            (0o17_777_776, 0o034340),
            (0o17_777_546, 0o100),
        ] {
            m.access(address, Some(word));
        }
        m.cpu.display = 0o1234;
    };
    let code = [0o013703, 0o40100, 0o060304, 0o000774];
    let (_, l) = lamps_of(&code, (7, 1), &mapped);
    assert_eq!(on(&l, table::ADDRESS), 0o3000 | 0o60100);
    assert_eq!(on(&l, table::DATA), 0o013703 | 0o4040);
    assert_eq!(state(&l), [0b100, 0b001, 1, 0b001]);
    assert_eq!(on(&l, table::STATUS) >> 4, 0b11110);
    assert_eq!(more(&l), [0b100, 0b001, 0b0100, 0]);
    // The same register of a device with 22 bits. There is no microprogram for the third position of DATA
    // SELECT.
    let code = [0o013703, 0o177546, 0o060304, 0o000774];
    let (_, l) = lamps_of(&code, (7, 2), &|m| {
        for (address, word) in [
            (0o17_772_300, 0o77406),
            (0o17_772_316, 0o77406),
            (0o17_772_356, 0o177600),
            (0o17_772_516, 0o20),
            (0o17_777_572, 1),
        ] {
            m.access(address, Some(word));
        }
    });
    assert_eq!(on(&l, table::ADDRESS), 0o3000 | 0o17_777_546);
    assert_eq!(on(&l, table::DATA), 0);
    assert_eq!(state(&l), [0b101, 0b001, 0, 0b001]);
    let code = [0o013703, 0o40100, 0o060304, 0o000774];
    // KERNEL D is a virtual address.
    let (mut p, l) = lamps_of(&code, (2, 3), &mapped);
    assert_eq!(on(&l, table::ADDRESS), 0o3000 | 0o40100);
    assert_eq!(on(&l, table::DATA), 0o1234);

    // The lamps of a processor that waits, up to the next start. The clock of the model goes on only with
    // the accesses to it.
    let held = Panel {
        address_select: 2,
        data_select: 3,
        held: Some(3 | 1 << table::WAIT.first),
        devices: DEVICES,
        mips: MIPS,
    };
    p.pl.set_panel(held);
    let mut now = l;
    for _ in 0..20_000 {
        p.pl.brightness(&mut now);
        // The logic changes the lamps one after the other, also between two reads of this one.
        if now[0] > 50 && now[1] > 50 && now[table::WAIT.first] > 50 {
            break;
        }
    }
    assert!(
        now[0] > 50 && now[1] > 50 && now[table::CPU.first] < l[table::CPU.first],
        "{now:?}"
    );
    // The lamps of the core go out, and those of the devices stay.
    assert!(now[table::WAIT.first] > 50 && now[table::WINDOW.first] < l[table::WINDOW.first]);
    assert!(now[table::MSCP.first] >= l[table::MSCP.first]);
    let end = p.pl.time() + count;
    while p.pl.time() < end {
        p.pl.step_idle(end, &AtomicBool::new(false)).unwrap();
    }
    let before = now;
    p.pl.brightness(&mut now);
    assert!(
        now[0] < before[0] && now[table::CPU.first] > before[table::CPU.first],
        "{now:?}"
    );
}
