# NeoKB11: `kb11-mca`

`kb11-mca` gives the clocks of a piece of assembly on the core in the PL. Its purpose is that of LLVM-MCA, but it has no
model of the core. It runs the RTL in Verilator with warm caches, and observes it.

## Use

`make gcc-pdp11` builds the assembler and the linker. `make kb11-mca build/tb/kb11/tb_mca` builds the program and the
testbench. Then the program runs in the root directory of the repository:

```sh
kb11-mca loop.s
kb11-mca --timeline 40 loop.s library.a
kb11-mca --call '_sqrt(2.0)' libm.a libc.a
kb11-mca --call '_bcopy(text:1000, room:1000, 1000)' libc.a
```

- The source has the syntax of the GNU assembler for `pdp11-aout`. The code runs again and again from the label `body:` on.
  The code before this label runs once. Without the label, all of the source runs again.
- With `--call`, an iteration is one call. `--help` gives the forms of the arguments.
- The first 50 iterations warm the caches and the predictors. The next 100 iterations count. `--warm` and `--iterations`
  change these numbers.
- The processor is in kernel mode without relocation. `SP` has a stack, and the FPS has the double mode.
- The core must do all instructions itself. If the PS has work, for example for `WAIT` or a device register, the program
  stops with an error. A system call also stops it.

`kb11-core-soft` runs the same instructions. If one result is different, the program stops with an error, as
`kb11-cosim` does.

## The report

**The next instruction to end.** The core ends the instructions in order. Each clock belongs to the instruction that
ends next, and to what it did two clocks before. An instruction ends two clocks after its last work if nothing is before
it. The four lines give the bottleneck:

- *It is not in the window yet*: the front end is too slow, or the guess of a branch was wrong.
- *It waits for an operand or for a unit*: a dependency, or too few units.
- *A unit works on it*: the latency of this operation.
- *It is done, and two others end before it*: the core does its maximum of two places in each clock.

**Stage R gives no instruction to the window.** Stage R renames the registers. The list gives the reason for each clock
in which it did nothing. Such a clock is not always lost, because the window can have enough work.

**The units.** The part of the clocks in which an ALU, a load or a store started, and in which the other units were busy.

**The instructions.** `clocks` is the part of an iteration that belongs to the instruction. The sum is the length of the
iteration. An instruction needs four clocks from stage R to the ALU, so `waits` is at least 4. `again` counts the loads
that looked for their word more than once, because a store before them had no word yet.

**The timeline.** Each instruction has a line, and each clock has a column.

A floating point instruction has the name of its form for single precision and short integers, as in
`spec/pdp11/instructions.toml`. The FPS selects the other forms.

## The test of the speed

`tests/pdp11/clocks/` has small programs, one for each part of the core: the ALUs, the loads and stores, the units for
MUL and DIV, the floating point, and each predictor. `make clocks-pdp11` is a part of `make cosim`. It compares their
clocks with `tests/pdp11/clocks.txt`, and each difference is an error. The other tests do not find a change that only
makes the core slower.

If a change of the core has new clocks for a good reason, `make clocks-pdp11-new` writes the file again. The difference
is then a part of the commit. `make mutate` uses the same test.

## Parts

| File | Contents |
|---|---|
| `tb/pdp11/core/kb11_probe.sv` | The observation points: a line for each clock, which its comment describes. `bind` connects it to the core, so that the core has no code for it |
| `emu/pdp11/kb11-mca/` | The program: the assembly, the run, and the report |
| `emu/pdp11/kb11-cosim/` | The library with the testbench and the comparison |
| `emu/pdp11/kb11-core-soft/src/disasm.rs` | The disassembler, from the instruction table. `make check` compares it with SIMH for all instruction words |
