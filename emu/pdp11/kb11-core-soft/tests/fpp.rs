//! The floating point processor. "HB" is the PDP-11/70 Processor Handbook of 1977-78,
//! "MM" the FP11-C Maintenance Manual, EFPA and EFPB the DEC diagnostics.

mod common;

use common::{Memory, pc, sp, word};
use kb11_core_soft::{Cpu, State};

const CODE: u16 = 0o1000;
const DATA: u16 = 0o2000;
const VECTOR_244: u16 = 0o600;

// The FPS.
const ERROR: u16 = 0o100000;
const DISABLE: u16 = 0o40000;
const UNDEFINED: u16 = 0o4000;
const UNDERFLOW: u16 = 0o2000;
const OVERFLOW: u16 = 0o1000;
const CONVERSION: u16 = 0o400;
const DOUBLE: u16 = 0o200;
const LONG: u16 = 0o100;
const CHOP: u16 = 0o40;
const N: u16 = 0o10;
const Z: u16 = 0o4;
const V: u16 = 0o2;
const C: u16 = 0o1;

const ONE: u64 = 0x4080_0000_0000_0000;
const HALF: u64 = 0x4000_0000_0000_0000;
const MINUS: u64 = 1 << 63;
/// The largest number.
const LARGEST: u64 = 0x7fff_ffff_ffff_ffff;
/// The smallest number that is not zero.
const SMALLEST: u64 = 0x0080_0000_0000_0000;
const HIGH: u64 = 0xffff_ffff_0000_0000;

struct Test {
    cpu: Cpu,
    memory: Memory,
}

impl Test {
    /// The SP is 1000, and the priority is 7.
    fn new(code: &[u16], status: u16) -> Self {
        let mut memory = Memory(vec![0; 0o70000]);
        for (vector, handler) in [(0o4, 0o620), (0o240, 0o640), (0o244, VECTOR_244)] {
            memory.0[vector / 2..][..2].copy_from_slice(&[handler, 0o340]);
            memory.0[usize::from(handler) / 2] = 0o240;
        }
        memory.0[usize::from(CODE) / 2..][..code.len()].copy_from_slice(code);
        let mut cpu = Cpu::new(0o160000);
        cpu.start(CODE, 0o340);
        cpu.set_register(6, CODE);
        cpu.fpp.status = status;
        Self { cpu, memory }
    }

    fn accumulators(mut self, values: &[u64]) -> Self {
        self.cpu.fpp.ac[..values.len()].copy_from_slice(values);
        self
    }

    /// A number at 2000.
    fn data(mut self, bits: u64) -> Self {
        for k in 0..4 {
            self.memory.0[usize::from(DATA) / 2 + k] = (bits >> (48 - 16 * k)) as u16;
        }
        self
    }

    fn register(mut self, n: usize, value: u16) -> Self {
        self.cpu.set_register(n, value);
        self
    }

    /// One instruction, and the traps after it.
    fn step(mut self) -> Self {
        self.cpu.step(&mut self.memory);
        self.cpu.service(&mut self.memory);
        self
    }

    fn number(&self, address: u16) -> u64 {
        (0..4).fold(0, |bits, k| {
            bits << 16 | u64::from(word(&self.memory, address + 2 * k))
        })
    }

    /// The accumulator 0 and the FPS.
    fn result(&self) -> (u64, u16) {
        (self.cpu.fpp.ac[0], self.cpu.fpp.status)
    }

    /// The code of the exception, if its trap came.
    fn trap(&self) -> Option<u16> {
        let fpp = &self.cpu.fpp;
        (pc(&self.cpu) == VECTOR_244).then(|| {
            assert_ne!(fpp.status & ERROR, 0);
            assert_eq!(fpp.address, CODE);
            fpp.code
        })
    }
}

