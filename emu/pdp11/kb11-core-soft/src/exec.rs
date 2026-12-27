//! The instructions (Handbook, chapter 4).

use crate::cpu::{
    Abort, Access, Bus, Cpu, PC, PS_C, PS_N, PS_T, PS_V, PS_Z, SP, State, VECTOR_ERROR,
};
use crate::instructions::{Op, decode};
use crate::mmu::Space;

const VECTOR_RESERVED: u16 = 0o10;
const VECTOR_BPT: u16 = 0o14;
const VECTOR_IOT: u16 = 0o20;
const VECTOR_EMT: u16 = 0o30;
const VECTOR_TRAP: u16 = 0o34;

/// The place of an operand.
#[derive(Clone, Copy)]
pub(crate) enum Place {
    Register(usize),
    Memory {
        address: u16,
        space: Space,
        /// R6 gives the address: a write is a push onto the stack.
        stack: bool,
    },
}

/// The size of an operand. The const parameter `B` of the functions below
/// says "byte".
const fn sign<const B: bool>() -> u16 {
    if B { 0o200 } else { 0o100000 }
}

const fn mask<const B: bool>() -> u16 {
    if B { 0o377 } else { 0o177777 }
}

/// N and Z of a result.
fn nz<const B: bool>(value: u16) -> u16 {
    let n = if value & sign::<B>() != 0 { PS_N } else { 0 };
    let z = if value & mask::<B>() == 0 { PS_Z } else { 0 };
    n | z
}

fn flag(condition: bool, bit: u16) -> u16 {
    if condition { bit } else { 0 }
}

/// The offset of a branch, in bytes.
fn offset(word: u16) -> u16 {
    (i16::from(word as u8 as i8) as u16) << 1
}

impl Cpu {
    // ---- Operands ------------------------------------------------------------------

    fn step_register(&mut self, n: usize, step: i8) {
        self.r[n] = self.r[n].wrapping_add_signed(step.into());
        self.mmu.changed(n, step);
    }

    /// The address of an operand in the modes 1 to 7. A register changes also if
    /// the access that follows has an error (Table B, items 29 and 30).
    /// `step` is the change of a register in the modes 2 and 4.
    fn address(&mut self, bus: &mut impl Bus, spec: u16, step: i8) -> Access<u16> {
        let n = usize::from(spec & 7);
        // An absolute address is in the I space (Handbook, page 6-6).
        let words = if n == PC { Space::I } else { Space::D };
        Ok(match spec >> 3 & 7 {
            1 => self.r[n],
            2 => {
                let address = self.r[n];
                self.step_register(n, step);
                address
            }
            3 => {
                let address = self.r[n];
                self.step_register(n, 2);
                self.read(bus, words, address)?
            }
            4 => {
                self.step_register(n, -step);
                self.r[n]
            }
            5 => {
                self.step_register(n, -2);
                self.read(bus, words, self.r[n])?
            }
            mode => {
                let index = self.fetch(bus)?;
                let address = self.r[n].wrapping_add(index);
                if mode == 6 {
                    address
                } else {
                    self.read(bus, Space::D, address)?
                }
            }
        })
    }

    /// `spec` can have other bits above the 6 bits of the operand. `space` is that
    /// of the operand, if it is not an immediate one.
    pub(crate) fn place<const B: bool>(
        &mut self,
        bus: &mut impl Bus,
        spec: u16,
        space: Space,
    ) -> Access<Place> {
        let step = if B && spec & 7 < 6 { 1 } else { 2 };
        self.place_of(bus, spec, step, space)
    }

    pub(crate) fn place_of(
        &mut self,
        bus: &mut impl Bus,
        spec: u16,
        step: i8,
        space: Space,
    ) -> Access<Place> {
        if spec & 0o70 == 0 {
            return Ok(Place::Register(usize::from(spec & 7)));
        }
        let address = self.address(bus, spec, step)?;
        Ok(Place::Memory {
            address,
            space: match spec & 0o77 {
                0o17 | 0o27 | 0o47 if matches!(space, Space::D | Space::Destination) => Space::I,
                _ => space,
            },
            stack: matches!(spec & 0o77, 0o16 | 0o26 | 0o46),
        })
    }

