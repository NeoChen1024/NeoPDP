# The PDP-11 core in the PL

The PDP-11/70 PL core is a custom 2-wide out-of-order processor with a hardware FP11-C FPU and HDMI front panel. It issues up to two complete PDP-11 instructions per cycle out of order, retires them in order, and runs RT-11, Unix V5, and 2.11BSD on the PYNQ-Z2 at 100 MHz with devices on the PS. `kb11-core-soft` is its architectural reference, and [`perf-model.md`](perf-model.md) documents the pre-build performance study.

## Points decided

- **2-wide instruction-granular out-of-order execution with a 32-entry ROB.** Issuing two complete PDP-11 instructions per cycle (rather than two micro-ops) avoids wasting width on memory-operand instructions.
- **Speculative load wakeup before D-cache hit confirmation.** Worth +11% (Unix V5) and +7% (2.11BSD) IPC in the model at no clock penalty; on a miss, dependent micro-ops replay from their issue queues.
- **PS handles MMU aborts and rare instructions.** Stopping cleanly before a faulting or rare instruction keeps exact `MMR1`/`MMR2` and exception logic in `kb11-core-soft`.
- **No load bypassing of unresolved stores.** RTL measurement showed at most 5.1% (Unix V5) and 4.1% (2.11BSD) cycle loss, not worth a second recovery mechanism.
- **16 entries in the store ring (decision of 2027-01-02).** With 32 entries, the 19 workloads of `make perf-kernel-pdp11` need 1.6% fewer clocks (geometric mean; 4.4% at most), but the design needs 14.5% more LUTs (33,962 to 38,879) and closes 100 MHz at `-1` only after the last repair step **[measured]** (2027-01-02, one synthesis of each). Every entry has its own address comparators and write multiplexers, and the age matrix grows with the square of the size.
- **No access waits for the PS (decision of 2027-01-02).** The core either completes an access from a shadow memory (`unibus_cells.sv`), or stops before the instruction. A stop costs more than an answer in the middle of an instruction: a build of the 2.11BSD kernel takes the same time within the spread, and sending UDP, the worst case found, is 12% slower **[measured]** (2027-01-02, `iperf1nh` to the gateway, 6.9 instead of 7.8 MB/s, means of six and two runs). In return, the PS never changes state under a running core, and the handshake is small enough for an unbounded proof.
- **100 MHz clock with `-2` setup signoff.** Vivado optimizes for the board's `-1` part and closes hold timing for `-1`, while setup signoff targets `-2` ("The speed grade").

## Terms

| Term | Meaning |
|---|---|
| Micro-op | One unit operation within an instruction: a load, an ALU op, or a store |
| ROB slot | One reorder-buffer entry holding up to a load, an ALU op, and a store for one instruction |
| Tag | Physical result-bank index and entry number that dependent micro-ops wait on instead of architectural register names |
| Queue | Issue queue for one execution unit; selects the oldest ready micro-op |
| Wakeup | Broadcast of a newly ready tag to waiting issue-queue entries |
| Recovery | Pipeline flush and state restoration after a branch misprediction or serialization replay |

## Pipeline stages

| Stage | Function | Single-cycle loop |
|---|---|---|
| F1 | Predict next 8-byte fetch address from BTB and base counters | Next fetch address feeds the next read |
| F2 / B | I-cache way select, instruction-length predecode, and tagged-predictor override before the 16-word buffer | |
| D | Pop up to two instructions from the 16-word fetch buffer | Instruction lengths advance the buffer head |
| K | Crack each instruction into one or more ROB slots | |
| R | Rename architectural registers to tags and allocate ROB slots | Rename table updates for the next pair |
| Q | Dispatch micro-ops into the five issue queues | |
| I | Select one ready micro-op per queue | Selected micro-op broadcasts wakeup for the next cycle |
| G | Read operands from result banks and forwarding paths | |
| X | Execute ALU ops and branches; compute effective addresses and translate via PAR/PDR | ALU results bypass to G in the same cycle |
| M | Data-cache way select and store-queue forwarding | |
| C | Retire up to two instructions in order | |

An ALU consumer can execute 1 cycle after its producer. Branch misprediction penalty from branch resolution in X to the first corrected instruction reaching X is 8 cycles.

## What is built

`rtl/pdp11/core/` implements the 2-wide out-of-order core with two ALUs, five 6-entry issue queues, a 32-entry ROB, 64 KiB 2-way I-cache and D-cache (32-byte lines), dual EIS units, and an FP11-C FPU.

