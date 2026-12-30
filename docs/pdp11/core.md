# The PDP-11 core in the PL

State (2026-12-28): the core runs RT-11, Unix V5 and 2.11BSD on the board at 100 MHz, with the
devices on the PS ("What is built", "The core and the PS"). "Points decided" is decided, and "The
timing experiment" is done. The front panel on HDMI is built.

The core is a PDP-11/70 of its own design. It starts two instructions in each clock, out of
order, and ends them in order. Its reference is `kb11-core-soft`. The numbers of its speed are
from [`perf-model.md`](perf-model.md).

## Points decided

Design decisions of 2026-12-28:

1. The core does two complete PDP-11 instructions in each clock, and not two parts of
   instructions. Its window has 32 instructions.
2. The target is 100 MHz. If the timing experiment does not reach 80 MHz, the design changes
   before the logic starts.
3. The floating point is in the logic, but it comes after 2.11BSD runs. Until then, the PS does
   it.
4. The order of the work: the performance model, the timing experiment, this document, then
   the core. The core first takes one instruction in each clock, then two.
5. A load wakes the queues before its hit is known, from step 3a on. Reason: it makes the core
   11 % and 7 % faster in the model, it costs no clock rate, and the queues need it in their
   design.
6. The PS does an abort of the memory management. The logic stops before the instruction, and
   `kb11-core-soft` does it. Reason: an abort is rare, and `kb11-core-soft` has the rules of MMR1
   and MMR2.
7. A load does not pass a store with an unknown address. This can come in a later step. Reason:
   it gives 7 % and 3 % in the model, and it needs a second kind of repair.
8. The registers of the devices get a memory in the logic ("The core and the PS").
   Reason: if each access waits for the PS, 2.11BSD has half of the speed. The part is made for
   both machines, but only the PDP-11 core uses it now. The KS10 core can get it when it works
   well here; that is a new decision.

## Words

| Word | Meaning |
|---|---|
| Part | The work of one unit for an instruction: a load, an operation of an ALU, or a store |
| Place | The room for one entry in the window, in a queue or in a register bank. A place of the window holds a load, an operation and a store of one instruction |
| Tag | The number of the place in a register bank that a result goes to. An instruction waits for tags, and not for registers |
| Queue | The parts that wait for one unit. A queue selects the oldest part that has all its sources |
| Wake | A unit tells the queues that a tag is ready |
| Repair | The core takes back the work after a wrong guess |

## The stages

| Stage | Work | Loop of one clock |
|---|---|---|
| F1 | The address of the next 8 bytes, from the table of targets and the counters | The next address decides the next read |
| F2 | The way of the instruction cache. Each word gets the length of an instruction that starts there | |
| D | Two instructions leave the buffer of 16 words | The lengths give the new head of the buffer |
| K | An instruction becomes one or more places | |
| R | The registers become tags | The table is ready for the next two instructions |
| Q | The parts go to the queues | |
| I | Each queue selects one part | A selected part wakes the queues for the next clock |
| G | The operands: the register banks and the bypass | |
| X | The ALUs and the branch. The address units add, and relocate the address | A result goes to G in the same clock |
| M | The way of the data cache, and the stores that wait | |
| C | The end of two instructions, in order | |

If an instruction needs the result of an ALU, it can start one clock after that ALU. After a wrong
branch, the first right instruction gets to an ALU 8 clocks after the branch.

## What is built

`rtl/pdp11/core/` has the core with two places of the window in each clock, two ALUs, five queues,
the caches and the window.

| File | Contents |
|---|---|
| `kb11_fetch.sv` | F1, F2 and D: the table of targets, the instruction cache, the buffer |
| `kb11_decode.sv` | K: an instruction becomes places |
| `kb11_core.sv` | R, Q, G, X, M and C, the data cache, the stores |
| `kb11_queue.sv` | I: a queue |
| `kb11_alu.sv` | The operations |
| `kb11_eis.sv` | MUL, DIV, ASH and ASHC |
| `kb11_fpu.sv` | The floating point |
| `kb11_mem.sv` | The lines of the caches and the stores on the memory port of the PS |
| `kb11_regs.sv` | The registers for the PS, and the accesses to the devices |
| `kb11_panel.sv` | The signals of the lamps of the front panel |
| `rtl/common/unibus/unibus_cells.sv` | The copy of the registers of the devices |
| `kb11_pl.sv`, `kb11_top.sv` | All parts together, without and with the cells of the FPGA |

**The instructions.** The logic does all instructions other than those of this list. It does
them in all three modes, with the memory management of 18 and 22 bits. The core stops before an
instruction of the list, and the PS does it:

