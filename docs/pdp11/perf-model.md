# Performance model of the PDP-11 core

State (2026-12-30): complete. This model guided the design of the PDP-11/70 PL core ([`core.md`](core.md)) and remains runnable via `make -j perf-pdp11`.

`emu/pdp11/kb11-perf` runs scripted workloads on `kb11-core-soft` and feeds every retired instruction into analytical models of candidate pipelines, reporting projected IPC.

## Method

**Workloads.** Two scripts from `tests/pdp11/`:

- *Unix V5*: compiling, assembling, and linking the Unix V5 kernel.
- *2.11BSD*: C compilation, `awk`, `mkfs`, `tar`, `sum`, and `fsck`.

Neither workload uses much floating point. `WAIT` instructions are excluded from the counts.

**Micro-op decomposition.** `insn.rs` splits each instruction into loads, ALU operations, and stores, tracking register and flag dependencies. Carry (`C`) is tracked separately from `NZV` because `MOV`, `BIT`, `BIC`, `BIS`, `INC`, and `DEC` leave `C` unchanged. `CLR` emits no load: although a real KB11 performs a dummy read of the destination, the PL core omits it.

**Serialization.** Device-register accesses, PSW accesses, MMU register accesses, traps, and interrupts drain all older instructions before starting and block younger instructions until completion.

**Timing model** (`pipe.rs`). Rather than cycle-by-cycle simulation, `pipe.rs` computes the earliest cycle each micro-op can issue once its operands are ready and an execution unit is free, subject to front-end width, ROB capacity, issue queues, caches, and branch mispredictions. Unit tests in `pipe.rs` check hand-calculated schedules on short sequences.

**Sampling.** Caches and branch predictors see 100% of instructions. After a 20-million-instruction warmup, candidate pipelines evaluate 180,000-instruction windows every 4 million instructions.

**Modeled omissions:**

- Memory-port contention when multiple cache misses overlap.
- Replays after speculative-wakeup cache misses and the resulting extra issue-queue occupancy (affecting 2- and 3-cycle load candidates).
- Branch recovery cycles beyond the fixed penalty.
- Instruction fetch-alignment effects beyond 8-byte aligned blocks.

The model therefore yields an upper bound. On full board runs (excluding PS waits), the built core with 64 KiB caches and tagged predictors reaches 89% to 95% of the simplified model (0.82 vs 0.922 on 2.11BSD; 0.91 vs 0.963 on Unix V5), while cold-cache Verilator samples are lower ([`core.md`](core.md), "What is built"). The KS10 performance model had similar optimism, where a second lane delivered far less in RTL than in the model ([`dual-issue.md`](../pdp10/dual-issue.md)).

## The instructions

**[measured]** 2026-12-28, across 138 million (Unix V5) and 401 million (2.11BSD) instructions.

| Average per instruction | Unix V5 | 2.11BSD |
|---|---|---|
| Instruction words | 1.37 | 1.46 |
| Loads | 0.41 | 0.44 |
| Stores | 0.27 | 0.29 |
| Auto-increment/decrement address updates, `(Rn)+` or `-(Rn)` | 0.41 | 0.33 |
| Micro-ops | 1.33 | 1.35 |
| ROB slots (1 load + 1 ALU op + 1 store per slot) | 1.01 | 1.03 |
| Taken branches | 0.27 | 0.19 |

| Events per 1,000 instructions | Unix V5 | 2.11BSD |
|---|---|---|
| PSW or MMU register accesses | 9.4 | 13.3 |
| Device register accesses | 2.2 | 2.8 |
| Interrupts and traps | 0.5 | 1.2 |

| Misprediction and miss rates (%) | Unix V5 | 2.11BSD |
|---|---|---|
| Conditional branches (4 Ki counters, 10-branch history) | 7.0 | 7.0 |
| Conditional branches (16 Ki counters, 12-branch history) | 6.2 | 5.4 |
| Indirect jumps | 14.9 | 10.4 |
| Returns | 12.9 | 10.6 |
| I-cache misses (16 KiB, 32 KiB) | 0.15, 0.02 | 0.79, 0.32 |
| D-cache misses (16 KiB, 32 KiB) | 0.61, 0.28 | 0.41, 0.21 |

PDP-11 C compilers enter functions via `JSR R5,csv`, and `csv` returns using `JMP (Rn)` or `JSR PC,(Rn)` (the latter also reserving a stack slot). Treating `JSR PC,(Rn)` as a call corrupts the return stack, so the indirect-jump predictor first checks whether the target matches the last saved `R5` link address.

### The registers of the devices

**[measured]** 2026-12-28, accesses per 1,000 instructions (from the top 12 accessed registers in the report):

| Device registers | Unix V5 | 2.11BSD |
|---|---|---|
| DL11 receiver and transmitter status | 1.58 | 0.51 |
| Disk controller (RK11 / RH70) | 0.53 | 2.19 |
| KW11-L | 0.06 | — |

### Stores into the code

