# Performance model of the pipelined core

`emu/pdp10/ks10-perf` guided the design of the 6-stage pipelined KS10 core ([`core.md`](core.md)) and remains runnable via `make perf KS10_ITS_DISK=<rp0.dsk>` (~65 s). It runs an ITS workload on `ks10-core-soft` and feeds every executed instruction into analytical pipeline models (5 to 8 stages, various bypass/predictor options), reporting CPI broken down by stall cause.

## Method

**Workload.** Extends `make mips`: boot ITS from disk, log in, assemble STINK with MIDAS, run a MacLisp loop summing `sin(sqrt(1..1024))`, then compile (with F40) and execute four numeric FORTRAN programs from `tests/pdp10/perf/` (transferred via TECO over CTY, each self-checking):

| Program | Computation |
|---|---|
| `lin.f4` | 40 × 40 linear system, Gaussian elimination (single precision) |
| `dlin.f4` | Same in double precision |
| `fft.f4` | 512-point forward and inverse FFT |
| `orbit.f4` | 1,500-step Runge-Kutta orbit integration |

The report breaks out seven phases (boot to login, MIDAS assembly, MacLisp, and each numeric run excluding compilation). Idle-loop iterations are excluded.

**Trace (`trace.rs`).** Records fetch PC, address/execution read ACs, written ACs, memory references, and next PC for each instruction. `XCT` and its target count as two instructions; interrupts, traps, and page faults emit an `Exception` entry.

**Pipeline (`pipe.rs`).** In-order 1-wide (or 2-wide in the dual-issue study), stalling in D on hazards:

| Stage | Work |
|---|---|
| F | Instruction cache fetch |
| D | Decode and AC read |
| A | Effective address (`Y + XR`) |
| T | TLB lookup |
| M | Data cache read |
| X | Execution, skip/branch resolution |
| W | AC writeback |

The 6-stage shape merges T into A; 5 stages merge A and T into D; 8 stages split F into two cycles.

## Assumptions

Model inputs (fixed before RTL implementation; see [`core.md`](core.md), "The floating point unit", for actual built latencies):

| Parameter | Cycles | Basis |
|---|---|---|
| Cache miss | 22 | Median random DDR read latency at 100 MHz ([`mem-path-experiment.md`](mem-path-experiment.md), B4); full pipeline stall |
| Write-queue drain | 2 | ~57M writes/s per HP port (M2b); 16-word write queue |
| TLB refill | 10 | Pre-design estimate (built core takes 5 + cache read; [`core.md`](core.md)) |
| `IMUL`, `MUL` | 4 | Pre-design estimate |
| `IDIV`, `DIV` | 38 | Pre-design estimate (1 bit/cycle) |
| `FAD`, `FMP`, `FDV` | 5, 6, 31 | Pre-design estimate |
| PS I/O cycle | 160 | 1.1–1.6 µs register round-trip estimate |

- Unified 16 Ki-word, 2-way, 8-word-line cache allowing concurrent fetch and data access.
- Fixed 100 MHz clock across all pipeline shapes (timing feasibility is evaluated separately in [`core.md`](core.md), "The timing experiment").
- 512-entry TLB matching `ks10-core-soft`, shared between executive and user modes.

## Checks

**[measured]** 2026-12-25, `make perf`:

- Boot + MIDAS total 141,760,364 instructions (118,516,885 idle), matching `make mips` totals.
- `operands.rs` (driven from `spec/pdp10/instructions.toml`) agreed with `ks10-core-soft`'s live AC writes and memory accesses on all 25,048,659 compared instructions (`make perf` fails on any discrepancy).
- Boot averaged 0.40 reads and 0.16 writes per instruction, matching Part A of [`mem-path-experiment.md`](mem-path-experiment.md) (0.41 and 0.19 including 0.02 TLB-refill reads/writes).
- MacLisp output `-52.214211` matches an independent double-precision reference (`-52.2142107`).
- Unit tests in `pipe.rs` verify short instruction sequences against hand-worked pipeline diagrams.

## The instruction mix

**[measured]** 2026-12-25, `make perf`:

| Metric | Boot | MIDAS | MacLisp |
|---|---|---|---|
| Instructions | 19,343,685 | 4,503,305 | 1,821,561 |
| Skips (taken, not taken) | 17.5%, 20.7% | 17.2%, 9.3% | 13.9%, 7.0% |
| Jump immediately after skip (taken, not taken) | 9.2%, 7.5% | 9.9%, 4.5% | 9.8%, 3.8% |
| Conditional jumps (taken, not taken) | 8.0%, 3.8% | 3.4%, 0.7% | 2.8%, 4.6% |
| Direct jumps (`Y` in instruction) | 12.6% | 11.5% | 10.3% |
| `POPJ` | 0.8% | 4.3% | 3.4% |
| Indexed instructions | 23.4% | 17.6% | 33.3% |
| Previous instruction wrote an address AC | 6.5% | 7.7% | 14.0% |
| Cache misses per instruction | 0.0100 | 0.0072 | 0.0058 |
| TLB refills per instruction | 0.0194 | 0.0156 | 0.0199 |
| Floating point | 0.001% | 0.000% | 1.211% |
| I/O cycles | 0.287% | 0.039% | 0.084% |
| Non-idle instructions executing in ACs | 0.0% | 0.0% | 6.7% |

- Control-flow instructions (skips and jumps) account for 64% of boot and 48% of MIDAS.
- MacLisp has 1,000× more floating point than boot, heavy AC-resident code, and 2× the address dependencies, while `EXTEND`, double-precision FP, `DMUL`, and `DDIV` occur only twice across all three workloads.

### The numeric programs

**[measured]** 2026-12-25, `make perf`; bottom four rows are **[estimate]** for 6-stage candidate `h`:

| Metric | `LIN` | `DLIN` | `FFT` | `ORBIT` |
|---|---|---|---|---|
| Instructions | 412,484 | 521,943 | 462,574 | 809,193 |
| Single-precision FP (with `FSC`) | 13.2% | 0.9% | 17.9% | 25.0% |
| Double-precision FP | 0% | 9.5% | 0% | 0% |
| Multiplications | 5.6% | 4.4% | 6.9% | 10.3% |
| Divisions | 0.6% | 0.5% | 0.4% | 3.7% |
| `FSC` | 0.8% | 0.6% | 1.1% | 3.0% |
| `IMUL` (array subscripts) | 7.4% | 5.8% | 0.4% | 0.0% |
| `DMOVE`, `DMOVEM`, `DMOVNM` | 0% | 11.8% | 0% | 0% |
| CPI | 2.56 | 1.88 | 2.63 | 3.42 |
| Multi-cycle execution + extra memory refs | 1.14 | 0.50 | 1.18 | 2.10 |
| MIPS | 39.1 | 53.3 | 38.1 | 29.2 |
| MIPS if PS emulates double precision at 160 cycles/insn | 38.9 | 5.8 | 37.9 | 29.1 |

