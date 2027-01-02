//! The floating point processor FP11-C (Handbook, chapter 8). "MM" is the FP11-C
//! Maintenance Manual.
//!
//! - The FP11-C works at the same time as the processor. Here an instruction ends
//!   before the next one starts, and its trap comes directly after it. In a KB11,
//!   the processor can do the next instruction first.
//! - An arithmetic result is the exact result, then chopped or rounded, apart from
//!   the bits that a sum loses ([`Number::add`]).
//! - The maintenance instructions do nothing: there is no model of the data path.

use crate::cpu::{Access, Bus, Cpu, PS_C, PS_N, PS_V, PS_Z};
use crate::exec::Place;
use crate::instructions::Op;
use crate::mmu::Space;

// The status register FPS. Bits 3 to 0 are the condition codes, as in the PS.
const ERROR: u16 = 0o100000;
const DISABLE: u16 = 0o40000;
const TRAP_UNDEFINED: u16 = 0o4000;
const TRAP_UNDERFLOW: u16 = 0o2000;
const TRAP_OVERFLOW: u16 = 0o1000;
const TRAP_CONVERSION: u16 = 0o400;
const DOUBLE: u16 = 0o200;
const LONG: u16 = 0o100;
const CHOP: u16 = 0o40;
const MAINTENANCE: u16 = 0o20;
const CODES: u16 = 0o17;
/// Bits 13 and 12 are not used.
const STATUS: u16 = 0o147777;

// The exception codes FEC.
const ILLEGAL: u16 = 0o2;
const DIVIDE_BY_ZERO: u16 = 0o4;
const CONVERSION: u16 = 0o6;
const OVERFLOW: u16 = 0o10;
const UNDERFLOW: u16 = 0o12;
const UNDEFINED: u16 = 0o14;

/// A number in the D format: the sign, 8 bits of exponent, 55 bits of fraction. A
/// number in the F format is the high half.
const SIGN: u64 = 1 << 63;
const EXPONENT: u64 = 0o377 << 55;
const FRACTION: u64 = (1 << 55) - 1;
/// The first bit of a fraction, which a number does not store.
const HIDDEN: u64 = 1 << 55;
const HIGH: u64 = 0xffff_ffff_0000_0000;
/// The exponent has an excess of 200.
const EXCESS: i32 = 0o200;

/// The state that a program can see.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fpp {
    /// FPS.
    pub status: u16,
    /// FEC and FEA: the code of the last exception, and its instruction.
    pub code: u16,
    pub address: u16,
    /// AC0 to AC5.
    pub ac: [u64; 6],
    /// The address of the instruction that runs.
    instruction: u16,
    /// The trap to 244 waits for the end of the instruction.
    pub trap: bool,
}

/// A number that is not zero: 0.1xxx times 2 to the power `exponent` - 200. Bit 127
/// of the fraction is 1.
#[derive(Clone, Copy)]
struct Number {
    negative: bool,
    exponent: i32,
    fraction: u128,
}

impl Number {
    /// None for a biased exponent of 0: each such number is a zero.
    fn unpack(bits: u64) -> Option<Self> {
        let exponent = (bits & EXPONENT) >> 55;
        (exponent != 0).then(|| Self {
            negative: bits & SIGN != 0,
            exponent: exponent as i32,
            fraction: u128::from(bits & FRACTION | HIDDEN) << 72,
        })
    }

    /// Moves the first 1 of the fraction to bit 127. None for a zero.
    fn normal(negative: bool, exponent: i32, fraction: u128) -> Option<Self> {
        let shift = fraction.leading_zeros();
        (fraction != 0).then(|| Self {
            negative,
            exponent: exponent - shift as i32,
            fraction: fraction << shift,
        })
    }