    fn load<const B: bool>(&mut self, bus: &mut impl Bus, place: Place) -> Access<u16> {
        match place {
            Place::Register(n) => Ok(self.r[n] & mask::<B>()),
            Place::Memory { address, space, .. } if B => self.read_byte(bus, space, address),
            Place::Memory { address, space, .. } => self.read(bus, space, address),
        }
    }

    /// Reads an operand that the instruction changes.
    fn load_to_change<const B: bool>(&mut self, bus: &mut impl Bus, place: Place) -> Access<u16> {
        match place {
            Place::Register(_) => self.load::<B>(bus, place),
            Place::Memory {
                address,
                space,
                stack,
            } => {
                // The stack limit comes before the memory management (EKBE, test
                // 122).
                if stack {
                    self.check_stack(address)?;
                }
                self.read_to_change::<B>(bus, space, address)
            }
        }
    }

    /// A byte goes to the low half of a register. The high half does not change.
    pub(crate) fn store<const B: bool>(
        &mut self,
        bus: &mut impl Bus,
        place: Place,
        value: u16,
    ) -> Access<()> {
        match place {
            Place::Register(n) => {
                self.r[n] = self.r[n] & !mask::<B>() | value & mask::<B>();
                Ok(())
            }
            Place::Memory {
                address,
                space,
                stack,
            } => {
                if stack {
                    self.check_stack(address)?;
                }
                if B {
                    self.write_byte(bus, space, address, value)
                } else {
                    self.write(bus, space, address, value)
                }
            }
        }
    }

    fn source<const B: bool>(&mut self, bus: &mut impl Bus, spec: u16) -> Access<u16> {
        let place = self.place::<B>(bus, spec, Space::D)?;
        self.load::<B>(bus, place)
    }

    /// An operand that the instruction only reads, from the destination field.
    pub(crate) fn destination<const B: bool>(
        &mut self,
        bus: &mut impl Bus,
        spec: u16,
    ) -> Access<u16> {
        let place = self.place::<B>(bus, spec, Space::Destination)?;
        self.load::<B>(bus, place)
    }

    // ---- The forms of the instructions ---------------------------------------------

    /// destination = f(destination); f also gives the condition codes.
    fn single<const B: bool>(
        &mut self,
        bus: &mut impl Bus,
        word: u16,
        f: impl FnOnce(u16, u16) -> (u16, u16),
    ) -> Access<()> {
        let place = self.place::<B>(bus, word, Space::Destination)?;
        let old = self.load_to_change::<B>(bus, place)?;
        let (value, cc) = f(old, self.ps & PS_C);
        self.set_cc(cc);
        self.store::<B>(bus, place, value)
    }

    /// destination = f(source, destination).
    fn double<const B: bool>(
        &mut self,
        bus: &mut impl Bus,
        word: u16,
        f: impl FnOnce(u16, u16, u16) -> (u16, u16),
    ) -> Access<()> {
        // Table B, item 1: a register as the source has its value before the
        // destination changes it.
        let source = self.source::<B>(bus, word >> 6)?;
        let place = self.place::<B>(bus, word, Space::Destination)?;
        let old = self.load_to_change::<B>(bus, place)?;
        let (value, cc) = f(source, old, self.ps & PS_C);
        self.set_cc(cc);
        self.store::<B>(bus, place, value)
    }

    fn mov<const B: bool>(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        let value = self.source::<B>(bus, word >> 6)?;
        let place = self.place::<B>(bus, word, Space::Destination)?;
        self.set_cc(nz::<B>(value) | self.ps & PS_C);
        match place {
            // MOVB extends the sign in a register.
            Place::Register(n) if B => self.r[n] = i16::from(value as u8 as i8) as u16,
            _ => self.store::<B>(bus, place, value)?,
        }
        Ok(())
    }

    fn cmp<const B: bool>(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        let source = self.source::<B>(bus, word >> 6)?;
        let destination = self.destination::<B>(bus, word)?;
        let result = source.wrapping_sub(destination) & mask::<B>();
        let v = (source ^ destination) & (source ^ result) & sign::<B>() != 0;
        self.set_cc(nz::<B>(result) | flag(v, PS_V) | flag(source < destination, PS_C));
        Ok(())
    }