- MARK, HALT, WAIT and RESET;
- of the floating point: an instruction with an exception, STST, ABSF and NEGF in the memory, and the
  maintenance instructions with the LDFPS that turns their mode on;
- an instruction with an error, or with a trap of the memory management;
- a trap or a return to a PS with the T bit;
- a push of a trap or of JSR to a register of the I/O page, and a pointer of MTPI from there;
- the uses of the PC that no compiler makes, for example `SUB R0,PC` and `MOV R0,(PC)`;
- JSR with an indirect address and a link register other than the PC.

At a stop, the registers are those before the instruction, and all stores are in the memory.

RT-11 has counters in its instructions: `INC #0` writes the number in its own last word. For the logic, such a
destination is an operand in the memory with a known address, in the I space. The store goes to a line of
the instruction cache, so the front end starts again after it, as after each write to the program.

RT-11 also jumps with `ADD X,PC`, where X is a distance from a table. This is a jump to the sum of an operand and
a constant, as `JMP X(R)` is. The condition codes are those of the ADD.

**Two instructions in each clock.** The front end gives two instructions, and the next two come when
both have left K. In each clock, the first one that is not done gives one place. If this is its
last place, the second instruction also gives one. The second one waits in these cases:

- it is MUL, DIV, ASH or ASHC;
- it is BHI or BLOS, and the first one is not CMP or TST. These two branches read all flags
  through one tag, so one place must write all of them.

After a trap or a return, the second one goes away.

R gives the tags to both places, or to none. The second place gets the tags that the first one
makes. If the guess of the front end after the first one was wrong, the second one goes away. At
the end, two places go in each clock, but only one branch, because the front end learns from one
branch in each clock.

**MUL, DIV, ASH and ASHC** have two units of their own (`kb11_eis.sv`), each for one instruction at a time.
The instructions take the units in turn. If the next unit is busy, R waits. The ALUs give a unit the operands
and take its result, so it needs no register bank. An ALU can use the result 3 clocks after the start of the
unit, and that of DIV 11 clocks after it. DIV makes two bits of the quotient in each clock.

**The previous mode.** MFPI and MTPI are `MOV X,-(SP)` and `MOV (SP)+,X`, with X in other pages.
Each address in a queue has the number of its pages.

**Traps and returns.** EMT, TRAP, BPT and IOT load the vector, wait for it, and then push the PS
and the PC. RTI and RTT load the PC and the PS. At the end of the instruction, the PS changes, and
the front end starts at the new PC.

**Interrupts.** If the level of a request is above that of the PS, no new instruction leaves K.
When the core is empty, it asks for the vector, and then does the work of IOT with this vector.
After SPL, exactly one more instruction comes first. So K stops after this instruction, if the new
level lets a request come.

**The registers of the I/O page.** An access to them starts when it is the oldest work of the
core. A load waits in its queue and gets the word as an answer. A store happens before the end of
its instruction. Only a store that can change the work after it makes the instructions after it start
again.

| Store | The instructions after it start again if |
|---|---|
| The PS | The mode or the set of registers changes, an interrupt can come now, or an instruction used a flag from before the store |
| A PAR or a PDR | The front end read words of this page, or a store has an address in this page |
| MMR0 | The relocation goes on or off |
| Each access that the PS (the processor of the board) does | The PS changed the memory or the state of the core, or the level of the requests went up |

- MFPI and MTPI wait in K for the stores to the PS before them, because of the previous mode. K looks
  only at the words of an instruction: an address relative to the PC counts as that of the PS.
- The loads, and the stores to an address in a register, wait for the stores to a PAR or a PDR before
  them.
- If the address of a store to the PS is not in the instruction, all instructions after it start again.
- The PS, the PAR and the PDR of all pages are in the logic.
- If MMR0 has no abort and no trap, MOV and the like get MMR0, MMR1 and MMR2 from the logic: MMR2 is the
  PC. This is the use of a system at each trap. The logic also makes a write of MMR0 that changes only
  the bits 0 and 9, and the PS learns of it later.
- For another register, and for the vector of an interrupt, the core asks the PS through one port
  (`reg_*`). While the core waits, the PS can change the memory and the registers of the
  relocation. If the PS answers with an error, the core stops before the instruction.
- CLR and SXT do not read their operand. A KB11 reads it. No known program needs this read of a
  register of a device.

**The guesses of the front end.** The table of targets has two branches for each 8 bytes. An entry
says where the next address comes from: the entry, the stack of return addresses for the PC or
for R5, or a table of indirect jumps. The address of the counters and that of the table of
indirect jumps have the last taken branches in them. If a jump goes to the last link of R5, it is
a return: the C compilers leave `csv` in this way.

