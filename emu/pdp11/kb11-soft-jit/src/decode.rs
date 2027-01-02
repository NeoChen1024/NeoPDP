//! Basic-block scanner, instruction decoder, and backward 4-bit `NZVC` liveness.

use kb11_core_soft::Window;
use kb11_core_soft::instructions::{Op, decode};

/// Maximum guest instructions translated into one basic block.
pub const MAX_BLOCK_INSNS: usize = 64;

/// Condition-code bit masks matching PDP-11 PS bits 3..0.
pub const CC_C: u8 = 0o1;
pub const CC_V: u8 = 0o2;
pub const CC_Z: u8 = 0o4;
pub const CC_N: u8 = 0o10;
pub const CC_ALL: u8 = 0o17;

/// Decoded addressing mode for one PDP-11 operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operand {
    /// Mode 0: register `0..=7`.
    Reg(u8),
    /// Mode 2 with PC (`0o27`): compile-time immediate word.
    Imm(u16),
    /// Mode 3 with PC (`0o37`): absolute address `@#addr` in D space.
    Abs(u16),
    /// Mode 6 with PC (`0o67`): PC-relative address `pc + disp` in D space.
    Rel(u16),
    /// Mode 7 with PC (`0o77`): PC-relative deferred `@(pc + disp)` in D space.
    RelDef(u16),
    /// Mode 1: `(Rn)` (`n < 7`).
    Ind(u8),
    /// Mode 2: `(Rn)+` (`n < 7`), with byte-or-word `step` (1 or 2).
    AutoInc(u8, u8),
    /// Mode 3: `@(Rn)+` (`n < 7`), always steps by 2.
    AutoIncDef(u8),
    /// Mode 4: `-(Rn)` (`n < 7`), with byte-or-word `step` (1 or 2).
    AutoDec(u8, u8),
    /// Mode 5: `@-(Rn)` (`n < 7`), always steps by 2.
    AutoDecDef(u8),
    /// Mode 6: `disp(Rn)` (`n < 7`).
    Index(u8, u16),
    /// Mode 7: `@disp(Rn)` (`n < 7`).
    IndexDef(u8, u16),
}

impl Operand {
    /// True if writing through this operand uses R6 directly (`(SP)`, `(SP)+`, `-(SP)`),
    /// requiring the kernel stack-limit check (`exec.rs:112`).
    pub const fn is_stack(self) -> bool {
        matches!(
            self,
            Self::Ind(6) | Self::AutoInc(6, _) | Self::AutoDec(6, _)
        )
    }

    /// True if this operand is register `PC` (`R7`).
    pub const fn is_pc_reg(self) -> bool {
        matches!(self, Self::Reg(7))
    }

    /// Register mutated by auto-inc/dec, if any.
    pub const fn mutated_reg(self) -> Option<u8> {
        match self {
            Self::AutoInc(r, _)
            | Self::AutoIncDef(r)
            | Self::AutoDec(r, _)
            | Self::AutoDecDef(r) => Some(r),
            _ => None,
        }
    }
}

/// One decoded instruction in a basic block.
#[derive(Clone, Copy, Debug)]
pub struct DecodedInsn {
    /// Virtual PC of the opcode word.
    pub pc: u16,
    /// Virtual PC right after opcode + source extension word (if any).
    pub src_pc: u16,
    /// Virtual PC of the next instruction.
    pub next_pc: u16,
    /// Raw 16-bit opcode word.
    pub word: u16,
    /// Decoded opcode.
    pub op: Op,
    /// Source operand (for double-operand instructions) or `None`.
    pub src: Option<Operand>,
    /// Destination operand (for single/double/JMP/JSR/MUL/DIV/ASH/ASHC/XOR) or `None`.
    pub dst: Option<Operand>,
    /// Bitmask of `NZVC` needed after this instruction.
    pub live_cc: u8,
    /// It can leave the block before its end, or with a trap, so that the condition codes of the instructions before it
    /// must be there.
    pub can_bail: bool,
}