/// The instruction, the mode, AC0, AC1 and the result in AC0. A program with exact
/// fractions made the table, with the rule of MM, page 5-5, for the bits that a sum
/// loses.
#[rustfmt::skip]
const RESULTS: [(u16, u16, u64, u64, u64); 80] = [
    (0o172001, 0o0, 0x406d800000000000, 0x3300000000000000, 0x406d800000000000),
    (0o172001, 0o0, 0x4617800000000000, 0xc680000000000000, 0xc5d1000000000000),
    (0o172001, 0o0, 0xbe80000000000000, 0x3f00000000000000, 0x3e80000000000000),
    (0o172001, 0o0, 0xb300000000000000, 0xa6ffffff00000000, 0xb300000000000000),
    (0o172001, 0o0, 0x3900000000000000, 0xba80000000000000, 0xba60000000000000),
    (0o173001, 0o0, 0x3a6105d100000000, 0xba00000000000000, 0x3ab082e900000000),
    (0o173001, 0o0, 0x3b00000000000000, 0xba86800000000000, 0x3b43400000000000),
    (0o173001, 0o0, 0xc8ffffff00000000, 0xca00000000000000, 0x49c0000000000000),
    (0o173001, 0o0, 0xbf7fffff00000000, 0x3f3b800000000000, 0xbfddc00000000000),
    (0o173001, 0o0, 0xc7ffffff00000000, 0x4831000000000000, 0xc898800000000000),
    (0o171001, 0o0, 0x3880000000000000, 0xce00000000000000, 0xc600000000000000),
    (0o171001, 0o0, 0x447fffff00000000, 0x3a62e77e00000000, 0x3e62e77d00000000),
    (0o171001, 0o0, 0x347fffff00000000, 0xc57fffff00000000, 0xb97ffffe00000000),
    (0o171001, 0o0, 0x44c9800000000000, 0x4600000000000000, 0x4a49800000000000),
    (0o171001, 0o0, 0x4900000000000000, 0x4780000000000000, 0x5000000000000000),
    (0o174401, 0o0, 0xbf00000000000000, 0x3a5eb2b400000000, 0xc513241400000000),
    (0o174401, 0o0, 0x4c00000000000000, 0xc910000000000000, 0xc3638e3900000000),
    (0o174401, 0o0, 0x46ced4d800000000, 0x3888800000000000, 0x4ec1f3aa00000000),
    (0o174401, 0o0, 0xb985f6ed00000000, 0xc47fffff00000000, 0x3585f6ee00000000),
    (0o174401, 0o0, 0xc000000000000000, 0xb676000000000000, 0x4a05340800000000),
    (0o172001, 0o40, 0xbd00000000000000, 0x3d089c5200000000, 0x3b09c52000000000),
    (0o172001, 0o40, 0xb400000000000000, 0x34fb500300000000, 0x34bb500300000000),
    (0o172001, 0o40, 0xc789800000000000, 0xc780000000000000, 0xc804c00000000000),
    (0o172001, 0o40, 0x3e00000000000000, 0xbe7f000000000000, 0xbdfe000000000000),
    (0o172001, 0o40, 0x3c80000000000000, 0xb000000000000000, 0x3c7fffff00000000),
    (0o173001, 0o40, 0x424c800000000000, 0xc180000000000000, 0x4286400000000000),
    (0o173001, 0o40, 0x41f2bdd700000000, 0xc115b5af00000000, 0x421ecc5700000000),
    (0o173001, 0o40, 0xc01e800000000000, 0xc1ffffff00000000, 0x41ec2fff00000000),
    (0o173001, 0o40, 0x389c1b1d00000000, 0xb900000000000000, 0x394e0d8e00000000),
    (0o173001, 0o40, 0x347fffff00000000, 0x27f6000000000000, 0x347ffffe00000000),
    (0o171001, 0o40, 0x4600000000000000, 0x3c00000000000000, 0x4180000000000000),
    (0o171001, 0o40, 0xc7a3fa1c00000000, 0x4b52000000000000, 0xd286832a00000000),
    (0o171001, 0o40, 0xb87fffff00000000, 0x3680000000000000, 0xae7fffff00000000),
    (0o171001, 0o40, 0xb54487b600000000, 0x3419800000000000, 0xa8ebaebf00000000),
    (0o171001, 0o40, 0xb780000000000000, 0xb31cfc8700000000, 0x2a1cfc8700000000),
    (0o174401, 0o40, 0x487fffff00000000, 0x4d00000000000000, 0x3bffffff00000000),
    (0o174401, 0o40, 0xc97fffff00000000, 0xce00000000000000, 0x3bffffff00000000),
    (0o174401, 0o40, 0x4e65fc7800000000, 0x3c00000000000000, 0x52e5fc7800000000),
    (0o174401, 0o40, 0xb9b1f2d000000000, 0x4b00000000000000, 0xaf31f2d000000000),
    (0o174401, 0o40, 0x4200000000000000, 0xcaffffff00000000, 0xb780000000000000),
    (0o172001, 0o200, 0xcdffffffffffffff, 0x43f5000000000000, 0xcdfffff0afffffff),
    (0o172001, 0o200, 0xc2c2000000000000, 0x267fffffffffffff, 0xc2c2000000000000),
    (0o172001, 0o200, 0xc28000000000000b, 0x430000000000000e, 0x4280000000000011),
    (0o172001, 0o200, 0x3b8000000000000d, 0x3d00000000000008, 0x3d1000000000000a),
    (0o172001, 0o200, 0xc400000000000000, 0xc400000000000000, 0xc480000000000000),
    (0o173001, 0o200, 0x3e80000000000000, 0x3e8000000000000e, 0xa4e0000000000000),
    (0o173001, 0o200, 0x3f66000000000000, 0xbe90000000000000, 0x3f97000000000000),
    (0o173001, 0o200, 0x4c00000000000007, 0x4c35b3763102fad3, 0xcb56cdd8c40beb30),
    (0o173001, 0o200, 0x487fffffffffffff, 0x47d7f0bb0307784d, 0x481407a27e7c43d9),
    (0o173001, 0o200, 0x458000000000000b, 0xa880000000000003, 0x458000000000000b),
    (0o171001, 0o200, 0xbf80000000000006, 0xb70000000000000a, 0x3600000000000010),
    (0o171001, 0o200, 0xb880000000000008, 0xcd1dc7c022ef6a80, 0x451dc7c022ef6a8a),
    (0o171001, 0o200, 0x37ffffffffffffff, 0xcaffffffffffffff, 0xc27ffffffffffffe),
    (0o171001, 0o200, 0x398b000000000000, 0x3fffffffffffffff, 0x390affffffffffff),
    (0o171001, 0o200, 0x3e80000000000000, 0x442dc56eaeb0a94c, 0x422dc56eaeb0a94c),
    (0o174401, 0o200, 0xc880000000000005, 0x47e6800000000000, 0xc10e2917e0e702cc),
    (0o174401, 0o200, 0xb280000000000009, 0x4400000000000000, 0xaf00000000000009),
    (0o174401, 0o200, 0xb780000000000000, 0xb380000000000000, 0x4480000000000000),
    (0o174401, 0o200, 0x3500000000000006, 0xbf80000000000000, 0xb600000000000006),
    (0o174401, 0o200, 0x383437e52e67a853, 0x3800000000000000, 0x40b437e52e67a853),
    (0o172001, 0o240, 0xb4da000000000000, 0x344ad4a88119101e, 0xb4692b577ee6efe2),
    (0o172001, 0o240, 0x35e3800000000000, 0xabd8800000000000, 0x35e37ff278000000),
    (0o172001, 0o240, 0xb780000000000000, 0xadbc02f64d3b8462, 0xb780000bc02f64d3),
    (0o172001, 0o240, 0xc64fdfe5e717a666, 0x4780000000000006, 0x474c0806863a1672),
    (0o172001, 0o240, 0xc341800000000000, 0x4280000000000006, 0xc3017ffffffffffd),
    (0o173001, 0o240, 0x358dd4d39d8a9ea9, 0x19e1000000000000, 0x358dd4d39d8a9ea8),
    (0o173001, 0o240, 0xb5201d144230d4e8, 0x9800000000000008, 0xb5201d144230d4e8),
    (0o173001, 0o240, 0xb500000000000000, 0x3578000000000000, 0xb5bc000000000000),
    (0o173001, 0o240, 0x3700000000000009, 0x1b00000000000004, 0x3700000000000008),
    (0o173001, 0o240, 0xc543800000000000, 0x46f6f90c8f866186, 0xc707b48647c330c3),
    (0o171001, 0o240, 0x327fffffffffffff, 0xca31ea10af3031e2, 0xbc31ea10af3031e1),
    (0o171001, 0o240, 0x3eca76ac0cd72b2b, 0x4bb6800000000000, 0x4a105599a7276446),
    (0o171001, 0o240, 0x4a42800000000000, 0xcc00000000000000, 0xd5c2800000000000),
    (0o171001, 0o240, 0x3f00000000000000, 0xc2ffffffffffffff, 0xc17fffffffffffff),
    (0o171001, 0o240, 0xbf0000000000000a, 0xbf7fffffffffffff, 0x3e00000000000009),
    (0o174401, 0o240, 0xbb00000000000000, 0x3bc0f0e9c8c87666, 0xbfa9d590ea151617),
    (0o174401, 0o240, 0x3a80000000000009, 0xc67fffffffffffff, 0xb480000000000009),
    (0o174401, 0o240, 0xc680000000000000, 0xb380000000000000, 0x5380000000000000),
    (0o174401, 0o240, 0xb300000000000000, 0xb4ffffffffffffff, 0x3e80000000000000),
    (0o174401, 0o240, 0x3dbd414e7be80c9d, 0xc180000000000000, 0xbcbd414e7be80c9d),
];

