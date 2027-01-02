//! SLJIT code generation for PDP-11/70 basic blocks and shared stubs.
//!
//! Register pinning across all generated blocks and the shared trampoline:
//! - `S0`: `&mut JitContext`
//! - `S1`: `ctx.ram_ptr` (`*mut u8`, base of guest physical RAM)
//! - `S2`: `&ctx.windows[0]` (24 × 8-byte `Window`: I-read, D-read, D-write)
//! - `S3`: `ctx.areas_ptr` (`*const u8`, the areas with translated code, [`crate::code_map`])
//! - `S4`: remaining instruction budget (`i32` sign-extended in machine word)
//! - `S5`: PDP-11 condition codes (`N=8, Z=4, V=2, C=1`, upper bits always 0)
//! - `R0..R5`: scratch registers

use kb11_core_soft::instructions::Op;
use sljit::{
    Arg, ArgType, CodeAddr, CodeArena, Compiler, Cond, Error, Flags, Jump, JumpSite, Op1, Op2, Reg,
    Sig, helper2, helper3,
};

use crate::context::*;
use crate::decode::{BlockEnd, BlockIr, CC_ALL, CC_C, CC_N, CC_V, CC_Z, DecodedInsn, Operand};

/// Stack scratch space allocated in the shared trampoline for staging
/// two-operand memory instructions atomically.
const LOCAL_SIZE: i32 = 32;
const SLOT_SRC_VAL: isize = 0;
const SLOT_SRC_REG: isize = 8;
const SLOT_DST_REG: isize = 16;
const SLOT_DST_PA: isize = 24;

/// Shared ABI between the trampoline (`enter`) and every compiled block (`set_context`).
/// Arg 1 (`R0`): initial block address; Arg 2 (`S0`): `&mut JitContext`.
const BLOCK_SIG: Sig = Sig::new2(ArgType::Word, ArgType::PtrScratch, ArgType::Ptr);
const BLOCK_SCRATCHES: i32 = 6;
const BLOCK_SAVEDS: i32 = 6;

/// Shared code addresses inside a [`CodeArena`].
#[derive(Clone, Copy)]
pub struct Stubs {
    pub trampoline: CodeAddr,
    pub exit: CodeAddr,
    pub dispatch: CodeAddr,
}

/// Patchable intra-page jump exit recorded on a compiled block.
#[derive(Clone, Copy, Debug)]
pub struct ChainExit {
    pub target_vpc: u16,
    pub site: JumpSite,
}

/// Output of compiling one [`BlockIr`] into the [`CodeArena`].
pub struct CompiledBlock {
    pub entry: CodeAddr,
    pub exits: [Option<ChainExit>; 2],
}

/// Emit the shared trampoline, exit epilogue, and in-JIT `dispatch_stub`.
pub fn emit_stubs(arena: &mut CodeArena) -> Result<Stubs, Error> {
    let mut c = Compiler::new()?;
    c.enter(BLOCK_SIG, BLOCK_SCRATCHES, BLOCK_SAVEDS, LOCAL_SIZE);

    // Load pinned context pointers and hot scalar state.
    c.op1(Op1::MovP, Reg::S1, Arg::Mem1(Reg::S0, OFF_RAM_PTR));
    c.op2(Op2::Add, Reg::S2, Reg::S0, Arg::Imm(OFF_WINDOWS));
    c.op1(Op1::MovP, Reg::S3, Arg::Mem1(Reg::S0, OFF_AREAS_PTR));
    c.op1(Op1::MovS32, Reg::S4, Arg::Mem1(Reg::S0, OFF_BUDGET));
    c.op1(Op1::MovU32, Reg::S5, Arg::Mem1(Reg::S0, OFF_CC));

    // Jump into the initial block (`R0`).
    c.ijump(Reg::R0);

    // Shared exit epilogue: `R0` holds exit code, `ctx.r[7]` already holds PC.
    let exit_lbl = c.label();
    c.op1(Op1::MovU32, Arg::Mem1(Reg::S0, OFF_CC), Reg::S5);
    c.op1(Op1::MovS32, Arg::Mem1(Reg::S0, OFF_BUDGET), Reg::S4);
    c.return_val(Op1::Mov, Reg::R0);

    // Shared `dispatch_stub`: `R0` holds 16-bit target `vpc`, `S4` already updated.
    let dispatch_lbl = c.label();
    // Odd PC -> miss (let Rust/soft take odd-address trap).
    c.op2u(Op2::And, Flags::ZERO, Reg::R0, Arg::Imm(1));
    let j_odd = c.jump_if(Cond::NotEqual);

    // Translate `R0` through I-read window `S2[0..8]`.
    c.op2(Op2::Lshr, Reg::R1, Reg::R0, Arg::Imm(13));
    c.add_shl(Reg::R2, Reg::S2, Reg::R1, 3);
    c.op2(Op2::And, Reg::R3, Reg::R0, Arg::Imm(0o17777));
    c.op1(Op1::MovU16, Reg::R4, Arg::Mem1(Reg::R2, OFF_WIN_START));
    c.op2(Op2::Sub, Reg::R4, Reg::R3, Reg::R4);
    c.op1(Op1::MovU16, Reg::R5, Arg::Mem1(Reg::R2, OFF_WIN_SIZE));
    let j_win = c.cmp_jump(Cond::GreaterEqual, false, Reg::R4, Reg::R5);

    // `R4 = pa = win.base + off`.
    c.op1(Op1::MovU32, Reg::R4, Arg::Mem1(Reg::R2, OFF_WIN_BASE));
    c.op2(Op2::Add, Reg::R4, Reg::R4, Reg::R3);

    // Build expected dispatch tag in `R3` (`make_tag`).
    c.op2(
        Op2::Lshr,
        Reg::R3,
        Reg::R4,
        Arg::Imm(TAG_PHYS_SHIFT as isize),
    );
    c.op2(
        Op2::Shl,
        Reg::R3,
        Reg::R3,
        Arg::Imm(TAG_PHYS_PLACE as isize),
    );
    c.op2(Op2::Or, Reg::R3, Reg::R3, Reg::R0);
    c.op1(Op1::MovU32, Reg::R5, Arg::Mem1(Reg::S0, OFF_MODE_TAG));
    c.op2(Op2::Or, Reg::R3, Reg::R3, Reg::R5);

    // Probe direct-mapped dispatch table (`slot_of`).
    c.op2(Op2::Lshr, Reg::R1, Reg::R4, Arg::Imm(1));
    c.op2(Op2::And, Reg::R1, Reg::R1, Arg::Imm(DISPATCH_MASK as isize));
    c.op1(Op1::MovP, Reg::R2, Arg::Mem1(Reg::S0, OFF_DISPATCH_PTR));
    c.add_shl(Reg::R2, Reg::R2, Reg::R1, ENTRY_SHIFT);
    c.op1(Op1::Mov, Reg::R5, Arg::Mem1(Reg::R2, OFF_ENTRY_TAG));
    let j_miss = c.cmp_jump(Cond::NotEqual, false, Reg::R5, Reg::R3);

    // Dispatch hit: jump straight to cached target block.
    c.op1(Op1::MovP, Reg::R1, Arg::Mem1(Reg::R2, OFF_ENTRY_TARGET));
    c.ijump(Reg::R1);

    // Dispatch miss: save target PC and return `EXIT_LOOKUP`.
    let miss_lbl = c.label();
    c.set_label(j_odd, miss_lbl);
    c.set_label(j_win, miss_lbl);
    c.set_label(j_miss, miss_lbl);
    c.op1(Op1::MovU16, Arg::Mem1(Reg::S0, OFF_R + 14), Reg::R0);
    c.op1(Op1::Mov, Reg::R0, Arg::Imm(EXIT_LOOKUP as isize));
    let j_exit = c.jump();
    c.set_label(j_exit, exit_lbl);

    let built = c.generate_into(arena)?;
    Ok(Stubs {
        trampoline: built.entry(),
        exit: built.label_addr(exit_lbl),
        dispatch: built.label_addr(dispatch_lbl),
    })
}

// ---- Exact `extern "C"` helpers for DIV / ASH / ASHC -------------------------

#[inline]
fn nz16(val: u16) -> u32 {
    let n = if val & 0o100000 != 0 {
        u32::from(CC_N)
    } else {
        0
    };
    let z = if val == 0 { u32::from(CC_Z) } else { 0 };
    n | z
}

extern "C" fn helper_div(ctx: &mut JitContext, reg: u32, divisor_u16: u32) -> u32 {
    let divisor = i64::from(divisor_u16 as u16 as i16);
    let n = (reg & 7) as usize;
    let dividend = i64::from((u32::from(ctx.r[n]) << 16 | u32::from(ctx.r[n | 1])) as i32);
    if divisor == 0 {
        return u32::from(CC_Z | CC_V | CC_C);
    }
    let quotient = dividend / divisor;
    let Ok(q16) = i16::try_from(quotient) else {
        return u32::from(CC_V);
    };
    ctx.r[n] = q16 as u16;
    ctx.r[n | 1] = (dividend % divisor) as u16;
    nz16(q16 as u16)
}

#[inline]
fn arith_shift<const BITS: u32>(value: i64, count_u16: u16) -> (i64, u32) {
    let count = i32::from((count_u16 << 10) as i16 >> 10);
    if count == 0 {
        return (value, 0);
    }
    if count < 0 {
        let right = count.unsigned_abs();
        let c = if (value >> (right - 1)) & 1 != 0 {
            u32::from(CC_C)
        } else {
            0
        };
        return (value >> right, c);
    }
    let wide = i128::from(value) << count;
    let result = (wide << (128 - BITS) >> (128 - BITS)) as i64;
    let v = if i128::from(result) != wide {
        u32::from(CC_V)
    } else {
        0
    };
    let c = if (wide >> BITS) & 1 != 0 {
        u32::from(CC_C)
    } else {
        0
    };
    (result, c | v)
}

extern "C" fn helper_ash(ctx: &mut JitContext, reg: u32, count_u16: u32) -> u32 {
    let n = (reg & 7) as usize;
    let (result, cv) = arith_shift::<16>(i64::from(ctx.r[n] as i16), count_u16 as u16);
    ctx.r[n] = result as u16;
    nz16(result as u16) | cv
}

extern "C" fn helper_ashc(ctx: &mut JitContext, reg: u32, count_u16: u32) -> u32 {
    let n = (reg & 7) as usize;
    let value = (u32::from(ctx.r[n]) << 16 | u32::from(ctx.r[n | 1])) as i32;
    let (result, cv) = arith_shift::<32>(i64::from(value), count_u16 as u16);
    ctx.r[n] = (result >> 16) as u16;
    ctx.r[n | 1] = result as u16;
    let n_bit = if result < 0 { u32::from(CC_N) } else { 0 };
    let z_bit = if result == 0 { u32::from(CC_Z) } else { 0 };
    n_bit | z_bit | cv
}

// ---- Exact `extern "C"` FP11-C helpers (delegate straight to `Fpp`) ---------

const FPP_OP_LDF: u32 = 0;
const FPP_OP_ADDF: u32 = 1;
const FPP_OP_SUBF: u32 = 2;
const FPP_OP_MULF: u32 = 3;
const FPP_OP_DIVF: u32 = 4;
const FPP_OP_MODF: u32 = 5;
const FPP_OP_CMPF: u32 = 6;
const FPP_OP_LDCDF: u32 = 7;

#[inline]
fn fpp_op_from_code(code: u32) -> Op {
    match code {
        FPP_OP_LDF => Op::Ldf,
        FPP_OP_ADDF => Op::Addf,
        FPP_OP_SUBF => Op::Subf,
        FPP_OP_MULF => Op::Mulf,
        FPP_OP_DIVF => Op::Divf,
        FPP_OP_MODF => Op::Modf,
        FPP_OP_CMPF => Op::Cmpf,
        FPP_OP_LDCDF => Op::Ldcdf,
        _ => unreachable!(),
    }
}

#[inline]
fn fpp_code_of(op: Op) -> u32 {
    match op {
        Op::Ldf => FPP_OP_LDF,
        Op::Addf => FPP_OP_ADDF,
        Op::Subf => FPP_OP_SUBF,
        Op::Mulf => FPP_OP_MULF,
        Op::Divf => FPP_OP_DIVF,
        Op::Modf => FPP_OP_MODF,
        Op::Cmpf => FPP_OP_CMPF,
        Op::Ldcdf => FPP_OP_LDCDF,
        _ => unreachable!(),
    }
}

/// Set FP11-C precision/integer mode (`0=SETF, 1=SETD, 2=SETI, 3=SETL`) and
/// refresh `ctx.mode_tag`.
extern "C" fn helper_fpp_set_mode(ctx: &mut JitContext, code: u32) -> u32 {
    let op = match code {
        0 => Op::Setf,
        1 => Op::Setd,
        2 => Op::Seti,
        _ => Op::Setl,
    };
    ctx.fpp.jit_set_mode(op);
    let (fp_double, fp_long) = ctx.fpp.jit_modes();
    ctx.mode_tag = mode_tag(is_kernel(ctx.mode_tag), fp_double, fp_long);
    0
}

/// Execute `LDF`/`ADDF`/`SUBF`/`MULF`/`DIVF`/`MODF`/`CMPF`/`LDCDF` from `ctx.fpp_tmp`.
/// `packed = op_code | (ac << 4) | (memory << 8)`. Returns `1` if `fpp.trap` fired.
extern "C" fn helper_fpp_alu_mem(ctx: &mut JitContext, packed: u32, pc: u32) -> u32 {
    let op = fpp_op_from_code(packed & 0xf);
    let ac = ((packed >> 4) & 3) as usize;
    let memory = (packed >> 8) & 1 != 0;
    let trap = ctx.fpp.jit_alu(op, ac, pc as u16, ctx.fpp_tmp, memory);
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    u32::from(trap)
}