    /// The fraction gets `bits` bits. The value of the first lost bit is added, if
    /// the mode is not to chop.
    fn round(self, bits: u32, chop: bool) -> Self {
        let last = 1u128 << (128 - bits);
        let kept = self.fraction & !(last - 1);
        if chop || self.fraction & last >> 1 == 0 {
            return Self {
                fraction: kept,
                ..self
            };
        }
        match kept.checked_add(last) {
            Some(fraction) => Self { fraction, ..self },
            None => Self {
                exponent: self.exponent + 1,
                fraction: 1 << 127,
                ..self
            },
        }
    }

    /// The low 8 bits of the exponent only: 400 is lost or added in an overflow or
    /// an underflow.
    fn pack(self) -> u64 {
        u64::from(self.negative) << 63
            | u64::from(self.exponent as u8) << 55
            | (self.fraction >> 72) as u64 & FRACTION
    }

    /// The registers have 59 bits: the fraction and at least 3 guard bits. The smaller
    /// number loses the bits below them. If its exponent is smaller by more than the
    /// precision and 1, all its bits are lost (MM, page 5-5). Thus the result can
    /// differ from the exact one in the last bit (Handbook, page 8-10).
    fn add(self, other: Self, precision: u32) -> Option<Self> {
        let (large, small) = if (self.exponent, self.fraction) >= (other.exponent, other.fraction) {
            (self, other)
        } else {
            (other, self)
        };
        let shift = (large.exponent - small.exponent) as u32;
        let (a, mut b) = ((large.fraction >> 69) as u64, (small.fraction >> 69) as u64);
        b = if shift > precision + 1 { 0 } else { b >> shift };
        let sum = if large.negative == small.negative {
            a + b
        } else {
            a - b
        };
        Self::normal(large.negative, large.exponent + 1, u128::from(sum) << 68)
    }

    fn multiply(self, other: Self) -> Self {
        // Each fraction has 56 bits.
        let product = (self.fraction >> 72) * (other.fraction >> 72);
        Self::normal(
            self.negative != other.negative,
            self.exponent + other.exponent - EXCESS + 16,
            product,
        )
        .expect("both fractions have their first bit")
    }

    fn divide(self, other: Self) -> Self {
        let quotient = (self.fraction >> 1) / (other.fraction >> 72);
        Self::normal(
            self.negative != other.negative,
            self.exponent - other.exponent + EXCESS + 57,
            quotient,
        )
        .expect("the divisor is less than two times the dividend")
    }
}

/// What the instruction does with a result.
#[derive(Clone, Copy)]
struct Packed {
    bits: u64,
    overflow: bool,
}

impl Fpp {
    /// The signal INIT.
    pub(crate) fn init(&mut self) {
        self.status = 0;
        self.trap = false;
    }

    fn on(&self, bit: u16) -> bool {
        self.status & bit != 0
    }

    fn precision(&self) -> u32 {
        if self.on(DOUBLE) { 56 } else { 24 }
    }

    /// Writes an accumulator. In the single precision, the low half does not change.
    fn set(&mut self, n: usize, bits: u64) {
        self.ac[n] = if self.on(DOUBLE) {
            bits
        } else {
            bits & HIGH | self.ac[n] & !HIGH
        };
    }

    /// An accumulator in the present precision.
    fn get(&self, n: usize) -> u64 {
        self.ac[n] & if self.on(DOUBLE) { !0 } else { HIGH }
    }

    /// FER, FEC and FEA change also if the interrupt is disabled (Handbook, page
    /// 8-9).
    fn exception(&mut self, code: u16) {
        self.status |= ERROR;
        (self.code, self.address) = (code, self.instruction);
        self.trap = !self.on(DISABLE);
    }

    /// N and Z from a number, V as given, and C is 0.
    fn set_codes(&mut self, bits: u64, overflow: bool) {
        let n = if bits & SIGN != 0 { PS_N } else { 0 };
        let z = if bits & EXPONENT == 0 { PS_Z } else { 0 };
        let v = if overflow { PS_V } else { 0 };
        self.status = self.status & !CODES | n | z | v;
    }

