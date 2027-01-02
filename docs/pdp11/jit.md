# The software JIT

`kb11-soft-jit` translates PDP-11 instructions into instructions of the host. It is an accelerator for `kb11-core-soft`, not
a second processor: `Jit::run` takes the same `Cpu` and the same memory, does a number of instructions, and leaves the state
that the same number of calls of `Cpu::step` leaves. The code generator is SLJIT (`3rdparty/sljit`) behind the crate
`emu/common/sljit`, which also works on the ARMv7 processors of the board.

`neokb11-exec --jit` uses it ([`exec.md`](exec.md)). The complete machine, `neokb11`, does not use it yet.

## Blocks

A block is a sequence of up to 64 instructions in one page, up to the first jump, or up to an instruction that the
translator does not have. These stay with `kb11-core-soft`:

- traps, HALT, WAIT, RESET, RTI, RTT, SPL, MARK, MFPI, MTPI, and the instructions for the FPS and the exception registers;
- uncommon uses of the PC and the SP, such as `-(PC)`, `JSR SP,x` and `JSR PC,@(SP)+`.

The floating-point instructions are in the blocks, but the generated code calls the functions of `kb11-core-soft` for their
arithmetic.

An instruction in a block either completes or does nothing. It checks all its references before it changes a register or the
memory. If a check fails, the block ends before this instruction, and `kb11-core-soft` does it, with its abort or its trap.
Thus the translator has no code for faults, and MMR0 to MMR2 and the order of the changes are those of `kb11-core-soft`.

A block computes only the condition codes that somebody can see. An instruction that can leave the block needs all four
from the instructions before it. `DecodedInsn::can_bail` marks it, and the code generator asserts that only marked
instructions leave.

## References to the memory

Each reference goes through a `Window`, the part of a page that `kb11-core-soft` has opened for reads or for writes. An open
window means that a reference has no other effect: the A and W bits are set, no trap is enabled, and the page is not in the
I/O page. So the first reference after a change of a page register is always one for `kb11-core-soft`.

## From block to block

- **In the same page:** the jump goes directly to the next block after its first use.
- **To another page, or to an address in a register:** the generated code looks in a table with 16,384 entries.

The code of a block contains its virtual addresses. So a block belongs to its physical address, its complete virtual address,
the kernel mode (for the stack limit) and the two modes of the FPS. A change of the overlay or of the process needs no flush.

These rules keep the blocks valid:

- **A page gets shorter.** Direct jumps do not look at the window. `Jit::check_pages` compares each new instruction window
  with the extent of the blocks of its page, and flushes if a block is outside.
- **A store into translated code.** `code_map.rs` has a byte for each 512 bytes of memory, and a bit for each word. The
  generated code looks at the bits only if the byte is not zero, so data directly behind the code cost nothing. A store into a
  translated word goes to `kb11-core-soft`, and then all blocks go.
- **A write from outside of `Jit::run`**, by a device, a system call, or an interrupt that the caller starts: the caller has to
  report it with `Jit::invalidate_phys`.

## Limits

- Any invalidation removes all blocks. A program that changes an instruction that it uses in a loop is much slower than without
  the translator: 0.9 MIPS instead of 103 MIPS on a Ryzen 7 5700X3D, and 0.02 MIPS instead of 3.8 MIPS on the PYNQ-Z2
  [measured, 2027-01-02, a loop of five instructions].
- The generated code does not record the page of the last reference (MMR0, bits 6 to 1), MMR1 and MMR2. An instruction that
  reads these registers stays with `kb11-core-soft`, which sets them for this instruction first, and an abort sets them too.
  So a program sees the right values, unless it uses MMR0 itself as an instruction. Between two instructions, a debugger sees
  older values.
- The crate has no `unsafe` code, but this does not make it safe: an error in the code generator can do what an error in C can.
  The tests have to find it.

## Tests

`cargo test -p kb11-soft-jit` is a part of `make check`, and of `make cross` for ARMv7. Each test does the same work with
`kb11-core-soft` and compares registers, PS, memory, pages, aborts and the floating-point state:

- `tests/random.rs`: each of the 65,536 instruction words with random operands in four modes of the memory management,
  sequences of random words, and the programs of `kb11-cosim` with changes of pages, interrupts, and writes of devices.
  `KB11_JIT_SCALE` and `KB11_JIT_SEED` give more cases.
- `tests/pages.rs` and `tests/lockstep.rs`: the cases that the rules above are about. One of them counts the instructions that
  go to `kb11-core-soft`, because a fast path that never works gives no wrong result.

`make exec-pdp11` runs its scripts also with `--jit`.
