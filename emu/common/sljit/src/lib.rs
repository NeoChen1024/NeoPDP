//! Machine-agnostic Rust interface to SLJIT (`3rdparty/sljit`).
//!
//! Together with `plio::mmio`, this crate isolates all `unsafe` FFI and
//! executable memory management, so a JIT backend (`kb11-soft-jit`) has no
//! `unsafe` of its own.
//!
//! This does not make the backend safe. The functions here check their own
//! handles and the bounds of the arena, but not the code that a backend emits:
//! a wrong address or a wrong signature in it is as bad as in C. In
//! particular, `CodeArena::call_ctx` and `CodeArena::call_trampoline` trust
//! that the code has their signature and uses the context with its real type,
//! and that a context contains only valid pointers. The tests of a backend
//! have to show this.

#[allow(unsafe_code)]
mod arena;
#[allow(unsafe_code)]
mod ffi;

use std::ffi::{CStr, c_void};
use std::fmt;
use std::sync::OnceLock;

pub use arena::{CodeAddr, CodeArena, JumpSite, helper1, helper2, helper3, helper4};

/// SLJIT compilation error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    AlreadyCompiled,
    AllocFailed,
    ExecAllocFailed,
    Unsupported,
    BadArgument,
    Unknown(i32),
}

impl Error {
    fn from_code(code: i32) -> Result<(), Self> {
        match code {
            ffi::SLJIT_SUCCESS => Ok(()),
            ffi::SLJIT_ERR_COMPILED => Err(Self::AlreadyCompiled),
            ffi::SLJIT_ERR_ALLOC_FAILED => Err(Self::AllocFailed),
            ffi::SLJIT_ERR_EX_ALLOC_FAILED => Err(Self::ExecAllocFailed),
            ffi::SLJIT_ERR_UNSUPPORTED => Err(Self::Unsupported),
            ffi::SLJIT_ERR_BAD_ARGUMENT => Err(Self::BadArgument),
            other => Err(Self::Unknown(other)),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyCompiled => write!(f, "SLJIT compiler already generated code"),
            Self::AllocFailed => write!(f, "SLJIT host memory allocation failed"),
            Self::ExecAllocFailed => write!(f, "SLJIT code arena out of space"),
            Self::Unsupported => write!(f, "unsupported SLJIT operation"),
            Self::BadArgument => write!(f, "invalid SLJIT argument"),
            Self::Unknown(code) => write!(f, "SLJIT error {code}"),
        }
    }
}

impl std::error::Error for Error {}

/// Cached architecture register constants resolved by `src/shim.c`.
struct ArchRegs {
    s: [i32; 6],
    sp: i32,
    num_regs: i32,
    num_saveds: i32,
    num_scratches: i32,
}

#[allow(unsafe_code)]
fn arch_regs() -> &'static ArchRegs {
    static REGS: OnceLock<ArchRegs> = OnceLock::new();
    REGS.get_or_init(|| unsafe {
        ArchRegs {
            s: [
                ffi::sljit_shim_reg_s(0),
                ffi::sljit_shim_reg_s(1),
                ffi::sljit_shim_reg_s(2),
                ffi::sljit_shim_reg_s(3),
                ffi::sljit_shim_reg_s(4),
                ffi::sljit_shim_reg_s(5),
            ],
            sp: ffi::sljit_shim_reg_sp(),
            num_regs: ffi::sljit_shim_num_regs(),
            num_saveds: ffi::sljit_shim_num_saveds(),
            num_scratches: ffi::sljit_shim_num_scratches(),
        }
    })
}

/// Human-readable name of the host SLJIT target (e.g. `"x86 64bit"`).
#[allow(unsafe_code)]
pub fn platform_name() -> &'static str {
    unsafe {
        CStr::from_ptr(ffi::sljit_get_platform_name())
            .to_str()
            .unwrap_or("unknown")
    }
}

/// Register counts reported by SLJIT for the current architecture:
/// `(total, saved, scratch)`.
pub fn register_counts() -> (i32, i32, i32) {
    let r = arch_regs();
    (r.num_regs, r.num_saveds, r.num_scratches)
}

/// Portable SLJIT integer registers guaranteed across all 64-bit and 32-bit
/// targets (6 scratch + 6 saved <= 12 registers everywhere).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reg {
    R0,
    R1,
    R2,
    R3,
    R4,
    R5,
    S0,
    S1,
    S2,
    S3,
    S4,
    S5,
    Sp,
}

impl Reg {
    fn raw(self) -> i32 {
        match self {
            Self::R0 => 1,
            Self::R1 => 2,
            Self::R2 => 3,
            Self::R3 => 4,
            Self::R4 => 5,
            Self::R5 => 6,
            Self::S0 => arch_regs().s[0],
            Self::S1 => arch_regs().s[1],
            Self::S2 => arch_regs().s[2],
            Self::S3 => arch_regs().s[3],
            Self::S4 => arch_regs().s[4],
            Self::S5 => arch_regs().s[5],
            Self::Sp => arch_regs().sp,
        }
    }
}