    /// The number, if its exponent has 8 bits. If not, the result is an exact zero,
    /// or an exception with the low 8 bits of the exponent.
    fn pack(&mut self, number: Option<Number>) -> Packed {
        let Some(number) = number else {
            return Packed {
                bits: 0,
                overflow: false,
            };
        };
        let overflow = number.exponent > 0o377;
        let (enable, code) = if overflow {
            (TRAP_OVERFLOW, OVERFLOW)
        } else if number.exponent <= 0 {
            (TRAP_UNDERFLOW, UNDERFLOW)
        } else {
            return Packed {
                bits: number.pack(),
                overflow,
            };
        };
        let bits = if self.on(enable) {
            self.exception(code);
            number.pack()
        } else {
            0
        };
        Packed { bits, overflow }
    }

    fn round(&mut self, number: Option<Number>) -> Packed {
        let (bits, chop) = (self.precision(), self.on(CHOP));
        self.pack(number.map(|n| n.round(bits, chop)))
    }

    /// The operand is an undefined variable, and there is a trap for it.
    fn undefined(&mut self, bits: u64) -> bool {
        let trap = bits & (SIGN | EXPONENT) == SIGN && self.on(TRAP_UNDEFINED);
        if trap {
            self.exception(UNDEFINED);
        }
        trap
    }

    fn arithmetic(&mut self, op: Op, n: usize, source: u64) {
        let (a, b) = (Number::unpack(self.get(n)), Number::unpack(source));
        let result = match (op, a, b) {
            (Op::Divf, _, None) => return self.exception(DIVIDE_BY_ZERO),
            (Op::Divf, Some(a), Some(b)) => Some(a.divide(b)),
            (Op::Mulf, Some(a), Some(b)) => Some(a.multiply(b)),
            (Op::Divf | Op::Mulf, ..) => None,
            (_, Some(a), Some(b)) => a.add(b, self.precision()),
            (_, a, b) => a.or(b),
        };
        let result = self.round(result);
        self.set(n, result.bits);
        self.set_codes(result.bits, result.overflow);
    }

    /// The integer part of the product goes to the accumulator `n` | 1, then the
    /// fractional part to `n` (Handbook, page 8-24). The product has 59 bits.
    fn modulo(&mut self, n: usize, source: u64) {
        let product = match (Number::unpack(self.get(n)), Number::unpack(source)) {
            (Some(a), Some(b)) => Some(a.multiply(b).round(59, true)),
            _ => None,
        };
        // The number of the bits before the binary point.
        let before = product.map_or(0, |p| p.exponent - EXCESS);
        let integer = product.filter(|_| before > 0).map(|p| Number {
            fraction: p.fraction & !(!0u128).checked_shr(before as u32).unwrap_or(0),
            ..p
        });
        let fraction = if before <= 0 {
            product
        } else {
            product
                .filter(|_| before <= self.precision() as i32)
                .and_then(|p| Number::normal(p.negative, EXCESS, p.fraction << before))
        };
        let bits = self.precision();
        let integer = self.pack(integer.map(|i| i.round(bits, true)));
        let fraction = self.round(fraction);
        self.set(n | 1, integer.bits);
        self.set(n, fraction.bits);
        self.set_codes(fraction.bits, integer.overflow);
    }

    /// (FSRC) - (AC): a number with the exponent 0 is a zero.
    fn compare(&mut self, n: usize, source: u64) {
        let value = |bits: u64| {
            let magnitude = if bits & EXPONENT == 0 {
                0
            } else {
                (bits & !SIGN) as i64
            };
            if bits & SIGN != 0 {
                -magnitude
            } else {
                magnitude
            }
        };
        let (source, ac) = (value(source), value(self.get(n)));
        let codes = match source.cmp(&ac) {
            std::cmp::Ordering::Less => PS_N,
            std::cmp::Ordering::Equal => PS_Z,
            std::cmp::Ordering::Greater => 0,
        };
        // Two zeros: the accumulator gets an exact zero (EFPA, test 31).
        if (source, ac) == (0, 0) {
            self.set(n, 0);
        }
        self.status = self.status & !CODES | codes;
    }

