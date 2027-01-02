# The pipelined core

The NeoKS10 PL core is a custom 6-stage in-order pipelined PDP-10 (`F D A M X W`) running at 100 MHz on the PYNQ-Z2. It conforms to Levels A and B of [`conformance.md`](conformance.md), uses `ks10-core-soft` as its architectural reference at every instruction, and runs ITS with devices on the PS. See [`perf-model.md`](perf-model.md) for the pre-build CPI study and [`dual-issue.md`](dual-issue.md) for the parked dual-issue study.

## Architectural constraints

| Decision of [`architecture.md`](architecture.md) | Effect on the core |
|---|---|
| 2: fastest KS10, no timing replica | No instruction replicates KS10 microcycle timing |
| 3: custom pipelined core | No microcode execution |
| 4: ITS first, TOPS-10/TOPS-20 possible | ITS-specific logic isolated ("The boundary for the DEC systems") |
| 5: rare instructions fall back to PS | Clean stop before unsupported opcodes ("PS integration") |
| 6: `ks10-core-soft` is the reference | Lockstep instruction-record verification ("The comparison") |

## What is built

`rtl/pdp10/core/` implements the 6-stage pipeline with bypasses, BTB and return-target prediction, hardware single- and double-precision floating point, ITS paging with generation-based TLB invalidation, dual-copy write-through caches, AXI memory bridge, PS register interface, and HDMI front-panel tap.

**Supported instructions in hardware (with indirect addressing):**

- Moves, halfwords, Booleans, tests, compares, skips, and loop counters (`200`–`217`, `250`, `252`, `253`, `300`–`677`);
- Integer arithmetic (`ADD`, `SUB`, `IMUL`, `MUL`, `IDIV`, `DIV`: `220`–`237`, `270`–`277`);
- Shifts including `CIRC` and `JFFO` (`240`–`247`);
- Double-word ops (`DADD`, `DSUB`, `DMOVE`, `DMOVN`, `DMOVEM`, `DMOVNM`);
- Byte instructions (`IBP`, `ILDB`, `LDB`, `IDPB`, `DPB`);
- Stack instructions (`ADJSP`, `PUSHJ`, `PUSH`, `POP`, `POPJ`);
- Floating point (`FAD`, `FSB`, `FMP`, `FDV` modes; `DFAD`, `DFSB`, `DFMP`, `DFDV`, `FSC`, `FIX`, `FIXR`, `FLTR`);
- `BLT`, `XCT`, `JSR`, `JSP`, `JSA`, `JRA`, `JFCL`, and `JRST` variants except `HALT` and `XPCW`;
- `LUUO`, `MUUO`, `XCTR`, `XCTRI`, `UMOVE`, `UMOVEM`;
- Executive ops (`WRAPR`, `WRPI`, `RDPI`, APR/PI tests, `RDUBR`, `WRUBR`, `RDEBR`, `WREBR`, `CLRPT`, `CLRCSH`, `RDPCST`, `WRPCST`, `LDBR`, `SDBR`, `SPM`, `LPMR`);
- ITS I/O instructions (`710`–`725` except `BLTBU`/`BLTUB`) on the registers that have a shadow word ("The registers of the devices");
- ITS page-table refills, non-vectored `JSR` interrupts, and overflow traps.

**PS fallback cases** (core drains the pipeline and stops before the instruction so `ks10-core-soft` executes it; under `XCT`/`XCTR`, the core stops before the `XCT`):

- `EXTEND`, `ADJBP`, `DMUL`, `DDIV`, `BLTBU`, `BLTUB`, `HALT`, `XPCW`;
- I/O instructions on all other addresses, such as the memory status register and missing devices;
- `APRID`, `RDAPR`, timer/interval/halt-status-block instructions (`RDTIM`, `WRINT`, `RDHSB`, etc.);
- Page faults, one-proceed traps, vectored interrupts, non-`JSR` interrupts, and ECC errors;
- Rare executive edge cases (`JRSTF` enabling one-proceed, `WRAPR` interrupting the 8080, `WRPI` with reserved bits, unmapped process table, multi-pass trap instructions).