/// Operand for SLJIT instructions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arg {
    /// Register operand.
    Reg(Reg),
    /// Immediate signed machine word.
    Imm(isize),
    /// `[base + offset]`.
    Mem1(Reg, isize),
    /// `[base + (index << shift)]`, where `shift` is in `0..=3`.
    Mem2(Reg, Reg, u8),
    /// Absolute address `[addr]`.
    Mem0(isize),
}

impl Arg {
    fn split(self) -> (i32, isize) {
        match self {
            Self::Reg(r) => (r.raw(), 0),
            Self::Imm(v) => (ffi::SLJIT_IMM, v),
            Self::Mem1(base, off) => (ffi::SLJIT_MEM | base.raw(), off),
            Self::Mem2(base, index, shift) => {
                debug_assert!(shift <= 3, "SLJIT index shift must be 0..=3");
                (
                    ffi::SLJIT_MEM | base.raw() | (index.raw() << 8),
                    isize::from(shift),
                )
            }
            Self::Mem0(addr) => (ffi::SLJIT_MEM, addr),
        }
    }
}

impl From<Reg> for Arg {
    fn from(r: Reg) -> Self {
        Self::Reg(r)
    }
}

/// Argument type for `enter`, `set_context`, and `call`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgType {
    /// Void (return position only).
    Void,
    /// Machine word in saved register (for `enter`) or argument register (for `call`).
    Word,
    /// Machine word in scratch register (`enter` only).
    WordScratch,
    /// 32-bit integer.
    Int32,
    /// 32-bit integer in scratch register (`enter` only).
    Int32Scratch,
    /// Pointer in saved register (`enter`) or argument register (`call`).
    Ptr,
    /// Pointer in scratch register (`enter` only).
    PtrScratch,
}

impl ArgType {
    const fn raw(self) -> i32 {
        match self {
            Self::Void => ffi::SLJIT_ARG_TYPE_RET_VOID,
            Self::Word => ffi::SLJIT_ARG_TYPE_W,
            Self::WordScratch => ffi::SLJIT_ARG_TYPE_W | ffi::SLJIT_ARG_TYPE_SCRATCH_REG,
            Self::Int32 => ffi::SLJIT_ARG_TYPE_32,
            Self::Int32Scratch => ffi::SLJIT_ARG_TYPE_32 | ffi::SLJIT_ARG_TYPE_SCRATCH_REG,
            Self::Ptr => ffi::SLJIT_ARG_TYPE_P,
            Self::PtrScratch => ffi::SLJIT_ARG_TYPE_P | ffi::SLJIT_ARG_TYPE_SCRATCH_REG,
        }
    }
}

/// Packed SLJIT function signature (up to 4 arguments).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sig(i32);

impl Sig {
    pub const fn new0(ret: ArgType) -> Self {
        Self(ret.raw())
    }

    pub const fn new1(ret: ArgType, a1: ArgType) -> Self {
        Self(ret.raw() | (a1.raw() << ffi::SLJIT_ARG_SHIFT))
    }

    pub const fn new2(ret: ArgType, a1: ArgType, a2: ArgType) -> Self {
        Self(
            ret.raw()
                | (a1.raw() << ffi::SLJIT_ARG_SHIFT)
                | (a2.raw() << (2 * ffi::SLJIT_ARG_SHIFT)),
        )
    }

    pub const fn new3(ret: ArgType, a1: ArgType, a2: ArgType, a3: ArgType) -> Self {
        Self(
            ret.raw()
                | (a1.raw() << ffi::SLJIT_ARG_SHIFT)
                | (a2.raw() << (2 * ffi::SLJIT_ARG_SHIFT))
                | (a3.raw() << (3 * ffi::SLJIT_ARG_SHIFT)),
        )
    }

    pub const fn new4(ret: ArgType, a1: ArgType, a2: ArgType, a3: ArgType, a4: ArgType) -> Self {
        Self(
            ret.raw()
                | (a1.raw() << ffi::SLJIT_ARG_SHIFT)
                | (a2.raw() << (2 * ffi::SLJIT_ARG_SHIFT))
                | (a3.raw() << (3 * ffi::SLJIT_ARG_SHIFT))
                | (a4.raw() << (4 * ffi::SLJIT_ARG_SHIFT)),
        )
    }
}

/// Zero-operand SLJIT operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op0 {
    Nop,
    LmulUw,
    LmulSw,
    DivModUw,
    DivModU32,
    DivModSw,
    DivModS32,
    DivUw,
    DivU32,
    DivSw,
    DivS32,
    Endbr,
}