    /// The conversion to the other precision: to the single one if `single`.
    fn convert(&mut self, bits: u64, single: bool) -> Packed {
        let chop = self.on(CHOP);
        let number = Number::unpack(bits);
        self.pack(if single {
            number.map(|n| n.round(24, chop))
        } else {
            number
        })
    }

    /// The integer in the high 16 or in all bits of `word`.
    fn load_integer(&mut self, n: usize, word: u32) {
        let value = if self.on(LONG) {
            word as i32
        } else {
            word as i32 >> 16
        };
        let fraction = u128::from(value.unsigned_abs()) << 96;
        let number = Number::normal(value < 0, EXCESS + 32, fraction);
        let result = self.round(number);
        self.set(n, result.bits);
        self.set_codes(result.bits, false);
    }

    /// The integer in the same form, and C if it has too many bits.
    fn to_integer(&self, n: usize) -> (u32, bool) {
        let Some(number) = Number::unpack(self.get(n)) else {
            return (0, false);
        };
        let size = if self.on(LONG) { 32 } else { 16 };
        let bits = number.exponent - EXCESS;
        if bits <= 0 {
            return (0, false);
        }
        if bits > size {
            return (0, true);
        }
        let magnitude = (number.fraction >> (128 - bits)) as i64;
        let value = if number.negative {
            -magnitude
        } else {
            magnitude
        };
        let limit = 1i64 << (size - 1);
        if value < -limit || value >= limit {
            return (0, true);
        }
        ((value << (32 - size)) as u32, false)
    }

    /// LDEXP. An exponent that does not fit keeps its low 7 bits (Handbook, page
    /// 8-31).
    fn load_exponent(&mut self, n: usize, source: u16) {
        let exponent = i32::from(source as i16);
        let old = self.get(n) & !EXPONENT;
        let new = |e: i32| old | (e as u64) << 55;
        let (enable, code) = match exponent {
            ..=-0o200 => (TRAP_UNDERFLOW, UNDERFLOW),
            0o200.. => (TRAP_OVERFLOW, OVERFLOW),
            _ => {
                let bits = new(exponent + EXCESS);
                self.set(n, bits);
                return self.set_codes(bits, false);
            }
        };
        let bits = if self.on(enable) {
            self.exception(code);
            new(exponent & 0o177)
        } else {
            0
        };
        self.set(n, bits);
        self.set_codes(bits, code == OVERFLOW);
    }

    // ---- Software JIT hooks --------------------------------------------------------

    /// `(double_precision, long_integer)` mode bits from FPS.
    #[inline]
    pub fn jit_modes(&self) -> (bool, bool) {
        (self.on(DOUBLE), self.on(LONG))
    }

    /// Execute `SETF`, `SETD`, `SETI`, or `SETL`.
    #[inline]
    pub fn jit_set_mode(&mut self, op: Op) {
        match op {
            Op::Setf => self.status &= !DOUBLE,
            Op::Setd => self.status |= DOUBLE,
            Op::Seti => self.status &= !LONG,
            Op::Setl => self.status |= LONG,
            _ => unreachable!(),
        }
    }

    /// Read accumulator `n` masked to current precision (`STF`/`STD`).
    #[inline]
    pub fn jit_get_ac(&self, n: usize) -> u64 {
        self.get(n)
    }

    /// Copy accumulator `src` into accumulator `dst` in current precision (`STF`/`STD` to AC).
    #[inline]
    pub fn jit_stf_reg(&mut self, src: usize, dst: usize) {
        let bits = self.get(src);
        self.set(dst, bits);
    }

    /// Write all 64 bits of accumulator `n` (`STCFD` to register, EFPA test 7).
    #[inline]
    pub fn jit_set_ac_raw(&mut self, n: usize, bits: u64) {
        self.ac[n] = bits;
    }