#[test]
fn the_arithmetic() {
    for (code, status, a, b, result) in RESULTS {
        let test = Test::new(&[code], status).accumulators(&[a, b]).step();
        assert_eq!(
            test.cpu.fpp.ac[0], result,
            "{code:06o} {status:o} {a:016x} {b:016x}"
        );
        let n = if result & MINUS != 0 { N } else { 0 };
        assert_eq!(test.cpu.fpp.status, status | n);
        // The single precision does not use the low half, and does not change it.
        if status & DOUBLE == 0 {
            let test = Test::new(&[code], status)
                .accumulators(&[a | 0x1234_5678, b | !HIGH])
                .step();
            assert_eq!(test.cpu.fpp.ac[0], result | 0x1234_5678);
        }
    }
}

/// HB, pages 8-15 to 8-22: the exponent of the result has 400 too much or too little,
/// or the result is an exact zero if the trap is off.
#[test]
fn an_overflow_and_an_underflow() {
    const ADD: u16 = 0o172001;
    const MULTIPLY: u16 = 0o171001;
    const DIVIDE: u16 = 0o174401;
    for (code, a, b, trap, fec, bits, codes) in [
        // Two times the largest number: the exponent 400 becomes 0.
        (
            ADD,
            LARGEST,
            LARGEST,
            OVERFLOW,
            0o10,
            0x007f_ffff_ffff_ffff,
            V | Z,
        ),
        (
            MULTIPLY,
            LARGEST | MINUS,
            0x4100_0000_0000_0000,
            OVERFLOW,
            0o10,
            0x807f_ffff_ffff_ffff,
            V | Z | N,
        ),
        (
            DIVIDE,
            0x7f80_0000_0000_0000,
            0x3f80_0000_0000_0000,
            OVERFLOW,
            0o10,
            0x0080_0000_0000_0000,
            V,
        ),
        (MULTIPLY, SMALLEST, HALF, UNDERFLOW, 0o12, 0, Z),
        (
            MULTIPLY,
            SMALLEST,
            0x3f80_0000_0000_0000,
            UNDERFLOW,
            0o12,
            0x7f80_0000_0000_0000,
            0,
        ),
        (
            ADD,
            0x00c0_0000_0000_0000,
            SMALLEST | MINUS,
            UNDERFLOW,
            0o12,
            0,
            Z,
        ),
    ] {
        let run = |status| {
            Test::new(&[code], status | DOUBLE | CHOP)
                .accumulators(&[a, b])
                .step()
        };
        let v = codes & V;
        let test = run(trap);
        assert_eq!(test.trap(), Some(fec), "{code:06o}");
        assert_eq!(
            test.result(),
            (bits, trap | DOUBLE | CHOP | ERROR | codes),
            "{code:06o}"
        );
        // The trap is off for this exception.
        let test = run(0);
        assert_eq!(test.trap(), None);
        assert_eq!(test.result(), (0, DOUBLE | CHOP | Z | v));
        assert_eq!((test.cpu.fpp.code, test.cpu.fpp.address), (0, 0));
        // All interrupts are off: only the trap does not come (HB, page 8-9).
        let test = run(trap | DISABLE);
        assert_eq!(test.trap(), None);
        assert_eq!(test.result().0, bits);
        assert_eq!((test.cpu.fpp.code, test.cpu.fpp.address), (fec, CODE));
    }
}