    fn bit<const B: bool>(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        let source = self.source::<B>(bus, word >> 6)?;
        let destination = self.destination::<B>(bus, word)?;
        self.set_cc(nz::<B>(source & destination) | self.ps & PS_C);
        Ok(())
    }

    fn shift<const B: bool>(
        &mut self,
        bus: &mut impl Bus,
        word: u16,
        f: impl FnOnce(u16, u16) -> (u16, bool),
    ) -> Access<()> {
        self.single::<B>(bus, word, |d, c| {
            let (value, carry) = f(d, c);
            let value = value & mask::<B>();
            let cc = nz::<B>(value) | flag(carry, PS_C);
            // V is the exclusive OR of N and C.
            (value, cc | flag((cc & PS_N != 0) != carry, PS_V))
        })
    }

    fn branch(&mut self, word: u16, condition: bool) {
        if condition {
            self.r[PC] = self.r[PC].wrapping_add(offset(word));
        }
    }

    fn jump_address(&mut self, bus: &mut impl Bus, word: u16) -> Access<u16> {
        if word & 0o70 == 0 {
            // Table B, item 5.
            return Err(Abort::Trap(VECTOR_ERROR));
        }
        self.address(bus, word, 2)
    }

    // ---- The multiply group ----------------------------------------------------------

    fn mul(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        let source = self.destination::<false>(bus, word)? as i16;
        let n = usize::from(word >> 6 & 7);
        let product = i32::from(self.r[n] as i16) * i32::from(source);
        self.r[n] = (product >> 16) as u16;
        self.r[n | 1] = product as u16;
        let c = i16::try_from(product).is_err();
        self.set_cc(flag(product < 0, PS_N) | flag(product == 0, PS_Z) | flag(c, PS_C));
        Ok(())
    }

    fn div(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        let divisor = i64::from(self.destination::<false>(bus, word)? as i16);
        let n = usize::from(word >> 6 & 7);
        let dividend = i64::from((u32::from(self.r[n]) << 16 | u32::from(self.r[n | 1])) as i32);
        if divisor == 0 {
            // TM, page II-1-27.
            self.set_cc(PS_Z | PS_V | PS_C);
            return Ok(());
        }
        let quotient = dividend / divisor;
        let Ok(quotient) = i16::try_from(quotient) else {
            // The registers do not change. EKBB, test 14: only V is on. A KB11
            // leaves the complement of a negative dividend in the registers, and
            // sets N and Z for 100000 000000; this processor does not.
            self.set_cc(PS_V);
            return Ok(());
        };
        self.r[n] = quotient as u16;
        self.r[n | 1] = (dividend % divisor) as u16;
        self.set_cc(nz::<false>(quotient as u16));
        Ok(())
    }

    /// Shifts by the low 6 bits of `count`, a number from -32 to 31. The value
    /// has `BITS` bits. Returns the result and C and V.
    fn arithmetic_shift<const BITS: u32>(value: i64, count: u16) -> (i64, u16) {
        let count = i32::from((count << 10) as i16 >> 10);
        if count == 0 {
            return (value, 0);
        }
        if count < 0 {
            let right = count.unsigned_abs();
            return (value >> right, flag(value >> (right - 1) & 1 != 0, PS_C));
        }
        let wide = i128::from(value) << count;
        let result = (wide << (128 - BITS) >> (128 - BITS)) as i64;
        // V: the sign changed at any time during the shift.
        let changed = i128::from(result) != wide;
        (
            result,
            flag(wide >> BITS & 1 != 0, PS_C) | flag(changed, PS_V),
        )
    }

    fn ash(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        let count = self.destination::<false>(bus, word)?;
        let n = usize::from(word >> 6 & 7);
        let (result, cc) = Self::arithmetic_shift::<16>(i64::from(self.r[n] as i16), count);
        self.r[n] = result as u16;
        self.set_cc(nz::<false>(result as u16) | cc);
        Ok(())
    }