    /// Set FPS condition codes after `CLRF`/`CLRD`.
    #[inline]
    pub fn jit_clrf_codes(&mut self) {
        self.set_codes(0, false);
    }

    /// Execute `CLRF`/`ABSF`/`NEGF` on accumulator `n`.
    pub fn jit_single_reg(&mut self, op: Op, n: usize, pc: u16) {
        self.instruction = pc;
        let old = self.get(n);
        let new = match op {
            Op::Clrf => 0,
            Op::Absf if old & EXPONENT == 0 => 0,
            Op::Absf => old & !SIGN,
            Op::Negf if old & EXPONENT == 0 => 0,
            Op::Negf => old ^ SIGN,
            _ => unreachable!(),
        };
        self.set(n, new);
        self.set_codes(new, false);
    }

    /// Execute `ABSF`/`NEGF` on a memory operand given its first word `old_w0`.
    /// Returns `(new_w0, write_zero_all_words, trap)`.
    pub fn jit_single_mem(&mut self, op: Op, pc: u16, old_w0: u16) -> (u16, bool, bool) {
        self.instruction = pc;
        let old = u64::from(old_w0) << 48;
        let zero = old & EXPONENT == 0;
        let new = if zero {
            0
        } else if op == Op::Absf {
            old & !SIGN
        } else {
            old ^ SIGN
        };
        self.set_codes(new, false);
        self.undefined(old);
        ((new >> 48) as u16, zero, self.trap)
    }

    /// Execute `TSTF`/`TSTD` given the first word (shifted to top 16 bits) or AC bits.
    /// Returns `self.trap`.
    pub fn jit_tstf(&mut self, pc: u16, bits: u64, memory: bool) -> bool {
        self.instruction = pc;
        self.set_codes(bits, false);
        if memory {
            self.undefined(bits);
        }
        self.trap
    }

    /// Execute `LDF`, `LDCDF`, `CMPF`, `MODF`, `ADDF`, `SUBF`, `MULF`, or `DIVF`.
    /// Returns `self.trap`.
    pub fn jit_alu(&mut self, op: Op, n: usize, pc: u16, source: u64, memory: bool) -> bool {
        self.instruction = pc;
        if memory && self.undefined(source) {
            return self.trap;
        }
        match op {
            Op::Ldf => {
                self.set(n, source);
                self.set_codes(source, false);
            }
            Op::Ldcdf => {
                let to_single = !self.on(DOUBLE);
                let result = self.convert(source, to_single);
                self.set(n, result.bits);
                self.set_codes(result.bits, result.overflow);
            }
            Op::Cmpf => self.compare(n, source),
            Op::Modf => self.modulo(n, source),
            Op::Subf => self.arithmetic(op, n, source ^ SIGN),
            Op::Addf | Op::Mulf | Op::Divf => self.arithmetic(op, n, source),
            _ => unreachable!(),
        }
        self.trap
    }

    /// Execute `STCFD` conversion from accumulator `n`; returns `(bits, trap)`.
    pub fn jit_stcfd(&mut self, n: usize, pc: u16) -> (u64, bool) {
        self.instruction = pc;
        let result = self.convert(self.get(n), self.on(DOUBLE));
        self.set_codes(result.bits, result.overflow);
        (result.bits, self.trap)
    }

    /// Execute `LDCIF` from integer `value` (high 16 bits for short, all 32 for long).
    pub fn jit_ldcif(&mut self, n: usize, pc: u16, value: u32) {
        self.instruction = pc;
        self.load_integer(n, value);
    }

    /// Execute `STCFI` from accumulator `n`. Returns `(value, cc, trap)`.
    pub fn jit_stcfi(&mut self, n: usize, pc: u16) -> (u32, u16, bool) {
        self.instruction = pc;
        let (value, error) = self.to_integer(n);
        let n_bit = if (value as i32) < 0 { PS_N } else { 0 };
        let z_bit = if value == 0 { PS_Z } else { 0 };
        let c_bit = if error { PS_C } else { 0 };
        let cc = n_bit | z_bit | c_bit;
        self.status = self.status & !CODES | cc;
        if error && self.on(TRAP_CONVERSION) {
            self.exception(CONVERSION);
        }
        (value, cc, self.trap)
    }