An entry has the physical address of the last word of its branch. If other code comes to this address, the entry
is wrong: Unix does this at each `exec`. An entry for a word that does not end a branch goes away. The end of the
instruction tells this to the table, or the buffer, if the word is in the middle of an instruction.

Two tables of 2 Ki counters are for longer paths, of the last 8 and 32 taken branches. Their entries have a tag, the
place of the branch in the 8 bytes, and a mark for how often the entry was better than the others. The entry with the
longest path wins, and the counters without a tag are for the rest. After a wrong guess, the branch gets
an entry with a longer path. The stage F reads these tables, so they are too late for the next fetch. If their guess is
not that of the other counters, D ends the block at the branch, and the front end starts again behind it or at
its target. This costs 2 clocks. The guess also goes with the instruction, for a branch that is not
in the table of targets: if it says that the branch is taken, R starts the front end again. **[measured]** 2026-12-29, on the complete workloads in a copy of the
performance model: the wrong guesses of the conditional branches go from 5.2 % to 2.7 % with Unix V5,
and from 5.3 % to 3.8 % with 2.11BSD.

**After a wrong branch**, the front end starts at once. The window goes away when the branch
ends, and until then no new instruction gets a tag. So the core needs no copies of the table of
the names. This costs 1 % ([`perf-model.md`](perf-model.md), "The simplifications of the core").

**A load after a store.** 16 stores can wait for the memory. A load takes the word of a store that
has the same address. A search for the youngest store with this address does not fit in the clock.
So each store looks for older stores with its address, before the loads after it need the result.
A load does not look at the older ones, and finds one store at most.

The relocation does not change the bits 5 to 0 of an address. So the comparison with the stores has two
parts: the bits 5 to 1 in X, before the relocation, and the others in M.

**A load after a miss.** A line comes in 4 words of 64 bits, and its write into the cache takes 16 clocks. The
loads do not wait for this write: they take their words from the registers with the new line.

**A store into the code.** Before its end, each store looks for its line in the instruction
cache. If the line is there, the core takes it out, and all instructions after the store start
again. A new line can take the place of a line with instructions that are in the core. So the
front end keeps the sets of the last four new lines until these instructions have left the core.
A store to one of these sets counts as a store into the code.

**The test.** `make cosim-pdp11` runs random programs. `kb11-cosim` does each instruction that
ended on `kb11-core-soft`, and compares the registers, the flags, the PC, the stores in their
order, the pages with a write, and the accesses to the registers. If the core asks for a register,
`kb11-core-soft` does the instruction first, and its access gives the answer. For each stop, the
program checks that the core needs the PS. Half of the runs have caches of 256 bytes.
`tests/pdp11/core-seeds.txt` has the programs that found an error before. `make mutate
MODULE=kb11_core` tests the test.

`make diag-core-pdp11` runs ten DEC diagnostics on the core, with the same comparison. EKBE and EKBF do
one pass, with the number of errors that `make diag-pdp11` knows. EKBB runs up to its question to
the operator. The other programs do each test many times, so only their first 2 million
instructions run, and the first 5 million of EKBA.

**Real code.** `make perf-core-pdp11` runs samples of the two workloads of the performance model
on the core, with the same comparison. It prints the instructions for each clock and the
reasons of the stops.

**[measured]** 2026-12-29, 1.65 and 4.95 million instructions, with 10 clocks for an access to a
register on the PS:

| | Unix V5 | 2.11BSD |
|---|---|---|
| Instructions for each clock | 0.817 | 0.748 |
| An earlier form with one instruction in each clock (`WIDTH` = 1), caches of 32 KiB and no floating point | 0.579 | 0.494 |
| The performance model with the simplifications of the core, two instructions in each clock, caches of 32 KiB | 0.963 | 0.922 |
| Stops in 1000 instructions | 0.03 | 0.20 |

The stops of 2.11BSD are WAIT. The caches of the core start a sample without the
lines of the program, and those of the model have them.

The core is much slower than the model. **[measured]** 2026-12-28, on two forms of the core before
the last one, these changes show what is not the main reason:

| Change | Unix V5 | 2.11BSD |
|---|---|---|
| All queues with 12 places | +1 % | +1 % |
| A memory that answers after 1 clock and not 20 | +5 % | +5 % |

Two kinds of work are not in the model. After a wrong guess of a branch, the places after it go away. And a
load can start more than one time. **[measured]** 2026-12-29, for each 1000 instructions of the samples: 16 and 14
wrong guesses, 7 and 6 new starts of the front end by R, and 73 and 37 loads that start again.