/// HB, page 8-21: the accumulator does not change.
#[test]
fn a_division_by_zero() {
    for (a, b) in [(ONE, 0), (0, 0), (ONE, 0x007f_0000_0000_0000)] {
        let test = Test::new(&[0o174401], V | C).accumulators(&[a, b]).step();
        assert_eq!(test.trap(), Some(4));
        assert_eq!(test.result(), (a, ERROR | V | C));
    }
    let test = Test::new(&[0o174401], 0).accumulators(&[0, ONE]).step();
    assert_eq!(test.result(), (0, Z));
}

/// HB, page 8-10: the operands of the instructions with a number. The register changes
/// by 4 or 10 (octal), and an immediate operand has one word. EFPB, test 50: (PC) and
/// -(PC) also.
#[test]
fn the_operands() {
    let number = 0x4112_3456_789a_bcde;
    let single = number & HIGH;
    for (mode, start, end, indirect) in [
        (0o11, DATA, DATA, false),
        (0o21, DATA, DATA + 8, false),
        (0o31, 0o3000, 0o3002, true),
        (0o41, DATA + 8, DATA, false),
        (0o51, 0o3002, 0o3000, true),
        (0o61, DATA - 0o10, DATA - 0o10, false),
        (0o71, 0o3000 - 0o10, 0o3000 - 0o10, true),
    ] {
        for double in [true, false] {
            // LDF, then STF to 2100
            let mut test =
                Test::new(&[0o172400 | mode, 0o10], if double { DOUBLE } else { 0 }).data(number);
            test.memory.0[0o3000 / 2] = DATA;
            let half = if double || indirect { 0 } else { 4 };
            let start = if mode == 0o41 { start - half } else { start };
            let end = if mode == 0o21 { end - half } else { end };
            let mut test = test.register(1, start).step();
            let expected = if double { number } else { single };
            assert_eq!(test.cpu.fpp.ac[0], expected, "mode {mode:o}");
            assert_eq!(test.cpu.registers()[1], end, "mode {mode:o}");
            // The same operand as a destination.
            test.cpu.start(CODE, 0o340);
            test.cpu.fpp.status = if double { DOUBLE } else { 0 };
            test.cpu.fpp.ac[0] = !number;
            test.cpu.set_register(1, start);
            test.memory.0[usize::from(CODE) / 2] = 0o174000 | mode;
            let test = test.step();
            let expected = if double {
                !number
            } else {
                !number & HIGH | number & !HIGH
            };
            assert_eq!(test.number(DATA), expected, "mode {mode:o}");
        }
    }
    for (spec, bits, next) in [
        (0o27, 0x4080_0000_0000_0000, CODE + 4),
        (0o17, 0x4080_0000_0000_0000, CODE + 2),
        (0o47, 0o172447 << 48, CODE),
    ] {
        let test = Test::new(&[0o172400 | spec, 0o040200], DOUBLE)
            .accumulators(&[!0])
            .step();
        assert_eq!((test.cpu.fpp.ac[0], pc(&test.cpu)), (bits, next));
    }
}