impl Op0 {
    const fn raw(self) -> i32 {
        match self {
            Self::Nop => ffi::SLJIT_NOP,
            Self::LmulUw => ffi::SLJIT_LMUL_UW,
            Self::LmulSw => ffi::SLJIT_LMUL_SW,
            Self::DivModUw => ffi::SLJIT_DIVMOD_UW,
            Self::DivModU32 => ffi::SLJIT_DIVMOD_UW | ffi::SLJIT_32,
            Self::DivModSw => ffi::SLJIT_DIVMOD_SW,
            Self::DivModS32 => ffi::SLJIT_DIVMOD_SW | ffi::SLJIT_32,
            Self::DivUw => ffi::SLJIT_DIV_UW,
            Self::DivU32 => ffi::SLJIT_DIV_UW | ffi::SLJIT_32,
            Self::DivSw => ffi::SLJIT_DIV_SW,
            Self::DivS32 => ffi::SLJIT_DIV_SW | ffi::SLJIT_32,
            Self::Endbr => ffi::SLJIT_ENDBR,
        }
    }
}

/// Unary SLJIT operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op1 {
    Mov,
    MovU8,
    MovS8,
    MovU16,
    MovS16,
    MovU32,
    MovS32,
    Mov32,
    Mov32U8,
    Mov32S8,
    Mov32U16,
    Mov32S16,
    MovP,
    Clz,
    Clz32,
    Ctz,
    Ctz32,
    Rev,
    Rev32,
    RevU16,
    RevS16,
    Rev32U16,
    Rev32S16,
    RevU32,
    RevS32,
}

impl Op1 {
    const fn raw(self) -> i32 {
        match self {
            Self::Mov => ffi::SLJIT_MOV,
            Self::MovU8 => ffi::SLJIT_MOV_U8,
            Self::MovS8 => ffi::SLJIT_MOV_S8,
            Self::MovU16 => ffi::SLJIT_MOV_U16,
            Self::MovS16 => ffi::SLJIT_MOV_S16,
            Self::MovU32 => ffi::SLJIT_MOV_U32,
            Self::MovS32 => ffi::SLJIT_MOV_S32,
            Self::Mov32 => ffi::SLJIT_MOV32,
            Self::Mov32U8 => ffi::SLJIT_MOV_U8 | ffi::SLJIT_32,
            Self::Mov32S8 => ffi::SLJIT_MOV_S8 | ffi::SLJIT_32,
            Self::Mov32U16 => ffi::SLJIT_MOV_U16 | ffi::SLJIT_32,
            Self::Mov32S16 => ffi::SLJIT_MOV_S16 | ffi::SLJIT_32,
            Self::MovP => ffi::SLJIT_MOV_P,
            Self::Clz => ffi::SLJIT_CLZ,
            Self::Clz32 => ffi::SLJIT_CLZ | ffi::SLJIT_32,
            Self::Ctz => ffi::SLJIT_CTZ,
            Self::Ctz32 => ffi::SLJIT_CTZ | ffi::SLJIT_32,
            Self::Rev => ffi::SLJIT_REV,
            Self::Rev32 => ffi::SLJIT_REV | ffi::SLJIT_32,
            Self::RevU16 => ffi::SLJIT_REV_U16,
            Self::RevS16 => ffi::SLJIT_REV_S16,
            Self::Rev32U16 => ffi::SLJIT_REV_U16 | ffi::SLJIT_32,
            Self::Rev32S16 => ffi::SLJIT_REV_S16 | ffi::SLJIT_32,
            Self::RevU32 => ffi::SLJIT_REV_U32,
            Self::RevS32 => ffi::SLJIT_REV_S32,
        }
    }
}

/// Binary SLJIT operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op2 {
    Add,
    Add32,
    Addc,
    Addc32,
    Sub,
    Sub32,
    Subc,
    Subc32,
    Mul,
    Mul32,
    And,
    And32,
    Or,
    Or32,
    Xor,
    Xor32,
    Shl,
    Shl32,
    Mshl,
    Mshl32,
    Lshr,
    Lshr32,
    Mlshr,
    Mlshr32,
    Ashr,
    Ashr32,
    Mashr,
    Mashr32,
    Rotl,
    Rotl32,
    Rotr,
    Rotr32,
}

