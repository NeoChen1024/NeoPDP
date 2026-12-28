//! Random programs that use the devices, on the core in the PL and on `kb11-core-soft`: the
//! registers of the devices, transfers to memory that is in the caches, interrupts, WAIT, the
//! registers of the processor, and instructions that the PS does (`make cosim-pl-pdp11`).
//!
//! With PL_RANDOM=1, the model has random times of the memory. KB11_PL_SEEDS are the numbers of the programs, "FIRST LAST". With KB11_PL_GRAIN, there are no
//! more instructions than this between two comparisons.

mod pair;

use std::fs::File;

use kb11_machine::devregs::{QUIET, dl11, kw11l, rh11, rk11, tm11};
use kb11_machine::{DiskType, DriveType, State};
use pair::Pair;

const SAVE: u16 = 0o1200;
const HANDLERS: u16 = 0o2000;
const MAIN: u16 = 0o3000;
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

/// The low 16 bits of an address of the I/O page.
fn io(address: u32) -> u16 {
    address as u16
}

/// The words of the memory from 0 on.
fn program(rng: &mut Random) -> Vec<u16> {
    let mut memory = vec![0; 0o100000 / 2];
    for word in &mut memory[usize::from(BUFFER) / 2..] {
        *word = rng.word();
    }
    // The vectors: each handler counts, looks at some registers, and returns.
    let mut at = HANDLERS;
    let vectors = [
        0o4, 0o10, 0o14, 0o20, 0o24, 0o30, 0o34, 0o60, 0o64, 0o100, 0o120, 0o220, 0o224, 0o240,
        0o244, 0o250, 0o254,
    ];
    for (n, vector) in vectors.into_iter().enumerate() {
        let mut code = vec![0o005237, SAVE + 0o100 + 2 * n as u16];
        for _ in 0..rng.below(4) {
            let from = QUIET[rng.below(QUIET.len() as u64) as usize].0;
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
    let put = |code: &mut Vec<u16>, address: u32, word: u16| {
        code.extend([0o012737, word, io(address)]);
    };
    if rng.one_in(2) {
        // The identity, with the I/O page, for the kernel.
        for page in 0..8 {
            let base = if page == 7 {
                0o177600
            } else {
                page as u16 * 0o200
            };
            put(&mut code, 0o17_772_340 + 2 * page, base);
            put(&mut code, 0o17_772_300 + 2 * page, 0o77406);
        }
        put(&mut code, 0o17_772_516, rng.pick(&[0, 0o20]));
        put(&mut code, 0o17_777_572, 1);
    }
    put(&mut code, rh11::CS1, 0o21);
    put(&mut code, rh11::OF, 0o10000);
    let first = MAIN + 2 * code.len() as u16;
    while code.len() < 700 {
        let quiet = QUIET[rng.below(QUIET.len() as u64) as usize].0;
        let word = rng.word();
        match rng.below(30) {
            0..=2 => code.extend([0o013737, io(quiet), SAVE + 4]),
            3 => code.extend([0o123737, io(quiet) + 1, SAVE + 4]),
            // A transfer uses these registers at its end, and must not go into the program.
            4..=6 if [rk11::RKBA, rh11::BA].contains(&quiet) => {
                put(&mut code, quiet, rng.buffer());
            }
            4..=6 if [rk11::RKWC, rh11::WC].contains(&quiet) => {
                put(&mut code, quiet, 0o177400 | word);
            }
            4..=6 if [rk11::RKCS, tm11::MTC, rh11::CS1, rh11::BAE].contains(&quiet) => {}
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
                put(&mut code, rh11::CS2, 0);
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
fn run(model: &std::ffi::OsString, seed: u64) -> Result<u64, String> {
    let mut rng = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let memory = program(&mut rng);
    let mut p = Pair::new(model, || {
        let mut m = kb11_machine::Machine::new(0o1_000_000);
        m.bus.memory.words_mut()[..memory.len()].copy_from_slice(&memory);
        m
    });
    for kind in [DiskType::Rk05, DiskType::Massbus(DriveType::Rp06)] {
        let unit = usize::from(kind != DiskType::Rk05);
        let [a, b] = image(&mut rng);
        p.pl.attach_disk(unit, a, false, Some(kind))?;
        p.soft.attach_disk(unit, b, false, Some(kind))?;
    }
    p.both(|m| {
        // An address without an answer ends an instruction in its middle.
        m.bus.add_ethernet([2, 0, 0, 0, 0, 1]);
        m.cpu.switches = 0o123456;
        m.start(MAIN);
    });
    let grain = std::env::var("KB11_PL_GRAIN").ok();
    let grain = grain.map_or(u64::MAX, |n| n.parse().unwrap());
    for _ in 0..60 {
        let time = match rng.below(3) {
            0 => 1 + rng.below(20),
            _ => 1 + rng.below(3000),
        };
        let mut state = State::Run;
        let end = p.soft.time() + time;
        while p.soft.time() < end && state != State::Halt {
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
    println!("{seed}: {} instructions, {:?}", p.pl.time(), p.pl.counts);
    Ok(p.pl.counts.posted)
}

#[test]
fn small() {
    let Some(model) = pair::model() else { return };
    let seeds = std::env::var("KB11_PL_SEEDS").unwrap_or("1 24".into());
    let seeds: Vec<u64> = seeds.split(' ').map(|n| n.parse().unwrap()).collect();
    // The model gives an error for some reads of the memory: the driver must tell it.
    if std::env::var_os("PL_ERRORS").is_some() {
        let e = run(&model, seeds[0]).expect_err("no error");
        assert!(e.contains("memory port"), "{e}");
        return;
    }
    let mut posted = 0;
    for seed in seeds[0]..=seeds[1] {
        match run(&model, seed) {
            Ok(n) => posted += n,
            Err(e) => panic!("program {seed}: {e}"),
        }
    }
    // An access that waits without a reason is right, but slow.
    let programs = seeds[1] - seeds[0] + 1;
    assert!(
        programs < 10 || posted > 50 * programs,
        "{posted} writes did not wait"
    );
}
