//! The instructions that the core leaves to the PS (docs/pdp11/core.md, "What is built"). A
//! stop at any other instruction is an error, although the result is right.

use kb11_core_soft::instructions::{Op, decode};

/// An operand that uses the PC in a way that no compiler makes.
fn strange(spec: u16, written: bool) -> bool {
    let mode = spec >> 3 & 7;
    spec & 7 == 7 && (matches!(mode, 1 | 4 | 5) || written && mode == 0)
}

/// The same for an operand in the pages of the previous mode.
fn strange_previous(spec: u16) -> bool {
    spec & 7 == 7 && matches!(spec >> 3 & 7, 0 | 1 | 2 | 4 | 5)
}

/// The same for a floating point operand, or an accumulator that is not there.
fn strange_floating(spec: u16) -> bool {
    matches!(spec, 6 | 7) || spec & 7 == 7 && matches!(spec >> 3 & 7, 1 | 4 | 5)
}

/// A number in the instruction, or the PC.
fn constant(spec: u16) -> bool {
    matches!(spec & 0o77, 0o07 | 0o27)
}

/// CLR and SXT read their operand on a KB11, and on `kb11-core-soft`. The core does not.
pub fn only_writes(word: u16) -> bool {
    matches!(decode(word), Op::Clr | Op::Clrb | Op::Sxt)
}

/// The core does some accesses of these instructions only to the memory: the pushes of EMT,
/// TRAP, BPT, IOT and JSR, the read of a pointer for MTPI and MTPD, and all of the floating point.
pub fn only_memory(word: u16) -> bool {
    match decode(word) {
        Op::Emt | Op::Trap | Op::Bpt | Op::Iot | Op::Jsr => true,
        _ if word >= 0o170000 => true,
        Op::Mtpi | Op::Mtpd => matches!(word >> 3 & 7, 3 | 5 | 7),
        _ => false,
    }
}

pub fn is_for_the_ps(word: u16) -> bool {
    let (s, d) = (word >> 6 & 0o77, word & 0o77);
    let (register, mode) = (word >> 6 & 7, d >> 3);
    let s = match (s, mode, d & 7) {
        // BIT (PC),@X(R5): the X is also the number.
        (0o17, 6 | 7, _) | (0o17, 2 | 3, 7) => 0o27,
        _ => s,
    };
    match decode(word) {
        // A jump to the sum.
        Op::Add if d == 0o07 => strange(s, false) || constant(s),
        Op::Mov | Op::Movb | Op::Bic | Op::Bicb | Op::Bis | Op::Bisb | Op::Add | Op::Sub => {
            strange(s, false) || strange(d, true)
        }
        Op::Cmp | Op::Cmpb | Op::Bit | Op::Bitb => {
            strange(s, false) || strange(d, false) || constant(s) && constant(d)
        }
        Op::Tst | Op::Tstb => strange(d, false),
        Op::Clr | Op::Clrb | Op::Com | Op::Comb | Op::Inc | Op::Incb | Op::Dec | Op::Decb => {
            strange(d, true)
        }
        Op::Neg | Op::Negb | Op::Adc | Op::Adcb | Op::Sbc | Op::Sbcb | Op::Swab | Op::Sxt => {
            strange(d, true)
        }
        Op::Ror | Op::Rorb | Op::Rol | Op::Rolb | Op::Asr | Op::Asrb | Op::Asl | Op::Aslb => {
            strange(d, true)
        }
        Op::Xor => strange(d, true) || register == 7,
        Op::Br | Op::Bne | Op::Beq | Op::Bge | Op::Blt | Op::Bgt | Op::Ble | Op::Bpl => false,
        Op::Bmi | Op::Bhi | Op::Blos | Op::Bvc | Op::Bvs | Op::Bcc | Op::Bcs | Op::Ccc => false,
        Op::Sob => register == 7,
        Op::Rts => word & 7 == 6,
        Op::Jmp | Op::Jsr => {
            let direct = matches!(d, 0o37 | 0o67);
            let link = word >= 0o004000 && register != 7;
            matches!(mode, 0 | 2 | 4) || strange(d, false) || link && (register == 6 || !direct)
        }
        Op::Mul | Op::Div | Op::Ash | Op::Ashc => strange(d, false) || register >= 6,
        Op::Mfpi | Op::Mfpd | Op::Mtpi | Op::Mtpd => strange_previous(d),
        Op::Spl | Op::Emt | Op::Trap | Op::Bpt | Op::Iot | Op::Rti | Op::Rtt => false,
        Op::Cfcc | Op::Setf | Op::Setd | Op::Seti | Op::Setl => false,
        Op::Ldfps | Op::Ldexp | Op::Ldcif => strange(d, false) || d == 7,
        Op::Stfps | Op::Stexp | Op::Stcfi => strange(d, true) || d == 0o27,
        Op::Stf | Op::Stcfd | Op::Clrf => strange_floating(d) || d == 0o27,
        Op::Absf | Op::Negf => mode != 0 || d >= 6,
        Op::Ldf | Op::Addf | Op::Subf | Op::Mulf | Op::Divf | Op::Modf | Op::Cmpf | Op::Tstf => {
            strange_floating(d)
        }
        Op::Ldcdf => strange_floating(d),
        _ => true,
    }
}
