//! Raw FFI declarations for SLJIT (`3rdparty/sljit`) and `src/shim.c`.
//!
//! Constants mirror `3rdparty/sljit/sljit_src/sljitLir.h`.

use std::ffi::{c_char, c_void};

#[repr(C)]
pub struct SljitCompiler {
    _private: [u8; 0],
}

#[repr(C)]
pub struct SljitLabel {
    _private: [u8; 0],
}

#[repr(C)]
pub struct SljitJump {
    _private: [u8; 0],
}

#[repr(C)]
pub struct SljitGenerateCodeBuffer {
    pub buffer: *mut c_void,
    pub size: usize,
    pub executable_offset: isize,
}

// Error codes.
pub const SLJIT_SUCCESS: i32 = 0;
pub const SLJIT_ERR_COMPILED: i32 = 1;
pub const SLJIT_ERR_ALLOC_FAILED: i32 = 2;
pub const SLJIT_ERR_EX_ALLOC_FAILED: i32 = 3;
pub const SLJIT_ERR_UNSUPPORTED: i32 = 4;
pub const SLJIT_ERR_BAD_ARGUMENT: i32 = 5;

// Argument type tags.
pub const SLJIT_ARG_TYPE_SCRATCH_REG: i32 = 0x8;
pub const SLJIT_ARG_TYPE_RET_VOID: i32 = 0;
pub const SLJIT_ARG_TYPE_W: i32 = 1;
pub const SLJIT_ARG_TYPE_32: i32 = 2;
pub const SLJIT_ARG_TYPE_P: i32 = 3;
pub const SLJIT_ARG_SHIFT: i32 = 4;

// Code generation options.
pub const SLJIT_GENERATE_CODE_BUFFER: i32 = 0x1;

// Operand encodings.
pub const SLJIT_IMM: i32 = 0x7f;
pub const SLJIT_MEM: i32 = 0x80;

// Width and status flag modifiers.
pub const SLJIT_32: i32 = 0x100;
pub const SLJIT_SET_Z: i32 = 0x0200;

// Op0 opcodes.
pub const SLJIT_NOP: i32 = 1;
pub const SLJIT_LMUL_UW: i32 = 2;
pub const SLJIT_LMUL_SW: i32 = 3;
pub const SLJIT_DIVMOD_UW: i32 = 4;
pub const SLJIT_DIVMOD_SW: i32 = 5;
pub const SLJIT_DIV_UW: i32 = 6;
pub const SLJIT_DIV_SW: i32 = 7;
pub const SLJIT_ENDBR: i32 = 9;

// Op1 opcodes (SLJIT_OP1_BASE = 32).
pub const SLJIT_MOV: i32 = 32;
pub const SLJIT_MOV_U8: i32 = 33;
pub const SLJIT_MOV_S8: i32 = 34;
pub const SLJIT_MOV_U16: i32 = 35;
pub const SLJIT_MOV_S16: i32 = 36;
pub const SLJIT_MOV_U32: i32 = 37;
pub const SLJIT_MOV_S32: i32 = 38;
pub const SLJIT_MOV32: i32 = 39;
pub const SLJIT_MOV_P: i32 = 40;
pub const SLJIT_CLZ: i32 = 41;
pub const SLJIT_CTZ: i32 = 42;
pub const SLJIT_REV: i32 = 43;
pub const SLJIT_REV_U16: i32 = 44;
pub const SLJIT_REV_S16: i32 = 45;
pub const SLJIT_REV_U32: i32 = 46;
pub const SLJIT_REV_S32: i32 = 47;

// Op2 opcodes (SLJIT_OP2_BASE = 64).
pub const SLJIT_ADD: i32 = 64;
pub const SLJIT_ADDC: i32 = 65;
pub const SLJIT_SUB: i32 = 66;
pub const SLJIT_SUBC: i32 = 67;
pub const SLJIT_MUL: i32 = 68;
pub const SLJIT_AND: i32 = 69;
pub const SLJIT_OR: i32 = 70;
pub const SLJIT_XOR: i32 = 71;
pub const SLJIT_SHL: i32 = 72;
pub const SLJIT_MSHL: i32 = 73;
pub const SLJIT_LSHR: i32 = 74;
pub const SLJIT_MLSHR: i32 = 75;
pub const SLJIT_ASHR: i32 = 76;
pub const SLJIT_MASHR: i32 = 77;
pub const SLJIT_ROTL: i32 = 78;
pub const SLJIT_ROTR: i32 = 79;

// Shift-add option.
pub const SLJIT_SHL_IMM: i32 = 1 << 9;

// Integer comparison and jump types.
pub const SLJIT_EQUAL: i32 = 0;
pub const SLJIT_NOT_EQUAL: i32 = 1;
pub const SLJIT_LESS: i32 = 2;
pub const SLJIT_GREATER_EQUAL: i32 = 3;
pub const SLJIT_GREATER: i32 = 4;
pub const SLJIT_LESS_EQUAL: i32 = 5;
pub const SLJIT_SIG_LESS: i32 = 6;
pub const SLJIT_SIG_GREATER_EQUAL: i32 = 7;
pub const SLJIT_SIG_GREATER: i32 = 8;
pub const SLJIT_SIG_LESS_EQUAL: i32 = 9;
pub const SLJIT_OVERFLOW: i32 = 10;
pub const SLJIT_NOT_OVERFLOW: i32 = 11;
pub const SLJIT_CARRY: i32 = 12;
pub const SLJIT_NOT_CARRY: i32 = 13;