/// HB, page 6-12: MMR1 has the change of the register. The access has an error, and the
/// accumulator does not change.
#[test]
fn an_error_of_an_access() {
    for (code, status, change) in [
        (0o172421, 0, 4),
        (0o172421, DOUBLE, 0o10),
        (0o172441, DOUBLE, -0o10i16),
        (0o177021, LONG, 4),
        (0o177021, 0, 2),
    ] {
        let mut test = Test::new(&[code], status)
            .accumulators(&[ONE])
            .register(1, 0o40100);
        // The relocation is on, and the page 2 is not resident.
        for (address, value) in [
            (0o17_772_300, 0o77406),
            (0o17_772_316, 0o77406),
            (0o17_772_356, 0o7600),
            (0o17_777_572, 1),
        ] {
            test.cpu.access(&mut test.memory, address, Some(value));
        }
        test.cpu.execute(&mut test.memory);
        assert_eq!(
            test.cpu.registers()[1],
            0o40100u16.wrapping_add_signed(change)
        );
        let mut read = |address| test.cpu.access(&mut test.memory, address, None).unwrap();
        // The first byte of MMR1; the trap adds its pushes only in the second one.
        assert_eq!(read(0o17_777_574) & 0o377, (change as u16 & 0o37) << 3 | 1);
        assert_eq!(read(0o17_777_576), CODE);
        assert_eq!(test.cpu.fpp.ac[0], ONE);
        assert_eq!(test.cpu.fpp.status, status);
    }
}

/// HB, page 8-6: a trap for -0 from the memory only. ABS, NEG and TST execute first.
#[test]
fn the_undefined_variable() {
    const FROM_1: u16 = 0o11;
    let minus_zero = MINUS | 0x7f << 48;
    for (code, executes) in [
        (0o172400, false),
        (0o172000, false),
        (0o173000, false),
        (0o171000, false),
        (0o171400, false),
        (0o174400, false),
        (0o173400, false),
        (0o177400, false),
        (0o170500, true),
        (0o170600, true),
        (0o170700, true),
    ] {
        let run = |status, spec| {
            Test::new(&[code | spec], status | C)
                .data(minus_zero)
                .accumulators(&[ONE, minus_zero])
                .register(1, DATA)
                .step()
        };
        let test = run(UNDEFINED, FROM_1);
        assert_eq!(test.trap(), Some(0o14), "{code:06o}");
        assert_eq!(test.cpu.fpp.ac[0], ONE);
        assert_eq!(test.cpu.fpp.status & C != 0, !executes, "{code:06o}");
        let changed = matches!(code, 0o170600 | 0o170700);
        assert_eq!(test.number(DATA), if changed { 0 } else { minus_zero });
        // An accumulator, or no trap: -0 is a zero (DIV has another exception).
        if code != 0o174400 {
            assert_eq!(run(UNDEFINED, 1).trap(), None, "{code:06o}");
            assert_eq!(run(0, FROM_1).trap(), None, "{code:06o}");
        }
    }
    // Another negative number is not an undefined variable.
    let test = Test::new(&[0o172411], UNDEFINED)
        .data(ONE | MINUS)
        .register(1, DATA);
    assert_eq!(test.step().result(), (ONE | MINUS, UNDEFINED | N));
    // LDF keeps it: N and Z.
    let test = Test::new(&[0o172411], 0)
        .data(minus_zero)
        .register(1, DATA)
        .step();
    assert_eq!(test.result(), (minus_zero, N | Z));
}

/// HB, pages 8-19, 8-34, 8-35 and 8-36. MM, page 3-18: only the first word of a number
/// changes.
#[test]
fn clear_test_absolute_and_negate() {
    let number = 0xc123_4567_89ab_cdef;
    let dirty = 0x007f_4567_89ab_cdef;
    for (code, before, after, codes) in [
        (0o170400, number, 0, Z),
        (0o170500, number, number, N),
        (0o170500, dirty, dirty, Z),
        (0o170600, number, number & !MINUS, 0),
        (0o170600, dirty, 0, Z),
        (0o170700, number, number ^ MINUS, 0),
        (0o170700, number ^ MINUS, number, N),
        (0o170700, dirty, 0, Z),
    ] {
        for status in [DOUBLE, 0] {
            let after = if status == DOUBLE {
                after
            } else {
                after & HIGH | before & !HIGH
            };
            let test = Test::new(&[code | 0o11], status | C | V)
                .data(before)
                .register(1, DATA)
                .step();
            assert_eq!(
                (test.number(DATA), test.cpu.fpp.status),
                (after, status | codes),
                "{code:06o}"
            );
            let test = Test::new(&[code], status | C | V)
                .accumulators(&[before])
                .step();
            assert_eq!(test.result(), (after, status | codes), "{code:06o}");
        }
    }
}