**The clock.** **[measured]** 2026-12-28, Vivado 2025.2.1, the core alone, one build for each of two
strategies of the placement: the setup slack at 10 ns is 0.15 ns (`ExtraTimingOpt`) and 0.03 ns
(`Explore`). The core uses 24300 LUTs, 10700 registers, 21 RAMB36 and 16 RAMB18. This was before the
floating point. **[measured]** 2026-12-30: the complete design of `make synth-pdp11` with the floating point and the
front panel has a setup slack of 0.006 ns at 10 ns for the speed grade -1. It uses 34480 LUTs, 15825 registers, 44 RAMB36, 23 RAMB18
and 8 DSP blocks. The front panel is 665 of these LUTs.

**The speed grade.** The chip of the board has the speed grade -1. Design decision, 2026-12-29: Vivado builds the
design for -1, but the setup time must only be right for -2. This gives room for more logic, and a path becomes
slower than -1 permits only if it must. The hold time must be right for -1. `build.sh` prints the slacks for both.

- **[measured]** 2026-12-30: the same design has a setup slack of 0.006 ns for -1 and of 1.777 ns for -2.
- The setup slack of Vivado is for the slow corner of the chip. **[measured]** 2026-12-29, `xadc` of Linux: the chip has
  53 °C to 55 °C and a core voltage of 1.02 V during the tests.
- **[measured]** 2026-12-29: a build for -2 with 1.95 ns too much for -1, and a build for -3 with 3.30 ns too much, did
  the sessions, 401 random programs and the network without an error. This was one board at this temperature.
- If the setup slack for -1 is negative, no report shows that the design works on each board. Then a wrong result can
  come from the timing. Build for -1 and compare.

These rules keep the clock:

- K does not wait for the decision of R in the same clock. If R keeps its places, those of K go to
  a spare pair of registers.
- R looks at the room that the window and the stores had one clock before. So it keeps room for the
  places that came since then.
- What a new place needs goes to its free entry before R decides. Only the bits that make the
  entry valid wait for the decision.
- The words of the two ALUs and of a load go to an operand through one last selector.

## The floating point

Step 4b, as built. `kb11_fpu.sv` has the six accumulators and the FPS. It does
one instruction at a time, in the order of the program, and gives the numbers of `fpp.rs` of
`kb11-core-soft`.

- **The operands.** K divides an instruction into its places: the pointer, one load or store for
  each word, and the operation in the last one of these. So the pages, the caches and the errors of the
  memory need no other logic. The loads can come in any order.
- **The number of the places** needs the modes D and L of the FPS. K has a copy of these modes. SETD
  and the three like it change the copy at once, and an instruction behind them waits for one clock. After
  LDFPS and after a new start of the front end, K waits until no floating point instruction is before it,
  and reads the FPS.
- **The start and the end.** An instruction starts when it is the first one in the queue of
  `kb11_fpu.sv` and has its operands. This can be before a branch is certain. The next one can start in
  the last clock of the one before. If the operands already give the result, the instruction ends in its first
  clock.
- **DIVF** makes four bits of the quotient in each clock. It subtracts the multiples 1 to 15 of the divisor from the
  rest at the same time, and takes the largest multiple that fits.
- **Two copies of the accumulators and the FPS.** The first copy has the results of the instructions
  that are certain to end: `safe` is after their last place. The second copy also has the results before that,
  and each instruction takes its operands from there. Up to 4 results wait for the first copy. After a new
  start of the front end, the results that are not certain go away, and the first copy goes into the second one
  in 6 clocks. An instruction with an exception lets no other one start after it. The core stops only when no
  result waits, so the PS reads the first copy.
- **An exception.** `kb11_fpu.sv` marks the place as an error, and the core stops before the
  instruction. The PS does it, with the FEC, the FEA and the trap to 244. If the trap for an underflow
  or an overflow is off, the result is 0 and the logic has it.
- **The words of a store** go from `kb11_fpu.sv` to the places of the stores in the ring, all in one clock.
  They need no ALU and no place in the queue for the data.
- **A load of a result that is on its way to a store.** `kb11_fpu.sv` does the instructions in their order, so
  it has this result before the instruction that needs it. The load then gives only the place of the
  store in the ring, and does not wait for the word. `kb11_fpu.sv` keeps its last word for each place of the
  ring. The word must have the same number in the two operands. If not, the load waits for the store.
- **A result for a register or the flags of the processor** (CFCC, STCFI, STEXP, STFPS) goes through the registers
  of `kb11_eis.sv` and an ALU. The instruction holds these registers until it is certain to end, so the next
  one of this kind waits for that. No other instruction uses the second unit in this time, because
  `kb11_fpu.sv` works with one pair of registers only.
- **CLRF in the memory** gives the words of its stores at once. Only its condition codes need
  `kb11_fpu.sv`. 2.11BSD clears its memory with it.

The clocks in `kb11_fpu.sv`, from the start to the result, counted in random programs:

| Instruction | Clocks |
|---|---|
| LDF, STF, CMPF, CLRF, TSTF, ABSF, NEGF, STEXP, STFPS, the modes | 1 |
| LDEXP, LDFPS | 2 |
| ADDF, SUBF | 4, 6 if the difference has two zeros or more before its first bit, 5 if it is 0, or 2 if one number is 0 |
| MULF | 6, or 2 if one number is 0 |
| MODF | 9, 11 or 12 if the product has an integer part, or 4 if one number is 0 |
| DIVF | 11 in the single precision, 18 in the double one, or 2 if the dividend is 0 |

**Why one instruction at a time.** Most instructions need the result of the one before them, so a pipeline gives
almost nothing. **[measured]** 2026-12-30, instructions for each clock on the Verilator model, with a model of
`kb11_fpu.sv` that does the arithmetic at once and gives the result after a set number of clocks. The samples are from
Whetstone and from a loop with additions, multiplications and one division in the double precision:

| `kb11_fpu.sv` | Whetstone | Loop |
|---|---|---|
| As built | 0.551 | 0.344 |
| 8 results wait for the first copy, not 4 | 0.551 | |
| A pipeline: an instruction can start in each clock, in the order of the program | 0.552 | 0.348 |
| The pipeline, also out of order, with units for all, and with 8 places in the queue and for the results | 0.561 | 0.377 |
| The pipeline, ADDF and SUBF in 2 clocks | 0.562 | 0.369 |
| The pipeline, MULF in 3 clocks | 0.563 | 0.358 |
| The pipeline, DIVF in 9 clocks | 0.583 | 0.398 |
| Each instruction in 1 clock | 0.606 | 0.451 |

## The core and the PS

Step 4a. The design follows that of the KS10 ([`../pdp10/core.md`](../pdp10/core.md), "Step P6").
`kb11-machine` keeps the devices and the time, and `kb11-core-soft` does what the logic does not
have. The crate `kb11-core-pl` is the driver. `neokb11 --cpu pl` uses it, and `--pl-model FILE` takes
the Verilator model in place of the board. [`regmap.md`](regmap.md) has the registers.

- **The time** is the number of instructions, as in `kb11-core-soft`. The PS gives the core a limit:
  the last instruction before the next event of a device. After the stop, the PS does the event and
  starts the core again. So a device has its event at the same instruction on both processors, and a
  record of one is good for the other.
- **An access to a register** waits for the PS, if it is not one of those below. The answer has the
  new level of the interrupts. If the access makes an earlier event, the PS makes the limit
  smaller.
- **The registers of the processor** that the logic does not have, for example MMR3, get an error as
  the answer. Then the core stops before the instruction, and `kb11-core-soft` does it. If the core
  had an answer for an access of this instruction before, `kb11-core-soft` gets the same answer.
- **The state.** The PS reads the registers and the pages of the core only if `kb11-core-soft` must do
  an instruction or if the operator needs them. A stop at the limit needs none of them. The PS reads
  the accumulators and the FPS only if this instruction can use them.
- **The memory** is the start of the reserved region. A word has 2 bytes. After a transfer of a device
  or a store of the PS, the PS names the lines, and the core takes them out of its caches.
- **A difference.** While the relocation is off, the bits 6 to 1 of MMR0 do not have the page of the last
  reference with the relocation, as they do in `kb11-core-soft`.
- **The idle loop.** The PS looks for a loop that only waits as `kb11-core-soft` does
  ([`architecture.md`](architecture.md), "Time"), but the pauses between two looks are longer.

**The registers of the devices.** The logic has a memory with one word for each address of the I/O
page, and two marks for each word:

| Marks | A read | A write |
|---|---|---|
| None | Waits for the PS | Waits for the PS |
| Read | Takes the word | Waits for the PS |
| Write | Waits for the PS | Goes to a queue of 16 writes |
| Both | Takes the word | Goes to the queue, and changes the word |

- The logic knows no device. `quiet` in `spec/pdp11/devices.toml` and `spec/common/unibus.toml` names
  the registers, and `Unibus::cell` has the conditions: a write to the disk address has no effect
  only while the controller is ready.
- The PS writes the words again after each event and after each access that waits. It takes the
  writes out of the queue at the next stop or access, before all other work.
- The test `cells` of `kb11-machine` checks each mark: the access must change nothing else.

**The test.** `make cosim-pl-pdp11` runs random programs with transfers, interrupts and WAIT on the
Verilator model of the design and on `kb11-core-soft` at the same time, and compares the registers,
the pages and the memory many times. `make rt11-boot-pl`, `make unix-boot-pl` and `make bsd-boot-pl` run
the sessions of `make rt11-boot` and the others on both. The output, the disks and the last state
must be the same.