| File | Contents |
|---|---|
| `pdp10_pkg.sv` | Shared types: decoded pass and instruction record |
| `pdp10_decode.sv` | Multi-pass decoder (`E` usage generated from `spec/pdp10/instructions.toml` via `rtl/pdp10/gen/pdp10_ops_pkg.sv`) |
| `pdp10_alu.sv` | Stage X ALU, shifts, skips, and jumps |
| `pdp10_long.sv` | Multi-cycle integer unit (`IMUL`, `MUL`, `IDIV`, `DIV`, `ASHC`, `CIRC`) |
| `pdp10_float.sv` | Single- and double-precision floating-point unit |
| `pdp10_divide.sv` | Radix-4 divider shared by `pdp10_long` and `pdp10_float` |
| `pdp10_page.sv` | ITS TLB and hardware page-table walker |
| `pdp10_sys.sv` | ITS executive state: process tables, AC blocks, DBRs, APR, and PI |
| `pdp10_core.sv` | 6-stage pipeline, hazard control, multi-pass sequencer, AC file, and predictors |
| `pdp10_mem.sv` | Memory bridge: dual-copy cache, 16-word write queue, line fill, ECC, and AXI master |
| `pdp10_ram.sv` | Single cache block RAM wrapper |
| `pdp10_cpu.sv` | Core + memory bridge |
| `pdp10_regs.sv` | PS register block (`spec/pdp10/regmap.toml`, `Block core`) |
| `pdp10_cells.sv` | I/O address and byte of an I/O instruction to the number of a shadow word |
| `rtl/common/unibus/unibus_cells.sv` | Shadow words of the device registers and the queue of accesses, shared with NeoKB11 |
| `rtl/common/pl/` | AXI slave (`pl_port.sv`), start and stop of a run (`pl_link.sv`), trace ring and clock counter (`pl_trace.sv`), shared with NeoKB11 |
| `pdp10_panel.sv` | Front-panel lamp signal tap |
| `pdp10_pl.sv` | Core + registers + panel (simulation and board wrapper) |
| `pdp10_top.sv` | PYNQ-Z2 top-level with PS7 and HDMI panel |

## Pipeline stages

An instruction stalls in D for data or structural hazards. Past D, only a cache miss, TLB refill, or full write queue stalls the pipeline.

| Stage | Function |
|---|---|
| F | Read I-cache copy and BTB; select cache way |
| D | Decode, read ACs, check hazards, compute direct jump targets (`Y`), read return-target table |
| A | Compute `Y + XR`, detect AC addresses (`< 20` octal), look up data TLB |
| M | Read D-cache copy; select cache way; forward early indirect/byte/XCT words to D |
| X | Execute ALU/branch/skip, verify branch predictions, wait on I/O bus cycles |
| W | Commit AC, flags, and memory store; trigger branch misprediction redirects |

Only W modifies architectural state, and an instruction reaches W only if it has no page fault, trap, or interrupt. All exceptions therefore occur cleanly at instruction boundaries.

**AC register file.** Eight blocks of 16 words in distributed LUT RAM, replicated across three read ports (index register, `AC`, and `E`-as-AC) with one write port. Instructions writing two ACs take two cycles in W. Current block selection comes from `pdp10_sys`; `XCTR` selects the previous AC block when required.

## The passes

Multi-operand or multi-result instructions stay in D and emit sequential passes through `A M X W`. Each pass performs at most one memory access, one `E` write, and one `AC` write.