    /// Execute `LDEXP` on accumulator `n`. Returns `self.trap`.
    pub fn jit_ldexp(&mut self, n: usize, pc: u16, source: u16) -> bool {
        self.instruction = pc;
        self.load_exponent(n, source);
        self.trap
    }

    /// Execute `STEXP` on accumulator `n`. Returns `(exponent_u16, cc)`.
    pub fn jit_stexp(&mut self, n: usize) -> (u16, u16) {
        let exponent = ((self.ac[n] & EXPONENT) >> 55) as i32 - EXCESS;
        let n_bit = if exponent < 0 { PS_N } else { 0 };
        let z_bit = if exponent == 0 { PS_Z } else { 0 };
        let cc = n_bit | z_bit;
        self.status = self.status & !CODES | cc;
        (exponent as u16, cc)
    }
}

/// The number of the words of an operand. An immediate operand has one word, and
/// so have (PC) and -(PC) (EFPB, test 50).
fn words_of(word: u16, double: bool) -> u16 {
    match (word & 0o77, double) {
        (0o17 | 0o27 | 0o47, _) => 1,
        (_, true) => 4,
        (_, false) => 2,
    }
}

impl Cpu {
    // ---- The operands --------------------------------------------------------------

    /// The place of a floating point operand of `bytes` bytes. In the mode 0, the
    /// register is an accumulator. An immediate operand has one word (Handbook, page
    /// 8-10).
    fn floating_place(&mut self, bus: &mut impl Bus, spec: u16, bytes: i8) -> Access<Place> {
        let step = if spec & 7 == 7 { 2 } else { bytes };
        self.place_of(bus, spec, step, Space::Destination)
    }

    /// The first `words` words, left justified.
    fn read_floating(&mut self, bus: &mut impl Bus, place: Place, words: u16) -> Access<u64> {
        match place {
            Place::Register(n) => Ok(self.fpp.ac[n] & if words == 4 { !0 } else { HIGH }),
            Place::Memory { address, space, .. } => {
                let mut bits = 0;
                for k in 0..words {
                    let word = self.read(bus, space, address.wrapping_add(2 * k))?;
                    bits |= u64::from(word) << (48 - 16 * k);
                }
                Ok(bits)
            }
        }
    }

    fn write_floating(
        &mut self,
        bus: &mut impl Bus,
        place: Place,
        words: u16,
        bits: u64,
    ) -> Access<()> {
        match place {
            Place::Register(n) => {
                self.fpp.ac[n] = if words == 4 {
                    bits
                } else {
                    bits & HIGH | self.fpp.ac[n] & !HIGH
                };
            }
            Place::Memory {
                address,
                space,
                stack,
            } => {
                if stack {
                    self.check_stack(address)?;
                }
                for k in 0..words {
                    let word = (bits >> (48 - 16 * k)) as u16;
                    self.write(bus, space, address.wrapping_add(2 * k), word)?;
                }
            }
        }
        Ok(())
    }

    fn floating_source(&mut self, bus: &mut impl Bus, word: u16, double: bool) -> Access<u64> {
        let place = self.floating_place(bus, word, if double { 8 } else { 4 })?;
        self.read_floating(bus, place, words_of(word, double))
    }

    fn floating_store(
        &mut self,
        bus: &mut impl Bus,
        word: u16,
        double: bool,
        bits: u64,
    ) -> Access<()> {
        let place = self.floating_place(bus, word, if double { 8 } else { 4 })?;
        self.write_floating(bus, place, words_of(word, double), bits)
    }