/// Execute `LDF`/`ADDF`/`SUBF`/`MULF`/`DIVF`/`MODF`/`CMPF`/`LDCDF` from AC register `src_ac`.
/// `packed = op_code | (ac << 4) | (src_ac << 8) | (src_double << 12)`.
extern "C" fn helper_fpp_alu_reg(ctx: &mut JitContext, packed: u32, pc: u32) -> u32 {
    let op = fpp_op_from_code(packed & 0xf);
    let ac = ((packed >> 4) & 3) as usize;
    let src_ac = ((packed >> 8) & 7) as usize;
    let src_double = (packed >> 12) & 1 != 0;
    let mask = if src_double {
        !0u64
    } else {
        0xffff_ffff_0000_0000
    };
    let source = ctx.fpp.ac[src_ac] & mask;
    let trap = ctx.fpp.jit_alu(op, ac, pc as u16, source, false);
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    u32::from(trap)
}

/// Copy `ac` into `dst_ac` (`STF`/`STD` register form; no CC change).
extern "C" fn helper_fpp_stf_reg(ctx: &mut JitContext, packed: u32) -> u32 {
    let ac = (packed & 3) as usize;
    let dst = ((packed >> 4) & 7) as usize;
    ctx.fpp.jit_stf_reg(ac, dst);
    0
}

/// Stage `fpp.jit_get_ac(ac)` into `ctx.fpp_tmp` for memory `STF`/`STD`.
extern "C" fn helper_fpp_get_ac(ctx: &mut JitContext, ac: u32) -> u32 {
    ctx.fpp_tmp = ctx.fpp.jit_get_ac((ac & 3) as usize);
    0
}

/// Execute `STCFD` into AC register `dst` (`packed = ac | (dst << 4)`).
extern "C" fn helper_fpp_stcfd_reg(ctx: &mut JitContext, packed: u32, pc: u32) -> u32 {
    let ac = (packed & 3) as usize;
    let dst = ((packed >> 4) & 7) as usize;
    let (bits, trap) = ctx.fpp.jit_stcfd(ac, pc as u16);
    ctx.fpp.jit_set_ac_raw(dst, bits);
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    u32::from(trap)
}

/// Execute `STCFD` into `ctx.fpp_tmp` for memory write.
extern "C" fn helper_fpp_stcfd_mem(ctx: &mut JitContext, ac: u32, pc: u32) -> u32 {
    let (bits, trap) = ctx.fpp.jit_stcfd((ac & 3) as usize, pc as u16);
    ctx.fpp_tmp = bits;
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    u32::from(trap)
}

/// Set FPS codes after memory `CLRF`/`CLRD`.
extern "C" fn helper_fpp_clrf_codes(ctx: &mut JitContext, _unused: u32) -> u32 {
    ctx.fpp.jit_clrf_codes();
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    0
}

/// Execute `CLRF`/`ABSF`/`NEGF` on AC register (`packed = kind | (ac << 4)`).
extern "C" fn helper_fpp_single_reg(ctx: &mut JitContext, packed: u32, pc: u32) -> u32 {
    let op = match packed & 3 {
        0 => Op::Clrf,
        1 => Op::Absf,
        _ => Op::Negf,
    };
    let ac = ((packed >> 4) & 7) as usize;
    ctx.fpp.jit_single_reg(op, ac, pc as u16);
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    0
}

/// Execute `ABSF`/`NEGF` on memory word 0 (`kind = 1 ABSF / 2 NEGF`, `w0_pc = w0 | (pc << 16)`).
/// Stores `new_w0` in `ctx.fpp_u32`; returns `(zero_all << 1) | trap`.
extern "C" fn helper_fpp_single_mem(ctx: &mut JitContext, kind: u32, w0_pc: u32) -> u32 {
    let op = if kind == 1 { Op::Absf } else { Op::Negf };
    let w0 = (w0_pc & 0xffff) as u16;
    let pc = (w0_pc >> 16) as u16;
    let (new_w0, zero_all, trap) = ctx.fpp.jit_single_mem(op, pc, w0);
    ctx.fpp_u32 = u32::from(new_w0);
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    (u32::from(zero_all) << 1) | u32::from(trap)
}

/// Execute `TSTF`/`TSTD` on AC register (`ac`) or memory/immediate first word.
/// `packed`: bit 16 = 0 -> AC `packed & 7`; bit 16 = 1 -> memory word `packed & 0xffff`.
extern "C" fn helper_fpp_tstf(ctx: &mut JitContext, packed: u32, pc: u32) -> u32 {
    let memory = (packed >> 16) & 1 != 0;
    let bits = if memory {
        u64::from(packed as u16) << 48
    } else {
        ctx.fpp.jit_get_ac((packed & 7) as usize)
    };
    let trap = ctx.fpp.jit_tstf(pc as u16, bits, memory);
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    u32::from(trap)
}

/// Execute `LDCIF` from `ctx.fpp_u32`.
extern "C" fn helper_fpp_ldcif(ctx: &mut JitContext, ac: u32, pc: u32) -> u32 {
    ctx.fpp.jit_ldcif((ac & 3) as usize, pc as u16, ctx.fpp_u32);
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    0
}

/// Execute `STCFI` into `ctx.fpp_u32`; returns `cc | (trap << 4)`.
extern "C" fn helper_fpp_stcfi(ctx: &mut JitContext, ac: u32, pc: u32) -> u32 {
    let (val, cc, trap) = ctx.fpp.jit_stcfi((ac & 3) as usize, pc as u16);
    ctx.fpp_u32 = val;
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    u32::from(cc) | (u32::from(trap) << 4)
}

/// Execute `LDEXP` (`packed = ac | (pc << 4)`, `src_u16`). Returns `trap`.
extern "C" fn helper_fpp_ldexp(ctx: &mut JitContext, packed: u32, src_u16: u32) -> u32 {
    let ac = (packed & 3) as usize;
    let pc = (packed >> 4) as u16;
    let trap = ctx.fpp.jit_ldexp(ac, pc, src_u16 as u16);
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    u32::from(trap)
}

/// Execute `STEXP`: stores exponent in `ctx.fpp_u32`, returns CPU `cc`.
extern "C" fn helper_fpp_stexp(ctx: &mut JitContext, ac: u32) -> u32 {
    let (exp, cc) = ctx.fpp.jit_stexp((ac & 3) as usize);
    ctx.fpp_u32 = u32::from(exp);
    ctx.fpp_cc = u32::from(ctx.fpp.status & 0o17);
    u32::from(cc)
}

// ---- Bailout tracking and block emitter -------------------------------------

struct PendingBail {
    jump: Jump,
    insn_index: usize,
    pc: u16,
    exit_code: usize,
}

struct PendingChain {
    slot: usize,
    target_vpc: u16,
    jump: Jump,
}

struct Emitter {
    c: Compiler,
    /// The decoder knows that the instruction at work can leave the block ([`DecodedInsn::can_bail`]).
    can_bail: bool,
    stubs: Stubs,
    block_id: u32,
    start_vpc: u16,
    kernel: bool,
    fp_double: bool,
    fp_long: bool,
    insns_len: usize,
    bails: Vec<PendingBail>,
    chains: Vec<PendingChain>,
}

impl Emitter {
    fn bail(&mut self, jump: Jump, insn_index: usize, pc: u16, exit_code: usize) {
        debug_assert!(
            self.can_bail,
            "the condition codes of the instruction before {pc:o} are not there"
        );
        self.bails.push(PendingBail {
            jump,
            insn_index,
            pc,
            exit_code,
        });
    }

    #[inline]
    fn reg_off(r: u8) -> isize {
        OFF_R + 2 * isize::from(r)
    }

    /// Load guest register `r` (or compile-time `pc_val` if `r == 7`), honoring
    /// a staged register update from the source operand if present.
    fn load_guest_reg(&mut self, dst: Reg, r: u8, pc_val: u16, staged: Option<(u8, isize)>) {
        if r == 7 {
            self.c.op1(Op1::Mov, dst, Arg::Imm(pc_val as isize));
        } else if let Some((sr, slot)) = staged
            && sr == r
        {
            self.c.op1(Op1::MovU16, dst, Arg::Mem1(Reg::Sp, slot));
        } else {
            self.c
                .op1(Op1::MovU16, dst, Arg::Mem1(Reg::S0, Self::reg_off(r)));
        }
    }

    /// Translate virtual address in `va_reg` into physical address in `va_reg`.
    /// Clobbers `t1`, `t2`, `t3`. All four registers must be distinct.
    #[allow(clippy::too_many_arguments)]
    fn emit_translate(
        &mut self,
        va_reg: Reg,
        t1: Reg,
        t2: Reg,
        t3: Reg,
        win_group: isize,
        need_even: bool,
        is_write: bool,
        is_stack: bool,
        insn_index: usize,
        pc: u16,
    ) {
        if need_even {
            self.c.op2u(Op2::And, Flags::ZERO, va_reg, Arg::Imm(1));
            let j = self.c.jump_if(Cond::NotEqual);
            self.bail(j, insn_index, pc, EXIT_SOFT);
        }
        if is_write && is_stack && self.kernel {
            self.c
                .op1(Op1::MovU32, t1, Arg::Mem1(Reg::S0, OFF_STACK_GUARD));
            let j1 = self.c.cmp_jump(Cond::Less, false, va_reg, t1);
            self.bail(j1, insn_index, pc, EXIT_SOFT);
            let j2 = self
                .c
                .cmp_jump(Cond::GreaterEqual, false, va_reg, Arg::Imm(0o177776));
            self.bail(j2, insn_index, pc, EXIT_SOFT);
        }

        // `t1 = &windows[win_group + (va >> 13)]`.
        self.c.op2(Op2::Lshr, t1, va_reg, Arg::Imm(13));
        if win_group != 0 {
            self.c.op2(Op2::Add, t1, t1, Arg::Imm(win_group));
        }
        self.c.add_shl(t1, Reg::S2, t1, 3);

        // `t2 = off = va & 0o17777`; check `(off - win.start) < win.size` unsigned.
        self.c.op2(Op2::And, t2, va_reg, Arg::Imm(0o17777));
        self.c
            .op1(Op1::MovU16, va_reg, Arg::Mem1(t1, OFF_WIN_START));
        self.c.op2(Op2::Sub, va_reg, t2, va_reg);
        self.c.op1(Op1::MovU16, t3, Arg::Mem1(t1, OFF_WIN_SIZE));
        let j_win = self.c.cmp_jump(Cond::GreaterEqual, false, va_reg, t3);
        self.bail(j_win, insn_index, pc, EXIT_SOFT);

        // `va_reg = pa = win.base + off`.
        self.c.op1(Op1::MovU32, va_reg, Arg::Mem1(t1, OFF_WIN_BASE));
        self.c.op2(Op2::Add, va_reg, va_reg, t2);

        if is_write {
            self.emit_smc_check(va_reg, t1, t2, 1, insn_index, pc);
        }
    }

    /// Translate compile-time constant virtual address `addr` into physical address in `pa_reg`.
    #[allow(clippy::too_many_arguments)]
    fn emit_translate_const(
        &mut self,
        pa_reg: Reg,
        t1: Reg,
        t2: Reg,
        addr: u16,
        win_group: isize,
        need_even: bool,
        is_write: bool,
        insn_index: usize,
        pc: u16,
    ) {
        if need_even && (addr & 1 != 0) {
            let j = self.c.jump();
            self.bail(j, insn_index, pc, EXIT_SOFT);
            return;
        }
        let page = win_group + (addr >> 13) as isize;
        let win_off = page * 8;
        let off = (addr & 0o17777) as isize;

        self.c
            .op1(Op1::MovU16, t1, Arg::Mem1(Reg::S2, win_off + OFF_WIN_START));
        self.c.op2(Op2::Sub, t1, Arg::Imm(off), t1);
        self.c
            .op1(Op1::MovU16, t2, Arg::Mem1(Reg::S2, win_off + OFF_WIN_SIZE));
        let j_win = self.c.cmp_jump(Cond::GreaterEqual, false, t1, t2);
        self.bail(j_win, insn_index, pc, EXIT_SOFT);

        self.c.op1(
            Op1::MovU32,
            pa_reg,
            Arg::Mem1(Reg::S2, win_off + OFF_WIN_BASE),
        );
        if off != 0 {
            self.c.op2(Op2::Add, pa_reg, pa_reg, Arg::Imm(off));
        }

        if is_write {
            self.emit_smc_check(pa_reg, t1, t2, 1, insn_index, pc);
        }
    }

    /// Leaves the block if one of the `words` words (1, 2 or 4) at the physical address `pa_reg` is in a block, before the
    /// write ([`crate::code_map`]). `kb11-core-soft` then does the write, and the caller flushes.
    fn emit_smc_check(
        &mut self,
        pa_reg: Reg,
        t1: Reg,
        t2: Reg,
        words: usize,
        insn_index: usize,
        pc: u16,
    ) {
        // More words can reach into the next byte of a table.
        let load = if words == 1 { Op1::MovU8 } else { Op1::MovU16 };
        self.c.op2(Op2::Lshr, t1, pa_reg, Arg::Imm(9));
        self.c.op1(load, t2, Arg::Mem2(Reg::S3, t1, 0));
        let j_hot = self.c.cmp_jump(Cond::Equal, false, t2, Arg::Imm(0));

        self.c.op2(Op2::Lshr, t1, pa_reg, Arg::Imm(4));
        self.c.op1(Op1::MovP, t2, Arg::Mem1(Reg::S0, OFF_WORDS_PTR));
        self.c.op1(load, t2, Arg::Mem2(t2, t1, 0));
        self.c.op2(Op2::Lshr, t1, pa_reg, Arg::Imm(1));
        self.c.op2(Op2::And, t1, t1, Arg::Imm(7));
        self.c.op2(Op2::Lshr, t2, t2, t1);
        let bits = (1 << words) - 1;
        self.c.op2u(Op2::And, Flags::ZERO, t2, Arg::Imm(bits));
        let j_smc = self.c.jump_if(Cond::NotEqual);
        self.bail(j_smc, insn_index, pc, EXIT_SOFT);

        let ok = self.c.label();
        self.c.set_label(j_hot, ok);
    }

