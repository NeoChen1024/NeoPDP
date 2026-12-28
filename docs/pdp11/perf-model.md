# Performance model of the PDP-11 core

State (2026-12-28): the model is done. It gives the numbers for the design of a core of the
PDP-11/70 in the PL ([`core.md`](core.md)).

`emu/pdp11/kb11-perf` does the work of a script on `kb11-core-soft` and gives each instruction
to a model of each candidate. The result is the number of instructions for each clock.
`make -j perf-pdp11` prints the two reports.

## Method

**The workloads** are two scripts of `tests/pdp11/`:

- *Unix V5*: the C compiler, the assembler and the linker build the kernel.
- *2.11BSD*: a C compiler, `awk`, a new file system, `tar`, `sum` and `fsck`.

Neither has much floating point. A WAIT is not in the counts.

**The parts.** `insn.rs` divides an instruction into loads, operations of an ALU and stores,
with the registers and the flags that each part needs and gives. C is a flag of its own,
because MOV, BIT, BIC, BIS, INC and DEC do not change it. CLR has no load: the real processor
reads the place, and a core does not need this.

**Alone.** Before an access to a device, to the PS or to a register of the memory management,
all instructions before it end. The instructions after it wait. The same is true of a trap and
of an interrupt.

**The clocks** (`pipe.rs`). The model does not simulate each clock. For each part, it
calculates the first clock in which the part can start: its sources are there, and its unit is
free. It has the limits of the front end, the window, the queues, the units, the caches, and the
wrong predictions. The tests of `pipe.rs` have short sequences with clocks by hand.

**The samples.** The caches and the predictors get all instructions. The candidates get
180000 of each 4 million, after the first 20 million.

**What the model does not have:**

- the limit of the ports to the memory, if several misses come together;
- a part that starts again after a wrong guess, and its longer time in the queue. The
  candidates with a load of 2 or 3 clocks need such guesses;
- the clocks to repair the state after a wrong branch, other than the fixed number;
- the place of an instruction in the ways of a fetch, other than the aligned 8 bytes.

So the numbers are an upper limit. The core in the logic has 81 % to 83 % of them, with larger caches and a better predictor
([`core.md`](core.md), "What is built"). The model of the KS10 core had the same kind of limits, and
a second lane gave less in the logic than in the model
([`dual-issue.md`](../pdp10/dual-issue.md)).

## The instructions

**[measured]** 2026-12-28, 138 and 401 million instructions.

| For each instruction | Unix V5 | 2.11BSD |
|---|---|---|
| Words | 1.37 | 1.46 |
| Loads | 0.41 | 0.44 |
| Stores | 0.27 | 0.29 |
| Changes of an address register, (Rn)+ or -(Rn) | 0.41 | 0.33 |
| Parts | 1.33 | 1.35 |
| Places, if a place has a load, an operation and a store | 1.01 | 1.03 |
| Taken branches | 0.27 | 0.19 |

| For each 1000 instructions | Unix V5 | 2.11BSD |
|---|---|---|
| Accesses to the PS or the memory management | 9.4 | 13.3 |
| Device accesses | 2.2 | 2.8 |
| Interrupts and traps | 0.5 | 1.2 |

| Wrong or missed, in % | Unix V5 | 2.11BSD |
|---|---|---|
| Conditional branches, 4 Ki counters with a history of 10 branches | 7.0 | 7.0 |
| Conditional branches, 16 Ki counters with a history of 12 | 6.2 | 5.4 |
| Indirect jumps | 14.9 | 10.4 |
| Returns | 12.9 | 10.6 |
| Fetches, 16 KiB and 32 KiB | 0.15, 0.02 | 0.79, 0.32 |
| Loads, 16 KiB and 32 KiB | 0.61, 0.28 | 0.41, 0.21 |

The C compilers start a function with `JSR R5,csv`, and `csv` goes back with `JMP (Rn)` or
`JSR PC,(Rn)`. The second one also makes a place on the stack. A predictor that takes it for a
call loses its return addresses. So an indirect jump first tries the last link of R5.

### The registers of the devices

**[measured]** 2026-12-28, accesses for each 1000 instructions:

| Registers | Unix V5 | 2.11BSD |
|---|---|---|
| DL11: the status of the receiver and of the transmitter | 1.58 | 0.51 |
| The disk controller: RK11, and RH70 | 0.53 | 2.19 |
| KW11-L | 0.06 | — |

The report lists the 12 registers with the most accesses, so the small ones are not here.

### Stores into the code

A store to a line of the instruction cache takes this line out of the cache. **[measured]**
2026-12-28: for each 1000 instructions, Unix V5 has 0.19 of these stores and 2.11BSD has 0.00.