    /// The place of an integer of one or two words, and if it has two words: a
    /// register and an immediate operand have the high word only.
    fn integer_place(
        &mut self,
        bus: &mut impl Bus,
        word: u16,
        long: bool,
    ) -> Access<(Place, bool)> {
        let place = self.floating_place(bus, word, if long { 4 } else { 2 })?;
        let two = long
            && matches!(place, Place::Memory { .. })
            && !matches!(word & 0o77, 0o17 | 0o27 | 0o47);
        Ok((place, two))
    }

    fn store_integer(
        &mut self,
        bus: &mut impl Bus,
        word: u16,
        long: bool,
        value: u32,
    ) -> Access<()> {
        match self.integer_place(bus, word, long)? {
            (Place::Register(n), _) => self.r[n] = (value >> 16) as u16,
            (place, two) => {
                self.write_floating(bus, place, 1 + u16::from(two), u64::from(value) << 32)?;
            }
        }
        Ok(())
    }

    /// CLR, ABS and NEG. ABS and NEG read the first word, and write only it if the
    /// number is not zero (MM, page 3-18). Their trap for an undefined variable comes
    /// after the execution (Handbook, page 8-19).
    fn floating_single(
        &mut self,
        bus: &mut impl Bus,
        word: u16,
        double: bool,
        f: impl FnOnce(u64) -> u64,
    ) -> Access<()> {
        let place = self.floating_place(bus, word, if double { 8 } else { 4 })?;
        let old = match place {
            Place::Register(n) => self.fpp.get(n),
            Place::Memory {
                address,
                space,
                stack,
            } => {
                if stack {
                    self.check_stack(address)?;
                }
                u64::from(self.read_to_change::<false>(bus, space, address)?) << 48
            }
        };
        let zero = old & EXPONENT == 0;
        let new = if zero { 0 } else { f(old) };
        let words = match place {
            Place::Memory { .. } if !zero => 1,
            _ => words_of(word, double),
        };
        self.write_floating(bus, place, words, new)?;
        self.fpp.set_codes(new, false);
        if matches!(place, Place::Memory { .. }) {
            self.fpp.undefined(old);
        }
        Ok(())
    }

    // ---- The instructions ----------------------------------------------------------