    fn ashc(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        let count = self.destination::<false>(bus, word)?;
        let n = usize::from(word >> 6 & 7);
        let value = (u32::from(self.r[n]) << 16 | u32::from(self.r[n | 1])) as i32;
        let (result, cc) = Self::arithmetic_shift::<32>(i64::from(value), count);
        self.r[n] = (result >> 16) as u16;
        self.r[n | 1] = result as u16;
        self.set_cc(flag(result < 0, PS_N) | flag(result == 0, PS_Z) | cc);
        Ok(())
    }

    // ---- The previous address space ----------------------------------------------------

    fn move_from_previous(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        // MFPI of a user from the user reads the D space: a program cannot read
        // a page that it can only execute (TM, page IV-3-5).
        let space = if word & 0o100000 != 0 || self.ps >> 12 == 0o17 {
            Space::PreviousD
        } else {
            Space::PreviousI
        };
        let value = match self.place::<false>(bus, word, space)? {
            Place::Register(SP) => *self.previous_sp(),
            place => self.load::<false>(bus, place)?,
        };
        self.set_cc(nz::<false>(value) | self.ps & PS_C);
        self.push(bus, value)
    }

    fn move_to_previous(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        let value = self.pop(bus)?;
        self.set_cc(nz::<false>(value) | self.ps & PS_C);
        let space = if word & 0o100000 != 0 {
            Space::PreviousD
        } else {
            Space::PreviousI
        };
        match self.place::<false>(bus, word, space)? {
            Place::Register(SP) => *self.previous_sp() = value,
            Place::Register(n) => self.r[n] = value,
            Place::Memory { address, .. } => self.write(bus, space, address, value)?,
        }
        Ok(())
    }

    /// The SP changes after both words are read.
    fn return_from_trap(&mut self, bus: &mut impl Bus) -> Access<()> {
        let sp = self.r[SP];
        let pc = self.read(bus, Space::D, sp)?;
        let ps = self.read(bus, Space::D, sp.wrapping_add(2))?;
        self.r[SP] = sp.wrapping_add(4);
        self.r[PC] = pc;
        self.return_ps(ps);
        Ok(())
    }

    // ---- The dispatch ----------------------------------------------------------------