| Instruction class | Passes |
|---|---|
| Moves, halfwords, Booleans, tests, compares, skips, `ADD`, `SUB`, jumps, `POPJ`, `IBP` | 1 |
| Indirect word, `XCT`, `XCTR` | +1 per level (D waits for word from M) |
| `PUSHJ` | 1 (2 with index register) |
| `PUSH`, `POP` | 2 (read, then write + AC update) |
| `ILDB`, `LDB`, `IDPB`, `DPB` | 2 (pointer read/increment, then byte access) |
| `BLT` | 2 setup + 2 per word (or 1 per word when source = destination − 1) |
| `DMOVE`, `DMOVN`, `DADD`, `DSUB` | 4 (two reads, two AC writes) |
| `DMOVEM`, `DMOVNM` | 2 (`E+1`, then `E`) |
| `ROTC`, `LSHC` | 3 (rotate/shift high word, then two AC writes) |
| `IMUL`, `MUL`, `IDIV`, `DIV`, `ASHC`, `CIRC` | 1–2 operand passes, stall for `pdp10_long`, then 1–2 result passes |
| `JRA` | 2 (D waits for AC) |
| Floating point | 1–2 operand passes, stall for `pdp10_float`, then 1–2 result passes |
| `MUUO` | 4 (store 3 words to UPT, fetch new PC word) |
| `LUUO` | 3 (compute `E`, store to `40`, fetch instruction at `41`) |
| Interrupt | Fetch EPT instruction, then execute its `JSR` passes |
| `XJRSTF`, `XJEN` | 2 |
| `SPM`, `LPMR` | 3 |

- **No write before the last read.** Ensures page faults leave clean state, except for the two KS10 architectural exceptions: byte instructions update the pointer with `FPD` set, and `BLT` updates the AC before failing (`DMOVEM`/`DMOVNM` write `E+1` before `E`, matching `ks10-core-soft`).
- **Old AC reads.** Multi-pass double-word and double-shift ops wait until both source ACs are committed to the AC file and read them before the first pass writes back.
- **Flags** forward from W to X with zero latency.
- **Multi-cycle integer unit (`pdp10_long.sv`).** Uses a 6-DSP-block multiplier (4 cycles), a radix-4 divider (`pdp10_divide.sv`, 2 bits/cycle with 6-bit zero skipping), and 1-bit/cycle `ASHC`/`CIRC`.
- **Unbounded loops.** `run = 0` stops cleanly even inside infinite indirect or `XCT` chains; interrupts also break infinite indirect/byte-pointer chains.

## The floating point unit

`pdp10_float.sv` executes both single- and double-precision operations on one unified 124-bit fractional datapath (treating single precision as double with low word 0), preserving exact two's-complement arithmetic through rounding without converting to sign-magnitude. Unrounded negative truncation and unnormalized operands follow `ks10-core-soft` rather than KS10 register artifacts ([`conformance.md`](conformance.md), "Rules for the levels").

| Step | `FAD`, `FSB`, `FSC`, `FLTR`, `FIX` | `FMP` | `FDV` |
|---|---|---|---|
| X | Exponent diff, operand swap | Exponent sum | Exponent diff |
| 1 | Alignment (0–255 bits) | Twelve 25 × 18-bit partial products | Magnitudes |
| 2 | Sum | Two partial-product sums | Quotient-fit check |
| Follow-up | 4-bit/cycle normalize, final 3 bits, round, pack | Final sum, normalize, round, pack | 14 or 32 radix-4 steps, sign, round, pack |

Measured instruction latencies (D-to-D cycles, verified in `make cosim-core`):

| Instruction | Cycles |
|---|---|
| `FAD`, `FSB`, `FSC`, `FIX`, `FIXR`, `FLTR` | 7 |
| `FMP` | 8 |
| `FDV` | 23 |
| `DFAD`, `DFSB` | 9 |
| `DFMP` | 10 |
| `DFDV` | 43 |
| `IMUL`, `MUL` | 7, 8 |
| `IDIV`, `DIV` | 15–25, 16–26 (7–8 on overflow/no-divide) |

## Waits and bypasses

The built core uses full forwarding and target prediction (form 4). Setting RTL parameters `TARGETS = 0` selects form 2 (no BTB), and `BYPASS = 0, AHEAD = 0` selects form 1 (interlock-only) for regression isolation.

**The bypass.** Instructions read ACs in D/A/M and pick up younger results along the pipeline:

| Producer | Consumer | Stall |
|---|---|---|
| End of X | Next instruction's X operands; D address adder | 0 cycles (operand), 2 cycles (address) |
| End of A (right-half loop/stack count) | Next instruction's D address adder | 0 cycles |
| W AC write | D, A, and M | 0 cycles |
| W memory store | M load to the same address | 0 cycles |