/// HB, page 8-23: (FSRC) - (AC). EFPA, test 31: two zeros give an exact zero.
#[test]
fn compare() {
    let dirty = 0x007f_0000_0000_0000;
    for (ac, source, codes, after) in [
        (ONE, HALF, N, ONE),
        (HALF, ONE, 0, HALF),
        (ONE, ONE, Z, ONE),
        (ONE | MINUS, HALF | MINUS, 0, ONE | MINUS),
        (HALF | MINUS, ONE | MINUS, N, HALF | MINUS),
        (ONE | MINUS, ONE, 0, ONE | MINUS),
        (ONE, dirty, N, ONE),
        (ONE | MINUS, dirty, 0, ONE | MINUS),
        (dirty, ONE, 0, dirty),
        (dirty, dirty | MINUS, Z, 0),
        (ONE, ONE + 1, 0, ONE),
    ] {
        let test = Test::new(&[0o173401], DOUBLE | V | C)
            .accumulators(&[ac, source])
            .step();
        assert_eq!(
            test.result(),
            (after, DOUBLE | codes),
            "{ac:016x} {source:016x}"
        );
    }
}

/// HB, pages 8-24 and 8-25: the integer part goes to the accumulator with bit 0 on.
#[test]
fn multiply_and_integerize() {
    let ten = 0x4220_0000_0000_0000;
    // 36.5 * 10 = 365; 0.75 * 10 = 7.5; 1/32 * 10 = 0.3125; 2^56 * 10
    let table = [
        (0x4312_0000_0000_0000, 0x44b6_8000_0000_0000, 0, Z),
        (0x4040_0000_0000_0000, 0x41e0_0000_0000_0000, HALF, 0),
        (
            0xc040_0000_0000_0000,
            0xc1e0_0000_0000_0000,
            HALF | MINUS,
            N,
        ),
        (0x3e00_0000_0000_0000, 0, 0x3fa0_0000_0000_0000, 0),
        (0x5c80_0000_0000_0000, 0x5e20_0000_0000_0000, 0, Z),
        (0, 0, 0, Z),
    ];
    for (ac, integer, fraction, codes) in table {
        for (code, n) in [(0o171405, 0), (0o171505, 1)] {
            let mut test = Test::new(&[code], DOUBLE | V | C);
            test.cpu.fpp.ac[n] = ac;
            test.cpu.fpp.ac[5] = ten;
            let test = test.step();
            assert_eq!(test.cpu.fpp.ac[n], fraction, "{ac:016x}");
            assert_eq!(test.cpu.fpp.status, DOUBLE | codes, "{ac:016x}");
            // For an odd accumulator, only the fractional part stays.
            if n == 0 {
                assert_eq!(test.cpu.fpp.ac[1], integer, "{ac:016x}");
            }
        }
    }
    // The product has 59 bits: the last bits of the fractional part are not exact. The
    // value comes from the same calculation with fractions as RESULTS.
    let factors = [0x4655_5555_5555_555b, 0, 0x40ff_ffff_ffff_fff5];
    let test = Test::new(&[0o171402], DOUBLE).accumulators(&factors).step();
    assert_eq!(test.cpu.fpp.ac[1], 0x46d5_5000_0000_0000);
    assert_eq!(test.cpu.fpp.ac[0], 0x402a_aaaa_aaaa_3800);
    // An overflow: both parts are 0, or the exponent has 400 too little: 10 * 2^127 is
    // 0.625 * 2^131, and 403 becomes 3.
    let run = |status| {
        let test = Test::new(&[0o171402], status | DOUBLE);
        test.accumulators(&[LARGEST, ONE, ten]).step()
    };
    assert_eq!(
        (run(0).result(), run(0).cpu.fpp.ac[1]),
        ((0, DOUBLE | V | Z), 0)
    );
    let test = run(OVERFLOW);
    assert_eq!(test.trap(), Some(0o10));
    assert_eq!(
        (test.cpu.fpp.ac[0], test.cpu.fpp.ac[1]),
        (0, 0x019f_ffff_ffff_ffff)
    );
}

/// HB, pages 8-27 and 8-28. EFPA, test 7: a single result clears the low half.
#[test]
fn the_conversion_of_the_precision() {
    let number = 0x4111_1111_8000_0001;
    // LDCDF F1,F0 and STCDF F1,F0
    for (status, single) in [(CHOP, 0x4111_1111_0000_0000), (0, 0x4111_1112_0000_0000)] {
        let load = Test::new(&[0o177401], status)
            .accumulators(&[!0, number])
            .step();
        assert_eq!(load.cpu.fpp.ac[0], single | !HIGH);
        let store = Test::new(&[0o176100], status | DOUBLE)
            .accumulators(&[!0, number])
            .step();
        assert_eq!(store.cpu.fpp.ac[0], single);
    }
    // LDCFD and STCFD
    let load = Test::new(&[0o177401], DOUBLE)
        .accumulators(&[!0, number])
        .step();
    assert_eq!(load.cpu.fpp.ac[0], number & HIGH);
    let store = Test::new(&[0o176111], 0)
        .accumulators(&[0, number])
        .data(!0)
        .register(1, DATA)
        .step();
    assert_eq!(store.number(DATA), number & HIGH);
    // The round of the largest number is an overflow.
    for (code, status) in [(0o177401, 0), (0o176100, DOUBLE)] {
        let run = |trap| {
            Test::new(&[code], status | trap)
                .accumulators(&[0, LARGEST | MINUS])
                .step()
        };
        assert_eq!(run(0).result(), (0, status | V | Z));
        assert_eq!(run(OVERFLOW).trap(), Some(0o10));
        assert_eq!(run(OVERFLOW).cpu.fpp.ac[0], MINUS);
    }
}