/// How control leaves the end of a decoded basic block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockEnd {
    /// Falls through to `next_pc` (hit max block length, page boundary, or unsupported insn).
    Fallthrough(u16),
    /// Unconditional branch (`BR`).
    Branch(u16),
    /// Conditional branch (`BNE`..`BCS`) or `SOB` with `(taken_pc, fallthrough_pc)`.
    CondBranch { taken: u16, fallthrough: u16 },
    /// Direct or indirect jump (`JMP`, `JSR`, `RTS`, or write to `PC`).
    Dynamic,
}

/// Decoded basic block ready for SLJIT emission.
#[derive(Debug)]
pub struct BlockIr {
    pub start_vpc: u16,
    /// Number of physical bytes spanned by the instructions in this block.
    pub byte_len: u32,
    pub kernel: bool,
    pub fp_double: bool,
    pub fp_long: bool,
    pub insns: Vec<DecodedInsn>,
    pub end: BlockEnd,
}

/// Fetch one 16-bit instruction word from physical RAM if `vpc` lies within the
/// active I-page `win` (same virtual page as `start_vpc`).
#[inline]
fn fetch_word(ram: &[u16], win: Window, start_vpage: u16, vpc: u16) -> Option<u16> {
    if vpc & 1 != 0 || (vpc >> 13) != start_vpage {
        return None;
    }
    let off = vpc & 0o17777;
    if off.wrapping_sub(win.start) >= win.size {
        return None;
    }
    let pa = win.base + u32::from(off);
    ram.get((pa as usize) >> 1).copied()
}

/// Decode a 6-bit PDP-11 operand specifier with explicit auto-inc/dec `step`
/// (1 for byte, 2 for word, 4 for F-float / long, 8 for D-float).
fn decode_operand_step(
    ram: &[u16],
    win: Window,
    start_vpage: u16,
    pc: &mut u16,
    spec: u16,
    step: u8,
    writable: bool,
) -> Option<Operand> {
    let mode = (spec >> 3) & 7;
    let reg = (spec & 7) as u8;
    let effective_step = if reg == 7 { 2 } else { step };
    match (mode, reg) {
        (0, r) => Some(Operand::Reg(r)),
        // Standard PC modes.
        (2, 7) => {
            // Writing to `(PC)+` mutates the instruction stream; let soft handle it.
            if writable {
                return None;
            }
            let imm = fetch_word(ram, win, start_vpage, *pc)?;
            *pc = pc.wrapping_add(2);
            Some(Operand::Imm(imm))
        }
        (3, 7) => {
            let addr = fetch_word(ram, win, start_vpage, *pc)?;
            *pc = pc.wrapping_add(2);
            Some(Operand::Abs(addr))
        }
        (6, 7) => {
            let disp = fetch_word(ram, win, start_vpage, *pc)?;
            *pc = pc.wrapping_add(2);
            Some(Operand::Rel(pc.wrapping_add(disp)))
        }
        (7, 7) => {
            let disp = fetch_word(ram, win, start_vpage, *pc)?;
            *pc = pc.wrapping_add(2);
            Some(Operand::RelDef(pc.wrapping_add(disp)))
        }
        // Unusual PC modes: `(PC)`, `-(PC)`, `@-(PC)` -> delegate to soft.
        (_, 7) => None,
        // General register modes 1..=7 (`reg < 7`).
        (1, r) => Some(Operand::Ind(r)),
        (2, r) => Some(Operand::AutoInc(r, effective_step)),
        (3, r) => Some(Operand::AutoIncDef(r)),
        (4, r) => Some(Operand::AutoDec(r, effective_step)),
        (5, r) => Some(Operand::AutoDecDef(r)),
        (6, r) => {
            let disp = fetch_word(ram, win, start_vpage, *pc)?;
            *pc = pc.wrapping_add(2);
            Some(Operand::Index(r, disp))
        }
        (7, r) => {
            let disp = fetch_word(ram, win, start_vpage, *pc)?;
            *pc = pc.wrapping_add(2);
            Some(Operand::IndexDef(r, disp))
        }
        _ => None,
    }
}

/// Decode a standard integer 6-bit PDP-11 operand specifier.
fn decode_operand(
    ram: &[u16],
    win: Window,
    start_vpage: u16,
    pc: &mut u16,
    spec: u16,
    byte: bool,
    writable: bool,
) -> Option<Operand> {
    let reg = (spec & 7) as u8;
    let step = if byte && reg < 6 { 1 } else { 2 };
    decode_operand_step(ram, win, start_vpage, pc, spec, step, writable)
}