A store to an address cached in the I-cache invalidates that cache line. **[measured]** 2026-12-28: Unix V5 performs 0.19 code stores per 1,000 instructions, and 2.11BSD performs 0.00.

## The candidates

The baseline out-of-order candidate (*the core*) issues two complete instructions per cycle out of order with a 32-entry ROB, 8-entry memory queues, 12-entry ALU queues, 1 load and 1 store per cycle, 2 ALUs, and 32 KiB I-cache and D-cache. Load-to-use latency is 4 cycles (non-speculative wakeup on hit), and loads wait for older store addresses. Mispredicted branches incur 6 cycles plus branch resolution latency. PSW/MMU accesses take 3 cycles, device accesses take 10 cycles, and cache misses take 30 cycles **[estimate]** (based on the 22-cycle median DDR read latency in [`mem-path-experiment.md`](../pdp10/mem-path-experiment.md)).

**[measured]** 2026-12-28, `make perf-pdp11`, projected IPC:

| Candidate | Unix V5 | 2.11BSD |
|---|---|---|
| In-order, 1-wide | 0.694 | 0.620 |
| In-order, 2-wide | 0.896 | 0.778 |
| Out-of-order, 1-wide, 16-entry ROB | 0.733 | 0.682 |
| Out-of-order, 2 micro-ops/cycle | 0.802 | 0.777 |
| **Baseline core** | **0.965** | **0.951** |
| Baseline + 3-wide, 2 loads/cycle, 3 ALUs | 1.034 | 1.039 |
| In-order, 2-wide, 16 Ki counters | 0.906 | 0.788 |
| Baseline + 3-cycle load + bypass unresolved stores | 1.082 | 1.016 |
| Same + 16 Ki counters | 1.107 | 1.042 |

The in-order baseline places address generation two stages before ALU execution so load-use pairs avoid stalling, which favors PDP-11's memory-operand ISA.

Single-parameter sensitivity around the baseline core:

| Change from baseline | Unix V5 | 2.11BSD |
|---|---|---|
| ROB 16; 48 entries | −3%; +1% | −5%; 0% |
| Queues 4/8; 16/16 | −4%; +1% | −7%; +1% |
| Shared load/store address unit | −7% | −9% |
| 1 ALU; 3 ALUs | −8%; 0% | −9%; 0% |
| 2 loads/cycle | +3% | +3% |
| Loads bypass unresolved stores | +7% | +3% |
| Load latency 3; 5; 6 cycles | +5%; −5%; −10% | +4%; −4%; −8% |
| Fetch width 4; 16 bytes | −7%; +1% | −12%; +1% |
| 1-cycle taken-branch bubble | −10% | −6% |
| Misprediction penalty 4; 8; 10 cycles | +4%; −4%; −7% | +3%; −3%; −5% |
| Perfect branch prediction | +29% | +18% |
| Cache size 16 KiB; 64 KiB | −5%; +2% | −11%; +7% |
| 10-cycle PSW/MMU access | −5% | −8% |
| 50; 160; 300-cycle device access | −3%; −11%; −19% | −12%; −33%; −49% |
| Split per-unit queues (half depth each) | −3% | −4% |

## Results

Conclusions drawn from the model for the PL core design:

1. Issue granularity must be full instructions: issuing two micro-ops per cycle out of order fails to beat a 2-wide in-order core.
2. The baseline out-of-order core beats 2-wide in-order by 8% (Unix V5) and 23% (2.11BSD); adding speculative load wakeup and a larger predictor widens the lead to 22% and 32%.
3. To stay ahead of a 100 MHz in-order core, the out-of-order core needs at least 93 MHz (Unix V5) and 82 MHz (2.11BSD), or 82 MHz and 75 MHz with load speculation.
4. Branch prediction offers the largest remaining IPC headroom, followed by cache capacity and load-store bypassing.
5. An ROB beyond 32 entries or a third ALU provides negligible gain.
6. Device registers cannot stall for the PS on every access: at the KS10 core's 3.0 µs round-trip ([`../pdp10/core.md`](../pdp10/core.md), "Step P6"), 2.11BSD speed drops by half.

## The simplifications of the core

**[measured]** 2026-12-28, `make perf-pdp11`, projected IPC for simplifications adopted in the built RTL. The first row starts from the timing-experiment pipeline with speculative load wakeup ([`core.md`](core.md), "The speed"):

| Variant | Unix V5 | 2.11BSD |
|---|---|---|
| Full timing-experiment pipeline | 1.014 | 0.966 |
| Stall rename after mispredicted branch until branch retires (no rename checkpoints) | 1.006 | 0.961 |
| Hold micro-ops in issue queue 2 extra cycles until hit confirms | 0.972 | 0.926 |
| Flush front end on every store into I-cache | 1.012 | 0.966 |
| All three simplifications combined | 0.963 | 0.922 |
| All three combined, with 8/6-entry queues | 1.011 | 0.974 |
| All three combined, 1-wide | 0.740 | 0.707 |