| File | Contents |
|---|---|
| `kb11_pkg.sv` | Shared types, register names, opcodes, and front-panel view struct |
| `kb11_fetch.sv` | F1, F2/B, and D: BTB, predictors, return stacks, I-cache, and 16-word fetch buffer |
| `kb11_split.sv` | K: which instruction gives a slot, dual-issue rules, FPU modes, and interrupts |
| `kb11_decode.sv` | K: one ROB slot of an instruction |
| `kb11_core.sv` | R, Q, X, M, and C, rename table, store queue, and MMU registers |
| `kb11_banks.sv` | G: result banks and forwarding |
| `kb11_dcache.sv` | M: D-cache arrays and line refill |
| `kb11_queue.sv` | I: issue queue |
| `kb11_alu.sv` | Integer ALU |
| `kb11_eis.sv` | `MUL`, `DIV`, `ASH`, and `ASHC` unit (two instances) |
| `kb11_fpu.sv` | FP11-C floating-point unit |
| `kb11_mem.sv` | Cache line refill and store drain over the PS AXI HP port |
| `kb11_forget.sv` | The lines of a `FORGET`, one in each clock |
| `kb11_regs.sv` | PS registers |
| `kb11_panel.sv` | Front-panel lamp signals |
| `rtl/common/unibus/unibus_cells.sv` | Shadow memory for device registers |
| `rtl/common/pl/pl_link.sv` | The handshake of a run: start, limit, stop, and the reason of the stop |
| `rtl/common/pl/pl_port.sv`, `pl_trace.sv` | AXI slave of the PS registers; trace ring and clock counter |
| `kb11_pl.sv`, `kb11_top.sv` | Top-level integration (simulation and FPGA wrapper) |

**Microarchitecture sizing.**

- **Instruction-granular ROB slots.** Each PDP-11 instruction averages 1.01 to 1.03 ROB slots: memory-to-memory `MOV` and `ADD R0,(R1)+` each fit in a single slot, while two-load instructions take two. Issuing two micro-ops per cycle instead of two instructions was no faster than an in-order core in [`perf-model.md`](perf-model.md).
- **Register renaming.** The rename table tracks 20 names (`kb11_pkg.sv`): `R0`–`R5` for both register sets (12), `SP` for all 4 modes (4), flags `NZV` (1), flag `C` (1), and two intra-instruction temporaries (`N_T0`, `N_T1`). Splitting `C` from `NZV` lets `ADC`/`BCS` skip false dependencies on `MOV`, `BIT`, `BIC`, `BIS`, `INC`, and `DEC`.
- **Result banks.** Five 64-entry banks store in-flight results (one each for ALU0, ALU1, load data, load auto-increment/decrement base, and store auto-increment/decrement base), so every bank needs only a single write port. A tag identifies the bank and the 6-bit ROB sequence number (twice the 32-entry ROB depth, keeping results live until no consumer remains). At retirement in C, results commit to the architectural register file.
- **Issue queues.** Five dedicated 6-entry queues serve ALU0, ALU1, loads, store addresses, and store data. ALU ops alternate between ALU0 and ALU1. Unified queues gained 3% to 4% in the model, but select logic dominates critical-path timing.

**Supported instructions and PS fallbacks.** Hardware executes all instructions across all three modes with 18-bit and 22-bit MMU addressing except the cases below, where the core stops cleanly before the instruction (with architectural registers updated and all older stores drained to memory) and `kb11-core-soft` on the PS executes it:

- `MARK`, `HALT`, `WAIT`, and `RESET`;
- FPU exceptions, `STST`, memory-destination `ABSF`/`NEGF`, and maintenance instructions (along with `LDFPS` enabling maintenance mode);
- faulting instructions (illegal opcodes, odd addresses, stack limits, bus timeouts, MMU aborts, or MMU traps);
- traps or returns targeting a PSW with the `T` bit set or invalid mode 2;
- I/O-page accesses by trap or `JSR` stack pushes, `MTPI`/`MTPD` indirect pointers, or any FPU operand;
- uncommon addressing and register forms that compilers do not emit: exotic PC modes (such as `SUB R0,PC`, `MOV R0,(PC)`), `ADD #imm,PC`, `CMP`/`BIT` with two immediates, `MUL`/`DIV`/`ASH`/`ASHC` with `SP` or `PC`, `RTS SP`, `JMP`/`JSR` in modes 0/2/4, `JSR` with a non-PC link register that is `SP` or uses an indirect target, and FPU ops targeting `AC6`/`AC7` or an immediate destination.

RT-11 uses self-modifying immediate counters such as `INC #0`, which modifies its own trailing immediate word. Hardware treats that destination as a known I-space memory store, which hits the I-cache snoop and flushes the front end just like any other store into code.

RT-11 also dispatches jump tables with `ADD X,PC`, decoded as a computed jump to the operand plus a constant (like `JMP X(R)`) while still updating condition codes.