impl Op2 {
    const fn raw(self) -> i32 {
        match self {
            Self::Add => ffi::SLJIT_ADD,
            Self::Add32 => ffi::SLJIT_ADD | ffi::SLJIT_32,
            Self::Addc => ffi::SLJIT_ADDC,
            Self::Addc32 => ffi::SLJIT_ADDC | ffi::SLJIT_32,
            Self::Sub => ffi::SLJIT_SUB,
            Self::Sub32 => ffi::SLJIT_SUB | ffi::SLJIT_32,
            Self::Subc => ffi::SLJIT_SUBC,
            Self::Subc32 => ffi::SLJIT_SUBC | ffi::SLJIT_32,
            Self::Mul => ffi::SLJIT_MUL,
            Self::Mul32 => ffi::SLJIT_MUL | ffi::SLJIT_32,
            Self::And => ffi::SLJIT_AND,
            Self::And32 => ffi::SLJIT_AND | ffi::SLJIT_32,
            Self::Or => ffi::SLJIT_OR,
            Self::Or32 => ffi::SLJIT_OR | ffi::SLJIT_32,
            Self::Xor => ffi::SLJIT_XOR,
            Self::Xor32 => ffi::SLJIT_XOR | ffi::SLJIT_32,
            Self::Shl => ffi::SLJIT_SHL,
            Self::Shl32 => ffi::SLJIT_SHL | ffi::SLJIT_32,
            Self::Mshl => ffi::SLJIT_MSHL,
            Self::Mshl32 => ffi::SLJIT_MSHL | ffi::SLJIT_32,
            Self::Lshr => ffi::SLJIT_LSHR,
            Self::Lshr32 => ffi::SLJIT_LSHR | ffi::SLJIT_32,
            Self::Mlshr => ffi::SLJIT_MLSHR,
            Self::Mlshr32 => ffi::SLJIT_MLSHR | ffi::SLJIT_32,
            Self::Ashr => ffi::SLJIT_ASHR,
            Self::Ashr32 => ffi::SLJIT_ASHR | ffi::SLJIT_32,
            Self::Mashr => ffi::SLJIT_MASHR,
            Self::Mashr32 => ffi::SLJIT_MASHR | ffi::SLJIT_32,
            Self::Rotl => ffi::SLJIT_ROTL,
            Self::Rotl32 => ffi::SLJIT_ROTL | ffi::SLJIT_32,
            Self::Rotr => ffi::SLJIT_ROTR,
            Self::Rotr32 => ffi::SLJIT_ROTR | ffi::SLJIT_32,
        }
    }
}

/// Integer condition codes for jumps, comparisons, `op_flags`, and `select`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cond {
    Equal,
    NotEqual,
    Less,
    GreaterEqual,
    Greater,
    LessEqual,
    SigLess,
    SigGreaterEqual,
    SigGreater,
    SigLessEqual,
    Overflow,
    NotOverflow,
    Carry,
    NotCarry,
}

impl Cond {
    const fn raw(self) -> i32 {
        match self {
            Self::Equal => ffi::SLJIT_EQUAL,
            Self::NotEqual => ffi::SLJIT_NOT_EQUAL,
            Self::Less => ffi::SLJIT_LESS,
            Self::GreaterEqual => ffi::SLJIT_GREATER_EQUAL,
            Self::Greater => ffi::SLJIT_GREATER,
            Self::LessEqual => ffi::SLJIT_LESS_EQUAL,
            Self::SigLess => ffi::SLJIT_SIG_LESS,
            Self::SigGreaterEqual => ffi::SLJIT_SIG_GREATER_EQUAL,
            Self::SigGreater => ffi::SLJIT_SIG_GREATER,
            Self::SigLessEqual => ffi::SLJIT_SIG_LESS_EQUAL,
            Self::Overflow => ffi::SLJIT_OVERFLOW,
            Self::NotOverflow => ffi::SLJIT_NOT_OVERFLOW,
            Self::Carry => ffi::SLJIT_CARRY,
            Self::NotCarry => ffi::SLJIT_NOT_CARRY,
        }
    }

    /// Corresponding `SLJIT_SET_*` bit for `op2_flags`.
    const fn set_flag(self) -> i32 {
        match self {
            Self::Equal | Self::NotEqual => ffi::SLJIT_SET_Z,
            other => ((other.raw()) & !1) << 10,
        }
    }
}

/// Status flags requested from a binary operation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags(i32);

impl Flags {
    pub const NONE: Self = Self(0);
    pub const ZERO: Self = Self(ffi::SLJIT_SET_Z);

    pub const fn of(cond: Cond) -> Self {
        Self(cond.set_flag())
    }

    pub const fn with_zero(self) -> Self {
        Self(self.0 | ffi::SLJIT_SET_Z)
    }
}

/// Handle to a label owned by a [`Compiler`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label(usize);

/// Handle to a jump owned by a [`Compiler`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Jump(usize);

/// Wrapper around an active SLJIT compiler session.
///
/// Compilation errors are sticky inside SLJIT; call [`Self::generate_into`] to
/// produce executable code inside a [`CodeArena`] and surface any error.
pub struct Compiler {
    raw: *mut ffi::SljitCompiler,
    labels: Vec<*mut ffi::SljitLabel>,
    jumps: Vec<*mut ffi::SljitJump>,
}