- **A-stage address forwarding.** `AOBJN`, `AOJx`, `SOJx`, `PUSH`, `POP`, `PUSHJ`, and `POPJ` update an index or stack pointer by ±1 in its right half. Stage A forwards that updated right half directly to the next instruction's address adder with zero stall (unless a preceding skip can squash the count).
- **Optimistic indexed stores.** An indexed store rarely targets an AC (`< 20` octal), so D does not stall address calculations behind it; M compares the store's `E` against the next address AC and replays younger instructions on a match.
- **M-to-D early word forwarding.** Indirect words, `XCT` targets, and byte pointers bypass from the end of M directly into D (reducing multi-pass latency from 4 cycles to 3 cycles, except on cache miss, X-stage producer, `XCTR`, or process-table reads). For `ILDB`/`IDPB` pointer overflow to the next word, stage A increments the address by 1.
- **W-only results.** Store data, low words of products/doubles, and memory-mapped AC writes complete only in W, stalling a dependent consumer by 1 cycle in M.

## Branch prediction and self-modifying code

**Branch target buffer (BTB).** A 1,024-entry direct-mapped BTB in one block RAM (2-bit counter, 10-bit tag, 9-bit in-page target offset) indexes by physical fetch address, independent of page tables or processor mode.

- **BTB hit (predicted taken):** fetches the in-page target on the next cycle with zero bubbles.
- **BTB miss:** fetches `PC + 1` sequentially. Direct jumps to `Y` (unindexed) redirect from D (1-cycle bubble); `POPJ` redirects from D via the return table (2–3 cycles); other jumps stall until resolved.
- **Misprediction:** X verifies every predicted next PC (including when overwritten code is no longer a branch) and updates the BTB. W issues the flush and redirect (6 cycles, or 7 across a page boundary), removing the X-to-I-cache-address critical path. On an unpredicted taken skip whose fall-through instruction is a single-pass op in M, only that instruction squashes (2 cycles to `PC + 2`).
- Instructions fetched from the ACs (`< 20` octal) never allocate in the BTB.

**Return-address table (`POPJ`).** Rather than a push/pop stack (which desynchronizes when PDP-10 code adjusts `SP` directly to drop frames), a 16-entry table indexed by the low 4 bits of the stack pointer records return addresses written by `PUSHJ` and incremented by `AOS` (86% accuracy vs 60% for a counter stack on ITS boot/MIDAS **[measured]**). W writes the table in program order so mispredictions never corrupt it; D reads it using the `POPJ` AC's low bits, and X validates against the word popped from memory.

**Self-modifying code (Level A).** Fetch tracks both virtual and physical PC (staying within a 512-word page without re-reading the TLB). W compares every memory store address against instructions in F and D (and every AC write when PC `< 20` octal), flushing and restarting younger instructions on any match.

## Paging and executive state

**TLB and generation-based invalidation (`pdp10_page.sv`).** Two identical 512-entry TLBs in distributed RAM serve stage A and instruction fetch. Each entry holds `user`, `writeable`, an 11-bit physical page number, and a 6-bit generation tag (`epoch`).

- **Dirty-tracked clears.** ITS frequently executes `WRUBR` and `LPMR` without modifying page tables. The core tracks whether executive or user page tables changed (via `LDBR`/`LPMR` pointer change, store to a page-table word, or PS invalidation) and increments a mode's 6-bit generation only when its table actually changed (flushing all 512 entries only when the 6-bit tag wraps, averaging 8 cycles/wrap). This eliminates 94% of ITS TLB refills while remaining architecturally exact.
- **Hardware refill.** On a TLB miss in A, the instruction pauses in M; fetch misses pause in D until no trap or interrupt precedes them. Refills run non-speculatively after older instructions drain (ensuring exact refill order vs `ks10-core-soft`), reading the ITS page-table word through the D-cache, loading two entries, and writing back only if the age bit was 1. A refill takes 5 cycles plus cache read time.