    pub(crate) fn instruction(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        let (c, v, z, n) = (
            self.ps & PS_C != 0,
            self.ps & PS_V != 0,
            self.ps & PS_Z != 0,
            self.ps & PS_N != 0,
        );
        let op = decode(word);
        match op {
            Op::Mov => self.mov::<false>(bus, word)?,
            Op::Movb => self.mov::<true>(bus, word)?,
            Op::Cmp => self.cmp::<false>(bus, word)?,
            Op::Cmpb => self.cmp::<true>(bus, word)?,
            Op::Bit => self.bit::<false>(bus, word)?,
            Op::Bitb => self.bit::<true>(bus, word)?,
            Op::Bic => {
                self.double::<false>(bus, word, |s, d, c| (d & !s, nz::<false>(d & !s) | c))?
            }
            Op::Bicb => {
                self.double::<true>(bus, word, |s, d, c| (d & !s, nz::<true>(d & !s) | c))?
            }
            Op::Bis => {
                self.double::<false>(bus, word, |s, d, c| (d | s, nz::<false>(d | s) | c))?
            }
            Op::Bisb => self.double::<true>(bus, word, |s, d, c| (d | s, nz::<true>(d | s) | c))?,
            Op::Add => self.double::<false>(bus, word, |s, d, _| {
                let (sum, carry) = d.overflowing_add(s);
                let v = !(s ^ d) & (s ^ sum) & 0o100000 != 0;
                (sum, nz::<false>(sum) | flag(v, PS_V) | flag(carry, PS_C))
            })?,
            Op::Sub => self.double::<false>(bus, word, |s, d, _| {
                let (difference, borrow) = d.overflowing_sub(s);
                let v = (s ^ d) & (d ^ difference) & 0o100000 != 0;
                (
                    difference,
                    nz::<false>(difference) | flag(v, PS_V) | flag(borrow, PS_C),
                )
            })?,
            Op::Clr => self.single::<false>(bus, word, |_, _| (0, PS_Z))?,
            Op::Clrb => self.single::<true>(bus, word, |_, _| (0, PS_Z))?,
            Op::Com => self.single::<false>(bus, word, |d, _| (!d, nz::<false>(!d) | PS_C))?,
            Op::Comb => self.single::<true>(bus, word, |d, _| (!d, nz::<true>(!d) | PS_C))?,
            Op::Inc => self.increment::<false>(bus, word, 1)?,
            Op::Incb => self.increment::<true>(bus, word, 1)?,
            Op::Dec => self.increment::<false>(bus, word, 0o177777)?,
            Op::Decb => self.increment::<true>(bus, word, 0o177777)?,
            Op::Neg => self.negate::<false>(bus, word)?,
            Op::Negb => self.negate::<true>(bus, word)?,
            Op::Adc => self.add_carry::<false>(bus, word)?,
            Op::Adcb => self.add_carry::<true>(bus, word)?,
            Op::Sbc => self.subtract_carry::<false>(bus, word)?,
            Op::Sbcb => self.subtract_carry::<true>(bus, word)?,
            Op::Tst => {
                let value = self.destination::<false>(bus, word)?;
                self.set_cc(nz::<false>(value));
            }
            Op::Tstb => {
                let value = self.destination::<true>(bus, word)?;
                self.set_cc(nz::<true>(value));
            }
            Op::Ror => self.shift::<false>(bus, word, |d, c| (d >> 1 | c << 15, d & 1 != 0))?,
            Op::Rorb => self.shift::<true>(bus, word, |d, c| (d >> 1 | c << 7, d & 1 != 0))?,
            Op::Rol => self.shift::<false>(bus, word, |d, c| (d << 1 | c, d & 0o100000 != 0))?,
            Op::Rolb => self.shift::<true>(bus, word, |d, c| (d << 1 | c, d & 0o200 != 0))?,
            Op::Asr => {
                self.shift::<false>(bus, word, |d, _| (d >> 1 | d & 0o100000, d & 1 != 0))?
            }
            Op::Asrb => self.shift::<true>(bus, word, |d, _| (d >> 1 | d & 0o200, d & 1 != 0))?,
            Op::Asl => self.shift::<false>(bus, word, |d, _| (d << 1, d & 0o100000 != 0))?,
            Op::Aslb => self.shift::<true>(bus, word, |d, _| (d << 1, d & 0o200 != 0))?,
            Op::Swab => {
                self.single::<false>(bus, word, |d, _| (d.swap_bytes(), nz::<true>(d >> 8)))?
            }
            Op::Sxt => self.single::<false>(bus, word, |_, c| {
                let value = if n { 0o177777 } else { 0 };
                (value, flag(n, PS_N) | flag(!n, PS_Z) | c)
            })?,
            Op::Xor => {
                let source = self.r[usize::from(word >> 6 & 7)];
                self.single::<false>(bus, word, |d, c| (d ^ source, nz::<false>(d ^ source) | c))?;
            }
            Op::Mul => self.mul(bus, word)?,
            Op::Div => self.div(bus, word)?,
            Op::Ash => self.ash(bus, word)?,
            Op::Ashc => self.ashc(bus, word)?,

            Op::Br => self.branch(word, true),
            Op::Bne => self.branch(word, !z),
            Op::Beq => self.branch(word, z),
            Op::Bge => self.branch(word, n == v),
            Op::Blt => self.branch(word, n != v),
            Op::Bgt => self.branch(word, !z && n == v),
            Op::Ble => self.branch(word, z || n != v),
            Op::Bpl => self.branch(word, !n),
            Op::Bmi => self.branch(word, n),
            Op::Bhi => self.branch(word, !c && !z),
            Op::Blos => self.branch(word, c || z),
            Op::Bvc => self.branch(word, !v),
            Op::Bvs => self.branch(word, v),
            Op::Bcc => self.branch(word, !c),
            Op::Bcs => self.branch(word, c),
            Op::Sob => {
                let r = &mut self.r[usize::from(word >> 6 & 7)];
                *r = r.wrapping_sub(1);
                if *r != 0 {
                    self.r[PC] = self.r[PC].wrapping_sub((word & 0o77) << 1);
                }
            }

            Op::Jmp => self.r[PC] = self.jump_address(bus, word)?,
            Op::Jsr => {
                let address = self.jump_address(bus, word)?;
                let link = usize::from(word >> 6 & 7);
                // If the link register is the SP, the new SP goes to the stack, as
                // in SIMH. No document gives this case.
                let word = if link == SP {
                    self.r[SP].wrapping_sub(2)
                } else {
                    self.r[link]
                };
                self.push(bus, word)?;
                self.r[link] = self.r[PC];
                self.r[PC] = address;
            }
            Op::Rts => {
                let link = usize::from(word & 7);
                self.r[PC] = self.r[link];
                self.r[link] = self.pop(bus)?;
            }
            Op::Mark => {
                self.r[SP] = self.r[PC].wrapping_add((word & 0o77) << 1);
                self.r[PC] = self.r[5];
                self.r[5] = self.pop(bus)?;
            }

            Op::Ccc => {
                let bits = word & 0o17;
                self.ps = if word & 0o20 != 0 {
                    self.ps | bits
                } else {
                    self.ps & !bits
                };
            }
            Op::Spl if self.kernel() => {
                self.set_priority(word & 7);
                self.hold = true;
            }
            Op::Spl => {}
            Op::Mfpi | Op::Mfpd => self.move_from_previous(bus, word)?,
            Op::Mtpi | Op::Mtpd => self.move_to_previous(bus, word)?,

            Op::Rti | Op::Rtt => self.return_from_trap(bus)?,
            Op::Bpt => return Err(Abort::Trap(VECTOR_BPT)),
            Op::Iot => return Err(Abort::Trap(VECTOR_IOT)),
            Op::Emt => return Err(Abort::Trap(VECTOR_EMT)),
            Op::Trap => return Err(Abort::Trap(VECTOR_TRAP)),
            Op::Halt if self.kernel() => self.state = State::Halt,
            Op::Halt => {
                // Table B, item 43.
                self.halt_error();
                return Err(Abort::Trap(VECTOR_ERROR));
            }
            Op::Wait => self.state = State::Wait,
            Op::Reset if self.kernel() => self.init(bus),
            Op::Reset => {}
            _ if word >= 0o170000 => self.floating(bus, op, word)?,
            _ => return Err(Abort::Trap(VECTOR_RESERVED)),
        }
        // Table B, items 10 and 11: the trap comes after RTI, and one
        // instruction after RTT.
        self.trace = self.ps & PS_T != 0 && op != Op::Rtt;
        Ok(())
    }