#[allow(unsafe_code)]
impl Compiler {
    /// Start a new SLJIT compilation session.
    pub fn new() -> Result<Self, Error> {
        let raw = unsafe { ffi::sljit_create_compiler(std::ptr::null_mut()) };
        if raw.is_null() {
            return Err(Error::AllocFailed);
        }
        Ok(Self {
            raw,
            labels: Vec::new(),
            jumps: Vec::new(),
        })
    }

    /// Return the current sticky error code, if any.
    pub fn check_error(&self) -> Result<(), Error> {
        let code = unsafe { ffi::sljit_shim_get_error(self.raw) };
        Error::from_code(code)
    }

    /// Emit a C-callable function prologue.
    pub fn enter(&mut self, sig: Sig, scratches: i32, saveds: i32, local_size: i32) {
        unsafe {
            ffi::sljit_emit_enter(self.raw, 0, sig.0, scratches, saveds, local_size);
        }
    }

    /// Set the register/stack context without emitting a prologue (for chained
    /// code fragments entered from a shared trampoline).
    pub fn set_context(&mut self, sig: Sig, scratches: i32, saveds: i32, local_size: i32) {
        unsafe {
            ffi::sljit_set_context(self.raw, 0, sig.0, scratches, saveds, local_size);
        }
    }

    /// Emit a void return.
    pub fn return_void(&mut self) {
        unsafe {
            ffi::sljit_emit_return_void(self.raw);
        }
    }

    /// Emit a value-returning epilogue.
    pub fn return_val(&mut self, op: Op1, src: impl Into<Arg>) {
        let (s, sw) = src.into().split();
        unsafe {
            ffi::sljit_emit_return(self.raw, op.raw(), s, sw);
        }
    }

    /// Emit a zero-operand operation.
    pub fn op0(&mut self, op: Op0) {
        unsafe {
            ffi::sljit_emit_op0(self.raw, op.raw());
        }
    }

    /// Emit a unary operation (`dst = op(src)`).
    pub fn op1(&mut self, op: Op1, dst: impl Into<Arg>, src: impl Into<Arg>) {
        let (d, dw) = dst.into().split();
        let (s, sw) = src.into().split();
        unsafe {
            ffi::sljit_emit_op1(self.raw, op.raw(), d, dw, s, sw);
        }
    }

    /// Emit a binary operation without requesting status flags.
    pub fn op2(
        &mut self,
        op: Op2,
        dst: impl Into<Arg>,
        src1: impl Into<Arg>,
        src2: impl Into<Arg>,
    ) {
        self.op2_flags(op, Flags::NONE, dst, src1, src2);
    }

    /// Emit a binary operation setting the requested SLJIT status flags.
    pub fn op2_flags(
        &mut self,
        op: Op2,
        flags: Flags,
        dst: impl Into<Arg>,
        src1: impl Into<Arg>,
        src2: impl Into<Arg>,
    ) {
        let (d, dw) = dst.into().split();
        let (s1, s1w) = src1.into().split();
        let (s2, s2w) = src2.into().split();
        unsafe {
            ffi::sljit_emit_op2(self.raw, op.raw() | flags.0, d, dw, s1, s1w, s2, s2w);
        }
    }

    /// Emit a binary operation that discards its result and sets `flags`.
    pub fn op2u(&mut self, op: Op2, flags: Flags, src1: impl Into<Arg>, src2: impl Into<Arg>) {
        let (s1, s1w) = src1.into().split();
        let (s2, s2w) = src2.into().split();
        unsafe {
            ffi::sljit_emit_op2u(self.raw, op.raw() | flags.0, s1, s1w, s2, s2w);
        }
    }

    /// Emit `dst = src1 + (src2 << shift)` (word-sized).
    pub fn add_shl(
        &mut self,
        dst: impl Into<Arg>,
        src1: impl Into<Arg>,
        src2: impl Into<Arg>,
        shift: u8,
    ) {
        let (d, dw) = dst.into().split();
        let (s1, s1w) = src1.into().split();
        let (s2, s2w) = src2.into().split();
        unsafe {
            ffi::sljit_emit_op2_shift(
                self.raw,
                ffi::SLJIT_ADD | ffi::SLJIT_SHL_IMM,
                d,
                dw,
                s1,
                s1w,
                s2,
                s2w,
                isize::from(shift),
            );
        }
    }

    /// Materialize a flag condition (0 or 1) via `MOV` / `MOV32` into `dst`.
    pub fn mov_flag(&mut self, dst: impl Into<Arg>, cond: Cond, is_32: bool) {
        let (d, dw) = dst.into().split();
        let op = if is_32 {
            ffi::SLJIT_MOV32
        } else {
            ffi::SLJIT_MOV
        };
        unsafe {
            ffi::sljit_emit_op_flags(self.raw, op, d, dw, cond.raw());
        }
    }