**The speed on the board.** **[measured]** 2026-12-30, the core at 100 MHz, `--pace fast`, the
scripts of `tests/pdp11/`. The last state is that of `kb11-core-soft` in each case. The rates are
the instructions of a complete run, with the work of the PS, for each second:

| Script | `kb11-core-soft` on the board | The core in the PL | Instructions for each clock, without the waits for the PS |
|---|---|---|---|
| RT-11, `files` | 2.88 MIPS | 56.2 MIPS | 0.73 |
| Unix V5, `session` | 2.43 MIPS | 72.0 MIPS | 1.01 |
| Unix V5, `kernel` | 2.42 MIPS | 66.2 MIPS | 0.91 |
| 2.11BSD, `tape` | 2.22 MIPS | 50.8 MIPS | 0.75 |
| 2.11BSD, `session` | 2.23 MIPS | 45.8 MIPS | 0.82 |

Where the time of the 2.11BSD session goes, **[measured]** 2026-12-29, of 9.0 s:

| Part | Time | Number |
|---|---|---|
| The core works | 5.1 s | 402 million instructions |
| An access waits for the PS | 1.7 s | 539000, and 435000 of them are writes to the RH70 |
| The core is stopped: the events of the devices, the transfers of the disk, and the starts | 2.2 s | 105000 |

The PS needs 0.15 µs for a read of a register of the PL and 0.12 µs for a write. A simple access takes about 2.2 µs
to 2.8 µs, and a command of the RH70 about 7 µs to 10 µs.