pub const SLJIT_JUMP: i32 = 36;
pub const SLJIT_CALL: i32 = 38;
pub const SLJIT_REWRITABLE_JUMP: i32 = 0x10000;

// op2cmpz options.
pub const SLJIT_JUMP_IF_NON_ZERO: i32 = 0;
pub const SLJIT_JUMP_IF_ZERO: i32 = SLJIT_SET_Z;

unsafe extern "C" {
    pub fn sljit_create_compiler(allocator_data: *mut c_void) -> *mut SljitCompiler;
    pub fn sljit_free_compiler(compiler: *mut SljitCompiler);
    pub fn sljit_generate_code(
        compiler: *mut SljitCompiler,
        options: i32,
        exec_allocator_data: *mut c_void,
    ) -> *mut c_void;

    pub fn sljit_emit_enter(
        compiler: *mut SljitCompiler,
        options: i32,
        arg_types: i32,
        scratches: i32,
        saveds: i32,
        local_size: i32,
    ) -> i32;
    pub fn sljit_set_context(
        compiler: *mut SljitCompiler,
        options: i32,
        arg_types: i32,
        scratches: i32,
        saveds: i32,
        local_size: i32,
    ) -> i32;
    pub fn sljit_emit_return_void(compiler: *mut SljitCompiler) -> i32;
    pub fn sljit_emit_return(compiler: *mut SljitCompiler, op: i32, src: i32, srcw: isize) -> i32;

    pub fn sljit_emit_op0(compiler: *mut SljitCompiler, op: i32) -> i32;
    pub fn sljit_emit_op1(
        compiler: *mut SljitCompiler,
        op: i32,
        dst: i32,
        dstw: isize,
        src: i32,
        srcw: isize,
    ) -> i32;
    pub fn sljit_emit_op2(
        compiler: *mut SljitCompiler,
        op: i32,
        dst: i32,
        dstw: isize,
        src1: i32,
        src1w: isize,
        src2: i32,
        src2w: isize,
    ) -> i32;
    pub fn sljit_emit_op2u(
        compiler: *mut SljitCompiler,
        op: i32,
        src1: i32,
        src1w: isize,
        src2: i32,
        src2w: isize,
    ) -> i32;
    pub fn sljit_emit_op2_shift(
        compiler: *mut SljitCompiler,
        op: i32,
        dst: i32,
        dstw: isize,
        src1: i32,
        src1w: isize,
        src2: i32,
        src2w: isize,
        shift_arg: isize,
    ) -> i32;
    pub fn sljit_emit_op_flags(
        compiler: *mut SljitCompiler,
        op: i32,
        dst: i32,
        dstw: isize,
        cond: i32,
    ) -> i32;
    pub fn sljit_emit_select(
        compiler: *mut SljitCompiler,
        cond: i32,
        dst_reg: i32,
        src1: i32,
        src1w: isize,
        src2_reg: i32,
    ) -> i32;

    pub fn sljit_emit_label(compiler: *mut SljitCompiler) -> *mut SljitLabel;
    pub fn sljit_emit_jump(compiler: *mut SljitCompiler, jump_type: i32) -> *mut SljitJump;
    pub fn sljit_emit_cmp(
        compiler: *mut SljitCompiler,
        cond: i32,
        src1: i32,
        src1w: isize,
        src2: i32,
        src2w: isize,
    ) -> *mut SljitJump;
    pub fn sljit_emit_op2cmpz(
        compiler: *mut SljitCompiler,
        op: i32,
        dst: i32,
        dstw: isize,
        src1: i32,
        src1w: isize,
        src2: i32,
        src2w: isize,
    ) -> *mut SljitJump;
    pub fn sljit_set_label(jump: *mut SljitJump, label: *mut SljitLabel);
    pub fn sljit_set_target(jump: *mut SljitJump, target: usize);
    pub fn sljit_emit_ijump(
        compiler: *mut SljitCompiler,
        jump_type: i32,
        src: i32,
        srcw: isize,
    ) -> i32;
    pub fn sljit_emit_icall(
        compiler: *mut SljitCompiler,
        call_type: i32,
        arg_types: i32,
        src: i32,
        srcw: isize,
    ) -> i32;

    pub fn sljit_set_jump_addr(addr: usize, new_target: usize, executable_offset: isize);
    pub fn sljit_get_platform_name() -> *const c_char;

    // Shim helpers from src/shim.c.
    pub fn sljit_shim_reg_s(idx: i32) -> i32;
    pub fn sljit_shim_reg_sp() -> i32;
    pub fn sljit_shim_num_regs() -> i32;
    pub fn sljit_shim_num_saveds() -> i32;
    pub fn sljit_shim_num_scratches() -> i32;
    pub fn sljit_shim_get_error(compiler: *mut SljitCompiler) -> i32;
    pub fn sljit_shim_get_code_size(compiler: *mut SljitCompiler) -> usize;
    pub fn sljit_shim_get_label_addr(label: *mut SljitLabel) -> usize;
    pub fn sljit_shim_get_jump_addr(jump: *mut SljitJump) -> usize;
}