**Dual-issue rules.** The front end delivers two instructions to K and advances only after both finish cracking. Each cycle, the first unfinished instruction emits one ROB slot; if that is its final slot, the second instruction can emit a slot in the same cycle. The second instruction stalls until the next cycle if:

- it uses an EIS unit (`MUL`, `DIV`, `ASH`, `ASHC`), or is an FPU mode/register-result instruction (`k_first`);
- both instructions are FPU ops (`kb11_fpu` accepts one per cycle), or the second is an FPU op waiting on pending `FPS` mode updates;
- it is `BHI` or `BLOS` and the first instruction is neither `CMP` nor `TST` (these branches read all four flags via one tag, requiring a single producer);
- it is `MFPI`/`MTPI` behind a PSW store;
- the first instruction is `SPL`, or an interrupt is pending.

A trap or return discards the second instruction. Rename (R) allocates tags for both slots atomically or stalls both, forwarding the first slot's outputs to the second slot. If the front end mispredicted after the first slot, the second slot is squashed. Commit (C) retires up to two slots per cycle, but at most one branch per cycle because the front end trains on one branch per cycle.

**MUL, DIV, ASH, and ASHC.** Two `kb11_eis.sv` units execute EIS instructions, each handling one instruction at a time. An instruction takes the unit that is free, and R stalls only if both are busy. The ALUs supply operands and collect results, avoiding a dedicated result bank. Results are available to an ALU 3 cycles after dispatch (11 cycles for `DIV`, which computes 2 quotient bits per cycle).

**Previous-mode instructions.** `MFPI` and `MTPI` crack into `MOV X,-(SP)` and `MOV (SP)+,X`, tagging `X` with the previous-mode page bank in the address queues.

**Traps and returns.** `EMT`, `TRAP`, `BPT`, and `IOT` fetch the vector pair, wait for it, and push PSW and PC. `RTI` and `RTT` pop PC and PSW. At retirement, the new PSW takes effect and the front end redirects to the new PC.

**Interrupts.** When the pending interrupt level exceeds the PSW priority, K stops issuing new instructions. Once the pipeline drains, the core stops, and the PS does the interrupt. After `SPL`, hardware guarantees that exactly one subsequent instruction executes before taking an enabled interrupt.

**I/O page and processor registers.** An I/O-page access executes once it becomes the oldest in-flight operation. Loads wait in the load queue for their response; stores complete before retirement. Only stores that can affect younger instructions trigger a pipeline replay:

| Store target | Pipeline replays younger instructions when |
|---|---|
| PSW | Mode or register set changes, an interrupt becomes unmasked, or a younger instruction read an older flag |
| PAR or PDR | Front end fetched from that page, or a younger store targets that page |
| `MMR0` | Relocation turns on or off |

- `MFPI` and `MTPI` stall in K behind pending PSW stores because their address space depends on the previous mode (K checks statically; PC-relative stores conservatively count as potential PSW stores).
- Loads and register-indirect stores wait for older PAR/PDR stores.
- A store to the PSW whose address was not statically encoded in the instruction forces a full replay of younger instructions.
- The PSW and all PAR/PDR registers live in PL hardware.
- When `MMR0` has no abort or trap bits set, reads of `MMR0`, `MMR1`, and `MMR2` (`MMR2` returns the PC) are served directly in PL hardware, covering the common OS trap-entry path. Hardware also does `MMR0` writes that leave no abort, trap or maintenance bit set. The PS reads the result from `STATE` at the next stop.
- All other I/O registers go to `unibus_cells.sv` over `reg_*`, which answers after two clocks. The access starts when all older stores are in memory. An error response stops the core cleanly before the instruction.
- Unlike a real KB11, `CLR` and `SXT` do not perform a dummy read of their operand before writing; no known program relies on that read on a device register.