/// Branch byte offset from the low 8 bits of a branch opcode.
#[inline]
pub const fn branch_offset(word: u16) -> u16 {
    (word as u8 as i8 as i16 as u16).wrapping_shl(1)
}

/// `(reads, writes)` 4-bit `NZVC` masks for one instruction.
fn cc_effects(op: Op, word: u16) -> (u8, u8) {
    match op {
        Op::Mov
        | Op::Movb
        | Op::Bit
        | Op::Bitb
        | Op::Bic
        | Op::Bicb
        | Op::Bis
        | Op::Bisb
        | Op::Xor => (0, CC_N | CC_Z | CC_V),
        Op::Cmp
        | Op::Cmpb
        | Op::Add
        | Op::Sub
        | Op::Clr
        | Op::Clrb
        | Op::Com
        | Op::Comb
        | Op::Neg
        | Op::Negb
        | Op::Tst
        | Op::Tstb
        | Op::Asr
        | Op::Asrb
        | Op::Asl
        | Op::Aslb
        | Op::Swab
        | Op::Mul
        | Op::Div
        | Op::Ash
        | Op::Ashc => (0, CC_ALL),
        Op::Inc | Op::Incb | Op::Dec | Op::Decb => (0, CC_N | CC_Z | CC_V),
        Op::Adc | Op::Adcb | Op::Sbc | Op::Sbcb | Op::Ror | Op::Rorb | Op::Rol | Op::Rolb => {
            (CC_C, CC_ALL)
        }
        Op::Sxt => (CC_N, CC_N | CC_Z | CC_V),
        Op::Ccc => (0, (word & 0o17) as u8),
        Op::Cfcc | Op::Stcfi | Op::Stexp => (0, CC_ALL),
        Op::Setf
        | Op::Setd
        | Op::Seti
        | Op::Setl
        | Op::Clrf
        | Op::Tstf
        | Op::Absf
        | Op::Negf
        | Op::Ldf
        | Op::Stf
        | Op::Addf
        | Op::Subf
        | Op::Mulf
        | Op::Divf
        | Op::Modf
        | Op::Cmpf
        | Op::Ldcdf
        | Op::Stcfd
        | Op::Ldcif
        | Op::Ldexp => (0, 0),
        Op::Br | Op::Sob | Op::Jmp | Op::Jsr | Op::Rts => (0, 0),
        Op::Bne | Op::Beq => (CC_Z, 0),
        Op::Bpl | Op::Bmi => (CC_N, 0),
        Op::Bvc | Op::Bvs => (CC_V, 0),
        Op::Bcc | Op::Bcs => (CC_C, 0),
        Op::Bge | Op::Blt => (CC_N | CC_V, 0),
        Op::Bgt | Op::Ble => (CC_N | CC_Z | CC_V, 0),
        Op::Bhi | Op::Blos => (CC_C | CC_Z, 0),
        _ => (CC_ALL, CC_ALL),
    }
}