    /// An instruction with bits 15 to 12 on.
    pub(crate) fn floating(&mut self, bus: &mut impl Bus, op: Op, word: u16) -> Access<()> {
        self.fpp.instruction = self.r[7].wrapping_sub(2);
        let double = self.fpp.on(DOUBLE);
        let long = self.fpp.on(LONG);
        let n = usize::from(word >> 6 & 3);
        let memory = word & 0o70 != 0;
        // There are no accumulators 6 and 7 (MM, section 6.5.3).
        let floating_operand = !matches!(
            op,
            Op::Ldfps | Op::Stfps | Op::Stst | Op::Stexp | Op::Stcfi | Op::Ldexp | Op::Ldcif
        );
        if word >= 0o170400 && floating_operand && !memory && word & 7 >= 6 {
            self.fpp.exception(ILLEGAL);
            return Ok(());
        }
        match op {
            Op::Cfcc => self.set_cc(self.fpp.status & CODES),
            Op::Setf => self.fpp.status &= !DOUBLE,
            Op::Setd => self.fpp.status |= DOUBLE,
            Op::Seti => self.fpp.status &= !LONG,
            Op::Setl => self.fpp.status |= LONG,
            Op::Ldfps => {
                let user = if self.kernel() { 0 } else { MAINTENANCE };
                self.fpp.status = self.destination::<false>(bus, word)? & STATUS & !user;
            }
            Op::Stfps => {
                let place = self.place::<false>(bus, word, Space::Destination)?;
                self.store::<false>(bus, place, self.fpp.status)?;
            }
            Op::Stst => {
                let both = u32::from(self.fpp.code) << 16 | u32::from(self.fpp.address);
                self.store_integer(bus, word, true, both)?;
            }
            Op::Clrf => {
                self.floating_store(bus, word, double, 0)?;
                self.fpp.set_codes(0, false);
            }
            Op::Tstf => {
                // The first word is sufficient (MM, page 3-18).
                let place = self.floating_place(bus, word, if double { 8 } else { 4 })?;
                let bits = self.read_floating(bus, place, 1)?;
                self.fpp.set_codes(bits, false);
                if memory {
                    self.fpp.undefined(bits);
                }
            }
            Op::Absf => self.floating_single(bus, word, double, |bits| bits & !SIGN)?,
            Op::Negf => self.floating_single(bus, word, double, |bits| bits ^ SIGN)?,
            Op::Ldf
            | Op::Addf
            | Op::Subf
            | Op::Mulf
            | Op::Divf
            | Op::Modf
            | Op::Cmpf
            | Op::Ldcdf => {
                let double = double != (op == Op::Ldcdf);
                let source = self.floating_source(bus, word, double)?;
                if memory && self.fpp.undefined(source) {
                    return Ok(());
                }
                match op {
                    Op::Ldf => {
                        self.fpp.set(n, source);
                        self.fpp.set_codes(source, false);
                    }
                    Op::Ldcdf => {
                        let result = self.fpp.convert(source, double);
                        self.fpp.set(n, result.bits);
                        self.fpp.set_codes(result.bits, result.overflow);
                    }
                    Op::Cmpf => self.fpp.compare(n, source),
                    Op::Modf => self.fpp.modulo(n, source),
                    Op::Subf => self.fpp.arithmetic(op, n, source ^ SIGN),
                    _ => self.fpp.arithmetic(op, n, source),
                }
            }
            Op::Stf => self.floating_store(bus, word, double, self.fpp.get(n))?,
            Op::Stcfd => {
                let place = self.floating_place(bus, word, if double { 4 } else { 8 })?;
                let words = words_of(word, !double);
                let result = self.fpp.convert(self.fpp.get(n), double);
                match place {
                    // Also the low half of a single result, which is 0 (EFPA, test 7).
                    Place::Register(n) => self.fpp.ac[n] = result.bits,
                    _ => self.write_floating(bus, place, words, result.bits)?,
                }
                self.fpp.set_codes(result.bits, result.overflow);
            }
            Op::Ldexp => {
                let source = self.destination::<false>(bus, word)?;
                self.fpp.load_exponent(n, source);
            }
            Op::Stexp => {
                let exponent = ((self.fpp.ac[n] & EXPONENT) >> 55) as i32 - EXCESS;
                let place = self.place::<false>(bus, word, Space::Destination)?;
                self.integer_codes(exponent, false);
                self.store::<false>(bus, place, exponent as u16)?;
            }
            Op::Ldcif => {
                let value = match self.integer_place(bus, word, long)? {
                    (Place::Register(n), _) => u32::from(self.r[n]) << 16,
                    (place, two) => {
                        (self.read_floating(bus, place, 1 + u16::from(two))? >> 32) as u32
                    }
                };
                self.fpp.load_integer(n, value);
            }
            Op::Stcfi => {
                let (value, error) = self.fpp.to_integer(n);
                self.integer_codes(value as i32, error);
                self.store_integer(bus, word, long, value)?;
                if error && self.fpp.on(TRAP_CONVERSION) {
                    self.fpp.exception(CONVERSION);
                }
            }
            // The maintenance instructions.
            Op::Ldub | Op::Msn | Op::Stao | Op::Stqo => {}
            _ => self.fpp.exception(ILLEGAL),
        }
        Ok(())
    }

    /// STEXP and STCFI also change the codes of the processor, before the store: the PS
    /// as the destination gets the value.
    fn integer_codes(&mut self, value: i32, carry: bool) {
        let n = if value < 0 { PS_N } else { 0 };
        let z = if value == 0 { PS_Z } else { 0 };
        let codes = n | z | if carry { PS_C } else { 0 };
        self.fpp.status = self.fpp.status & !CODES | codes;
        self.set_cc(codes);
    }
}