**Branch prediction.** The 2048-entry, 2-way BTB tracks up to two branches per 8-byte fetch block and selects the next address source: direct target, PC or R5 return stack (32 entries each, the depth of one distributed RAM; `JSR R5` and `JSR PC` do not nest in LIFO order, so they have separate stacks), or a 1024-entry indirect jump table. Both the 16 Ki 2-bit base counters and the indirect jump table hash in recent taken-branch history. Jumps targeting the top of the R5 return stack are recognized as returns (handling the C compiler's `csv` epilogue). A correctly predicted taken branch incurs zero bubbles (a 1-cycle bubble costs 6% to 10% IPC).

BTB entries tag the physical address of the branch's last word. When an OS overwrites code at that physical address (for example on Unix `exec`), stale BTB entries can match non-branch words; either retirement (when a predicted-taken word is not a branch) or the fetch buffer (when an entry lands mid-instruction) invalidates the stale entry.

Two 2 Ki tagged predictor tables (TAGE-style) track longer histories of the last 8 and 32 taken branches, storing a 7-bit tag, word position within the 8-byte block, 3-bit counter, and 2-bit usefulness counter. The longest matching history overrides the untagged base counters; mispredictions allocate into a longer-history table. Stage F2 reads the tagged tables and stage B compares them against the base prediction before the 16-word buffer. On a disagreement, stage B truncates the block at the branch and redirects the front end at a 2-cycle penalty. The prediction also travels with the instruction so R can redirect early on a taken branch that missed in the BTB. **[measured]** 2026-12-29 (full workloads in a copy of the performance model): tagged tables reduce conditional branch mispredictions from 5.2% to 2.7% on Unix V5 and from 5.3% to 3.8% on 2.11BSD.

**Branch misprediction recovery.** On a mispredicted branch, the front end redirects immediately, while the ROB flushes only when the branch retires; rename stalls until then. Avoiding rename-table checkpoints costs only 1% IPC ([`perf-model.md`](perf-model.md), "The simplifications of the core").

**Store-to-load forwarding.** Up to 16 stores buffer in the store ring while waiting to drain. Rather than searching for the youngest matching store within one cycle, each incoming store marks the older stores whose bytes it overwrites as superseded before younger loads read them, so a byte load matches at most one active store. A byte load ignores a store to the other byte of its word. A word load that needs a byte store waits until that store is in the cache, because the core does not merge bytes from two sources. Because address translation leaves bits 5:0 unchanged, store comparison splits across two stages: bits 5:0 in X (pre-translation) and upper physical bits in M.

**Cache miss forwarding.** A 32-byte refill arrives as four 64-bit beats and takes 16 cycles to write into the 16-bit D-cache array. Loads bypass directly from the refill buffer registers without waiting for array writes to finish.

**Self-modifying code.** Before retiring, every store snoops the I-cache; on a hit, the core invalidates the line and flushes younger instructions. To guard against lines evicted while their instructions are still in flight, the front end remembers the sets of the last four refilled I-cache lines until those instructions drain; stores to those sets also trigger a code-modification flush.

**The stops of a debugger.** The PS can set four instruction addresses (`BREAK0` to `BREAK3`) and two physical words (`WATCH0` and `WATCH1`, for reads, writes or both). The logic does not decide if the program stops; it only leaves every candidate to the PS, with the same mechanism as an instruction that it does not have:

- The front end compares the address of each fetched block with the `BREAK` registers in stage B, and keeps one bit for each word in the instruction buffer. A comparison after the buffer is one of the longest paths, because the PC of the second instruction depends on the length of the first one.
- If the first word of an instruction has this bit, K makes one empty ROB slot with `stop`, as for an instruction whose fetch had an error. The bits of its other words have no effect.
- M compares the physical address of each load and store with the `WATCH` registers. A match marks the ROB slot as `bad` and changes neither the load data nor its wakeup, so the comparison is outside the critical path. An access to an I/O register does not start for a `bad` slot. An instruction fetch does not match.
- A device writes memory only between two runs. If a write watch is set, the debugger compares the watched word after the next instruction.
- When the marked slot is the oldest one, the core stops before the instruction, and `kb11-core-soft` executes it. The PS does each interrupt anyway. The driver then applies the mode, the overlay, the condition and the count ([`debugger.md`](debugger.md)). A candidate that is not a hit costs one stop of the core, and is not visible to the program.

The comparisons did not change the clock: the setup slack stayed within 0.1 ns ("What is built").

**Verification.** `make cosim-pdp11` runs random programs in Verilator while `kb11-cosim` steps `kb11-core-soft` in lockstep, comparing GPRs, flags, PC, `FPS`, `AC0`–`AC5`, store order, page dirty bits, and register accesses after every retired instruction. On device register accesses, `kb11-core-soft` executes first to supply the response. Every PL stop is checked to confirm it is an allowed PS fallback (`stops.rs`). Half of all runs shrink caches to 256 bytes. Seeds 400 to 499 also set random `BREAK` and `WATCH` registers: it is an error if the core retires an instruction that matches, or stops without a match. Only an instruction that changes its own immediate word can stop for a read watch on that word: the core reads it as data. `tests/pdp11/core-seeds.txt` records regression seeds. Each one finds its error only with the present timing of the core, so the RTL also has assertions for rules that random programs rarely break. `make mutate MODULE=kb11_core` runs mutation testing.

`make clocks-pdp11` compares the clocks of small programs with recorded ones, so that a slower core is an error too. [`kb11-mca`](mca.md) reports where the clocks of a piece of code go.

`make diag-core-pdp11` runs 12 DEC diagnostics on the Verilator core with instruction-by-instruction comparison: `EKBEE1` and `EKBFD1` run one full pass (matching the known error counts of `make diag-pdp11`), `EKBBF0` runs to its operator prompt, `EKBAD0`, `EFPAA0`, and `EFPBA1` run 5 million instructions each, and the six `CKB*` tests run 2 million instructions each.

**Real-code samples.** `make perf-core-pdp11` runs Verilator samples of the Unix V5 and 2.11BSD workloads with lockstep comparison, reporting IPC and stop causes. On full board sessions with warm caches (see "The speed on the board" below), the core reaches 0.91 IPC on Unix V5 kernel build and 0.82 IPC on the 2.11BSD session (excluding PS waits), or 95% and 89% of the simplified performance model (`0.963` / `0.922`). Cold-cache Verilator samples run lower (`0.817` / `0.748`, **[measured]** 2026-12-29), with remaining loss versus the idealized model coming from branch mispredictions and load replays (16 / 14 mispredictions, 7 / 6 late R-stage redirects, and 73 / 37 load replays per 1,000 instructions).

**The clock.** **[measured]** 2027-01-02, Vivado 2025.2.1 (`make synth-pdp11`, complete core with FP11-C FPU and HDMI front panel at 100 MHz):

- Utilization: 34,018 LUTs (621 for the HDMI front panel), 14,469 registers, 45 RAMB36, 20 RAMB18, and 8 DSP blocks.
- Setup slack at 10 ns: `+0.006 ns` for speed grade `-1`, `+1.724 ns` for speed grade `-2`; hold timing passes for `-1`.

**The speed grade.** The PYNQ-Z2 carries a `-1` part. Design decision (2026-12-29): Vivado optimizes for `-1`, hold timing must pass for `-1`, and setup signoff uses `-2`. This preserves timing headroom for microarchitecture features while still keeping paths close to `-1` limits. `build.sh` reports both slacks.

- Vivado's `-1` slack assumes the worst-case slow process/voltage/temperature corner. **[measured]** 2026-12-29 via Linux `xadc`: the board runs at 53 °C–55 °C and 1.02 V core voltage under load.
- **[measured]** 2026-12-29: builds deliberately timed for `-2` (1.95 ns over `-1`) and `-3` (3.30 ns over `-1`) passed all OS sessions, 401 random programs, and networking without error on this board at that temperature.
- Negative `-1` slack is not guaranteed across all boards or temperatures. If an unexpected error occurs on a build with negative `-1` slack, rebuild for `-1` and compare.

**Memories.** An array with a `ram_style` attribute has a packed bit vector as its element type, not a structure. With a structure, Vivado can ignore the attribute and build the array from registers and multiplexers. `build.tcl` makes that message an error.

Key RTL timing techniques:

- K does not wait for R's stall decision in the same cycle; if R stalls, K spills into a spare register pair.
- R checks ROB and store-ring free space registered one cycle earlier, reserving margin for in-flight allocations.
- Micro-op payloads write into free queue entries speculatively before R commits, gating only the valid bits on R's decision.
- Forwarding from ALU0, ALU1, and loads merges through a single final mux per operand.

## The floating point

`kb11_fpu.sv` holds the six 64-bit accumulators and `FPS`, executing one instruction at a time in program order and matching `kb11-core-soft`'s `fpp.rs`.

- **Operand cracking.** K splits each FPU instruction into ROB slots for address calculation, one load or store per 16-bit word, and the FPU operation on the final slot. Memory management, caches, and faults require no FPU-specific logic, and operand words can load out of order.
- **Mode tracking.** Cracking depends on `FPS` modes `D` (double) and `L` (long), so K keeps a shadow copy updated immediately by `SETF`/`SETD`/`SETI`/`SETL` (stalling the next instruction by 1 cycle). After `LDFPS` or a pipeline flush, K waits for older FPU ops to finish and reloads its shadow copy from `FPS`.
- **Speculative execution.** An FPU op starts as soon as it reaches the head of `kb11_fpu`'s queue with ready operands, even behind unresolved branches. The next op can start on the final cycle of the previous one. Trivial cases (such as zero operands) finish in 1–2 cycles.
- **Radix-16 `DIVF`.** `DIVF` produces 4 quotient bits per cycle by subtracting multiples 1× through 15× of the divisor in parallel and selecting the largest non-negative remainder.
- **Dual accumulator/FPS copies.** An architectural copy holds results of committed/non-speculative ops (behind `safe`), while a speculative copy feeds younger ops immediately. Up to 4 speculative results queue for retirement. On a flush, speculative results discard and the architectural copy copies back in 6 cycles. Faulting ops block younger ops from starting, and the core stops only after pending results drain so the PS reads the architectural copy.
- **Exceptions.** `kb11_fpu.sv` flags the slot with an error, stopping the core before the instruction so `kb11-core-soft` sets `FEC`/`FEA` and takes trap `244`. When overflow or underflow traps are disabled, hardware produces 0 directly.
- **Direct store path.** `kb11_fpu.sv` writes all store words directly into the store ring in a single cycle, bypassing the ALUs and store-data queue.
- **Store-to-load bypass.** Because FPU instructions execute in order, a load hitting a pending FPU store without data yet completes immediately with the store-ring index; `kb11_fpu.sv` keeps its recent outputs keyed by ring index (falling back to waiting if word alignment differs between store and load).
- **Integer operands and results.** `CFCC`, `STCFI`, `STEXP`, and `STFPS` route their result through the output registers of a `kb11_eis.sv` unit and an ALU, and release the unit when the ALU takes the result. An FPU instruction with an integer register operand (`LDCIF`, `LDEXP`, `LDFPS`) reads it from the unit, and releases the unit when its operation completes. Each instruction carries the number of its unit, so two of them can be in progress, or one next to an EIS instruction.
- **Memory `CLRF`.** Writes zero words to the store ring immediately and uses `kb11_fpu.sv` only for condition codes (2.11BSD uses `CLRF` to zero memory).

Measured execution latencies in `kb11_fpu.sv` (from dispatch to result, counted in random programs):

| Instruction | Cycles |
|---|---|
| `LDF`, `STF`, `CMPF`, `CLRF`, `TSTF`, `ABSF`, `NEGF`, `STEXP`, `STFPS`, mode ops | 1 |
| `LDEXP`, `LDFPS` | 2 |
| `ADDF`, `SUBF` | 4 (6 on cancellation of 2+ leading bits, 5 on zero result, 2 if either operand is 0) |
| `MULF` | 6 (2 if either operand is 0) |
| `MODF` | 9 (11–12 with integer part, 4 if either operand is 0) |
| `DIVF` | 11 single precision, 18 double precision (2 if dividend is 0) |

**Why single-issue, non-pipelined FPU execution.** Dependent chains dominate floating-point loops, so pipelining the FPU adds almost nothing. **[measured]** 2026-12-30, Verilator IPC using an idealized fixed-latency FPU model on hot-loop samples of Whetstone and a double-precision add/mul/div loop (higher than full-program board IPCs of 0.47–0.49 and 0.30 because samples exclude OS/DDR overhead):

| FPU model | Whetstone | FP loop |
|---|---|---|
| As built | 0.551 | 0.344 |
| 8 speculative results instead of 4 | 0.551 | |
| In-order pipelined (1 start/cycle) | 0.552 | 0.348 |
| Out-of-order pipelined, dedicated units, 8-entry queues | 0.561 | 0.377 |
| Pipelined, 2-cycle `ADDF`/`SUBF` | 0.562 | 0.369 |
| Pipelined, 3-cycle `MULF` | 0.563 | 0.358 |
| Pipelined, 9-cycle `DIVF` | 0.583 | 0.398 |
| Every FPU op in 1 cycle | 0.606 | 0.451 |

## The core and the PS

The PS/PL boundary follows NeoKS10 ([`../pdp10/core.md`](../pdp10/core.md), "PS integration"). `kb11-machine` runs all devices and timing, `kb11-core-soft` handles fallback instructions, and `kb11-core-pl` drives the hardware (selected via `neokb11 --cpu pl`, or `--pl-model FILE` for Verilator). [`regmap.md`](regmap.md) defines the register interface.

- **Time.** Instruction count drives device timing, identical to `kb11-core-soft`. The PS programs an instruction limit up to the next scheduled device event, handles the event when the core stops, and resumes the core. Both CPUs therefore fire device events at identical instructions and share compatible recordings.
- **Stop from outside.** `LIMIT` is only for events whose instruction is known in advance: a device event or the next probe for an idle loop. It has 24 bits, so a run without such an event can have 16,777,215 instructions. Events that no count can predict (a network frame, a key, a console command, a look at the wall clock) end a run with the command `STOP`. The core then stops after the next instruction that completes, on the same path as the instruction limit, so an interrupt in progress is never cut between its vector and its handler. The thread that sends a request to the engine sets a flag, and the PS reads that flag while it polls `STATUS`. Records stay exact, because the input is stamped with the instruction count at which the core stopped.
- **Interrupt level.** The PS gives the core the highest level that a device or `PIRQ` requests, with each start. It stays the same for the run, because only work of the PS can change it. The core compares it with its own priority, which the program can lower in the middle of a run, and stops before the next instruction.
- **Device registers.** An access either has its result in the shadow memory, or the core stops before the instruction and `kb11-core-soft` does all of it ("The registers of the devices").
- **Unhandled CPU registers.** Registers absent from PL hardware (such as `MMR3`) have no entry in the shadow memory, so `kb11-core-soft` does these instructions too.
- **Proofs.** `make formal` proves properties of `pl_link.sv`, `kb11_forget.sv`, and `unibus_cells.sv` without a bound: each start gives one run, no stop is lost or goes into the next run, the limit, the interrupt level and the memory do not change in a run, each line of a FORGET is invalidated exactly once before the next run, and a RESET ends any run. The queue of the accesses loses nothing, and takes only writes and at most one read with an effect per run. The proof of `pl_link.sv` assumes two rules of the core; assertions in the RTL check them in the co-simulation.
- **State sync.** The PS reads GPRs and MMU registers only when `kb11-core-soft` needs to step an instruction or the operator inspects state; normal limit stops require no state transfer. FPU accumulators and `FPS` are synced only when an instruction can touch them.
  - The PS reads the first 16 words of `STATE` in two bursts, which takes 1.1 µs. It writes back only the words that changed, because writing all 16 in bursts takes about 2 µs **[measured]** (2027-01-02, global timer of the Cortex-A9).
  - `kb11-core-soft` marks the pages whose registers it can have changed, so the PS does not compare all 64 pages at each start.
- **The memory** starts at the base of the reserved DDR region, stored as 16-bit words (2 bytes each). After any DMA transfer or PS memory write, the PS sends line addresses for the core to invalidate from both caches.
- **Minor difference.** With MMU relocation off, `MMR0` bits 6:1 do not retain the page number of the last translated access as they do in `kb11-core-soft`.
- **Idle loop fast-forward.** The PS probes for spin loops using the same method as `kb11-core-soft` ([`architecture.md`](architecture.md), "Time"), with longer intervals between probes: one probe takes the PS about 1 ms, in which the core does nothing. The interval starts at 65,536 instructions and doubles while the program works. A clock tick or a network frame does not reset it.

**The registers of the devices.** `unibus_cells.sv` holds a shadow word and four marks for every I/O-page address. In [`perf-model.md`](perf-model.md), waiting for the PS on every device access (at the KS10 core's 3.0 µs / 300-cycle round-trip) would cut 2.11BSD from 0.95 to 0.49 IPC and Unix V5 from 0.97 to 0.78 IPC **[estimate]**. The marks are separate for reads and writes:

| Mark | Read | Write |
|---|---|---|
| None | The core stops before the instruction | The core stops before the instruction |
| `READ`, `POST` | Takes the shadow word | Goes into a 16-entry queue for the PS. With `READ`, it also changes the shadow word |
| The same with `READ_STOPS`, `POST_STOPS` | Takes the shadow word and goes into the queue. The core stops after the instruction | Goes into the queue. The core stops after the instruction |

- The RTL is device-agnostic. In `spec/pdp11/devices.toml` and `spec/common/unibus.toml`, `quiet` names the accesses without an effect, and `early` those with an effect whose result is known before the device acts: nearly all writes, and a few reads (`IP` of the UDA50 is always 0, `RBUF` of the DL11 and of the DZ11 has the character already). `Unibus::cell` computes the live marks, with the types of `unibus_devices::cells`, which the KS10 uses too; a write that is quiet only while a controller is ready gets `POST_STOPS` at other times.
- A stop for a mark needs no state of the processor: the PS gives the device its access, lets it act, and starts the core again.
- **Two registers in one instruction.** After a read with `READ_STOPS`, the shadow words can be old, because the device has not acted yet. So a later read of the same instruction gets an error, and the core stops before the instruction. The first read is then in the queue although its instruction did not end. The PS drops it, and `kb11-core-soft` does the complete instruction. A write is always the last access of its instruction, so nothing else is ever dropped.
- A read with `early` must not change guest memory, since the same instruction can use that memory afterwards. This is why the UDA50 does its commands before the next instruction and not in the read of `IP`.
- The PS refreshes the shadow words before each start, and drains the queue after each stop, at the time of the last instruction.
- `kb11-machine`'s `cells` test checks the marks with random device work: a quiet access changes nothing else, the word of an early read is right, and a missing device has no marks.

**Co-simulation tests.** `make cosim-pl-pdp11` runs random programs with DMA, interrupts, and `WAIT` on both the Verilator PL model and `kb11-core-soft`, verifying registers, MMU state, and memory repeatedly. `make rt11-boot-pl`, `make unix-boot-pl`, and `make bsd-boot-pl` run complete OS sessions on both cores and assert identical console output, disk images, and final state.

**The speed on the board.** **[measured]** 2026-12-31, 100 MHz PL core, `--pace fast`, full scripts from `tests/pdp11/`, the median of three runs with the disk image on the SD card. Final state matches `kb11-core-soft` in every run. Rates include PS overhead:

| Script | `kb11-core-soft` on board | PL core on board | Core IPC (excluding PS waits) |
|---|---|---|---|
| RT-11, `files` | 2.88 MIPS | 61.0 MIPS | 0.75 |
| Unix V5, `session` | 2.43 MIPS | 77.5 MIPS | 1.01 |
| Unix V5, `kernel` | 2.42 MIPS | 72.1 MIPS | 0.91 |
| 2.11BSD, `tape` | 2.22 MIPS | 47.4 MIPS | 0.75 |
| 2.11BSD, `session` | 2.23 MIPS | 46.3 MIPS | 0.83 |

Where the time of a build of the 2.11BSD kernel goes, with the disks on the UDA50 **[measured]** (2027-01-02, global timer of the Cortex-A9; 2.97 billion instructions, 33.3 s, `--mips 100`):

| Part | Number | Mean time | Total |
|---|---|---|---|
| The core runs, 0.958 IPC | | | 31.05 s |
| A stop for a device, nearly all for a read of `IP` and the disk transfer after it | 70,400 | 28 µs | 1.98 s |
| A stop at the limit: an event of a device, or a look for an idle loop | 33,900 | 7 µs | 0.23 s |
| A stop for an instruction that the PS does | 6,200 | 16 µs | 0.10 s |
| A stop for an interrupt | 2,660 | 13 µs | 0.03 s |

A stop costs about 2 µs without the work of the device. If the PS needs the state of the processor, reading and writing it costs another 4 to 7 µs.

- **A CPU for this thread.** If Linux keeps a CPU of the board free (`isolcpus=1` in its command line), the thread that runs the core takes it. All other threads and programs stay on the other CPU. The driver of the PDP-10 core does the same. **[measured]** 2026-12-31, `211bsd/session` beside two busy programs: 7.9 s, as on an idle board. Without `isolcpus`, it takes 12.3 to 13.2 s.
- One thread does this work. The core gets no faster service from a second thread: the PS only polls while the core runs, and the data of a disk transfer is less than half of the time of its end.
- A transfer of an MSCP disk has one stop: after the read of `IP`, the PS does the command. Nearly no interrupt follows: 6 in a build of the `GENERIC` kernel of 2.11BSD, with 45,300 transfers **[measured]** (2027-01-01). A block of its file systems has 1 KB.
- This build has 22,100 transfers of the system disk and 23,200 of `/tmp`, which is the disk in the memory of the PS. It takes 20.1 s **[measured]** (2027-01-01, the last two of three builds, `--pace normal`).

**Benchmarks.** [`benchmarks.md`](benchmarks.md) reports CoreMark, Dhrystone, Whetstone, and `mnist` from `cc -O`, `kb11cc` and GCC 16. Under `cc -O`, `mnist` executes 80 `MUL`/`DIV`/`ASH` instructions per 1,000 instructions; with a single EIS unit, 41% of sampled cycles stalled in R waiting for it, motivating the second EIS unit.

A 3-million-iteration C double-precision add/mul/div loop under 2.11BSD takes 2.1 s on the PL core (0.30 IPC) versus 58.1 s on `kb11-core-soft` on the board.

## The timing experiment

`rtl/pdp11/core-path/` (`fpga/pdp11/core-path/build.sh`) is a standalone critical-path harness for stages F1 through M on `xc7z020clg400-1`. It established two lasting design constraints (**[measured]** 2026-12-28, Vivado 2025.2.1):

- **Queue depth sets Fmax.** Wakeup-and-select in stage I is the limiting path: 6/4-entry queues reached 8.38–8.65 ns (>115 MHz; +0.26 ns slack at 10 ns with speculative load wakeup), whereas 8/6-entry queues slowed to 9.29 ns (+0.02 ns slack).
- **Base-register page prediction is unneeded.** Skipping the EA adder on the translation path did not improve Fmax (8.56–8.63 ns) because stages I and G remained slower.
- Registers in the harness require explicit resets so synthesis cannot prune the queues by picking an all-full initial state (`build.sh` fails if expected blocks disappear).

## The speed

Pre-build upper-bound IPC estimates from `make perf-pdp11` for the timing-experiment pipeline ([`perf-model.md`](perf-model.md), **[measured]** 2026-12-28):

| Configuration | Unix V5 | 2.11BSD |
|---|---|---|
| 2-wide in-order (reference) | 0.896 | 0.778 |
| Out-of-order, non-speculative load wakeup (on hit) | 0.916 | 0.906 |
| Out-of-order, speculative load wakeup (before hit) | 1.014 | 0.966 |
| Same + loads bypass unresolved stores + 16 Ki counters | 1.075 | 1.008 |

Without speculative load wakeup, the out-of-order core beat 2-wide in-order by only 2% on Unix V5.