    /// Compute the virtual effective address of memory operand `op` into `ea_reg`.
    /// If the operand mutates a register via auto-inc/dec, stores the new 16-bit
    /// register value in `stage_slot` (`Arg::Mem1(Reg::Sp, stage_slot)`) and returns
    /// `Some((reg, stage_slot))` without mutating `ctx.r` yet.
    /// Clobbers `t1`, `t2`, `t3`.
    #[allow(clippy::too_many_arguments)]
    fn emit_eval_ea(
        &mut self,
        op: Operand,
        ea_reg: Reg,
        t1: Reg,
        t2: Reg,
        t3: Reg,
        pc_val: u16,
        prior_staged: Option<(u8, isize)>,
        stage_slot: isize,
        insn_index: usize,
        pc: u16,
    ) -> Option<(u8, isize)> {
        match op {
            Operand::Abs(a) | Operand::Rel(a) => {
                self.c.op1(Op1::Mov, ea_reg, Arg::Imm(a as isize));
                None
            }
            Operand::RelDef(a) => {
                self.emit_translate_const(ea_reg, t1, t2, a, 8, true, false, insn_index, pc);
                self.c
                    .op1(Op1::MovU16, ea_reg, Arg::Mem2(Reg::S1, ea_reg, 0));
                None
            }
            Operand::Ind(r) => {
                self.load_guest_reg(ea_reg, r, pc_val, prior_staged);
                None
            }
            Operand::AutoInc(r, step) => {
                self.load_guest_reg(ea_reg, r, pc_val, prior_staged);
                self.c
                    .op2(Op2::Add, t1, ea_reg, Arg::Imm(isize::from(step)));
                self.c.op2(Op2::And, t1, t1, Arg::Imm(0xffff));
                self.c.op1(Op1::MovU16, Arg::Mem1(Reg::Sp, stage_slot), t1);
                Some((r, stage_slot))
            }
            Operand::AutoIncDef(r) => {
                self.load_guest_reg(ea_reg, r, pc_val, prior_staged);
                self.c.op2(Op2::Add, t1, ea_reg, Arg::Imm(2));
                self.c.op2(Op2::And, t1, t1, Arg::Imm(0xffff));
                self.c.op1(Op1::MovU16, Arg::Mem1(Reg::Sp, stage_slot), t1);
                // Read indirect word from D space (since `r < 7`).
                self.emit_translate(ea_reg, t1, t2, t3, 8, true, false, false, insn_index, pc);
                self.c
                    .op1(Op1::MovU16, ea_reg, Arg::Mem2(Reg::S1, ea_reg, 0));
                Some((r, stage_slot))
            }
            Operand::AutoDec(r, step) => {
                self.load_guest_reg(ea_reg, r, pc_val, prior_staged);
                self.c
                    .op2(Op2::Sub, ea_reg, ea_reg, Arg::Imm(isize::from(step)));
                self.c.op2(Op2::And, ea_reg, ea_reg, Arg::Imm(0xffff));
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::Sp, stage_slot), ea_reg);
                Some((r, stage_slot))
            }
            Operand::AutoDecDef(r) => {
                self.load_guest_reg(ea_reg, r, pc_val, prior_staged);
                self.c.op2(Op2::Sub, ea_reg, ea_reg, Arg::Imm(2));
                self.c.op2(Op2::And, ea_reg, ea_reg, Arg::Imm(0xffff));
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::Sp, stage_slot), ea_reg);
                self.emit_translate(ea_reg, t1, t2, t3, 8, true, false, false, insn_index, pc);
                self.c
                    .op1(Op1::MovU16, ea_reg, Arg::Mem2(Reg::S1, ea_reg, 0));
                Some((r, stage_slot))
            }
            Operand::Index(r, disp) => {
                self.load_guest_reg(ea_reg, r, pc_val, prior_staged);
                if disp != 0 {
                    self.c
                        .op2(Op2::Add, ea_reg, ea_reg, Arg::Imm(disp as isize));
                    self.c.op2(Op2::And, ea_reg, ea_reg, Arg::Imm(0xffff));
                }
                None
            }
            Operand::IndexDef(r, disp) => {
                self.load_guest_reg(ea_reg, r, pc_val, prior_staged);
                if disp != 0 {
                    self.c
                        .op2(Op2::Add, ea_reg, ea_reg, Arg::Imm(disp as isize));
                    self.c.op2(Op2::And, ea_reg, ea_reg, Arg::Imm(0xffff));
                }
                self.emit_translate(ea_reg, t1, t2, t3, 8, true, false, false, insn_index, pc);
                self.c
                    .op1(Op1::MovU16, ea_reg, Arg::Mem2(Reg::S1, ea_reg, 0));
                None
            }
            Operand::Reg(_) | Operand::Imm(_) => unreachable!(),
        }
    }

    /// Read a read-only operand `op` into `val_reg` (masked to 8 or 16 bits).
    /// Returns staged auto-inc/dec `(reg, slot)` if any. Clobbers `t1..t3`.
    #[allow(clippy::too_many_arguments)]
    fn emit_read_operand(
        &mut self,
        op: Operand,
        byte: bool,
        val_reg: Reg,
        t1: Reg,
        t2: Reg,
        t3: Reg,
        pc_val: u16,
        prior_staged: Option<(u8, isize)>,
        stage_slot: isize,
        insn_index: usize,
        pc: u16,
    ) -> Option<(u8, isize)> {
        match op {
            Operand::Reg(r) => {
                self.load_guest_reg(val_reg, r, pc_val, prior_staged);
                if byte {
                    self.c.op2(Op2::And, val_reg, val_reg, Arg::Imm(0xff));
                }
                None
            }
            Operand::Imm(imm) => {
                let v = if byte { imm & 0xff } else { imm };
                self.c.op1(Op1::Mov, val_reg, Arg::Imm(v as isize));
                None
            }
            Operand::Abs(a) | Operand::Rel(a) => {
                self.emit_translate_const(val_reg, t1, t2, a, 8, !byte, false, insn_index, pc);
                let mov = if byte { Op1::MovU8 } else { Op1::MovU16 };
                self.c.op1(mov, val_reg, Arg::Mem2(Reg::S1, val_reg, 0));
                None
            }
            _ => {
                let staged = self.emit_eval_ea(
                    op,
                    val_reg,
                    t1,
                    t2,
                    t3,
                    pc_val,
                    prior_staged,
                    stage_slot,
                    insn_index,
                    pc,
                );
                self.emit_translate(val_reg, t1, t2, t3, 8, !byte, false, false, insn_index, pc);
                let mov = if byte { Op1::MovU8 } else { Op1::MovU16 };
                self.c.op1(mov, val_reg, Arg::Mem2(Reg::S1, val_reg, 0));
                staged
            }
        }
    }

    /// Resolve a writable destination `dst` (checking write window, alignment,
    /// kernel stack guard, and SMC). If `dst` is memory, stores its physical
    /// address into `SLOT_DST_PA` (and if `load_old`, reads old value into `old_reg`).
    /// If `dst` is a register and `load_old`, reads old value into `old_reg`.
    /// Returns staged auto-inc/dec `(reg, SLOT_DST_REG)` if any.
    #[allow(clippy::too_many_arguments)]
    fn emit_prepare_dst(
        &mut self,
        dst: Operand,
        byte: bool,
        load_old: bool,
        old_reg: Reg,
        t1: Reg,
        t2: Reg,
        t3: Reg,
        pc_val: u16,
        prior_staged: Option<(u8, isize)>,
        insn_index: usize,
        pc: u16,
    ) -> Option<(u8, isize)> {
        match dst {
            Operand::Reg(r) => {
                if load_old {
                    self.load_guest_reg(old_reg, r, pc_val, prior_staged);
                    if byte {
                        self.c.op2(Op2::And, old_reg, old_reg, Arg::Imm(0xff));
                    }
                }
                None
            }
            Operand::Abs(a) | Operand::Rel(a) => {
                self.emit_translate_const(old_reg, t1, t2, a, 16, !byte, true, insn_index, pc);
                self.c
                    .op1(Op1::Mov, Arg::Mem1(Reg::Sp, SLOT_DST_PA), old_reg);
                if load_old {
                    let mov = if byte { Op1::MovU8 } else { Op1::MovU16 };
                    self.c.op1(mov, old_reg, Arg::Mem2(Reg::S1, old_reg, 0));
                }
                None
            }
            _ => {
                let staged = self.emit_eval_ea(
                    dst,
                    old_reg,
                    t1,
                    t2,
                    t3,
                    pc_val,
                    prior_staged,
                    SLOT_DST_REG,
                    insn_index,
                    pc,
                );
                self.emit_translate(
                    old_reg,
                    t1,
                    t2,
                    t3,
                    16,
                    !byte,
                    true,
                    dst.is_stack(),
                    insn_index,
                    pc,
                );
                self.c
                    .op1(Op1::Mov, Arg::Mem1(Reg::Sp, SLOT_DST_PA), old_reg);
                if load_old {
                    let mov = if byte { Op1::MovU8 } else { Op1::MovU16 };
                    self.c.op1(mov, old_reg, Arg::Mem2(Reg::S1, old_reg, 0));
                }
                staged
            }
        }
    }

    /// Commit staged auto-inc/dec register updates (guaranteed past all bailouts).
    fn commit_staged(
        &mut self,
        src_staged: Option<(u8, isize)>,
        dst_staged: Option<(u8, isize)>,
        dst_written_reg: Option<u8>,
        tmp: Reg,
    ) {
        if let Some((sr, slot)) = src_staged {
            let shadowed =
                dst_staged.is_some_and(|(dr, _)| dr == sr) || dst_written_reg == Some(sr);
            if !shadowed {
                self.c.op1(Op1::MovU16, tmp, Arg::Mem1(Reg::Sp, slot));
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(sr)), tmp);
            }
        }
        if let Some((dr, slot)) = dst_staged
            && dst_written_reg != Some(dr)
        {
            self.c.op1(Op1::MovU16, tmp, Arg::Mem1(Reg::Sp, slot));
            self.c
                .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(dr)), tmp);
        }
    }

    /// Store result in `val_reg` (masked to 8 or 16 bits) into `dst`.
    /// For `MOVB` to a register (`sign_ext_reg == true`), sign-extends byte to 16 bits.
    /// For other byte ops to a register, preserves the high byte of the register.
    /// Note: if `dst` is `Operand::Reg(7)` (`PC`), leaves the new 16-bit PC in `R0`
    /// and does NOT write `ctx.r[7]` (caller jumps to `dispatch_stub`).
    fn commit_store(
        &mut self,
        dst: Operand,
        byte: bool,
        sign_ext_reg: bool,
        val_reg: Reg,
        tmp: Reg,
    ) {
        match dst {
            Operand::Reg(7) => {
                if byte && sign_ext_reg {
                    self.c.op1(Op1::MovS8, Reg::R0, val_reg);
                    self.c.op2(Op2::And, Reg::R0, Reg::R0, Arg::Imm(0xffff));
                } else if byte {
                    unreachable!("`commit_store_pc_byte_aware` has the other half of the PC");
                } else if val_reg != Reg::R0 {
                    self.c.op1(Op1::Mov, Reg::R0, val_reg);
                }
            }
            Operand::Reg(r) => {
                if byte && sign_ext_reg {
                    self.c.op1(Op1::MovS8, tmp, val_reg);
                    self.c
                        .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(r)), tmp);
                } else if byte {
                    // Little-endian host: low byte of `ctx.r[r]` is at `reg_off(r)`.
                    self.c
                        .op1(Op1::MovU8, Arg::Mem1(Reg::S0, Self::reg_off(r)), val_reg);
                } else {
                    self.c
                        .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(r)), val_reg);
                }
            }
            _ => {
                self.c.op1(Op1::Mov, tmp, Arg::Mem1(Reg::Sp, SLOT_DST_PA));
                let mov = if byte { Op1::MovU8 } else { Op1::MovU16 };
                self.c.op1(mov, Arg::Mem2(Reg::S1, tmp, 0), val_reg);
            }
        }
    }

    // ---- Condition-code helpers --------------------------------------------

    /// Update `S5` with `N` and `Z` from `val_reg` (masked to 8 or 16 bits),
    /// clearing `V`, and setting `C` according to `c_mode`:
    /// - `None`: preserve old `C`
    /// - `Some(false)`: clear `C`
    /// - `Some(true)`: set `C = 1`
    fn emit_nz_v0(
        &mut self,
        val_reg: Reg,
        byte: bool,
        c_mode: Option<bool>,
        live_cc: u8,
        t1: Reg,
        t2: Reg,
    ) {
        let writes = match c_mode {
            None => CC_N | CC_Z | CC_V,
            Some(_) => CC_ALL,
        };
        if live_cc & writes == 0 {
            return;
        }
        // Start `t1` with C bit.
        match c_mode {
            None => {
                self.c.op2(Op2::And, t1, Reg::S5, Arg::Imm(1));
            }
            Some(false) => {
                self.c.op1(Op1::Mov, t1, Arg::Imm(0));
            }
            Some(true) => {
                self.c.op1(Op1::Mov, t1, Arg::Imm(1));
            }
        }
        if live_cc & CC_N != 0 {
            let shift = if byte { 4 } else { 12 };
            self.c.op2(Op2::Lshr, t2, val_reg, Arg::Imm(shift));
            self.c.op2(Op2::And, t2, t2, Arg::Imm(isize::from(CC_N)));
            self.c.op2(Op2::Or, t1, t1, t2);
        }
        if live_cc & CC_Z != 0 {
            self.c.op2u(Op2::Sub, Flags::ZERO, val_reg, Arg::Imm(0));
            self.c.mov_flag(t2, Cond::Equal, false);
            self.c.add_shl(t1, t1, t2, 2);
        }
        self.c.op1(Op1::Mov, Reg::S5, t1);
    }

    /// Compute `N` (bit 3) and `Z` (bit 2) of `val_reg` OR'd into `cc_reg`.
    fn or_nz(&mut self, cc_reg: Reg, val_reg: Reg, byte: bool, live_cc: u8, tmp: Reg) {
        if live_cc & CC_N != 0 {
            let shift = if byte { 4 } else { 12 };
            self.c.op2(Op2::Lshr, tmp, val_reg, Arg::Imm(shift));
            self.c.op2(Op2::And, tmp, tmp, Arg::Imm(isize::from(CC_N)));
            self.c.op2(Op2::Or, cc_reg, cc_reg, tmp);
        }
        if live_cc & CC_Z != 0 {
            self.c.op2u(Op2::Sub, Flags::ZERO, val_reg, Arg::Imm(0));
            self.c.mov_flag(tmp, Cond::Equal, false);
            self.c.add_shl(cc_reg, cc_reg, tmp, 2);
        }
    }

    /// Emit `S4 -= insns_len` and jump to `target_vpc`:
    /// - Intra-page target: `rewritable_jump` chained later via `EXIT_CHAIN`.
    /// - Cross-page target: jump via `dispatch_stub`.
    fn emit_static_exit(&mut self, target_vpc: u16, slot: usize) {
        self.c.op2(
            Op2::Sub,
            Reg::S4,
            Reg::S4,
            Arg::Imm(self.insns_len as isize),
        );
        if (target_vpc >> 13) == (self.start_vpc >> 13) {
            let j = self.c.rewritable_jump();
            self.chains.push(PendingChain {
                slot,
                target_vpc,
                jump: j,
            });
        } else {
            self.c.op1(Op1::Mov, Reg::R0, Arg::Imm(target_vpc as isize));
            let j = self.c.jump();
            self.c.set_target(j, self.stubs.dispatch);
        }
    }

    /// Emit `S4 -= insns_len` and jump to `dispatch_stub` with target PC in `R0`.
    fn emit_dynamic_exit(&mut self) {
        self.c.op2(
            Op2::Sub,
            Reg::S4,
            Reg::S4,
            Arg::Imm(self.insns_len as isize),
        );
        let j = self.c.jump();
        self.c.set_target(j, self.stubs.dispatch);
    }

    /// Emit conditional jump on PDP-11 branch opcode `op` testing `S5`.
    fn emit_branch_cond(&mut self, op: Op) -> Jump {
        match op {
            Op::Bne => {
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(4));
                self.c.jump_if(Cond::Equal)
            }
            Op::Beq => {
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(4));
                self.c.jump_if(Cond::NotEqual)
            }
            Op::Bpl => {
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(8));
                self.c.jump_if(Cond::Equal)
            }
            Op::Bmi => {
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(8));
                self.c.jump_if(Cond::NotEqual)
            }
            Op::Bvc => {
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(2));
                self.c.jump_if(Cond::Equal)
            }
            Op::Bvs => {
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(2));
                self.c.jump_if(Cond::NotEqual)
            }
            Op::Bcc => {
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(1));
                self.c.jump_if(Cond::Equal)
            }
            Op::Bcs => {
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(1));
                self.c.jump_if(Cond::NotEqual)
            }
            Op::Bhi => {
                // !C && !Z  <=>  (cc & 5) == 0
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(5));
                self.c.jump_if(Cond::Equal)
            }
            Op::Blos => {
                // C || Z  <=>  (cc & 5) != 0
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(5));
                self.c.jump_if(Cond::NotEqual)
            }
            Op::Bge | Op::Blt => {
                // N == V  <=>  (((cc >> 2) ^ cc) & 2) == 0
                self.c.op2(Op2::Lshr, Reg::R0, Reg::S5, Arg::Imm(2));
                self.c.op2(Op2::Xor, Reg::R0, Reg::R0, Reg::S5);
                self.c.op2u(Op2::And, Flags::ZERO, Reg::R0, Arg::Imm(2));
                let cond = if op == Op::Bge {
                    Cond::Equal
                } else {
                    Cond::NotEqual
                };
                self.c.jump_if(cond)
            }
            Op::Bgt | Op::Ble => {
                // !Z && (N == V)  <=>  ((((cc >> 2) ^ cc) & 2) | (cc & 4)) == 0
                self.c.op2(Op2::Lshr, Reg::R0, Reg::S5, Arg::Imm(2));
                self.c.op2(Op2::Xor, Reg::R0, Reg::R0, Reg::S5);
                self.c.op2(Op2::And, Reg::R0, Reg::R0, Arg::Imm(2));
                self.c.op2(Op2::And, Reg::R1, Reg::S5, Arg::Imm(4));
                self.c.op2u(Op2::Or, Flags::ZERO, Reg::R0, Reg::R1);
                let cond = if op == Op::Bgt {
                    Cond::Equal
                } else {
                    Cond::NotEqual
                };
                self.c.jump_if(cond)
            }
            _ => unreachable!("not a conditional branch: {op:?}"),
        }
    }

    // ---- Instruction emission ----------------------------------------------

    fn emit_insn(&mut self, idx: usize, insn: &DecodedInsn) {
        let pc = insn.pc;
        let live = insn.live_cc;

        match insn.op {
            Op::Mov | Op::Movb => {
                let byte = insn.op == Op::Movb;
                let src = insn.src.unwrap();
                let dst = insn.dst.unwrap();
                let src_staged = self.emit_read_operand(
                    src,
                    byte,
                    Reg::R0,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    insn.src_pc,
                    None,
                    SLOT_SRC_REG,
                    idx,
                    pc,
                );
                // Save `src` value if `dst` needs memory translation (which uses `R1..R4`).
                let need_spill = !matches!(dst, Operand::Reg(_));
                if need_spill {
                    self.c
                        .op1(Op1::MovU16, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL), Reg::R0);
                }
                let dst_staged = self.emit_prepare_dst(
                    dst,
                    byte,
                    false,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    Reg::R4,
                    insn.next_pc,
                    src_staged,
                    idx,
                    pc,
                );
                if need_spill {
                    self.c
                        .op1(Op1::MovU16, Reg::R0, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL));
                }
                let dst_reg = match dst {
                    Operand::Reg(r) => Some(r),
                    _ => None,
                };
                self.commit_staged(src_staged, dst_staged, dst_reg, Reg::R2);
                self.emit_nz_v0(Reg::R0, byte, None, live, Reg::R2, Reg::R3);
                self.commit_store(dst, byte, true, Reg::R0, Reg::R2);
                if dst.is_pc_reg() {
                    self.emit_dynamic_exit();
                }
            }

            Op::Cmp | Op::Cmpb => {
                let byte = insn.op == Op::Cmpb;
                let mask = if byte { 0xff } else { 0xffff };
                let src = insn.src.unwrap();
                let dst = insn.dst.unwrap();
                let src_staged = self.emit_read_operand(
                    src,
                    byte,
                    Reg::R0,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    insn.src_pc,
                    None,
                    SLOT_SRC_REG,
                    idx,
                    pc,
                );
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL), Reg::R0);
                let dst_staged = self.emit_read_operand(
                    dst,
                    byte,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    Reg::R4,
                    insn.next_pc,
                    src_staged,
                    SLOT_DST_REG,
                    idx,
                    pc,
                );
                self.c
                    .op1(Op1::MovU16, Reg::R0, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL));
                self.commit_staged(src_staged, dst_staged, None, Reg::R2);

                if live != 0 {
                    // `CMP src, dst` computes `src - dst` (`R0 - R1`).
                    self.c.op2(Op2::Sub, Reg::R2, Reg::R0, Reg::R1);
                    self.c.op2(Op2::And, Reg::R3, Reg::R2, Arg::Imm(mask));
                    // `C` = borrow (`src < dst` <=> bit 8/16 of `R2`).
                    let c_shift = if byte { 8 } else { 16 };
                    if live & CC_C != 0 {
                        self.c.op2(Op2::Lshr, Reg::R4, Reg::R2, Arg::Imm(c_shift));
                        self.c.op2(Op2::And, Reg::R4, Reg::R4, Arg::Imm(1));
                    } else {
                        self.c.op1(Op1::Mov, Reg::R4, Arg::Imm(0));
                    }
                    if live & CC_V != 0 {
                        // `V = ((src ^ dst) & (src ^ res) & sign) != 0`
                        let v_shift = if byte { 6 } else { 14 };
                        self.c.op2(Op2::Xor, Reg::R5, Reg::R0, Reg::R1);
                        self.c.op2(Op2::Xor, Reg::R2, Reg::R0, Reg::R3);
                        self.c.op2(Op2::And, Reg::R5, Reg::R5, Reg::R2);
                        self.c.op2(Op2::Lshr, Reg::R5, Reg::R5, Arg::Imm(v_shift));
                        self.c.op2(Op2::And, Reg::R5, Reg::R5, Arg::Imm(2));
                        self.c.op2(Op2::Or, Reg::R4, Reg::R4, Reg::R5);
                    }
                    self.or_nz(Reg::R4, Reg::R3, byte, live, Reg::R5);
                    self.c.op1(Op1::Mov, Reg::S5, Reg::R4);
                }
            }

            Op::Bit | Op::Bitb => {
                let byte = insn.op == Op::Bitb;
                let src = insn.src.unwrap();
                let dst = insn.dst.unwrap();
                let src_staged = self.emit_read_operand(
                    src,
                    byte,
                    Reg::R0,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    insn.src_pc,
                    None,
                    SLOT_SRC_REG,
                    idx,
                    pc,
                );
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL), Reg::R0);
                let dst_staged = self.emit_read_operand(
                    dst,
                    byte,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    Reg::R4,
                    insn.next_pc,
                    src_staged,
                    SLOT_DST_REG,
                    idx,
                    pc,
                );
                self.c
                    .op1(Op1::MovU16, Reg::R0, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL));
                self.commit_staged(src_staged, dst_staged, None, Reg::R2);

                if live & (CC_N | CC_Z | CC_V) != 0 {
                    self.c.op2(Op2::And, Reg::R0, Reg::R0, Reg::R1);
                    self.emit_nz_v0(Reg::R0, byte, None, live, Reg::R2, Reg::R3);
                }
            }

            Op::Bic | Op::Bicb | Op::Bis | Op::Bisb | Op::Add | Op::Sub => {
                let byte = matches!(insn.op, Op::Bicb | Op::Bisb);
                let src = insn.src.unwrap();
                let dst = insn.dst.unwrap();
                let src_staged = self.emit_read_operand(
                    src,
                    byte,
                    Reg::R0,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    insn.src_pc,
                    None,
                    SLOT_SRC_REG,
                    idx,
                    pc,
                );
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL), Reg::R0);
                let dst_staged = self.emit_prepare_dst(
                    dst,
                    byte,
                    true,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    Reg::R4,
                    insn.next_pc,
                    src_staged,
                    idx,
                    pc,
                );
                self.c
                    .op1(Op1::MovU16, Reg::R0, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL));
                // A byte goes only to the low half of a register: its high half then comes from the step of the source, as in
                // `BISB (R1)+,R1`.
                let dst_reg = match dst {
                    Operand::Reg(r) if !byte => Some(r),
                    _ => None,
                };
                self.commit_staged(src_staged, dst_staged, dst_reg, Reg::R2);

                // `R0` = src, `R1` = old dst. Result goes into `R2`.
                match insn.op {
                    Op::Bic | Op::Bicb => {
                        self.c.op2(Op2::Xor, Reg::R3, Reg::R0, Arg::Imm(-1));
                        self.c.op2(Op2::And, Reg::R2, Reg::R1, Reg::R3);
                        self.emit_nz_v0(Reg::R2, byte, None, live, Reg::R3, Reg::R4);
                    }
                    Op::Bis | Op::Bisb => {
                        self.c.op2(Op2::Or, Reg::R2, Reg::R1, Reg::R0);
                        self.emit_nz_v0(Reg::R2, byte, None, live, Reg::R3, Reg::R4);
                    }
                    Op::Add => {
                        self.c.op2(Op2::Add, Reg::R3, Reg::R1, Reg::R0);
                        self.c.op2(Op2::And, Reg::R2, Reg::R3, Arg::Imm(0xffff));
                        if live != 0 {
                            if live & CC_C != 0 {
                                self.c.op2(Op2::Lshr, Reg::R4, Reg::R3, Arg::Imm(16));
                                self.c.op2(Op2::And, Reg::R4, Reg::R4, Arg::Imm(1));
                            } else {
                                self.c.op1(Op1::Mov, Reg::R4, Arg::Imm(0));
                            }
                            if live & CC_V != 0 {
                                // `V = ((s ^ sum) & (d ^ sum)) >> 14 & 2`
                                self.c.op2(Op2::Xor, Reg::R5, Reg::R0, Reg::R2);
                                self.c.op2(Op2::Xor, Reg::R3, Reg::R1, Reg::R2);
                                self.c.op2(Op2::And, Reg::R5, Reg::R5, Reg::R3);
                                self.c.op2(Op2::Lshr, Reg::R5, Reg::R5, Arg::Imm(14));
                                self.c.op2(Op2::And, Reg::R5, Reg::R5, Arg::Imm(2));
                                self.c.op2(Op2::Or, Reg::R4, Reg::R4, Reg::R5);
                            }
                            self.or_nz(Reg::R4, Reg::R2, false, live, Reg::R5);
                            self.c.op1(Op1::Mov, Reg::S5, Reg::R4);
                        }
                    }
                    Op::Sub => {
                        // `SUB src, dst` computes `dst - src` (`R1 - R0`).
                        self.c.op2(Op2::Sub, Reg::R3, Reg::R1, Reg::R0);
                        self.c.op2(Op2::And, Reg::R2, Reg::R3, Arg::Imm(0xffff));
                        if live != 0 {
                            if live & CC_C != 0 {
                                self.c.op2(Op2::Lshr, Reg::R4, Reg::R3, Arg::Imm(16));
                                self.c.op2(Op2::And, Reg::R4, Reg::R4, Arg::Imm(1));
                            } else {
                                self.c.op1(Op1::Mov, Reg::R4, Arg::Imm(0));
                            }
                            if live & CC_V != 0 {
                                // `V = ((s ^ d) & (d ^ diff)) >> 14 & 2`
                                self.c.op2(Op2::Xor, Reg::R5, Reg::R0, Reg::R1);
                                self.c.op2(Op2::Xor, Reg::R3, Reg::R1, Reg::R2);
                                self.c.op2(Op2::And, Reg::R5, Reg::R5, Reg::R3);
                                self.c.op2(Op2::Lshr, Reg::R5, Reg::R5, Arg::Imm(14));
                                self.c.op2(Op2::And, Reg::R5, Reg::R5, Arg::Imm(2));
                                self.c.op2(Op2::Or, Reg::R4, Reg::R4, Reg::R5);
                            }
                            self.or_nz(Reg::R4, Reg::R2, false, live, Reg::R5);
                            self.c.op1(Op1::Mov, Reg::S5, Reg::R4);
                        }
                    }
                    _ => unreachable!(),
                }
                self.commit_store_pc_byte_aware(dst, byte, false, insn.next_pc, Reg::R2, Reg::R3);
                if dst.is_pc_reg() {
                    self.emit_dynamic_exit();
                }
            }

            Op::Tst | Op::Tstb => {
                let byte = insn.op == Op::Tstb;
                let dst = insn.dst.unwrap();
                let dst_staged = self.emit_read_operand(
                    dst,
                    byte,
                    Reg::R0,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    insn.next_pc,
                    None,
                    SLOT_DST_REG,
                    idx,
                    pc,
                );
                self.commit_staged(None, dst_staged, None, Reg::R2);
                self.emit_nz_v0(Reg::R0, byte, Some(false), live, Reg::R2, Reg::R3);
            }

            Op::Clr | Op::Clrb => {
                let byte = insn.op == Op::Clrb;
                let dst = insn.dst.unwrap();
                // CLR still requires write permission on memory (RMW in KB11).
                let dst_staged = self.emit_prepare_dst(
                    dst,
                    byte,
                    false,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    Reg::R4,
                    insn.next_pc,
                    None,
                    idx,
                    pc,
                );
                let dst_reg = match dst {
                    Operand::Reg(r) => Some(r),
                    _ => None,
                };
                self.commit_staged(None, dst_staged, dst_reg, Reg::R2);
                if live != 0 {
                    self.c.op1(Op1::Mov, Reg::S5, Arg::Imm(isize::from(CC_Z)));
                }
                self.c.op1(Op1::Mov, Reg::R0, Arg::Imm(0));
                self.commit_store_pc_byte_aware(dst, byte, false, insn.next_pc, Reg::R0, Reg::R2);
                if dst.is_pc_reg() {
                    self.emit_dynamic_exit();
                }
            }

            Op::Com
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
                self.emit_single_rmw(idx, insn);
            }

            Op::Xor => {
                let src_reg = ((insn.word >> 6) & 7) as u8;
                let dst = insn.dst.unwrap();
                // Read `source` BEFORE `dst` evaluates (`exec.rs:472`).
                self.load_guest_reg(Reg::R0, src_reg, insn.src_pc, None);
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL), Reg::R0);
                let dst_staged = self.emit_prepare_dst(
                    dst,
                    false,
                    true,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    Reg::R4,
                    insn.next_pc,
                    None,
                    idx,
                    pc,
                );
                self.c
                    .op1(Op1::MovU16, Reg::R0, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL));
                let dst_reg = match dst {
                    Operand::Reg(r) => Some(r),
                    _ => None,
                };
                self.commit_staged(None, dst_staged, dst_reg, Reg::R2);
                self.c.op2(Op2::Xor, Reg::R2, Reg::R1, Reg::R0);
                self.emit_nz_v0(Reg::R2, false, None, live, Reg::R3, Reg::R4);
                self.commit_store(dst, false, false, Reg::R2, Reg::R3);
                if dst.is_pc_reg() {
                    self.emit_dynamic_exit();
                }
            }

            Op::Mul => {
                let reg = ((insn.word >> 6) & 7) as u8;
                let src = insn.dst.unwrap();
                let staged = self.emit_read_operand(
                    src,
                    false,
                    Reg::R0,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    insn.next_pc,
                    None,
                    SLOT_DST_REG,
                    idx,
                    pc,
                );
                // Commit operand auto-inc/dec BEFORE reading `r[reg]` (`exec.rs:254`).
                self.commit_staged(None, staged, None, Reg::R2);
                self.c.op1(Op1::MovS16, Reg::R0, Reg::R0);
                self.c
                    .op1(Op1::MovS16, Reg::R1, Arg::Mem1(Reg::S0, Self::reg_off(reg)));
                self.c.op2(Op2::Mul, Reg::R2, Reg::R1, Reg::R0);
                // Write `r[reg] = product >> 16` then `r[reg | 1] = product as u16`.
                // Note order matches `exec.rs:257-258` when `reg` is odd (`reg | 1 == reg`)!
                self.c.op2(Op2::Lshr, Reg::R3, Reg::R2, Arg::Imm(16));
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(reg)), Reg::R3);
                self.c.op1(
                    Op1::MovU16,
                    Arg::Mem1(Reg::S0, Self::reg_off(reg | 1)),
                    Reg::R2,
                );
                if live != 0 {
                    self.c.op1(Op1::Mov, Reg::R4, Arg::Imm(0));
                    if live & CC_N != 0 {
                        // Sign bit of 32-bit signed product is bit 31.
                        self.c.op2(Op2::Lshr, Reg::R3, Reg::R2, Arg::Imm(28));
                        self.c.op2(Op2::And, Reg::R3, Reg::R3, Arg::Imm(8));
                        self.c.op2(Op2::Or, Reg::R4, Reg::R4, Reg::R3);
                    }
                    if live & CC_Z != 0 {
                        self.c.op1(Op1::MovS32, Reg::R3, Reg::R2);
                        self.c.op2u(Op2::Sub, Flags::ZERO, Reg::R3, Arg::Imm(0));
                        self.c.mov_flag(Reg::R3, Cond::Equal, false);
                        self.c.add_shl(Reg::R4, Reg::R4, Reg::R3, 2);
                    }
                    if live & CC_C != 0 {
                        // `C = (product as i16 as i32) != product`.
                        self.c.op1(Op1::MovS16, Reg::R3, Reg::R2);
                        self.c.op1(Op1::MovS32, Reg::R5, Reg::R2);
                        self.c.op2u(Op2::Sub, Flags::ZERO, Reg::R3, Reg::R5);
                        self.c.mov_flag(Reg::R3, Cond::NotEqual, false);
                        self.c.op2(Op2::Or, Reg::R4, Reg::R4, Reg::R3);
                    }
                    self.c.op1(Op1::Mov, Reg::S5, Reg::R4);
                }
            }

            Op::Div | Op::Ash | Op::Ashc => {
                let reg = ((insn.word >> 6) & 7) as u8;
                let src = insn.dst.unwrap();
                let staged = self.emit_read_operand(
                    src,
                    false,
                    Reg::R2,
                    Reg::R0,
                    Reg::R1,
                    Reg::R3,
                    insn.next_pc,
                    None,
                    SLOT_DST_REG,
                    idx,
                    pc,
                );
                self.commit_staged(None, staged, None, Reg::R0);
                // Call `extern "C" fn(&mut JitContext, u32, u32) -> u32`.
                self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(isize::from(reg)));
                self.c.op1(Op1::Mov32, Reg::R2, Reg::R2);
                let addr = match insn.op {
                    Op::Div => helper3(helper_div),
                    Op::Ash => helper3(helper_ash),
                    Op::Ashc => helper3(helper_ashc),
                    _ => unreachable!(),
                };
                self.c.call_addr(
                    Sig::new3(ArgType::Int32, ArgType::Ptr, ArgType::Int32, ArgType::Int32),
                    addr,
                );
                if live != 0 {
                    self.c.op1(Op1::MovU32, Reg::S5, Reg::R0);
                }
            }

            Op::Ccc => {
                let bits = (insn.word & 0o17) as isize;
                if bits != 0 && live & (bits as u8) != 0 {
                    if insn.word & 0o20 != 0 {
                        self.c.op2(Op2::Or, Reg::S5, Reg::S5, Arg::Imm(bits));
                    } else {
                        self.c
                            .op2(Op2::And, Reg::S5, Reg::S5, Arg::Imm(!bits & 0o17));
                    }
                }
            }

            Op::Br => {
                let target = insn
                    .next_pc
                    .wrapping_add(crate::decode::branch_offset(insn.word));
                self.emit_static_exit(target, 0);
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
                let taken = insn
                    .next_pc
                    .wrapping_add(crate::decode::branch_offset(insn.word));
                let fallthrough = insn.next_pc;
                let j_taken = self.emit_branch_cond(insn.op);
                self.emit_static_exit(fallthrough, 0);
                let taken_lbl = self.c.label();
                self.c.set_label(j_taken, taken_lbl);
                self.emit_static_exit(taken, 1);
            }

            Op::Sob => {
                let reg = ((insn.word >> 6) & 7) as u8;
                let taken = insn.next_pc.wrapping_sub((insn.word & 0o77) << 1);
                let fallthrough = insn.next_pc;
                self.c
                    .op1(Op1::MovU16, Reg::R0, Arg::Mem1(Reg::S0, Self::reg_off(reg)));
                self.c.op2(Op2::Sub, Reg::R0, Reg::R0, Arg::Imm(1));
                self.c.op2(Op2::And, Reg::R0, Reg::R0, Arg::Imm(0xffff));
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(reg)), Reg::R0);
                let j_taken = self.c.cmp_jump(Cond::NotEqual, false, Reg::R0, Arg::Imm(0));
                self.emit_static_exit(fallthrough, 0);
                let taken_lbl = self.c.label();
                self.c.set_label(j_taken, taken_lbl);
                self.emit_static_exit(taken, 1);
            }

            Op::Jmp => {
                let dst = insn.dst.unwrap();
                match dst {
                    Operand::Abs(target) | Operand::Rel(target) => {
                        self.emit_static_exit(target, 0);
                    }
                    _ => {
                        let staged = self.emit_eval_ea(
                            dst,
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            insn.next_pc,
                            None,
                            SLOT_DST_REG,
                            idx,
                            pc,
                        );
                        self.commit_staged(None, staged, None, Reg::R2);
                        self.emit_dynamic_exit();
                    }
                }
            }

            Op::Jsr => {
                let link = ((insn.word >> 6) & 7) as u8;
                let dst = insn.dst.unwrap();
                let static_target = match dst {
                    Operand::Abs(t) | Operand::Rel(t) => Some(t),
                    _ => None,
                };
                let dst_staged = if static_target.is_none() {
                    let s = self.emit_eval_ea(
                        dst,
                        Reg::R0,
                        Reg::R1,
                        Reg::R2,
                        Reg::R3,
                        insn.next_pc,
                        None,
                        SLOT_DST_REG,
                        idx,
                        pc,
                    );
                    self.c
                        .op1(Op1::MovU16, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL), Reg::R0);
                    s
                } else {
                    None
                };

                // Prepare push at `new_sp = SP - 2` (checked before any mutation!).
                self.c
                    .op1(Op1::MovU16, Reg::R1, Arg::Mem1(Reg::S0, Self::reg_off(6)));
                self.c.op2(Op2::Sub, Reg::R1, Reg::R1, Arg::Imm(2));
                self.c.op2(Op2::And, Reg::R1, Reg::R1, Arg::Imm(0xffff));
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::Sp, SLOT_DST_PA), Reg::R1);
                self.emit_translate(
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    Reg::R4,
                    16,
                    true,
                    true,
                    true,
                    idx,
                    pc,
                );

                // Commit: staged dst reg, push old link, SP = new_sp, link = next_pc.
                self.commit_staged(None, dst_staged, None, Reg::R2);
                if link == 7 {
                    self.c
                        .op1(Op1::Mov, Reg::R2, Arg::Imm(insn.next_pc as isize));
                } else {
                    self.c.op1(
                        Op1::MovU16,
                        Reg::R2,
                        Arg::Mem1(Reg::S0, Self::reg_off(link)),
                    );
                }
                self.c
                    .op1(Op1::MovU16, Arg::Mem2(Reg::S1, Reg::R1, 0), Reg::R2);
                self.c
                    .op1(Op1::MovU16, Reg::R2, Arg::Mem1(Reg::Sp, SLOT_DST_PA));
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(6)), Reg::R2);
                if link < 7 {
                    self.c.op1(
                        Op1::MovU16,
                        Arg::Mem1(Reg::S0, Self::reg_off(link)),
                        Arg::Imm(insn.next_pc as isize),
                    );
                }

                if let Some(target) = static_target {
                    self.emit_static_exit(target, 0);
                } else {
                    self.c
                        .op1(Op1::MovU16, Reg::R0, Arg::Mem1(Reg::Sp, SLOT_SRC_VAL));
                    self.emit_dynamic_exit();
                }
            }

            Op::Rts => {
                let link = (insn.word & 7) as u8;
                // Read `[SP]` via D-read window before mutating SP or link.
                self.c
                    .op1(Op1::MovU16, Reg::R1, Arg::Mem1(Reg::S0, Self::reg_off(6)));
                self.c
                    .op1(Op1::MovU16, Arg::Mem1(Reg::Sp, SLOT_DST_PA), Reg::R1);
                self.emit_translate(
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    Reg::R4,
                    8,
                    true,
                    false,
                    false,
                    idx,
                    pc,
                );
                // `R2 = popped word`, `R3 = old_sp`.
                self.c
                    .op1(Op1::MovU16, Reg::R2, Arg::Mem2(Reg::S1, Reg::R1, 0));
                self.c
                    .op1(Op1::MovU16, Reg::R3, Arg::Mem1(Reg::Sp, SLOT_DST_PA));
                match link {
                    7 => {
                        // `RTS PC`: SP += 2, target = popped.
                        self.c.op2(Op2::Add, Reg::R3, Reg::R3, Arg::Imm(2));
                        self.c
                            .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(6)), Reg::R3);
                        self.c.op1(Op1::Mov, Reg::R0, Reg::R2);
                    }
                    6 => {
                        // `RTS SP`: target = old SP, SP = popped.
                        self.c.op1(Op1::Mov, Reg::R0, Reg::R3);
                        self.c
                            .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(6)), Reg::R2);
                    }
                    _ => {
                        // `RTS Rn`: target = old Rn, SP += 2, Rn = popped.
                        self.c.op1(
                            Op1::MovU16,
                            Reg::R0,
                            Arg::Mem1(Reg::S0, Self::reg_off(link)),
                        );
                        self.c.op2(Op2::Add, Reg::R3, Reg::R3, Arg::Imm(2));
                        self.c
                            .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(6)), Reg::R3);
                        self.c.op1(
                            Op1::MovU16,
                            Arg::Mem1(Reg::S0, Self::reg_off(link)),
                            Reg::R2,
                        );
                    }
                }
                self.emit_dynamic_exit();
            }

            Op::Cfcc
            | Op::Setf
            | Op::Setd
            | Op::Seti
            | Op::Setl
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
            | Op::Clrf
            | Op::Tstf
            | Op::Absf
            | Op::Negf
            | Op::Ldcif
            | Op::Stcfi
            | Op::Ldexp
            | Op::Stexp => {
                self.emit_fpp(idx, insn);
            }

            _ => unreachable!("decoder emitted unsupported op {:?}", insn.op),
        }
    }

    /// Translate an even virtual address in `va_reg` spanning `span_bytes` (2, 4, or 8)
    /// into a physical address in `va_reg`. Bails atomically if unaligned, out of window,
    /// crossing a page boundary, failing kernel stack guard, or hitting SMC on either end.
    #[allow(clippy::too_many_arguments)]
    fn emit_translate_span(
        &mut self,
        va_reg: Reg,
        t1: Reg,
        t2: Reg,
        t3: Reg,
        win_group: isize,
        span_bytes: isize,
        is_write: bool,
        is_stack: bool,
        insn_index: usize,
        pc: u16,
    ) {
        if span_bytes == 2 {
            self.emit_translate(
                va_reg, t1, t2, t3, win_group, true, is_write, is_stack, insn_index, pc,
            );
            return;
        }
        // Check even alignment.
        self.c.op2u(Op2::And, Flags::ZERO, va_reg, Arg::Imm(1));
        let j_odd = self.c.jump_if(Cond::NotEqual);
        self.bail(j_odd, insn_index, pc, EXIT_SOFT);

        if is_write && is_stack && self.kernel {
            self.c
                .op1(Op1::MovU32, t1, Arg::Mem1(Reg::S0, OFF_STACK_GUARD));
            let j1 = self.c.cmp_jump(Cond::Less, false, va_reg, t1);
            self.bail(j1, insn_index, pc, EXIT_SOFT);
            let j2 = self
                .c
                .cmp_jump(Cond::GreaterEqual, false, va_reg, Arg::Imm(0o177776));
            self.bail(j2, insn_index, pc, EXIT_SOFT);
        }

        // `t1 = &windows[win_group + (va >> 13)]`.
        self.c.op2(Op2::Lshr, t1, va_reg, Arg::Imm(13));
        if win_group != 0 {
            self.c.op2(Op2::Add, t1, t1, Arg::Imm(win_group));
        }
        self.c.add_shl(t1, Reg::S2, t1, 3);

        // `t2 = off = va & 0o17777`. Check start (`off - start < size`) AND end
        // (`(off - start) + (span_bytes - 2) < size`), which also rejects page crossings.
        self.c.op2(Op2::And, t2, va_reg, Arg::Imm(0o17777));
        self.c
            .op1(Op1::MovU16, va_reg, Arg::Mem1(t1, OFF_WIN_START));
        self.c.op2(Op2::Sub, va_reg, t2, va_reg);
        self.c.op1(Op1::MovU16, t3, Arg::Mem1(t1, OFF_WIN_SIZE));
        let j_w1 = self.c.cmp_jump(Cond::GreaterEqual, false, va_reg, t3);
        self.bail(j_w1, insn_index, pc, EXIT_SOFT);
        self.c
            .op2(Op2::Add, va_reg, va_reg, Arg::Imm(span_bytes - 2));
        let j_w2 = self.c.cmp_jump(Cond::GreaterEqual, false, va_reg, t3);
        self.bail(j_w2, insn_index, pc, EXIT_SOFT);

        // `va_reg = pa = win.base + off`.
        self.c.op1(Op1::MovU32, va_reg, Arg::Mem1(t1, OFF_WIN_BASE));
        self.c.op2(Op2::Add, va_reg, va_reg, t2);

        if is_write {
            self.emit_smc_check(va_reg, t1, t2, span_bytes as usize / 2, insn_index, pc);
        }
    }

    /// Load `words` (2 or 4) PDP-11 big-endian-word-ordered 16-bit chunks from
    /// `[S1 + pa_reg]` into `ctx.fpp_tmp` (host little-endian `u64`: w0 at +6, w3 at +0).
    fn emit_load_fpp_tmp(&mut self, pa_reg: Reg, words: usize, tmp: Reg, addr: Reg) {
        if words == 2 {
            self.c
                .op1(Op1::MovU32, Arg::Mem1(Reg::S0, OFF_FPP_TMP), Arg::Imm(0));
        }
        self.c.op2(Op2::Add, addr, Reg::S1, pa_reg);
        for k in 0..words {
            let src_off = (2 * k) as isize;
            let dst_off = OFF_FPP_TMP + (6 - 2 * k) as isize;
            self.c.op1(Op1::MovU16, tmp, Arg::Mem1(addr, src_off));
            self.c.op1(Op1::MovU16, Arg::Mem1(Reg::S0, dst_off), tmp);
        }
    }

    /// Store `words` (2 or 4) 16-bit chunks from `ctx.fpp_tmp` into `[S1 + pa_reg]`.
    fn emit_store_fpp_tmp(&mut self, pa_reg: Reg, words: usize, tmp: Reg, addr: Reg) {
        self.c.op2(Op2::Add, addr, Reg::S1, pa_reg);
        for k in 0..words {
            let src_off = OFF_FPP_TMP + (6 - 2 * k) as isize;
            let dst_off = (2 * k) as isize;
            self.c.op1(Op1::MovU16, tmp, Arg::Mem1(Reg::S0, src_off));
            self.c.op1(Op1::MovU16, Arg::Mem1(addr, dst_off), tmp);
        }
    }

    /// Emit `if R0 != 0 { exit(EXIT_TRAP) at idx + 1, next_pc }` after a completed FP helper.
    fn emit_check_fpp_trap(&mut self, idx: usize, next_pc: u16) {
        self.c.op1(Op1::MovU32, Reg::R0, Reg::R0);
        let j = self.c.cmp_jump(Cond::NotEqual, false, Reg::R0, Arg::Imm(0));
        self.bail(j, idx + 1, next_pc, EXIT_TRAP);
    }

    fn emit_fpp(&mut self, idx: usize, insn: &DecodedInsn) {
        let op = insn.op;
        let pc = insn.pc;
        let ac = u32::from((insn.word >> 6) & 3);
        let sig2 = Sig::new2(ArgType::Int32, ArgType::Ptr, ArgType::Int32);
        let sig3 = Sig::new3(ArgType::Int32, ArgType::Ptr, ArgType::Int32, ArgType::Int32);

        match op {
            Op::Cfcc => {
                if insn.live_cc != 0 {
                    self.c
                        .op1(Op1::MovU32, Reg::S5, Arg::Mem1(Reg::S0, OFF_FPP_CC));
                }
            }
            Op::Setf | Op::Setd | Op::Seti | Op::Setl => {
                let (code, changes) = match op {
                    Op::Setf => (0isize, self.fp_double),
                    Op::Setd => (1, !self.fp_double),
                    Op::Seti => (2, self.fp_long),
                    Op::Setl => (3, !self.fp_long),
                    _ => unreachable!(),
                };
                if changes {
                    self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                    self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(code));
                    self.c.call_addr(sig2, helper2(helper_fpp_set_mode));
                    self.c
                        .op1(Op1::Mov, Reg::R0, Arg::Imm(insn.next_pc as isize));
                    self.emit_dynamic_exit();
                }
            }
            Op::Ldf
            | Op::Addf
            | Op::Subf
            | Op::Mulf
            | Op::Divf
            | Op::Modf
            | Op::Cmpf
            | Op::Ldcdf => {
                let src_double = self.fp_double != (op == Op::Ldcdf);
                let words = if src_double { 4 } else { 2 };
                let dst = insn.dst.unwrap();
                let op_code = fpp_code_of(op);
                match dst {
                    Operand::Reg(m) => {
                        let packed = op_code
                            | (ac << 4)
                            | (u32::from(m) << 8)
                            | (u32::from(src_double) << 12);
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(packed as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_alu_reg));
                        self.emit_check_fpp_trap(idx, insn.next_pc);
                    }
                    Operand::Imm(imm) => {
                        self.c
                            .op1(Op1::MovU32, Arg::Mem1(Reg::S0, OFF_FPP_TMP), Arg::Imm(0));
                        self.c.op1(
                            Op1::MovU16,
                            Arg::Mem1(Reg::S0, OFF_FPP_TMP + 4),
                            Arg::Imm(0),
                        );
                        self.c.op1(
                            Op1::MovU16,
                            Arg::Mem1(Reg::S0, OFF_FPP_TMP + 6),
                            Arg::Imm(imm as isize),
                        );
                        let packed = op_code | (ac << 4) | (1 << 8);
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(packed as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_alu_mem));
                        self.emit_check_fpp_trap(idx, insn.next_pc);
                    }
                    _ => {
                        let staged = self.emit_eval_ea(
                            dst,
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            insn.next_pc,
                            None,
                            SLOT_DST_REG,
                            idx,
                            pc,
                        );
                        self.emit_translate_span(
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            8,
                            (words * 2) as isize,
                            false,
                            false,
                            idx,
                            pc,
                        );
                        self.emit_load_fpp_tmp(Reg::R0, words, Reg::R1, Reg::R2);
                        self.commit_staged(None, staged, None, Reg::R2);
                        let packed = op_code | (ac << 4) | (1 << 8);
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(packed as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_alu_mem));
                        self.emit_check_fpp_trap(idx, insn.next_pc);
                    }
                }
            }
            Op::Stf => {
                let words = if self.fp_double { 4 } else { 2 };
                let dst = insn.dst.unwrap();
                match dst {
                    Operand::Reg(m) => {
                        let packed = ac | (u32::from(m) << 4);
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(packed as isize));
                        self.c.call_addr(sig2, helper2(helper_fpp_stf_reg));
                    }
                    _ => {
                        let staged = self.emit_eval_ea(
                            dst,
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            insn.next_pc,
                            None,
                            SLOT_DST_REG,
                            idx,
                            pc,
                        );
                        self.emit_translate_span(
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            16,
                            (words * 2) as isize,
                            true,
                            dst.is_stack(),
                            idx,
                            pc,
                        );
                        self.c
                            .op1(Op1::Mov, Arg::Mem1(Reg::Sp, SLOT_DST_PA), Reg::R0);
                        self.commit_staged(None, staged, None, Reg::R2);
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(ac as isize));
                        self.c.call_addr(sig2, helper2(helper_fpp_get_ac));
                        self.c
                            .op1(Op1::Mov, Reg::R0, Arg::Mem1(Reg::Sp, SLOT_DST_PA));
                        self.emit_store_fpp_tmp(Reg::R0, words, Reg::R1, Reg::R2);
                    }
                }
            }
            Op::Stcfd => {
                let words = if self.fp_double { 2 } else { 4 };
                let dst = insn.dst.unwrap();
                match dst {
                    Operand::Reg(m) => {
                        let packed = ac | (u32::from(m) << 4);
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(packed as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_stcfd_reg));
                        self.emit_check_fpp_trap(idx, insn.next_pc);
                    }
                    _ => {
                        let staged = self.emit_eval_ea(
                            dst,
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            insn.next_pc,
                            None,
                            SLOT_DST_REG,
                            idx,
                            pc,
                        );
                        self.emit_translate_span(
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            16,
                            (words * 2) as isize,
                            true,
                            dst.is_stack(),
                            idx,
                            pc,
                        );
                        self.c
                            .op1(Op1::Mov, Arg::Mem1(Reg::Sp, SLOT_DST_PA), Reg::R0);
                        self.commit_staged(None, staged, None, Reg::R2);
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(ac as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_stcfd_mem));
                        self.c
                            .op1(Op1::Mov, Reg::R1, Arg::Mem1(Reg::Sp, SLOT_DST_PA));
                        self.emit_store_fpp_tmp(Reg::R1, words, Reg::R2, Reg::R3);
                        self.emit_check_fpp_trap(idx, insn.next_pc);
                    }
                }
            }
            Op::Clrf => {
                let words = if self.fp_double { 4 } else { 2 };
                let dst = insn.dst.unwrap();
                match dst {
                    Operand::Reg(m) => {
                        let packed = u32::from(m) << 4;
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(packed as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_single_reg));
                    }
                    _ => {
                        let staged = self.emit_eval_ea(
                            dst,
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            insn.next_pc,
                            None,
                            SLOT_DST_REG,
                            idx,
                            pc,
                        );
                        self.emit_translate_span(
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            16,
                            (words * 2) as isize,
                            true,
                            dst.is_stack(),
                            idx,
                            pc,
                        );
                        self.commit_staged(None, staged, None, Reg::R2);
                        self.c.op2(Op2::Add, Reg::R1, Reg::S1, Reg::R0);
                        for k in 0..words {
                            self.c.op1(
                                Op1::MovU16,
                                Arg::Mem1(Reg::R1, (2 * k) as isize),
                                Arg::Imm(0),
                            );
                        }
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(0));
                        self.c.call_addr(sig2, helper2(helper_fpp_clrf_codes));
                    }
                }
            }
            Op::Tstf => {
                let dst = insn.dst.unwrap();
                match dst {
                    Operand::Reg(m) => {
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(isize::from(m)));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_tstf));
                    }
                    Operand::Imm(imm) => {
                        let packed = (1u32 << 16) | u32::from(imm);
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(packed as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_tstf));
                        self.emit_check_fpp_trap(idx, insn.next_pc);
                    }
                    _ => {
                        let staged = self.emit_eval_ea(
                            dst,
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            insn.next_pc,
                            None,
                            SLOT_DST_REG,
                            idx,
                            pc,
                        );
                        self.emit_translate(
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            8,
                            true,
                            false,
                            false,
                            idx,
                            pc,
                        );
                        self.c
                            .op1(Op1::MovU16, Reg::R1, Arg::Mem2(Reg::S1, Reg::R0, 0));
                        self.commit_staged(None, staged, None, Reg::R2);
                        self.c.op2(Op2::Or, Reg::R1, Reg::R1, Arg::Imm(1 << 16));
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Reg::R1);
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_tstf));
                        self.emit_check_fpp_trap(idx, insn.next_pc);
                    }
                }
            }
            Op::Absf | Op::Negf => {
                let kind = if op == Op::Absf { 1u32 } else { 2u32 };
                let words = if self.fp_double { 4 } else { 2 };
                let dst = insn.dst.unwrap();
                match dst {
                    Operand::Reg(m) => {
                        let packed = kind | (u32::from(m) << 4);
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(packed as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_single_reg));
                    }
                    _ => {
                        let staged = self.emit_eval_ea(
                            dst,
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            insn.next_pc,
                            None,
                            SLOT_DST_REG,
                            idx,
                            pc,
                        );
                        self.emit_translate_span(
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            16,
                            (words * 2) as isize,
                            true,
                            dst.is_stack(),
                            idx,
                            pc,
                        );
                        self.c
                            .op1(Op1::Mov, Arg::Mem1(Reg::Sp, SLOT_DST_PA), Reg::R0);
                        self.c
                            .op1(Op1::MovU16, Reg::R2, Arg::Mem2(Reg::S1, Reg::R0, 0));
                        self.commit_staged(None, staged, None, Reg::R3);
                        // Pack `w0 | (pc << 16)` into `R2`.
                        self.c.op2(
                            Op2::Or,
                            Reg::R2,
                            Reg::R2,
                            Arg::Imm((u32::from(pc) << 16) as isize),
                        );
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(kind as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Reg::R2);
                        self.c.call_addr(sig3, helper3(helper_fpp_single_mem));
                        // Write `new_w0` at `[pa + 0]`, and if `zero_all` (bit 1 of R0), zero rest.
                        self.c.op1(Op1::MovU32, Reg::R0, Reg::R0);
                        self.c
                            .op1(Op1::Mov, Reg::R1, Arg::Mem1(Reg::Sp, SLOT_DST_PA));
                        self.c.op2(Op2::Add, Reg::R1, Reg::S1, Reg::R1);
                        self.c
                            .op1(Op1::MovU16, Reg::R2, Arg::Mem1(Reg::S0, OFF_FPP_U32));
                        self.c.op1(Op1::MovU16, Arg::Mem1(Reg::R1, 0), Reg::R2);
                        self.c.op2u(Op2::And, Flags::ZERO, Reg::R0, Arg::Imm(2));
                        let j_nonzero = self.c.jump_if(Cond::Equal);
                        for k in 1..words {
                            self.c.op1(
                                Op1::MovU16,
                                Arg::Mem1(Reg::R1, (2 * k) as isize),
                                Arg::Imm(0),
                            );
                        }
                        let done_zero = self.c.label();
                        self.c.set_label(j_nonzero, done_zero);
                        self.c.op2(Op2::And, Reg::R0, Reg::R0, Arg::Imm(1));
                        let j_trap = self.c.cmp_jump(Cond::NotEqual, false, Reg::R0, Arg::Imm(0));
                        self.bail(j_trap, idx + 1, insn.next_pc, EXIT_TRAP);
                    }
                }
            }
            Op::Ldcif => {
                let dst = insn.dst.unwrap();
                match dst {
                    Operand::Reg(r) => {
                        self.load_guest_reg(Reg::R1, r, insn.next_pc, None);
                        self.c.op2(Op2::Shl, Reg::R1, Reg::R1, Arg::Imm(16));
                        self.c
                            .op1(Op1::MovU32, Arg::Mem1(Reg::S0, OFF_FPP_U32), Reg::R1);
                    }
                    Operand::Imm(imm) => {
                        let val = (u32::from(imm) << 16) as isize;
                        self.c
                            .op1(Op1::MovU32, Arg::Mem1(Reg::S0, OFF_FPP_U32), Arg::Imm(val));
                    }
                    _ => {
                        let span = if self.fp_long { 4 } else { 2 };
                        let staged = self.emit_eval_ea(
                            dst,
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            insn.next_pc,
                            None,
                            SLOT_DST_REG,
                            idx,
                            pc,
                        );
                        self.emit_translate_span(
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            8,
                            span,
                            false,
                            false,
                            idx,
                            pc,
                        );
                        self.c.op2(Op2::Add, Reg::R1, Reg::S1, Reg::R0);
                        self.c.op1(Op1::MovU16, Reg::R2, Arg::Mem1(Reg::R1, 0));
                        self.c.op2(Op2::Shl, Reg::R2, Reg::R2, Arg::Imm(16));
                        if self.fp_long {
                            self.c.op1(Op1::MovU16, Reg::R3, Arg::Mem1(Reg::R1, 2));
                            self.c.op2(Op2::Or, Reg::R2, Reg::R2, Reg::R3);
                        }
                        self.c
                            .op1(Op1::MovU32, Arg::Mem1(Reg::S0, OFF_FPP_U32), Reg::R2);
                        self.commit_staged(None, staged, None, Reg::R3);
                    }
                }
                self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(ac as isize));
                self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                self.c.call_addr(sig3, helper3(helper_fpp_ldcif));
            }
            Op::Stcfi => {
                let dst = insn.dst.unwrap();
                match dst {
                    Operand::Reg(r) => {
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(ac as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_stcfi));
                        self.c.op1(Op1::MovU32, Reg::R0, Reg::R0);
                        self.c.op2(Op2::And, Reg::S5, Reg::R0, Arg::Imm(0o17));
                        self.c
                            .op1(Op1::MovU32, Reg::R1, Arg::Mem1(Reg::S0, OFF_FPP_U32));
                        self.c.op2(Op2::Lshr, Reg::R1, Reg::R1, Arg::Imm(16));
                        self.c
                            .op1(Op1::MovU16, Arg::Mem1(Reg::S0, Self::reg_off(r)), Reg::R1);
                        self.c.op2u(Op2::And, Flags::ZERO, Reg::R0, Arg::Imm(0x10));
                        let j_trap = self.c.jump_if(Cond::NotEqual);
                        self.bail(j_trap, idx + 1, insn.next_pc, EXIT_TRAP);
                    }
                    _ => {
                        let span = if self.fp_long { 4 } else { 2 };
                        let staged = self.emit_eval_ea(
                            dst,
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            insn.next_pc,
                            None,
                            SLOT_DST_REG,
                            idx,
                            pc,
                        );
                        self.emit_translate_span(
                            Reg::R0,
                            Reg::R1,
                            Reg::R2,
                            Reg::R3,
                            16,
                            span,
                            true,
                            dst.is_stack(),
                            idx,
                            pc,
                        );
                        self.c
                            .op1(Op1::Mov, Arg::Mem1(Reg::Sp, SLOT_DST_PA), Reg::R0);
                        self.commit_staged(None, staged, None, Reg::R2);
                        self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                        self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(ac as isize));
                        self.c.op1(Op1::Mov32, Reg::R2, Arg::Imm(pc as isize));
                        self.c.call_addr(sig3, helper3(helper_fpp_stcfi));
                        self.c.op1(Op1::MovU32, Reg::R0, Reg::R0);
                        self.c.op2(Op2::And, Reg::S5, Reg::R0, Arg::Imm(0o17));
                        self.c
                            .op1(Op1::Mov, Reg::R1, Arg::Mem1(Reg::Sp, SLOT_DST_PA));
                        self.c.op2(Op2::Add, Reg::R1, Reg::S1, Reg::R1);
                        self.c
                            .op1(Op1::MovU32, Reg::R2, Arg::Mem1(Reg::S0, OFF_FPP_U32));
                        self.c.op2(Op2::Lshr, Reg::R3, Reg::R2, Arg::Imm(16));
                        self.c.op1(Op1::MovU16, Arg::Mem1(Reg::R1, 0), Reg::R3);
                        if self.fp_long {
                            self.c.op1(Op1::MovU16, Arg::Mem1(Reg::R1, 2), Reg::R2);
                        }
                        self.c.op2u(Op2::And, Flags::ZERO, Reg::R0, Arg::Imm(0x10));
                        let j_trap = self.c.jump_if(Cond::NotEqual);
                        self.bail(j_trap, idx + 1, insn.next_pc, EXIT_TRAP);
                    }
                }
            }
            Op::Ldexp => {
                let dst = insn.dst.unwrap();
                let staged = self.emit_read_operand(
                    dst,
                    false,
                    Reg::R2,
                    Reg::R0,
                    Reg::R1,
                    Reg::R3,
                    insn.next_pc,
                    None,
                    SLOT_DST_REG,
                    idx,
                    pc,
                );
                self.commit_staged(None, staged, None, Reg::R0);
                let packed = ac | (u32::from(pc) << 4);
                self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(packed as isize));
                self.c.op1(Op1::Mov32, Reg::R2, Reg::R2);
                self.c.call_addr(sig3, helper3(helper_fpp_ldexp));
                self.emit_check_fpp_trap(idx, insn.next_pc);
            }
            Op::Stexp => {
                let dst = insn.dst.unwrap();
                let dst_staged = self.emit_prepare_dst(
                    dst,
                    false,
                    false,
                    Reg::R1,
                    Reg::R2,
                    Reg::R3,
                    Reg::R4,
                    insn.next_pc,
                    None,
                    idx,
                    pc,
                );
                let dst_reg = match dst {
                    Operand::Reg(r) => Some(r),
                    _ => None,
                };
                self.commit_staged(None, dst_staged, dst_reg, Reg::R2);
                self.c.op1(Op1::MovP, Reg::R0, Reg::S0);
                self.c.op1(Op1::Mov32, Reg::R1, Arg::Imm(ac as isize));
                self.c.call_addr(sig2, helper2(helper_fpp_stexp));
                self.c.op1(Op1::MovU32, Reg::S5, Reg::R0);
                self.c
                    .op1(Op1::MovU16, Reg::R2, Arg::Mem1(Reg::S0, OFF_FPP_U32));
                self.commit_store(dst, false, false, Reg::R2, Reg::R3);
            }
            _ => unreachable!(),
        }
    }

    /// Like `commit_store`, but if a byte RMW targets `PC` (`R7`), merges the low
    /// byte with the high byte of `next_pc` into `R0`.
    fn commit_store_pc_byte_aware(
        &mut self,
        dst: Operand,
        byte: bool,
        sign_ext_reg: bool,
        next_pc: u16,
        val_reg: Reg,
        tmp: Reg,
    ) {
        if byte && !sign_ext_reg && dst.is_pc_reg() {
            let hi = (next_pc & 0xff00) as isize;
            self.c.op2(Op2::And, Reg::R0, val_reg, Arg::Imm(0xff));
            if hi != 0 {
                self.c.op2(Op2::Or, Reg::R0, Reg::R0, Arg::Imm(hi));
            }
        } else {
            self.commit_store(dst, byte, sign_ext_reg, val_reg, tmp);
        }
    }

    fn emit_single_rmw(&mut self, idx: usize, insn: &DecodedInsn) {
        let op = insn.op;
        let pc = insn.pc;
        let live = insn.live_cc;
        let byte = matches!(
            op,
            Op::Comb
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
        let mask: isize = if byte { 0xff } else { 0xffff };
        let sign: isize = if byte { 0x80 } else { 0x8000 };
        let dst = insn.dst.unwrap();

        // Note: `SXT` still reads memory (`load_to_change` in `exec.rs`), so `load_old = true`
        // (and write-window check runs for every single-operand RMW).
        let load_old = op != Op::Sxt;
        let dst_staged = self.emit_prepare_dst(
            dst,
            byte,
            load_old,
            Reg::R1,
            Reg::R2,
            Reg::R3,
            Reg::R4,
            insn.next_pc,
            None,
            idx,
            pc,
        );
        let dst_reg = match dst {
            Operand::Reg(r) => Some(r),
            _ => None,
        };
        self.commit_staged(None, dst_staged, dst_reg, Reg::R2);

        // `R1` = old value (masked). Compute result into `R2`.
        match op {
            Op::Com | Op::Comb => {
                self.c.op2(Op2::Xor, Reg::R2, Reg::R1, Arg::Imm(mask));
                self.emit_nz_v0(Reg::R2, byte, Some(true), live, Reg::R3, Reg::R4);
            }
            Op::Inc | Op::Incb => {
                self.c.op2(Op2::Add, Reg::R2, Reg::R1, Arg::Imm(1));
                self.c.op2(Op2::And, Reg::R2, Reg::R2, Arg::Imm(mask));
                if live & (CC_N | CC_Z | CC_V) != 0 {
                    // Keep old C; `V = (new == sign)`.
                    self.c.op2(Op2::And, Reg::R4, Reg::S5, Arg::Imm(1));
                    if live & CC_V != 0 {
                        self.c.op2u(Op2::Sub, Flags::ZERO, Reg::R2, Arg::Imm(sign));
                        self.c.mov_flag(Reg::R3, Cond::Equal, false);
                        self.c.add_shl(Reg::R4, Reg::R4, Reg::R3, 1);
                    }
                    self.or_nz(Reg::R4, Reg::R2, byte, live, Reg::R3);
                    self.c.op1(Op1::Mov, Reg::S5, Reg::R4);
                }
            }
            Op::Dec | Op::Decb => {
                self.c.op2(Op2::Sub, Reg::R2, Reg::R1, Arg::Imm(1));
                self.c.op2(Op2::And, Reg::R2, Reg::R2, Arg::Imm(mask));
                if live & (CC_N | CC_Z | CC_V) != 0 {
                    // Keep old C; `V = (old == sign)`.
                    self.c.op2(Op2::And, Reg::R4, Reg::S5, Arg::Imm(1));
                    if live & CC_V != 0 {
                        self.c.op2u(Op2::Sub, Flags::ZERO, Reg::R1, Arg::Imm(sign));
                        self.c.mov_flag(Reg::R3, Cond::Equal, false);
                        self.c.add_shl(Reg::R4, Reg::R4, Reg::R3, 1);
                    }
                    self.or_nz(Reg::R4, Reg::R2, byte, live, Reg::R3);
                    self.c.op1(Op1::Mov, Reg::S5, Reg::R4);
                }
            }
            Op::Neg | Op::Negb => {
                self.c.op2(Op2::Sub, Reg::R2, Arg::Imm(0), Reg::R1);
                self.c.op2(Op2::And, Reg::R2, Reg::R2, Arg::Imm(mask));
                if live != 0 {
                    // `C = (new != 0)`, `V = (new == sign)`.
                    if live & CC_C != 0 {
                        self.c.op2u(Op2::Sub, Flags::ZERO, Reg::R2, Arg::Imm(0));
                        self.c.mov_flag(Reg::R4, Cond::NotEqual, false);
                    } else {
                        self.c.op1(Op1::Mov, Reg::R4, Arg::Imm(0));
                    }
                    if live & CC_V != 0 {
                        self.c.op2u(Op2::Sub, Flags::ZERO, Reg::R2, Arg::Imm(sign));
                        self.c.mov_flag(Reg::R3, Cond::Equal, false);
                        self.c.add_shl(Reg::R4, Reg::R4, Reg::R3, 1);
                    }
                    self.or_nz(Reg::R4, Reg::R2, byte, live, Reg::R3);
                    self.c.op1(Op1::Mov, Reg::S5, Reg::R4);
                }
            }
            Op::Adc | Op::Adcb => {
                self.c.op2(Op2::And, Reg::R0, Reg::S5, Arg::Imm(1));
                self.c.op2(Op2::Add, Reg::R2, Reg::R1, Reg::R0);
                self.c.op2(Op2::And, Reg::R2, Reg::R2, Arg::Imm(mask));
                if live != 0 {
                    // `C = (c != 0 && new == 0)`, `V = (c != 0 && new == sign)`.
                    if live & CC_C != 0 {
                        self.c.op2u(Op2::Sub, Flags::ZERO, Reg::R2, Arg::Imm(0));
                        self.c.mov_flag(Reg::R4, Cond::Equal, false);
                        self.c.op2(Op2::And, Reg::R4, Reg::R4, Reg::R0);
                    } else {
                        self.c.op1(Op1::Mov, Reg::R4, Arg::Imm(0));
                    }
                    if live & CC_V != 0 {
                        self.c.op2u(Op2::Sub, Flags::ZERO, Reg::R2, Arg::Imm(sign));
                        self.c.mov_flag(Reg::R3, Cond::Equal, false);
                        self.c.op2(Op2::And, Reg::R3, Reg::R3, Reg::R0);
                        self.c.add_shl(Reg::R4, Reg::R4, Reg::R3, 1);
                    }
                    self.or_nz(Reg::R4, Reg::R2, byte, live, Reg::R3);
                    self.c.op1(Op1::Mov, Reg::S5, Reg::R4);
                }
            }
            Op::Sbc | Op::Sbcb => {
                self.c.op2(Op2::And, Reg::R0, Reg::S5, Arg::Imm(1));
                self.c.op2(Op2::Sub, Reg::R2, Reg::R1, Reg::R0);
                self.c.op2(Op2::And, Reg::R2, Reg::R2, Arg::Imm(mask));
                if live != 0 {
                    // `C = (c != 0 && old == 0)`, `V = (c != 0 && old == sign)`.
                    if live & CC_C != 0 {
                        self.c.op2u(Op2::Sub, Flags::ZERO, Reg::R1, Arg::Imm(0));
                        self.c.mov_flag(Reg::R4, Cond::Equal, false);
                        self.c.op2(Op2::And, Reg::R4, Reg::R4, Reg::R0);
                    } else {
                        self.c.op1(Op1::Mov, Reg::R4, Arg::Imm(0));
                    }
                    if live & CC_V != 0 {
                        self.c.op2u(Op2::Sub, Flags::ZERO, Reg::R1, Arg::Imm(sign));
                        self.c.mov_flag(Reg::R3, Cond::Equal, false);
                        self.c.op2(Op2::And, Reg::R3, Reg::R3, Reg::R0);
                        self.c.add_shl(Reg::R4, Reg::R4, Reg::R3, 1);
                    }
                    self.or_nz(Reg::R4, Reg::R2, byte, live, Reg::R3);
                    self.c.op1(Op1::Mov, Reg::S5, Reg::R4);
                }
            }
            Op::Ror | Op::Rorb => {
                let top_shift = if byte { 7 } else { 15 };
                self.c.op2(Op2::And, Reg::R0, Reg::S5, Arg::Imm(1));
                self.c.op2(Op2::Lshr, Reg::R2, Reg::R1, Arg::Imm(1));
                self.c.add_shl(Reg::R2, Reg::R2, Reg::R0, top_shift);
                if live != 0 {
                    // New carry = `old & 1`.
                    self.c.op2(Op2::And, Reg::R4, Reg::R1, Arg::Imm(1));
                    self.emit_shift_cc(Reg::R4, Reg::R2, byte, live, Reg::R3, Reg::R5);
                }
            }
            Op::Rol | Op::Rolb => {
                let carry_shift = if byte { 7 } else { 15 };
                self.c.op2(Op2::And, Reg::R0, Reg::S5, Arg::Imm(1));
                self.c.op2(Op2::Shl, Reg::R2, Reg::R1, Arg::Imm(1));
                self.c.op2(Op2::Or, Reg::R2, Reg::R2, Reg::R0);
                self.c.op2(Op2::And, Reg::R2, Reg::R2, Arg::Imm(mask));
                if live != 0 {
                    self.c
                        .op2(Op2::Lshr, Reg::R4, Reg::R1, Arg::Imm(carry_shift));
                    self.c.op2(Op2::And, Reg::R4, Reg::R4, Arg::Imm(1));
                    self.emit_shift_cc(Reg::R4, Reg::R2, byte, live, Reg::R3, Reg::R5);
                }
            }
            Op::Asr | Op::Asrb => {
                self.c.op2(Op2::Lshr, Reg::R2, Reg::R1, Arg::Imm(1));
                self.c.op2(Op2::And, Reg::R3, Reg::R1, Arg::Imm(sign));
                self.c.op2(Op2::Or, Reg::R2, Reg::R2, Reg::R3);
                if live != 0 {
                    self.c.op2(Op2::And, Reg::R4, Reg::R1, Arg::Imm(1));
                    self.emit_shift_cc(Reg::R4, Reg::R2, byte, live, Reg::R3, Reg::R5);
                }
            }
            Op::Asl | Op::Aslb => {
                let carry_shift = if byte { 7 } else { 15 };
                self.c.op2(Op2::Shl, Reg::R2, Reg::R1, Arg::Imm(1));
                self.c.op2(Op2::And, Reg::R2, Reg::R2, Arg::Imm(mask));
                if live != 0 {
                    self.c
                        .op2(Op2::Lshr, Reg::R4, Reg::R1, Arg::Imm(carry_shift));
                    self.c.op2(Op2::And, Reg::R4, Reg::R4, Arg::Imm(1));
                    self.emit_shift_cc(Reg::R4, Reg::R2, byte, live, Reg::R3, Reg::R5);
                }
            }
            Op::Swab => {
                self.c.op1(Op1::RevU16, Reg::R2, Reg::R1);
                // `SWAB`: N and Z come from the NEW LOW BYTE (`R2 & 0xff`), V = 0, C = 0.
                if live != 0 {
                    self.c.op2(Op2::And, Reg::R3, Reg::R2, Arg::Imm(0xff));
                    self.emit_nz_v0(Reg::R3, true, Some(false), live, Reg::R4, Reg::R5);
                }
            }
            Op::Sxt => {
                // `if N { 0xffff } else { 0 }`; N and C preserved, `Z = !N`, `V = 0`.
                self.c.op2u(Op2::And, Flags::ZERO, Reg::S5, Arg::Imm(8));
                self.c.mov_flag(Reg::R2, Cond::NotEqual, false);
                self.c.op2(Op2::Sub, Reg::R2, Arg::Imm(0), Reg::R2);
                self.c.op2(Op2::And, Reg::R2, Reg::R2, Arg::Imm(0xffff));
                if live & (CC_N | CC_Z | CC_V) != 0 {
                    // Keep N (bit 3) and C (bit 0); clear V (bit 1); set Z = !N (bit 2).
                    self.c.op2(Op2::And, Reg::R4, Reg::S5, Arg::Imm(9));
                    self.c.op2(Op2::Lshr, Reg::R3, Reg::R4, Arg::Imm(1));
                    self.c.op2(Op2::Xor, Reg::R3, Reg::R3, Arg::Imm(4));
                    self.c.op2(Op2::And, Reg::R3, Reg::R3, Arg::Imm(4));
                    self.c.op2(Op2::Or, Reg::S5, Reg::R4, Reg::R3);
                }
            }
            _ => unreachable!(),
        }
        self.commit_store_pc_byte_aware(dst, byte, false, insn.next_pc, Reg::R2, Reg::R3);
        if dst.is_pc_reg() {
            self.emit_dynamic_exit();
        }
    }

    /// Finish shift/rotate CC in `S5` given new carry (0 or 1) in `cc_reg` and
    /// masked result in `val_reg`: `N`, `Z` from `val_reg`, `V = N ^ C`.
    fn emit_shift_cc(
        &mut self,
        cc_reg: Reg,
        val_reg: Reg,
        byte: bool,
        live_cc: u8,
        t1: Reg,
        t2: Reg,
    ) {
        // Compute N if either N or V is live (since V = N ^ C).
        let need_n = live_cc & (CC_N | CC_V) != 0;
        self.or_nz(
            cc_reg,
            val_reg,
            byte,
            if need_n { live_cc | CC_N } else { live_cc },
            t1,
        );
        if live_cc & CC_V != 0 {
            self.c.op2(Op2::Lshr, t1, cc_reg, Arg::Imm(2));
            self.c.op2(Op2::Shl, t2, cc_reg, Arg::Imm(1));
            self.c.op2(Op2::Xor, t1, t1, t2);
            self.c.op2(Op2::And, t1, t1, Arg::Imm(2));
            self.c.op2(Op2::Or, cc_reg, cc_reg, t1);
        }
        self.c.op1(Op1::Mov, Reg::S5, cc_reg);
    }
}