/// HB, page 8-29: a register and an immediate operand are the high word of a long
/// integer.
#[test]
fn load_an_integer() {
    for (status, high, low, bits) in [
        (0, 1u16, 0u16, ONE),
        (0, 0o100000, 0, 0xc800_0000_0000_0000),
        (0, 0, 1, 0),
        (LONG, 0, 1, ONE),
        (LONG, 0o100000, 0, 0xd000_0000_0000_0000),
        (LONG, 0o77777, 0o177777, 0x5000_0000_0000_0000),
        (LONG | CHOP, 0o77777, 0o177777, 0x4fff_ffff_0000_0000),
        (LONG | DOUBLE, 0o77777, 0o177777, 0x4fff_ffff_fe00_0000),
    ] {
        let data = u64::from(high) << 48 | u64::from(low) << 32;
        let test = Test::new(&[0o177011], status)
            .data(data)
            .register(1, DATA)
            .step();
        let codes = if bits == 0 {
            Z
        } else {
            (bits >> 60) as u16 & N
        };
        assert_eq!(test.result(), (bits, status | codes), "{high:o} {low:o}");
    }
    for code in [&[0o177001][..], &[0o177027, 1]] {
        let test = Test::new(code, LONG).register(1, 1).step();
        // 200000 (octal)
        assert_eq!(test.cpu.fpp.ac[0], 0x4880_0000_0000_0000);
    }
}

/// HB, page 8-30: the fraction is lost also in the round mode. The codes go to the PS
/// also.
#[test]
fn store_an_integer() {
    let minus_32768 = 0xc800_0000_0000_0000;
    for (status, bits, value, codes) in [
        (0, 0x40c0_0000_0000_0000, 1, 0),
        (0, 0xc0ff_ffff_0000_0000, -1, N),
        (0, 0x407f_ffff_0000_0000, 0, Z),
        (0, 0x47ff_fe00_0000_0000, 32767, 0),
        (0, 0x4800_0000_0000_0000, 0, Z | C),
        (0, minus_32768, -32768, N),
        (0, minus_32768 + (1 << 40), 0, Z | C),
        (0, 0x7fff_ffff_0000_0000, 0, Z | C),
        (LONG, minus_32768 + (1 << 40), -32769, N),
        (LONG, 0xd000_0000_0000_0000, i32::MIN, N),
        (LONG, 0x5000_0000_0000_0000, 0, Z | C),
        (LONG | DOUBLE, 0x4fff_ffff_fe00_0000, i32::MAX, 0),
    ] {
        let test = Test::new(&[0o175411], status)
            .accumulators(&[bits])
            .data(!0)
            .register(1, DATA)
            .step();
        let high = if status & LONG != 0 {
            value
        } else {
            value << 16 | 0xffff
        };
        assert_eq!((test.number(DATA) >> 32) as u32, high as u32, "{bits:016x}");
        assert_eq!(test.cpu.fpp.status, status | codes, "{bits:016x}");
        assert_eq!(test.cpu.ps(), 0o340 | codes);
        assert_eq!(test.trap(), None);
        let test = Test::new(&[0o175411], status | CONVERSION)
            .accumulators(&[bits])
            .register(1, DATA);
        assert_eq!(test.step().trap(), (codes & C != 0).then_some(6));
    }
    // 65536 as a long integer: a register gets the high word.
    let test = Test::new(&[0o175401], LONG)
        .accumulators(&[0x4880_0000_0000_0000])
        .step();
    assert_eq!(test.cpu.registers()[1], 1);
}