    /// Combine a flag condition (0 or 1) into `dst` with `OR` / `OR32`.
    pub fn or_flag(&mut self, dst: impl Into<Arg>, cond: Cond, is_32: bool) {
        let (d, dw) = dst.into().split();
        let op = if is_32 {
            ffi::SLJIT_OR | ffi::SLJIT_32
        } else {
            ffi::SLJIT_OR
        };
        unsafe {
            ffi::sljit_emit_op_flags(self.raw, op, d, dw, cond.raw());
        }
    }

    /// Conditional select: `dst = if cond { src1 } else { src2 }`.
    pub fn select(&mut self, cond: Cond, dst: Reg, src1: impl Into<Arg>, src2: Reg, is_32: bool) {
        let (s1, s1w) = src1.into().split();
        let ty = cond.raw() | if is_32 { ffi::SLJIT_32 } else { 0 };
        unsafe {
            ffi::sljit_emit_select(self.raw, ty, dst.raw(), s1, s1w, src2.raw());
        }
    }

    fn push_jump(&mut self, ptr: *mut ffi::SljitJump) -> Jump {
        let idx = self.jumps.len();
        self.jumps.push(ptr);
        Jump(idx)
    }

    /// Emit a label at the current instruction position.
    pub fn label(&mut self) -> Label {
        let ptr = unsafe { ffi::sljit_emit_label(self.raw) };
        let idx = self.labels.len();
        self.labels.push(ptr);
        Label(idx)
    }

    /// Emit an unconditional jump.
    pub fn jump(&mut self) -> Jump {
        let ptr = unsafe { ffi::sljit_emit_jump(self.raw, ffi::SLJIT_JUMP) };
        self.push_jump(ptr)
    }

    /// Emit an unconditional jump whose target can be patched later via
    /// [`CodeArena::patch_jump`].
    pub fn rewritable_jump(&mut self) -> Jump {
        let ptr =
            unsafe { ffi::sljit_emit_jump(self.raw, ffi::SLJIT_JUMP | ffi::SLJIT_REWRITABLE_JUMP) };
        self.push_jump(ptr)
    }

    /// Emit a conditional jump testing the current SLJIT status flags.
    pub fn jump_if(&mut self, cond: Cond) -> Jump {
        let ptr = unsafe { ffi::sljit_emit_jump(self.raw, cond.raw()) };
        self.push_jump(ptr)
    }

    /// Emit a compare-and-branch (word-sized or 32-bit).
    pub fn cmp_jump(
        &mut self,
        cond: Cond,
        is_32: bool,
        src1: impl Into<Arg>,
        src2: impl Into<Arg>,
    ) -> Jump {
        let (s1, s1w) = src1.into().split();
        let (s2, s2w) = src2.into().split();
        let ty = cond.raw() | if is_32 { ffi::SLJIT_32 } else { 0 };
        let ptr = unsafe { ffi::sljit_emit_cmp(self.raw, ty, s1, s1w, s2, s2w) };
        self.push_jump(ptr)
    }

    /// Emit `dst = op(src1, src2)` and branch if result is zero (`if_zero`) or
    /// non-zero (`!if_zero`).
    pub fn op2_cmpz_jump(
        &mut self,
        op: Op2,
        if_zero: bool,
        dst: impl Into<Arg>,
        src1: impl Into<Arg>,
        src2: impl Into<Arg>,
    ) -> Jump {
        let (d, dw) = dst.into().split();
        let (s1, s1w) = src1.into().split();
        let (s2, s2w) = src2.into().split();
        let flag = if if_zero {
            ffi::SLJIT_JUMP_IF_ZERO
        } else {
            ffi::SLJIT_JUMP_IF_NON_ZERO
        };
        let ptr =
            unsafe { ffi::sljit_emit_op2cmpz(self.raw, op.raw() | flag, d, dw, s1, s1w, s2, s2w) };
        self.push_jump(ptr)
    }

    /// Bind a jump to a label within the same compiler session.
    pub fn set_label(&mut self, jump: Jump, label: Label) {
        let jp = self.jumps[jump.0];
        let lp = self.labels[label.0];
        if !jp.is_null() && !lp.is_null() {
            unsafe {
                ffi::sljit_set_label(jp, lp);
            }
        }
    }

    /// Bind a jump to a fixed executable address (such as another block or
    /// trampoline exit in the same [`CodeArena`]).
    pub fn set_target(&mut self, jump: Jump, target: CodeAddr) {
        let jp = self.jumps[jump.0];
        if !jp.is_null() {
            unsafe {
                ffi::sljit_set_target(jp, target.raw());
            }
        }
    }

    /// Emit an indirect unconditional jump (`jmp src`).
    pub fn ijump(&mut self, target: impl Into<Arg>) {
        let (s, sw) = target.into().split();
        unsafe {
            ffi::sljit_emit_ijump(self.raw, ffi::SLJIT_JUMP, s, sw);
        }
    }