**Serializing instructions.** Instructions modifying processor mode, AC block, paging pointers, or PI/APR enables (`pdp10_sys.sv`) flush and restart fetch after W (6-cycle penalty), avoiding forwarding complexity for system state. Read-only executive instructions do not serialize. `XCTR` and `UMOVE`/`UMOVEM` do not serialize; each pass carries its own context bit (`current` vs `previous` mode and AC block), and W prevents previous-block AC writes from forwarding to current-block readers.

**Traps, interrupts, and page faults.** Checked at instruction boundaries in `ks10-core-soft` priority order: (1) page fault in F/A/M aborts in W and stops for the PS (`BLT` writes its failing address pair into the AC first); (2) trap flags and one-proceed; (3) pending interrupts. `MUUO`, `LUUO`, overflow traps, and non-vectored `JSR` interrupts run as multi-pass sequences in D. Interrupts never split `BLT` because device requests only update at PS stops.

## Memory bridge

`rtl/pdp10/core/pdp10_mem.sv` connects the core (`pdp10_cpu.sv`) to PS DDR3 over AXI HP0:

- **Dual-copy 16 Ki-word cache.** Fetch and data each read a dedicated 16 Ki-word, 2-way, 8-word-line write-through cache (no write-allocate, 18 RAMB36 per copy). Stores and refills update both copies identically so fetch and data never contend.
- **Registered miss detection.** Tag comparison completes at the end of F/M and registers into D/X before stalling, keeping cache tags off the global stall critical path.
- **16-word write queue and read ordering.** Stores check cache tags in M, update both cache copies on a hit in W, and always push to the 16-word write queue (stalling W only if full). On a miss, the bridge re-checks tags, waits until older stores drain and all AXI write responses arrive, and then issues a critical-word-first 8-word burst. Bypassing each arriving beat directly to the core hides burst tail latency; replacement chooses an empty way or non-MRU way.
- **ECC.** The write queue appends 7 KS10 check bits (`spec/pdp10/ecc.toml`, [`memory-word.md`](memory-word.md)). Refills verify check bits on every beat; any check-bit mismatch or AXI error marks the line invalid and stops the core so `ks10-core-soft` handles the error and updates the memory status register. While guest force-check-bits or `ECC OFF` are set, `ks10-core-soft` executes all instructions.
- **PS cache invalidation.** While the core is stopped and the bridge is idle, the PS sends a base line and line count (`clr_a`, `clr_n`); the bridge invalidates each line in 2 cycles (1,024 lines invalidates the full cache).
- **Formal proof (`make formal MODULE=pdp10_mem`).** Unbounded proof on a 2-set cache verifies that no read issues before all prior writes receive AXI responses and every store issues once in order with valid check bits; 20-cycle bounded proof verifies every read returns the latest stored word.

## PS integration

`emu/pdp10/ks10-core-pl` wraps `ks10-core-soft`'s `Machine` (devices, 8080 console, timer, instruction count) and drives the PL over `spec/pdp10/regmap.toml` (`Block core`, [`regmap.md`](regmap.md)). The protocol is that of NeoKB11 ([`../pdp11/core.md`](../pdp11/core.md), "The core and the PS"): one command `RUN` with the limit and the interrupt requests, `STOP` at any time, and no wait of the core for the PS within a run. Both drivers use `plio::core` for the run, and both cores the same RTL modules for the handshake, the register port, and the device registers.

**Why a run ended (`STATUS.STATE`):**

| State | Cause | PS action |
|---|---|---|
| `INSTRUCTION` | Unsupported opcode, I/O address without a shadow word, page fault, or ECC error | Sync dirty state, execute one instruction on `ks10-core-soft`, write changes back |
| `INTERRUPT` | Interrupt of a device before the next instruction | The same: `ks10-core-soft` takes the vector from the device |
| `END` | Reached `LIMIT` (next device event), `STOP` from the PS, or a device access with a stop mark | Give the devices their accesses, and service 8080, timer, and due device events |