- `DLIN`'s modeled 1.88 CPI omits double-precision execution latency; adding actual FPU latencies ([`core.md`](core.md)) adds ~0.9 CPI (~36 MIPS **[estimate]**), up to 9× faster than PS fallback.
- In `ORBIT`, 3.7% divisions at 31 cycles each add 1.1 CPI.
- F40 uses unrounded `FAD`/`FSB`/`FMP`/`FDV` for 12% of non-`FSC` single-precision ops. (F40's print library uses `DFN` for negative outputs, which the KS10 lacks, so tests avoid printing negatives.)

## Results

**[estimate]** 2026-12-25, `make perf`, CPI and 100 MHz MIPS (including I/O cycles):

| Candidate | Stages | CPI (boot) | CPI (MIDAS) | MIPS (boot) | MIPS (MIDAS) |
|---|---|---|---|---|---|
| `a`: no bypass, stall on every branch | 7 | 4.88 | 4.31 | 18.7 | 22.9 |
| `b`: `a` + bypass | 7 | 4.73 | 4.06 | 19.3 | 24.3 |
| `c`: `b` + fetch `PC+1` speculatively | 7 | 3.18 | 3.28 | 27.5 | 29.9 |
| `d`: `c` + skip-over-jump prediction | 7 | 3.04 | 3.02 | 28.6 | 32.5 |
| `e`: `d` + backward-branch + return stack | 7 | 2.91 | 2.86 | 29.7 | 34.3 |
| `f`: `e` + 1,024-entry BTB | 7 | 2.39 | 2.48 | 35.1 | 39.4 |
| `g`: `e` + early address forwarding | 7 | 2.88 | 2.74 | 30.0 | 35.6 |
| `h`: `f` + early address forwarding | 7 | 2.33 | 2.32 | 35.8 | 41.9 |
| `i`: `h` + non-blocking write port | 7 | 2.23 | 2.23 | 37.3 | 43.6 |
| `c` + early address forwarding | 6 | 2.87 | 2.85 | 30.0 | 34.3 |
| `d` + early address forwarding | 6 | 2.75 | 2.65 | 31.2 | 36.9 |
| `g` | 6 | 2.63 | 2.52 | 32.4 | 38.7 |
| `g` | 5 | 2.48 | 2.40 | 34.0 | 40.7 |
| `h` | 8 | 2.37 | 2.37 | 35.3 | 41.1 |
| `h` | 6 | 2.16 | 2.13 | 38.2 | 45.6 |
| `h` | 5 | 2.09 | 2.05 | 39.2 | 47.3 |

CPI breakdown on MIDAS:

| Component | `a` (7-stage) | `g` (6-stage) | `h` (6-stage) |
|---|---|---|---|
| Base retirement | 1.00 | 1.00 | 1.00 |
| Control-flow penalties | 1.98 | 0.64 | 0.25 |
| Address AC hazards | 0.30 | 0.08 | 0.08 |
| Other AC / store hazards | 0.17 | 0.00 | 0.00 |
| Multi-cycle / multi-ref instructions | 0.52 | 0.46 | 0.46 |
| Cache misses | 0.16 | 0.16 | 0.16 |
| TLB refills | 0.16 | 0.16 | 0.16 |
| Write-queue stalls | 0.03 | 0.03 | 0.03 |

- MacLisp tracks MIDAS closely (`a` 7-stage: 4.18 CPI; `g` 6-stage: 2.51; `h` 6-stage: 2.15).
- Control flow dominates stalls: bypassing alone gains 3%–6%, whereas speculative `PC+1` fetch gains 19%–33%, and adding a 1,024-entry BTB cuts branch cost to 0.25 CPI.
- Deeper pipelines pay extra misprediction cycles: 7 stages cost 12%–13% more CPI than 5 stages, requiring >13% higher Fmax to break even.

## Dual-issue study

**[estimate]** 2026-12-25, `make perf`, 6-stage candidate `h` extended to issue two consecutive instructions per cycle when the second has no dependency on the first, both are single-cycle, the first does not jump (skips allowed), and neither is `XCT`/UUO/I/O/mode-changing. Speedup is relative to 1-wide `h` with non-blocking writes (excluding I/O):

| Candidate | CPI (boot) | CPI (MIDAS) | Second-lane usage (boot, MIDAS) | Speedup (boot, MIDAS) |
|---|---|---|---|---|
| 1-wide `h` | 2.16 | 2.13 | — | — |
| 1-wide `h`, non-blocking writes (baseline) | 2.05 | 2.04 | — | 1.00 |
| Dual-issue, 1 cache port, even-aligned pairs | 2.03 | 2.03 | 12%, 9% | 1.01, 1.00 |
| Dual-issue, 1 cache port | 1.94 | 1.99 | 21%, 14% | 1.06, 1.03 |
| Dual-issue, 2 cache ports | 1.79 | 1.83 | 26%, 20% | 1.15, 1.11 |
| Dual-issue, 2 cache ports, pair over predicted skip | 1.72 | 1.78 | 33%, 25% | 1.20, 1.14 |

Reasons the second lane stays idle (2 cache ports, % of instructions):

| Cause | Boot | MIDAS | Boot (over skip) | MIDAS (over skip) |
|---|---|---|---|---|
| First instruction changes PC | 25.6 | 26.9 | 9.1 | 12.1 |
| First instruction multi-cycle or serializing | 7.0 | 10.2 | 7.1 | 10.3 |
| Second waits on execution AC | 8.6 | 12.9 | 8.1 | 13.6 |
| Second waits on address AC | 1.9 | 5.0 | 2.2 | 5.1 |
| Other | 5.0 | 5.0 | 7.2 | 8.0 |

Even at 1.78 CPI, 1.03 cycles are non-issue stalls (multi-cycle ops, mispredictions, cache misses, TLB refills) unaffected by dual-issue. A follow-up RTL prototype confirmed dual-issue gained only ~1% while failing 10 ns timing, so dual-issue is parked ([`dual-issue.md`](dual-issue.md)) and the built core adopted single-lane optimizations ([`core.md`](core.md)).

## Limits

- `ks10-core-soft` ticks every 1,000 instructions rather than every 40,000 instructions (40 MIPS), inflating clock-interrupt frequency in the trace.
- DMA writes invalidate cache lines without modeling cache-port contention.
- The model stalls the entire pipeline on cache misses, multiplications, and divisions.
