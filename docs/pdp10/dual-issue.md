# Dual-issue in the pipelined core

State (2026-12-25): parked. A prototype of dual-issue for test instructions gained only ~1% IPC and missed 10 ns timing ("The timing experiment"). Single-lane optimizations delivered larger speedups at 100 MHz and were adopted in [`core.md`](core.md) instead ("Points decided", 5).

## Terms

| Term | Meaning |
|---|---|
| Pair | Two consecutive instructions issued by D in the same cycle |
| Lane | Stages A, M, X, and W serving one instruction of a pair |
| Test instruction | Memory-free, non-AC-writing control/test op: `JRST Y`, `JUMPx`, `CAIx`, `TRNx`, `TLNx`, or `TDNx` with an AC operand |
| Queue | Instruction buffer between F and D in predicted fetch order |
| Over a skip | Pairing a predicted-taken skip with the instruction at `PC + 2` |

## Upper-bound pair counts

**[measured]** 2026-12-25, non-idle `make its-boot-core` trace (21M instructions, 2.59 CPI; 90% single-pass and non-serializing). Speedup column is an **[estimate]** assuming every pair saves 1 full cycle:

| Allowed pair class | Instructions in second lane | Est. CPI | Est. speedup |
|---|---|---|---|
| Second instruction is a test op | 9.9% | 2.49 | 1.04 |
| **Either instruction is a test op** | 15.8% | 2.43 | 1.065 |
| Same, plus over a skip | 20.4% | 2.38 | 1.086 |
| At least one has no memory reference | 22.6% | 2.36 | 1.096 |
| Same, plus over a skip | 28.8% | 2.30 | 1.125 |
| Same, plus two writes to even/odd ACs | 24.4% | 2.35 | 1.104 |
| Any two instructions, plus over a skip | 33.9% | 2.25 | 1.151 |

Why an instruction cannot pair (unrestricted + over-skip): first instruction jumps (19.5%), RAW dependency on first instruction (16.2%), first is multi-pass or serializing (9.9%), second is multi-pass or serializing (7.7%).

Even unrestricted 2-port dual-issue caps out around 1.15× (1.07–1.26× in [`perf-model.md`](perf-model.md), 1.07–1.14× on FORTRAN) because multi-pass stalls, cache misses, and branch mispredictions consume over half of all cycles.

## The timing experiment

**[measured]** 2026-12-25: an uncommitted RTL prototype adding 2-word fetch, a 4-instruction fetch queue, and a second lane for trailing test instructions passed random co-simulation and ITS boot, then was routed at 10 ns in Vivado:

| Variant | CPI | Setup slack at 10 ns | LUTs |
|---|---|---|---|
| Single-lane baseline (with BTB + return table) | 2.590 | +0.15 ns | 11,100 |
| 2-word fetch + queue, single lane | 2.600 | −0.19 ns | 11,900 |
| Same + test-instruction second lane | 2.570 | −0.09 ns | 12,100 |

- **Missed 100 MHz timing.** First bottleneck was BTB-to-next-address (10-bit tag); cutting tags to 6 bits shifted the bottleneck to snooping stores against every entry in the fetch queue and both lanes.
- **Minimal real speedup (~0.8%).** Although 9.0% of instructions issued in the second lane, each saved only ~1/3 cycle rather than 1 cycle because following instructions still stalled on fetch bandwidth, shared data dependencies, or mispredicted fetches.

Comparison with `ks10-perf` **[estimate]** (optimistic because it omits fetch-word bottlenecks):

| Speedup vs single-lane | Boot | MIDAS | MacLisp | FORTRAN (4 programs) |
|---|---|---|---|---|
| Trailing test instruction | 1.04 | 1.03 | 1.02 | 1.00–1.01 |
| Either test instruction + over skip | 1.10 | 1.06 | 1.05 | 1.01–1.02 |
| Any two, 1 memory port + over skip | 1.16 | 1.09 | 1.10 | 1.03–1.07 |
| Any two, 2 memory ports + over skip | 1.19 | 1.12 | 1.12 | 1.05–1.09 |
| Single-lane with M-stage `MOVE` address bypass | 1.02 | 1.05 | 1.06 | 1.00–1.03 |

## Hardware cost of a second lane

The single-lane core uses ~20% of LUTs and <33% of BRAM, so area is not the bottleneck; timing is (+0.1–0.2 ns slack at 100 MHz, 65%–85% wire delay):

| Hardware addition | Test-op lane | Memory-free lane | Unrestricted lane |
|---|---|---|---|
| 2-word banked I-cache/BTB + fetch queue | Yes | Yes | Yes |
| Second decoder + inter-lane AC hazard check | Small | Yes | Yes |
| Extra AC read-port copies (currently 4) | +1 | +2 | +3 |
| Second AC write port | No | Yes | Yes |
| Extra X/W bypass mux inputs | None | +1 | +2 |
| Second TLB + D-cache read port | No | No | Yes |
| Dual retirement record (already supported) | Yes | Yes | Yes |

**Fetch and queue design notes:** banking the I-cache copy and BTB into even/odd halves fetches `PC` and `PC + 1` in one cycle with no extra BRAM, and an in-order fetch queue enables pairing over predicted skips without fetching 3 words/cycle (increasing test-op pairing from 13.3% to 20.3%, or 23.1% with AC operands **[measured]**). However, queue selection before D risks adding a pipeline stage (+0.05 CPI on mispredictions). For exception ordering, only lane 0 takes interrupts/traps/PS stops, a lane 0 page fault squashes lane 1, and execution drops to 1-wide near `LIMIT`.

## Remaining single-lane headroom

After adopting single-lane optimizations (`core.md`, bringing ITS boot/MIDAS down to **2.21 CPI** **[measured]** 2026-12-25), the main remaining stall causes are:

| Cause | CPI |
|---|---|
| Instruction and data cache misses | 0.28 |
| Byte instructions (`ILDB`, `LDB`, `IDPB`, `DPB`, `IBP`) | 0.12 |
| `BLT` (74% in transfers >256 words; write-port bandwidth caps speedup to 2.18 CPI) | 0.12 |
| `XCT` | 0.08 |
| BTB misses | 0.16 |

Doubling the cache to 32 Ki words cut CPI by 4% but failed 10 ns timing (−0.38 ns slack).

## Points decided

Decided on 2026-12-25:

1. **Test-instruction lane first** (if dual-issue resumes): captures roughly half the gain without widening AC write ports or bypass muxes.
2. **Order before parking:** timing prototype first, then single-lane `XCT`/byte improvements.
3. **Skip pairing** deferred behind simple pairing.
4. **100 MHz clock constraint:** any dual-issue design that lowers Fmax must gain more IPC than it loses in clock rate.
5. **Dual-issue parked.** Because the test-op lane gained only ~1% and missed 10 ns while single-lane M-to-D forwarding (+2.4%) and A-stage address forwarding (+5%) delivered far more at 100 MHz ([`core.md`](core.md)), further dual-issue work is on hold. Resuming would require evaluating a full memory-free second lane (3%–16% modeled **[estimate]**).