- **Deterministic timing.** Time lives on the PS. The PS sets `LIMIT` to the next device event's instruction count (under `--pace fast`, 1 ms ticks occur every `--mips` × 1,000 instructions, default 25 MIPS; under `--pace normal`, ticks follow the host wall clock). Device requests stay the same for a run: an access that can change one ends the run, and the next `RUN` brings the new requests. So identical recordings replay bit-for-bit between `--cpu pl` and `--cpu soft`.
- **Minimal state sync.** Dirty bits per AC block and executive state let the PS transfer only modified registers. `ks10-core-soft` executes directly whenever breakpoints, watchpoints, one-proceed, force-check-bits, or `ECC OFF` are active. An instruction can be endless (an indirect address that points to itself). After 200 ms without a retired instruction, or if the host asks for a stop first, the driver sends `STOP`, and `ks10-core-soft` does the next step so that guest time goes on.
- **Fast disk DMA and idle detection.** Bulk disk transfers write full 64-bit words with table-computed check bits when no ECC errors exist (avoiding halfword uncached RMW cycles). After detecting the ITS idle loop, the driver caps the first resume burst at 256 instructions and doubles it on successive resumes so `--pace fast` catches re-entry promptly.
- **Host events.** The thread that brings a key or a network frame sets a flag, and the driver sends `STOP` when it sees this flag between two reads of `STATUS`. The input gets the instruction count at which the core stopped, so a record stays exact.
- **Register block (`regmap.md`).** Includes ID/version, command/status, the queue of device accesses, the shadow words (`CELLS`), the processor state array, cache line invalidation (`FORGET`), DDR base/size, a 512-entry last-PC trace ring, a cycle counter, and front-panel registers (`PANEL`, `PANEL_MIPS`, `PANEL_LAMPS`). GP0 MMIO latency is 150 ns per read and 120 ns per write **[measured]** ([`data/gp0-latency.csv`](data/gp0-latency.csv)).

**The registers of the devices.** `unibus_cells.sv` has a shadow word of 16 bits and four marks for each register in the top 8 KiB of the two Unibus adapters (1 and 3), 8,192 words in total. [`../pdp11/core.md`](../pdp11/core.md) ("The registers of the devices") describes the marks: an access either has its result at once, goes into a 16-entry queue for the PS with or without a stop after the instruction, or is an instruction for the PS. The same crate (`unibus-devices`) decides the marks for both machines, from `quiet` and `early` in `spec/pdp10/devices.toml` and `spec/common/unibus.toml`.

- **Numbers of the words.** The Unibus has an address for each byte, but the adapter's own registers (763000–763177) have one for each word. `pdp10_cells.sv` packs both into one index; the description of `CELLS` in `regmap.toml` defines it.
- **18-bit writes.** The page RAM of an adapter takes 18 bits of the AC, so the queue has words of 18 bits. Its words have only `POST`: a write goes into the queue, and a read is an instruction for the PS.
- **Mix of ITS.** **[measured]** 2027-01-02, counted in `ks10-core-soft`: of 58,003 I/O instructions of a boot, login, and MIDAS, 84.5% need no stop, 15.5% end the run after the instruction, and one is for the PS. With a TCP session and terminal lines, 28% of 14,980 end the run.
- **Tests.** `ks10-machine`'s `cells` test checks the marks with random device work, and `ks10-core-pl`'s `small` runs random I/O programs with transfers, interrupts, input, and stops at random times on both the PL model and `ks10-core-soft`.

## The comparison

- **Verilator lockstep (`make cosim-core`, `make diag-core`, `make its-boot-core`).** The core emits a per-pass retirement record (PC, mode, instruction word, written ACs, flags, next PC, memory writes, exceptions); `ks10-cosim` steps `ks10-core-soft` in lockstep, validating state, I/O bus cycles, and partial-stop recovery across three configs (full cache, 64-word cache, form 1), random AXI latency, injected ECC errors, and a hand-checked cycle-count table. `make its-boot-core` verifies ITS boot, login, and MIDAS assembly of STINK across 8 parallel segments.
- **PS driver co-simulation (`make cosim-pl`, `make its-boot-pl`).** Exercises `ks10-core-pl` and `pdp10_regs.sv` and the modules under it (proved with `make formal`, modules `pdp10_regs`, `pl_link`, and `unibus_cells`) over the Verilator model against `ks10-core-soft`, checking state equivalence and `--cpu pl` → `--cpu soft` replay.
- **Board verification.** `neoks10 run --cpu pl --pace fast --record FILE --stats` produces a state/memory hash that replays identically on `--cpu soft`. `KS10_PL_MODEL=board` runs `ks10-core-pl`'s `small` and `its_boot` tests directly on the PYNQ-Z2.
- **Implementation-defined cases.** `impldef.md` still lists `open` for 14 pipelined cases; in all of them, the core matches `ks10-core-soft` so co-simulation requires no masks.