    /// Emit a C-ABI call to a known function address (from [`helper1`]..[`helper4`]).
    pub fn call_addr(&mut self, sig: Sig, target_addr: usize) {
        unsafe {
            ffi::sljit_emit_icall(
                self.raw,
                ffi::SLJIT_CALL,
                sig.0,
                ffi::SLJIT_IMM,
                target_addr as isize,
            );
        }
    }

    /// Emit machine code into `arena` and return a [`Generated`] view so label
    /// and rewritable-jump addresses can be read before the compiler is dropped.
    pub fn generate_into<'a>(self, arena: &'a mut CodeArena) -> Result<Generated<'a>, Error> {
        self.check_error()?;
        let Some((buffer, size)) = arena.next_buffer() else {
            return Err(Error::ExecAllocFailed);
        };
        let mut desc = ffi::SljitGenerateCodeBuffer {
            buffer,
            size,
            executable_offset: 0,
        };
        let code = unsafe {
            ffi::sljit_generate_code(
                self.raw,
                ffi::SLJIT_GENERATE_CODE_BUFFER,
                (&raw mut desc).cast::<c_void>(),
            )
        };
        if code.is_null() {
            let err = unsafe { ffi::sljit_shim_get_error(self.raw) };
            return Err(Error::from_code(err)
                .err()
                .unwrap_or(Error::ExecAllocFailed));
        }
        let written = unsafe { ffi::sljit_shim_get_code_size(self.raw) };
        let entry = arena.commit(code as usize, written);
        Ok(Generated {
            compiler: self,
            arena,
            entry,
            size: written,
        })
    }
}

#[allow(unsafe_code)]
impl Drop for Compiler {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                ffi::sljit_free_compiler(self.raw);
            }
        }
    }
}

/// Result of [`Compiler::generate_into`], allowing callers to resolve label and
/// jump addresses inside the arena before freeing the SLJIT compiler state.
pub struct Generated<'a> {
    compiler: Compiler,
    arena: &'a CodeArena,
    entry: CodeAddr,
    size: usize,
}

#[allow(unsafe_code)]
impl<'a> Generated<'a> {
    /// Entry address of the generated fragment.
    pub const fn entry(&self) -> CodeAddr {
        self.entry
    }

    /// Size of the generated machine code in bytes.
    pub const fn size(&self) -> usize {
        self.size
    }

    /// Resolve a label emitted by the compiler to its arena address.
    pub fn label_addr(&self, label: Label) -> CodeAddr {
        let lp = self.compiler.labels[label.0];
        let addr = unsafe { ffi::sljit_shim_get_label_addr(lp) };
        self.arena.make_code_addr(addr)
    }