/// Compile one decoded [`BlockIr`] into `arena`.
pub fn emit_block(
    arena: &mut CodeArena,
    stubs: Stubs,
    block_id: u32,
    ir: &BlockIr,
) -> Result<CompiledBlock, Error> {
    let mut c = Compiler::new()?;
    c.set_context(BLOCK_SIG, BLOCK_SCRATCHES, BLOCK_SAVEDS, LOCAL_SIZE);

    let mut em = Emitter {
        c,
        can_bail: true,
        stubs,
        block_id,
        start_vpc: ir.start_vpc,
        kernel: ir.kernel,
        fp_double: ir.fp_double,
        fp_long: ir.fp_long,
        insns_len: ir.insns.len(),
        bails: Vec::new(),
        chains: Vec::new(),
    };

    // Entry budget guard: `if S4 < block_len { exit(EXIT_BUDGET) }`.
    // Guarantees zero overshoot of `limit` while keeping a single check per block.
    let j_budget = em.c.cmp_jump(
        Cond::SigLess,
        false,
        Reg::S4,
        Arg::Imm(ir.insns.len() as isize),
    );
    em.bail(j_budget, 0, ir.start_vpc, EXIT_BUDGET);

    // Emit each instruction in the block.
    for (idx, insn) in ir.insns.iter().enumerate() {
        em.can_bail = insn.can_bail;
        em.emit_insn(idx, insn);
    }

    // Emit fallthrough exit if the block did not terminate with control flow.
    if let BlockEnd::Fallthrough(next_vpc) = ir.end {
        em.emit_static_exit(next_vpc, 0);
    }

    // Cold section: unlinked intra-page chain stubs (`EXIT_CHAIN`).
    let mut chain_jumps: [Option<(u16, Jump)>; 2] = [None, None];
    for ch in em.chains {
        let lbl = em.c.label();
        em.c.set_label(ch.jump, lbl);
        em.c.op1(
            Op1::MovU16,
            Arg::Mem1(Reg::S0, OFF_R + 14),
            Arg::Imm(ch.target_vpc as isize),
        );
        em.c.op1(
            Op1::MovU32,
            Arg::Mem1(Reg::S0, OFF_EXIT_BLOCK),
            Arg::Imm(em.block_id as isize),
        );
        em.c.op1(
            Op1::MovU32,
            Arg::Mem1(Reg::S0, OFF_EXIT_SLOT),
            Arg::Imm(ch.slot as isize),
        );
        em.c.op1(Op1::Mov, Reg::R0, Arg::Imm(EXIT_CHAIN as isize));
        let j_exit = em.c.jump();
        em.c.set_target(j_exit, em.stubs.exit);
        chain_jumps[ch.slot] = Some((ch.target_vpc, ch.jump));
    }

    // Cold section: deduplicated bailout stubs (`EXIT_BUDGET`, `EXIT_SOFT`, `EXIT_TRAP`).
    // Group identical `(insn_index, pc, exit_code)` so multiple checks in one instruction
    // share one tiny stub.
    let mut grouped: Vec<(usize, u16, usize, Vec<Jump>)> = Vec::new();
    for b in em.bails {
        if let Some(g) = grouped
            .iter_mut()
            .find(|g| g.0 == b.insn_index && g.1 == b.pc && g.2 == b.exit_code)
        {
            g.3.push(b.jump);
        } else {
            grouped.push((b.insn_index, b.pc, b.exit_code, vec![b.jump]));
        }
    }
    for (insn_index, bail_pc, exit_code, jumps) in grouped {
        let lbl = em.c.label();
        for j in jumps {
            em.c.set_label(j, lbl);
        }
        if insn_index > 0 {
            em.c.op2(Op2::Sub, Reg::S4, Reg::S4, Arg::Imm(insn_index as isize));
        }
        em.c.op1(
            Op1::MovU16,
            Arg::Mem1(Reg::S0, OFF_R + 14),
            Arg::Imm(bail_pc as isize),
        );
        em.c.op1(Op1::Mov, Reg::R0, Arg::Imm(exit_code as isize));
        let j_exit = em.c.jump();
        em.c.set_target(j_exit, em.stubs.exit);
    }

    let built = em.c.generate_into(arena)?;
    let exits = [
        chain_jumps[0].map(|(target_vpc, j)| ChainExit {
            target_vpc,
            site: built.jump_site(j),
        }),
        chain_jumps[1].map(|(target_vpc, j)| ChainExit {
            target_vpc,
            site: built.jump_site(j),
        }),
    ];

    Ok(CompiledBlock {
        entry: built.entry(),
        exits,
    })
}