/// HB, pages 8-31 to 8-33.
#[test]
fn the_exponent() {
    let fraction = 0x0055_5555_5555_5555;
    let ac = ONE | fraction | MINUS;
    for (source, trap, exponent, codes) in [
        (0i16, 0, 0o200, N),
        (0o177, 0, 0o377, N),
        (-0o177, 0, 1, N),
        // Bit 7 of the exponent is 0.
        (0o200, OVERFLOW, 0, N | V | Z),
        (0o377, OVERFLOW, 0o177, N | V),
        (0o600, OVERFLOW, 0, N | V | Z),
        (-0o200, UNDERFLOW, 0, N | Z),
        (-0o201, UNDERFLOW, 0o177, N),
    ] {
        let run = |status| {
            Test::new(&[0o176401], status | DOUBLE)
                .accumulators(&[ac])
                .register(1, source as u16)
                .step()
        };
        let bits = MINUS | exponent << 55 | fraction;
        let test = run(trap);
        assert_eq!(test.cpu.fpp.ac[0], bits, "{source:o}");
        assert_eq!(test.cpu.fpp.status & 0o17, codes, "{source:o}");
        let code = match trap {
            OVERFLOW => Some(0o10),
            UNDERFLOW => Some(0o12),
            _ => None,
        };
        assert_eq!(test.trap(), code);
        if trap != 0 {
            assert_eq!(run(0).result(), (0, DOUBLE | Z | codes & V));
        }
    }
    for (bits, value, codes) in [
        (ONE, 1u16, 0),
        (HALF | MINUS, 0, Z),
        (SMALLEST, 0o177601, N),
        (0, 0o177600, N),
    ] {
        let test = Test::new(&[0o175001], V | C).accumulators(&[bits]).step();
        assert_eq!(test.cpu.registers()[1], value);
        assert_eq!((test.cpu.fpp.status, test.cpu.ps()), (codes, 0o340 | codes));
    }
}

/// HB, pages 8-5 to 8-9 and 8-37 to 8-40.
#[test]
fn the_status() {
    // SETD, SETL, SETF, SETI
    for (code, before, after) in [
        (0o170011, 0, DOUBLE),
        (0o170012, 0, LONG),
        (0o170001, 0o147777, 0o147577),
        (0o170002, 0o147777, 0o147677),
    ] {
        assert_eq!(Test::new(&[code], before).step().cpu.fpp.status, after);
    }
    // LDFPS #177777: bits 13 and 12 do not exist, and bit 4 is for the kernel only.
    for (ps, status) in [(0, 0o147777), (0o140000, 0o147757)] {
        let mut test = Test::new(&[0o170127, 0o177777], 0);
        test.cpu.start(CODE, ps);
        assert_eq!(test.step().cpu.fpp.status, status);
    }
    // STFPS R1, CFCC
    let test = Test::new(&[0o170201], DOUBLE | N | C).step();
    assert_eq!(test.cpu.registers()[1], DOUBLE | N | C);
    let test = Test::new(&[0o170000], DOUBLE | N | C).step();
    assert_eq!(test.cpu.ps(), 0o340 | N | C);
    // STST (R1)+ has two words, and STST R1 only the code.
    let run = |code| {
        let mut test = Test::new(&[code], 0).register(1, DATA);
        (test.cpu.fpp.code, test.cpu.fpp.address) = (0o12, 0o1234);
        test.step()
    };
    let test = run(0o170321);
    assert_eq!(test.number(DATA) >> 32, 0o12 << 16 | 0o1234);
    assert_eq!(test.cpu.registers()[1], DATA + 4);
    assert_eq!(run(0o170301).cpu.registers()[1], 0o12);
    // RESET
    assert_eq!(
        Test::new(&[0o5], ERROR | DOUBLE).step().cpu.fpp.status & ERROR,
        0
    );
}

/// HB, page 8-9; MM, section 6.5.3: no accumulators 6 and 7. EFPB, test 42.
#[test]
fn an_illegal_code() {
    for code in [
        0o170006, 0o170010, 0o170020, 0o170077, 0o172406, 0o172007, 0o174006, 0o170407,
    ] {
        let test = Test::new(&[code], N).accumulators(&[ONE]).step();
        assert_eq!(test.trap(), Some(2), "{code:06o}");
        assert_eq!(test.result(), (ONE, ERROR | N));
        assert_eq!(sp(&test.cpu), CODE - 4);
        assert_eq!(word(&test.memory, CODE - 4), CODE + 2);
    }
    // The registers 6 and 7 of the processor are good operands: LDCIF, LDEXP, LDFPS.
    for code in [0o177006, 0o176406, 0o170106] {
        assert_eq!(Test::new(&[code], 0).step().trap(), None, "{code:06o}");
    }
    // The maintenance instructions do nothing.
    for code in [0o170003, 0o170004, 0o170005, 0o170007] {
        let test = Test::new(&[code], N).accumulators(&[ONE]).step();
        assert_eq!((test.trap(), test.result()), (None, (ONE, N)));
    }
}

/// KB11-C manual, table 6-2: the exception comes before a program interrupt, at each
/// priority of the processor.
#[test]
fn the_priority_of_the_trap() {
    let mut test = Test::new(&[0o170020], 0);
    test.cpu
        .access(&mut test.memory, 0o17_777_772, Some(0o100000));
    test.cpu.access(&mut test.memory, 0o17_777_776, Some(0));
    test.cpu.execute(&mut test.memory);
    test.cpu.service(&mut test.memory);
    assert_eq!(test.trap(), Some(2));
    assert_eq!(test.cpu.state(), State::Run);
}