This is the session on `system.dsk`. On `net.dsk`, the driver of the disk makes no search and fewer writes to
registers for a transfer ([2.11BSD](architecture.md#211bsd)). **[measured]** 2026-12-30, three runs of each:
the same session takes 7.7 s to 8.1 s there (51 to 54 MIPS). With the driver of the distribution, and without the DZ11 in
the kernel, it takes 9.3 s to 9.6 s (44 to 45 MIPS).

**Benchmarks.** These programs measure their time with the line clock, so they need `--pace normal`.
**[measured]** 2026-12-30, 2.11BSD on `net.dsk`, the middle of three runs. The columns "GCC" on the PC have one run.
Dhrystone, Whetstone and `mnist` are those of
<https://github.com/davepl/pdpsrc/tree/403fa682942882b6c35775e90aeb99845af52c02/bsd>: `dry/dry.c`, `whetstone/whetstone.c`
in the double precision, and `mnist` on the 10000 images of the test set. CoreMark is the version 1.02 of
<https://github.com/eembc/coremark>. The PC has a Ryzen 7 5700X3D and runs `kb11-core-soft`.

| Program | The core, `cc -O` | The core, GCC `-O2` | The core, GCC `-O3` | PC, `cc -O` | PC, GCC `-O2` | A real PDP-11, `cc -O` |
|---|---|---|---|---|---|---|
| CoreMark, iterations in each second | 57.3 | 235.8 | 224.3 | 30.8 | 113.5 | Not known |
| Dhrystone 2.2, passes in each second | 153846 | 291262 | 289855 | 64795 | 118343 | PDP-11/44: 738 (`BENCHMARK-RESULTS-20261019.txt`) |
| Whetstone | 31.5 MWIPS | 52.8 MWIPS | 52.8 MWIPS | 26.7 MWIPS | 43.7 MWIPS | PDP-11/73: approximately 1.1 MWIPS (`whetstone/README.md`) |
| `mnist test`, 9855 of 10000 correct | 12.4 s | 7.1 s | 6.5 s | 22.1 s | 14.1 s | Not known |

With GCC `-O2`, the core has 2.36 CoreMark/MHz. The rules of Dhrystone do not permit a compiler to put one procedure
into another, so its numbers are those with `-fno-inline`. Without this option, `-O3` gives 437956 passes in each
second.

**The two compilers.** `cc -O` is the compiler of 2.11BSD. It takes no ANSI C, so its CoreMark has the
declarations of K&R C, made from the original files with a program. This is not a result by the rules of CoreMark. "GCC" is
GCC 16.2.0 for `pdp11-aout` with `-m45 -mfpu -mint16 -msplit -mac0`. GNU `ld` links its programs with `crt0.o`, `libc.a` and
`libm.a` of 2.11BSD, so Whetstone has the same mathematical functions as with `cc`. The files of CoreMark have no change
there, and the two validations of CoreMark are correct.

The part of GCC 16.2.0 for the PDP-11 makes wrong code. The results come from a compiler with these corrections of `gcc/config/pdp11`:

- A signed comparison of two long numbers used the signed order for the low words also.
- `mulhisi3` multiplied the high register of its result if the operand was in the low one.
- A load of a long number could change its own address register before the second word.
- A shift to the right was a left shift by a negative number. Later steps then removed bits that it needed.
- An unsigned shift to the right by a variable lost the last bit if the variable was 0.

The programs also need `-fno-defer-pop`. Without it, an operand on the stack can have a wrong offset while the arguments of a
call are still there. `libm.a` keeps no register of the FP11, so `-fcall-used-ac1` to `-fcall-used-ac5` are also necessary.
Each benchmark checks its own results. The compiler still has other errors: of 1752 random functions with `-O2`, three give a
wrong result.

One loop of `whetstone.c` has the counts of the program of Netlib (<https://www.netlib.org/benchmark/whetstone.c>) with
`LOOP=10`, which are 1 million Whetstone instructions. `whetstone.c` takes them as 10000 and prints a hundredth of the
rate: 315.1 KWIPS for the core. The table has the rates of the definition, also for the real machine.

The numbers of the real machines are from the author of the programs. 9855 is also the number that the author gives.

GCC needs fewer instructions for the same work. The counters of the core, without the boot of the system:

| Program | Instructions, `cc -O` | Instructions, GCC | In each clock, `cc -O` | In each clock, GCC |
|---|---|---|---|---|
| CoreMark, one iteration, `-O2` | 1.59 million | 0.49 million | 0.90 | 1.12 |
| Dhrystone, one pass, `-O2 -fno-inline` | 775 | 452 | 1.16 | 1.27 |
| Whetstone, one loop, `-O2` | 1.54 million | 0.95 million | 0.47 | 0.49 |
| `mnist test`, `-O3` | 1124 million | 672 million | 0.90 | 1.03 |

With `cc -O`, `mnist` has 80 MUL, DIV and ASH in
1000 instructions. With one unit for these, 41 % of the clocks in the samples wait in R for it, so the core has two.

A loop of a C program on 2.11BSD, with 3 million passes of additions, multiplications and one
division in the double precision, takes 2.1 s on the core and 58.1 s on `kb11-core-soft` on the board.
The core then does 0.30 instructions in each clock.


## The parts of the design

**One place for one instruction.** An instruction needs 1.01 to 1.03 places of the window.
MOV with two memory operands and `ADD R0,(R1)+` have one place. An instruction with two loads
has two places. With two parts in each clock, the core is not faster than one in order.

**The names.** The table has 18 names: R0 to R5 of the two sets, the SP of each mode, the flags
N, Z and V as one name, and the flag C. MOV, BIT, BIC, BIS, INC and DEC do not change C, so an
ADC or a BCS does not wait for them.

**The register banks.** Each unit writes its own bank of 64 places: the two ALUs, the loads, and
the address registers of the load unit and of the store unit. Then no bank has two write ports.
A tag is the number of the bank and the place in it. This place has the number of the place in
the window. The window has only 32, so a result stays in its bank until no instruction needs it.
At the end of an instruction, its results go to the registers of the machine.

**The queues.** Each queue has 6 places: one for each ALU, and those of the loads, of the addresses
of the stores and of their data. The operations go to the two ALUs in turn. Common queues are 3 %
to 4 % faster in the model, but the select is the longest path.

**The loads.** The address is base + number, and the relocation is one more addition with the
page address register of the page. A load waits until the stores before it have an address, and
takes the data of the youngest one with the same address. The data are there 4 clocks after
the load starts, if the queues wait for the hit. If they do not wait, it is 2 clocks. This guess
needs a repair for a miss: a part stays in its queue until the hit is known. The guess makes
the core 11 % and 7 % faster in the model, and costs no clock rate.

**The caches.** 64 KiB for the instructions and 64 KiB for the data, two ways, lines of 32 bytes.
The instruction cache must see the stores: a program can write instructions and then go to them.
A transfer of a device must reach both caches.

**The branches.** 2048 targets in two ways, 16 Ki counters of 2 bits, 1024 targets of indirect
jumps, and 8 return addresses for each of two link registers. A right taken branch has no lost
clock: one lost clock at each of them makes the core 6 % to 10 % slower. `JSR R5` and `JSR PC` do
not return in one common order, so each link register has its own return addresses.

**What waits.** An access to the PS, to a register of the memory management or to a device
starts when it is the oldest instruction, and the later instructions wait for it. The kernels
do 9 to 13 accesses to the PS and the memory management for each 1000 instructions. So these
registers are in the logic, and an access has 3 clocks as its target.

**The registers of the devices.** The model takes 10 clocks for an access. If each access waits
for the PS, the time is that of the KS10 core, 3.0 µs or 300 clocks
([`../pdp10/core.md`](../pdp10/core.md), "Step P6"). Then 2.11BSD gets 0.49 instructions for
each clock and not 0.95, and Unix V5 gets 0.78 and not 0.97 **[estimate]**. Most of the accesses are
to the DL11 and to the disk controller ([`perf-model.md`](perf-model.md), "The registers of the
devices"). So the logic has a memory for these registers ("The core and the PS").

**Traps and interrupts.** An instruction changes the state of the machine only in C. An
interrupt comes between two instructions in C. TRAP, EMT and the interrupts are in the logic.

**The records.** C gives a record for each instruction, as in the KS10 core. A program compares
it with `kb11-core-soft`, first in the simulation.

## The timing experiment

`rtl/pdp11/core-path/` has the paths of the stages F1 to M with the widths that the core needs.
It has no complete function, and nothing checks the function. `fpga/pdp11/core-path/build.sh`
builds it for the `xc7z020clg400-1`, to the routed design.

**[measured]** 2026-12-28, Vivado 2025.2.1, one build for each value. With 8 ns, no build meets
the period, so the third column is the shortest period:

| Form | Setup slack at 10 ns | Shortest period |
|---|---|---|
| Queues of 6 and 4 places; the hit wakes the queues | +0.39 ns | 8.38 ns |
| The same; the load wakes them before the hit | +0.26 ns | 8.65 ns |
| The hit; the page is that of the base register | — | 8.56 ns |
| Before the hit; the page of the base register | — | 8.63 ns |
| Queues of 8 and 6 places; before the hit | +0.02 ns | 9.29 ns |

The longest path into each stage, for the first form with 8 ns:

| Path | Length |
|---|---|
| I: the wake, the select, the selected part | 8.38 ns |
| G: the way of the data cache, the bypass, the operand | 8.17 ns |
| X: the address, the relocation, the address of the data cache | 7.85 ns |
| M: the way of the data cache or a store, the data | 7.80 ns |
| F1: the table of targets, the next address | 7.78 ns |
| I: the wake of the next clock | 7.75 ns |
| D: the lengths, the head of the buffer | 7.75 ns |
| R: the table of the tags | 7.43 ns |
| X: the ALU flags, the branch | 6.29 ns |

- The design uses 6100 LUTs, 4100 registers, 18 RAMB36 and 7 RAMB18.
- All forms with queues of 6 and 4 places reach 115 MHz or more. So the design is good for
  100 MHz, and point 2 of "Points decided" needs no change.
- The wake and the select are the limit in each form. A larger queue makes them longer.
- With the page of the base register, the address takes one adder and not two. The clock does
  not get better, because this path is not the longest one. So the core does not need this guess.

Limits of the experiment:

- The core has more logic: C, the misses, the repair, the traps, the memory management and
  later the floating point. They are not in these paths, but they make the wires longer.
- One build for each value. The place and route differs from build to build.
- The KS10 core had the same kind of experiment. Its slack at 10 ns was 0.15 ns, and that of
  the complete core is 0.10 ns ([`../pdp10/core.md`](../pdp10/core.md), "The timing experiment").

The registers of the experiment need a reset. Without one, the synthesis selects the first
state itself, and can take one in which the queues are full for ever. Then it removes most of
the design, and the remaining paths look fast. `build.sh` fails if a part is not there.

## The speed

**[measured]** 2026-12-28, `make perf-pdp11`, instructions for each clock with the queues and the
stages of the experiment. The model gives an upper limit:

| Form | Unix V5 | 2.11BSD |
|---|---|---|
| Two instructions in order, for comparison | 0.896 | 0.778 |
| The hit wakes the queues | 0.916 | 0.906 |
| The load wakes the queues before the hit | 1.014 | 0.966 |
| The same, a load passes the stores with an unknown address, 16 Ki counters | 1.075 | 1.008 |

Without the guess of the hit, the core has only 2 % more than a core in order on Unix V5.

## Steps

| Step | Contents | Test |
|---|---|---|
| 1. Done | The performance model | [`perf-model.md`](perf-model.md) |
| 2. Done | The timing experiment | "The timing experiment" |
| 3a. Done | The core with one instruction in each clock, without floating point, in the simulation | Random programs and the DEC diagnostics, each instruction against `kb11-core-soft` |
| 3b. Done | Two instructions in each clock | The same |
| 4a. Done | The registers of the PS, the caches with the DDR memory, `neokb11` with the core | RT-11, Unix V5 and 2.11BSD on the Verilator model, then on the board |
| 4b. Done | The floating point in the logic | `EFPA` and `EFPB`, random programs |
| 4c. Done | The front panel of the 11/70 on HDMI ([`front-panel.md`](../common/front-panel.md)) | The picture against that of `front-panel`, and the lamps of short programs with the driver of the PS |