    fn increment<const B: bool>(&mut self, bus: &mut impl Bus, word: u16, step: u16) -> Access<()> {
        self.single::<B>(bus, word, |d, c| {
            let value = d.wrapping_add(step) & mask::<B>();
            // The sign changes: 077777 to 100000 for INC, 100000 to 077777 for DEC.
            let v = if step == 1 {
                value == sign::<B>()
            } else {
                d == sign::<B>()
            };
            (value, nz::<B>(value) | flag(v, PS_V) | c)
        })
    }

    fn negate<const B: bool>(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        self.single::<B>(bus, word, |d, _| {
            let value = d.wrapping_neg() & mask::<B>();
            (
                value,
                nz::<B>(value) | flag(value == sign::<B>(), PS_V) | flag(value != 0, PS_C),
            )
        })
    }

    fn add_carry<const B: bool>(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        self.single::<B>(bus, word, |d, c| {
            let value = d.wrapping_add(c) & mask::<B>();
            let v = c != 0 && value == sign::<B>();
            (
                value,
                nz::<B>(value) | flag(v, PS_V) | flag(c != 0 && value == 0, PS_C),
            )
        })
    }

    fn subtract_carry<const B: bool>(&mut self, bus: &mut impl Bus, word: u16) -> Access<()> {
        self.single::<B>(bus, word, |d, c| {
            let value = d.wrapping_sub(c) & mask::<B>();
            let v = c != 0 && d == sign::<B>();
            (
                value,
                nz::<B>(value) | flag(v, PS_V) | flag(c != 0 && d == 0, PS_C),
            )
        })
    }
}