    /// Resolve a rewritable jump emitted by the compiler to a [`JumpSite`].
    pub fn jump_site(&self, jump: Jump) -> JumpSite {
        let jp = self.compiler.jumps[jump.0];
        let addr = unsafe { ffi::sljit_shim_get_jump_addr(jp) };
        self.arena.make_jump_site(addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    struct TestCtx {
        a: u32,
        b: u32,
        out: u32,
    }

    extern "C" fn add_helper(ctx: &mut TestCtx, delta: u32) -> u32 {
        ctx.out = ctx.a.wrapping_add(ctx.b).wrapping_add(delta);
        ctx.out
    }

    #[test]
    fn platform_and_registers() {
        let name = platform_name();
        assert!(!name.is_empty());
        let (total, saved, scratch) = register_counts();
        assert!(total >= 12);
        assert!(saved >= 6);
        assert!(scratch >= 4);
    }

    #[test]
    fn simple_add_and_ctx() {
        let mut arena = CodeArena::new(64 * 1024).unwrap();
        let mut c = Compiler::new().unwrap();
        c.enter(Sig::new1(ArgType::Word, ArgType::Ptr), 3, 2, 0);
        c.op1(Op1::Mov32, Reg::R0, Arg::Mem1(Reg::S0, 0));
        c.op2(Op2::Add32, Reg::R0, Reg::R0, Arg::Mem1(Reg::S0, 4));
        c.op1(Op1::Mov32, Arg::Mem1(Reg::S0, 8), Reg::R0);
        c.op1(Op1::MovU32, Reg::R0, Reg::R0);
        c.return_val(Op1::Mov, Reg::R0);
        let entry = c.generate_into(&mut arena).unwrap().entry();

        let mut ctx = TestCtx {
            a: 17,
            b: 25,
            out: 0,
        };
        let ret = arena.call_ctx(entry, &mut ctx);
        assert_eq!(ret, 42);
        assert_eq!(ctx.out, 42);
    }

    #[test]
    fn helper_call_from_jit() {
        let mut arena = CodeArena::new(64 * 1024).unwrap();
        let mut c = Compiler::new().unwrap();
        c.enter(Sig::new1(ArgType::Word, ArgType::Ptr), 4, 2, 0);
        c.op1(Op1::MovP, Reg::R0, Reg::S0);
        c.op1(Op1::Mov32, Reg::R1, Arg::Imm(100));
        c.call_addr(
            Sig::new2(ArgType::Int32, ArgType::Ptr, ArgType::Int32),
            helper2(add_helper),
        );
        c.op1(Op1::MovU32, Reg::R0, Reg::R0);
        c.return_val(Op1::Mov, Reg::R0);
        let entry = c.generate_into(&mut arena).unwrap().entry();

        let mut ctx = TestCtx { a: 3, b: 4, out: 0 };
        let ret = arena.call_ctx(entry, &mut ctx);
        assert_eq!(ret, 107);
        assert_eq!(ctx.out, 107);
    }

    #[test]
    fn shared_trampoline_and_rewritable_jump_chaining() {
        let mut arena = CodeArena::new(64 * 1024).unwrap();
        let sig = Sig::new2(ArgType::Word, ArgType::PtrScratch, ArgType::Ptr);

        // Shared trampoline: enter(entry_addr in R0, ctx in S0), jump to R0;
        // shared exit label returns R0.
        let (trampoline, exit_addr) = {
            let mut c = Compiler::new().unwrap();
            c.enter(sig, 6, 6, 0);
            c.ijump(Reg::R0);
            let exit_lbl = c.label();
            c.return_val(Op1::Mov, Reg::R0);
            let built = c.generate_into(&mut arena).unwrap();
            (built.entry(), built.label_addr(exit_lbl))
        };

        // Block B: add 10 to ctx.out and jump to exit_addr returning ctx.out.
        let block_b = {
            let mut c = Compiler::new().unwrap();
            c.set_context(sig, 6, 6, 0);
            c.op1(Op1::Mov32, Reg::R0, Arg::Mem1(Reg::S0, 8));
            c.op2(Op2::Add32, Reg::R0, Reg::R0, Arg::Imm(10));
            c.op1(Op1::Mov32, Arg::Mem1(Reg::S0, 8), Reg::R0);
            c.op1(Op1::MovU32, Reg::R0, Reg::R0);
            let j = c.jump();
            c.set_target(j, exit_addr);
            c.generate_into(&mut arena).unwrap().entry()
        };

        // Block A: set ctx.out = ctx.a + ctx.b, then rewritable jump initially
        // pointing to exit_addr.
        let (block_a, patch_site) = {
            let mut c = Compiler::new().unwrap();
            c.set_context(sig, 6, 6, 0);
            c.op1(Op1::Mov32, Reg::R0, Arg::Mem1(Reg::S0, 0));
            c.op2(Op2::Add32, Reg::R0, Reg::R0, Arg::Mem1(Reg::S0, 4));
            c.op1(Op1::Mov32, Arg::Mem1(Reg::S0, 8), Reg::R0);
            c.op1(Op1::MovU32, Reg::R0, Reg::R0);
            let j = c.rewritable_jump();
            c.set_target(j, exit_addr);
            let built = c.generate_into(&mut arena).unwrap();
            (built.entry(), built.jump_site(j))
        };

        let mut ctx = TestCtx { a: 5, b: 7, out: 0 };
        assert_eq!(arena.call_trampoline(trampoline, block_a, &mut ctx), 12);
        assert_eq!(ctx.out, 12);

        // Chain block A -> block B in place without recompiling.
        arena.patch_jump(patch_site, block_b);
        assert_eq!(arena.call_trampoline(trampoline, block_a, &mut ctx), 22);
        assert_eq!(ctx.out, 22);
    }

    #[test]
    fn arena_clear_and_reuse() {
        let mut arena = CodeArena::new(4096).unwrap();
        let g1 = arena.generation();
        let mut c = Compiler::new().unwrap();
        c.enter(Sig::new1(ArgType::Word, ArgType::Ptr), 2, 1, 0);
        c.return_val(Op1::Mov, Arg::Imm(99));
        let e1 = c.generate_into(&mut arena).unwrap().entry();
        let mut ctx = TestCtx { a: 0, b: 0, out: 0 };
        assert_eq!(arena.call_ctx(e1, &mut ctx), 99);
        assert!(arena.used() > 0);

        arena.clear();
        assert_eq!(arena.used(), 0);
        assert_ne!(arena.generation(), g1);

        let mut c = Compiler::new().unwrap();
        c.enter(Sig::new1(ArgType::Word, ArgType::Ptr), 2, 1, 0);
        c.return_val(Op1::Mov, Arg::Imm(123));
        let e2 = c.generate_into(&mut arena).unwrap().entry();
        assert_eq!(arena.call_ctx(e2, &mut ctx), 123);
    }
}