## The boundary for the DEC systems

ITS-specific features are isolated behind module interfaces so TOPS-10/TOPS-20 support stays feasible without changing the pipeline:

| Interface | ITS (built) | DEC systems (future) |
|---|---|---|
| Page-table refill (`pdp10_page.sv`) | `DBR1`–`DBR4`, two halfwords per word | TOPS-10 / TOPS-20 page tables |
| Page-fail word | ITS format | DEC microcode format |
| Process-table events (`pdp10_sys.sv`) | ITS EPT/UPT offsets | DEC EPT/UPT offsets |
| Internal I/O (`701`–`702`) | `LDBR`, `SDBR`, `LPMR`, `SPM`, etc. | DEC `701`–`702` ops |
| Context override | `XCTR` and one-proceed | `PXCT`, no one-proceed |

The TLB entry layout reserves bits for both formats, no other module references ITS names, and `ks10-core-uop` with DEC microcode serves as the reference for a future DEC mode.

## The timing experiment

Before building the core, a standalone routing harness (`archive/core-path/`, Vivado 2025.2.1 on `xc7z020clg400-1`, **[measured]** 2026-12-25) compared 5-, 6-, and 7-stage shapes:

| Shape | Minimum period (8 ns target) | Setup slack at 10 ns | Estimated ns/insn (boot, MIDAS) |
|---|---|---|---|
| 5 stages (`F D M X W`) | 10.8 ns | −0.88 ns | 22.6 ns, 22.1 ns |
| **6 stages (`F D A M X W`)** | 9.2 ns | **+0.15 ns** | **19.9 ns, 19.6 ns** |
| 7 stages (`F D A T M X W`) | 8.8 ns | — | 20.5 ns, 20.4 ns |

Five stages missed 100 MHz because AC read, EA addition (with indirect/byte/stack muxing), and TLB lookup fell in one cycle; 7 stages cut period by only 5% while adding 8%–9% CPI. Six stages achieved the fastest instruction throughput and closed timing at 100 MHz.

**Built design synthesis (`make synth`).** **[measured]** 2027-01-02, Vivado 2025.2.1, complete core + memory bridge (HP0) + registers (GP0) + HDMI front panel at 10 ns, speed grade `-1`:

- **Timing:** `+0.011 ns` setup slack and `+0.049 ns` hold slack at 100 MHz (longest path: from the address in stage A to the block RAM of the data cache, 9.26 ns, 68% of it routing). Vivado stops as soon as it reaches 10 ns, so the slack is not the limit: with a target of 8 ns, a build of 2026-12-25 reached 9.13 ns.
- **Utilization:** 11,986 LUTs, 5,265 registers, 18 DSP blocks, 47 RAMB36, and 12 RAMB18 (pipeline + ACs + BTB: 3,400 LUTs; FPU: 3,300 LUTs, 12 DSPs; `pdp10_long`: 1,200 LUTs, 6 DSPs; `pdp10_sys`: 1,100 LUTs; `pdp10_page`: 1,000 LUTs; `pdp10_regs`: 730 LUTs, and 5.5 RAMB36 for the shadow words; `pdp10_mem`: 500 LUTs). The HDMI front panel has ~740 LUTs and 8 RAMB36 of this ([`front-panel.md`](../common/front-panel.md)).

## Board performance

**[measured]** on the PYNQ-Z2 at 100 MHz (`neoks10 run --cpu pl --pace fast`), 2026-12-25–26 if not stated otherwise:

| Workload | Result | Notes |
|---|---|---|
| ITS boot + login + MIDAS STINK (Verilator, board memory latencies, non-idle) | **2.21 CPI** | Down from 3.66 CPI before branch prediction, forwarding, and TLB epoch tracking |
| MacLisp sine-of-sqrt loop (322M instructions, `--mips 25`) | **2.53 CPI** / **39.5 MIPS** core (**35.4 MIPS** with PS) | Heavy FP, few jumps or TLB clears |
| ITS boot and login (`--mips 30`, commit `9995495`) | **4.73 s** | With fast word-wide disk DMA and adaptive idle-loop burst sizing |
| MUDDLE `FILE-COMPILE` of `COMBAT;MASTER` (99M instructions, `--mips 30`) | **4.10 s** (2.65 s in PL) | Disk-intensive workload |

These rows are from the earlier protocol, in which the core waited for the PS at each I/O instruction. **[measured]** 2027-01-02, both protocols on the same session (ITS boot, login, and MIDAS STINK, `--mips 30`, 26.6M–26.9M instructions outside the idle loop, mean of three runs each, commits `66eb155` and `650c6f6`):

| | Waits for the PS in X | Shadow words |
|---|---|---|
| Time outside the idle loop | 3.49 s | **2.19 s** |
| Rate with the PS | 7.6 MIPS | **12.2 MIPS** |
| Clocks for each instruction in the logic | 3.47 (2.64 without the waits) | 2.70 |
| Steps on the PS | 3,710 | 4,223 |
| Starts of the core | 33,718 | 41,497 |

The session has 57,248 I/O instructions. With the shadow words, 25,100 accesses go through the queue to a device, and 9,235 stop the core. All runs end in the same state as `ks10-core-soft`. The gain comes from I/O, so a program that only computes should keep its speed **[estimate]**.

## Design decisions

Key architectural decisions governing the current core (2026-12-25 if not stated otherwise):

- **6-stage pipeline (`F D A M X W`) at 100 MHz.** Best instruction-time product and clean `-1` timing closure ("The timing experiment").
- **Hardware single- and double-precision FPU.** Even at 1.2% FP mix (MacLisp), 10 µs PS fallbacks would add 12 CPI and cut speed 6×.
- **Match `ks10-core-soft` on all implementation-defined cases** (including saving old flags on `MOVNM` page fault) so co-simulation requires no masks.
- **16 Ki-word dual-copy write-through cache, 16-word write queue, critical-word-first fill.** A 32 Ki-word cache gained only 2%–3% while doubling BRAM and failing 10 ns timing (−0.38 ns); draining all AXI write responses before a miss costs only 0.5%–0.8% CPI while avoiding associative store-queue address comparisons.
- **PS handles ECC errors, page faults, and vectored interrupts.** They are rare, and each is a clean stop before the instruction.
- **Interrupts without a vector stay in the core** (2027-01-02). The APR and program requests of ITS use `JSR` through the process table, and need no device.
- **The PS/PL protocol of NeoKB11** (2027-01-02). The core used to wait in X for the PS at each I/O instruction (~3.0 µs average). With the shadow words, 84.5% of them need nothing from the PS before the next regular stop, at the cost of 5.5 RAMB36. The main reason is one protocol, one set of RTL modules, and one driver loop for both machines. An ITS boot with a login and MIDAS also needs 37% less time outside the idle loop ("Board performance").
- **Device requests update only at PS stops.** Preserves exact instruction-count determinism across `--cpu pl` and `--cpu soft` without hardware async interrupt injection (longest `BLT` delays interrupts by at most ~5 ms).
- **BTB with W-stage redirect and SP-indexed return table.** W-stage misprediction redirect trades 1 cycle of penalty (+2% CPI) to remove the X-to-fetch critical path; indexing returns by low stack-pointer bits survives direct `SP` manipulation and `AOS` skip-returns.
- **Single-issue over dual-issue.** Prototype dual-issue gained ~1% while failing 10 ns timing, whereas single-lane forwarding and dirty-tracked TLB clears delivered far larger speedups at 100 MHz ([`dual-issue.md`](dual-issue.md)).