/// Scan and decode a basic block starting at `start_vpc`.
/// Returns `None` if the very first instruction cannot be translated (caller runs 1 soft step).
pub fn decode_block(
    ram: &[u16],
    i_win: Window,
    start_vpc: u16,
    kernel: bool,
    fp_double: bool,
    fp_long: bool,
) -> Option<BlockIr> {
    let start_vpage = start_vpc >> 13;
    let mut pc = start_vpc;
    let mut insns = Vec::with_capacity(16);
    let mut end = BlockEnd::Fallthrough(start_vpc);

    while insns.len() < MAX_BLOCK_INSNS {
        let insn_pc = pc;
        let Some(word) = fetch_word(ram, i_win, start_vpage, pc) else {
            end = BlockEnd::Fallthrough(insn_pc);
            break;
        };
        let mut cursor = pc.wrapping_add(2);
        let op = decode(word);

        let decoded = match op {
            // Double-operand: read-only dst (`CMP`, `BIT`).
            Op::Cmp | Op::Cmpb | Op::Bit | Op::Bitb => {
                let byte = matches!(op, Op::Cmpb | Op::Bitb);
                let Some(src) =
                    decode_operand(ram, i_win, start_vpage, &mut cursor, word >> 6, byte, false)
                else {
                    break;
                };
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand(ram, i_win, start_vpage, &mut cursor, word, byte, false)
                else {
                    break;
                };
                (Some(src), Some(dst), src_pc, cursor, false)
            }

            // Double-operand: writable dst.
            Op::Mov | Op::Movb | Op::Bic | Op::Bicb | Op::Bis | Op::Bisb | Op::Add | Op::Sub => {
                let byte = matches!(op, Op::Movb | Op::Bicb | Op::Bisb);
                let Some(src) =
                    decode_operand(ram, i_win, start_vpage, &mut cursor, word >> 6, byte, false)
                else {
                    break;
                };
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand(ram, i_win, start_vpage, &mut cursor, word, byte, true)
                else {
                    break;
                };
                let terminates = dst.is_pc_reg();
                (Some(src), Some(dst), src_pc, cursor, terminates)
            }

            // Single-operand: read-only (`TST`, `TSTB`).
            Op::Tst | Op::Tstb => {
                let byte = matches!(op, Op::Tstb);
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand(ram, i_win, start_vpage, &mut cursor, word, byte, false)
                else {
                    break;
                };
                (None, Some(dst), src_pc, cursor, false)
            }

            // Single-operand: writable.
            Op::Clr
            | Op::Clrb
            | Op::Com
            | Op::Comb
            | Op::Inc
            | Op::Incb
            | Op::Dec
            | Op::Decb
            | Op::Neg
            | Op::Negb
            | Op::Adc
            | Op::Adcb
            | Op::Sbc
            | Op::Sbcb
            | Op::Ror
            | Op::Rorb
            | Op::Rol
            | Op::Rolb
            | Op::Asr
            | Op::Asrb
            | Op::Asl
            | Op::Aslb
            | Op::Swab
            | Op::Sxt => {
                let byte = matches!(
                    op,
                    Op::Clrb
                        | Op::Comb
                        | Op::Incb
                        | Op::Decb
                        | Op::Negb
                        | Op::Adcb
                        | Op::Sbcb
                        | Op::Rorb
                        | Op::Rolb
                        | Op::Asrb
                        | Op::Aslb
                );
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand(ram, i_win, start_vpage, &mut cursor, word, byte, true)
                else {
                    break;
                };
                let terminates = dst.is_pc_reg();
                (None, Some(dst), src_pc, cursor, terminates)
            }

            // XOR R, dst.
            Op::Xor => {
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand(ram, i_win, start_vpage, &mut cursor, word, false, true)
                else {
                    break;
                };
                let terminates = dst.is_pc_reg();
                (None, Some(dst), src_pc, cursor, terminates)
            }

            // MUL / DIV / ASH / ASHC: R is target register (0..=7), 6-bit operand is read-only.
            Op::Mul | Op::Div | Op::Ash | Op::Ashc => {
                let reg = ((word >> 6) & 7) as u8;
                // Avoid PC-as-destination quirks (`reg == 6` for odd pair or `reg == 7`).
                if reg >= 6 {
                    break;
                }
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand(ram, i_win, start_vpage, &mut cursor, word, false, false)
                else {
                    break;
                };
                (None, Some(dst), src_pc, cursor, false)
            }

            // Condition code ops (`CLC`..`SCC`).
            Op::Ccc => (None, None, cursor, cursor, false),

            // Branches.
            Op::Br => {
                let target = cursor.wrapping_add(branch_offset(word));
                insns.push(DecodedInsn {
                    pc: insn_pc,
                    src_pc: cursor,
                    next_pc: cursor,
                    word,
                    op,
                    src: None,
                    dst: None,
                    live_cc: CC_ALL,
                    can_bail: false,
                });
                pc = cursor;
                end = BlockEnd::Branch(target);
                break;
            }
            Op::Bne
            | Op::Beq
            | Op::Bge
            | Op::Blt
            | Op::Bgt
            | Op::Ble
            | Op::Bpl
            | Op::Bmi
            | Op::Bhi
            | Op::Blos
            | Op::Bvc
            | Op::Bvs
            | Op::Bcc
            | Op::Bcs => {
                let taken = cursor.wrapping_add(branch_offset(word));
                insns.push(DecodedInsn {
                    pc: insn_pc,
                    src_pc: cursor,
                    next_pc: cursor,
                    word,
                    op,
                    src: None,
                    dst: None,
                    live_cc: CC_ALL,
                    can_bail: false,
                });
                pc = cursor;
                end = BlockEnd::CondBranch {
                    taken,
                    fallthrough: cursor,
                };
                break;
            }

            // SOB Rn, offset.
            Op::Sob => {
                let reg = ((word >> 6) & 7) as u8;
                if reg == 7 {
                    break;
                }
                let taken = cursor.wrapping_sub((word & 0o77) << 1);
                insns.push(DecodedInsn {
                    pc: insn_pc,
                    src_pc: cursor,
                    next_pc: cursor,
                    word,
                    op,
                    src: None,
                    dst: None,
                    live_cc: CC_ALL,
                    can_bail: false,
                });
                pc = cursor;
                end = BlockEnd::CondBranch {
                    taken,
                    fallthrough: cursor,
                };
                break;
            }

            // JMP dst (mode 0 is illegal -> soft traps vector 4; mode 0o27 is `JMP (PC)+`).
            Op::Jmp => {
                if word & 0o70 == 0 || word & 0o77 == 0o27 {
                    break;
                }
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand(ram, i_win, start_vpage, &mut cursor, word, false, false)
                else {
                    break;
                };
                insns.push(DecodedInsn {
                    pc: insn_pc,
                    src_pc,
                    next_pc: cursor,
                    word,
                    op,
                    src: None,
                    dst: Some(dst),
                    live_cc: CC_ALL,
                    can_bail: false,
                });
                pc = cursor;
                end = BlockEnd::Dynamic;
                break;
            }

            // JSR link, dst (mode 0 is illegal -> soft traps vector 4; mode 0o27 is `JSR R,(PC)+`).
            Op::Jsr => {
                if word & 0o70 == 0 || word & 0o77 == 0o27 {
                    break;
                }
                let link = ((word >> 6) & 7) as u8;
                if link == 6 {
                    // Rare `JSR SP, ...` quirk -> delegate to soft.
                    break;
                }
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand(ram, i_win, start_vpage, &mut cursor, word, false, false)
                else {
                    break;
                };
                // Avoid rare `JSR R, (R)+` / `JSR R, (SP)+` ordering quirks.
                if let Some(m) = dst.mutated_reg()
                    && (m == link || m == 6)
                {
                    break;
                }
                insns.push(DecodedInsn {
                    pc: insn_pc,
                    src_pc,
                    next_pc: cursor,
                    word,
                    op,
                    src: None,
                    dst: Some(dst),
                    live_cc: CC_ALL,
                    can_bail: false,
                });
                pc = cursor;
                end = BlockEnd::Dynamic;
                break;
            }

            // RTS Rn.
            Op::Rts => {
                insns.push(DecodedInsn {
                    pc: insn_pc,
                    src_pc: cursor,
                    next_pc: cursor,
                    word,
                    op,
                    src: None,
                    dst: None,
                    live_cc: CC_ALL,
                    can_bail: false,
                });
                pc = cursor;
                end = BlockEnd::Dynamic;
                break;
            }

            // FP11-C: mode & condition code instructions.
            Op::Cfcc => (None, None, cursor, cursor, false),
            Op::Setf | Op::Setd | Op::Seti | Op::Setl => {
                let changes_mode = match op {
                    Op::Setf => fp_double,
                    Op::Setd => !fp_double,
                    Op::Seti => fp_long,
                    Op::Setl => !fp_long,
                    _ => false,
                };
                (None, None, cursor, cursor, changes_mode)
            }

            // FP11-C: floating read-only source ops.
            Op::Ldf
            | Op::Addf
            | Op::Subf
            | Op::Mulf
            | Op::Divf
            | Op::Modf
            | Op::Cmpf
            | Op::Ldcdf
            | Op::Tstf => {
                let op_double = fp_double != (op == Op::Ldcdf);
                let step = if op_double { 8 } else { 4 };
                if word & 0o70 == 0 && word & 7 >= 6 {
                    break;
                }
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand_step(ram, i_win, start_vpage, &mut cursor, word, step, false)
                else {
                    break;
                };
                (None, Some(dst), src_pc, cursor, false)
            }

            // FP11-C: floating writable destination ops.
            Op::Stf | Op::Stcfd | Op::Clrf | Op::Absf | Op::Negf => {
                let op_double = if op == Op::Stcfd {
                    !fp_double
                } else {
                    fp_double
                };
                let step = if op_double { 8 } else { 4 };
                if word & 0o70 == 0 && word & 7 >= 6 {
                    break;
                }
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand_step(ram, i_win, start_vpage, &mut cursor, word, step, true)
                else {
                    break;
                };
                (None, Some(dst), src_pc, cursor, false)
            }

            // FP11-C: integer <-> float conversions and exponent ops.
            Op::Ldcif => {
                let step = if fp_long { 4 } else { 2 };
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand_step(ram, i_win, start_vpage, &mut cursor, word, step, false)
                else {
                    break;
                };
                (None, Some(dst), src_pc, cursor, false)
            }
            Op::Stcfi => {
                let step = if fp_long { 4 } else { 2 };
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand_step(ram, i_win, start_vpage, &mut cursor, word, step, true)
                else {
                    break;
                };
                if dst.is_pc_reg() {
                    break;
                }
                (None, Some(dst), src_pc, cursor, false)
            }
            Op::Ldexp => {
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand_step(ram, i_win, start_vpage, &mut cursor, word, 2, false)
                else {
                    break;
                };
                (None, Some(dst), src_pc, cursor, false)
            }
            Op::Stexp => {
                let src_pc = cursor;
                let Some(dst) =
                    decode_operand_step(ram, i_win, start_vpage, &mut cursor, word, 2, true)
                else {
                    break;
                };
                if dst.is_pc_reg() {
                    break;
                }
                (None, Some(dst), src_pc, cursor, false)
            }

            // Everything else (traps, privileged, MARK, MFPI/MTPI, LDFPS/STFPS/STST, Reserved):
            // stop the block here so `kb11-core-soft` handles it.
            _ => {
                end = BlockEnd::Fallthrough(insn_pc);
                break;
            }
        };

        let (src, dst, src_pc, next_pc, terminates) = decoded;
        insns.push(DecodedInsn {
            pc: insn_pc,
            src_pc,
            next_pc,
            word,
            op,
            src,
            dst,
            live_cc: CC_ALL,
            can_bail: false,
        });
        pc = next_pc;
        if terminates {
            end = BlockEnd::Dynamic;
            break;
        }
        end = BlockEnd::Fallthrough(pc);
    }

    if insns.is_empty() {
        return None;
    }

    // Backward 4-bit NZVC liveness analysis.
    // All four bits are live leaving the block (and at any bailout point, where
    // an instruction that can fault needs the previous instruction's exact CC!).
    let mut live = CC_ALL;
    for insn in insns.iter_mut().rev() {
        insn.live_cc = live;
        let (reads, writes) = cc_effects(insn.op, insn.word);
        live = (live & !writes) | reads;
        // If this instruction can bail out to `kb11-core-soft` (memory access),
        // the preceding instruction's flags must be materialized before it!
        insn.can_bail = insn_can_bail(insn);
        if insn.can_bail {
            live = CC_ALL;
        }
    }

    let byte_len = u32::from(pc.wrapping_sub(start_vpc));
    Some(BlockIr {
        start_vpc,
        byte_len,
        kernel,
        fp_double,
        fp_long,
        insns,
        end,
    })
}

/// True if `insn` accesses memory or can raise a deferred trap, requiring `S5`
/// to hold the exact prior `NZVC` on entry to `insn`.
fn insn_can_bail(insn: &DecodedInsn) -> bool {
    let op_mem = |o: Option<Operand>| !matches!(o, None | Some(Operand::Reg(_) | Operand::Imm(_)));
    op_mem(insn.src)
        || op_mem(insn.dst)
        || matches!(
            insn.op,
            Op::Jsr
                | Op::Rts
                | Op::Ldf
                | Op::Cmpf
                | Op::Tstf
                | Op::Addf
                | Op::Subf
                | Op::Mulf
                | Op::Divf
                | Op::Modf
                | Op::Ldcdf
                | Op::Stcfd
                | Op::Stcfi
                | Op::Ldexp
        )
}