## The candidates

*The core* starts two complete instructions in each clock, out of order. It has a window of 32,
queues of 8 parts for the memory and 12 for the ALUs, one load and one store in each clock, 2
ALUs, and caches of 32 KiB for the instructions and for the data. The data of a load are there
after 4 clocks: a part that needs them starts only if the load has a hit. A load waits for the
addresses of the stores before it. After a wrong branch, the core loses 6 clocks and the time
to the result of the branch. An access to the PS or the memory management takes 3 clocks, and
one to a device 10 clocks. A miss takes 30 clocks **[estimate]**. The basis is the median of
22 clocks for a read of the DDR memory
([`mem-path-experiment.md`](../pdp10/mem-path-experiment.md)).

**[measured]** 2026-12-28, `make perf-pdp11`, instructions for each clock:

| Candidate | Unix V5 | 2.11BSD |
|---|---|---|
| In order, 1 instruction | 0.694 | 0.620 |
| In order, 2 instructions | 0.896 | 0.778 |
| Out of order, 1 instruction, window 16 | 0.733 | 0.682 |
| Out of order, 2 parts | 0.802 | 0.777 |
| **The core** | **0.965** | **0.951** |
| The core with 3 instructions, 2 loads and 3 ALUs | 1.034 | 1.039 |
| In order, 2 instructions, 16 Ki counters | 0.906 | 0.788 |
| The core, a load of 3 clocks that passes stores | 1.082 | 1.016 |
| The same with 16 Ki counters | 1.107 | 1.042 |

The candidate in order has the address two clocks before the operation. So an operation on the
data of a load does not wait. This is good for the PDP-11, where many instructions have a load
and an operation.

What one change does to the core:

| Change | Unix V5 | 2.11BSD |
|---|---|---|
| Window 16; 48 | −3 %; +1 % | −5 %; 0 % |
| Queues of 4 and 8; 16 and 16 | −4 %; +1 % | −7 %; +1 % |
| One address unit for loads and stores | −7 % | −9 % |
| 1 ALU; 3 ALUs | −8 %; 0 % | −9 %; 0 % |
| 2 loads in a clock | +3 % | +3 % |
| A load passes the stores with an unknown address | +7 % | +3 % |
| A load of 3; 5; 6 clocks | +5 %; −5 %; −10 % | +4 %; −4 %; −8 % |
| 4; 16 bytes in a fetch | −7 %; +1 % | −12 %; +1 % |
| One clock lost at a taken branch | −10 % | −6 % |
| 4; 8; 10 clocks after a wrong branch | +4 %; −4 %; −7 % | +3 %; −3 %; −5 % |
| All branches right | +29 % | +18 % |
| Caches of 16 KiB; 64 KiB | −5 %; +2 % | −11 %; +7 % |
| 10 clocks for an access to the PS or the memory management | −5 % | −8 % |
| 50; 160; 300 clocks for an access to a device | −3 %; −11 %; −19 % | −12 %; −33 %; −49 % |
| A queue for each unit, with a half of the places | −3 % | −4 % |

## Results

1. The unit of the pipeline must be the instruction. With two parts in each clock, the core
   out of order is not faster than one in order.
2. The core is 8 % and 23 % faster than two instructions in order. With the guesses for the
   loads and the larger predictor, it is 22 % and 32 % faster than that one with the same
   predictor.
3. So the core must keep most of the clock rate of a core in order. With 100 MHz in order, the
   core needs 93 MHz and 82 MHz for the same speed, and 82 MHz and 75 MHz with the guesses.
4. The branches have the largest reserve. Then come the size of the caches, and a load that
   passes stores.
5. A window larger than 32 and a third ALU give nothing.
6. The registers of the devices must not wait for the PS. With the 3.0 µs of the KS10 core
   ([`../pdp10/core.md`](../pdp10/core.md), "Step P6"), a session of 2.11BSD has half of the
   speed.

## The simplifications of the core

**[measured]** 2026-12-28, `make perf-pdp11`, instructions for each clock. The first row has the
stages of the timing experiment and the guess of the hit ([`core.md`](core.md), "The speed"):

| Form | Unix V5 | 2.11BSD |
|---|---|---|
| The design | 1.014 | 0.966 |
| After a wrong branch, the instructions wait for the end of the branch | 1.006 | 0.961 |
| A part stays in its queue for 2 clocks more | 0.972 | 0.926 |
| A store into the code starts the front end again | 1.012 | 0.966 |
| All three | 0.963 | 0.922 |
| All three, with queues of 8 and 6 places | 1.011 | 0.974 |
| All three, 1 instruction in each clock | 0.740 | 0.707 |
