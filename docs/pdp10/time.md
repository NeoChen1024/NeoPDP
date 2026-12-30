# Global time

This document defines the unified nanosecond and 4.1 MHz MSEC counter time base used by `ks10-core-uop`, `ks10-machine`, `neoks10`, and `ks10-csl`. It provides a 64-bit nanosecond clock (`time_ns`) synchronized with the KS10's 12-bit 4.1 MHz MSEC counter and its 1 ms tick.

`ks10-core-soft` and the pipelined PL core have no microcycles and instead use instruction-count timing on the PS ("The software processor"; [`core.md`](core.md), "PS integration"). The retired microcode PL core in [`archive/ucode-core`](../../archive/ucode-core/README.md) previously implemented these hardware counters in `ks10_time.sv`.

## Why this time base exists

Counting only instructions caused four problems for `ks10-core-uop`:

- Device events and the 1 ms timer fired only at instruction boundaries.
- DEC diagnostic `DSKDA` expects a 1 ms timer interrupt to fire *inside* an octal `2001`-word `BLT`, failing unless switch `INHBLT` is set **[measured]** (2026-11-29, `emu/pdp10/ks10-core-uop/tests/diag.rs`; [`verification.md`](verification.md), "DEC diagnostics on the DEC microcode").
- Device manuals express baud rates, seek times, and transfer delays in real time (nanoseconds), not instructions.
- Real KS10 hardware ticks every `999.024 µs` rather than `1,000 µs`, so ticking every 1 ms runs guest time 0.0976% (~84 s/day) slow (`ks10-core-soft` retains the 1 ms tick; see "The software processor").

## Facts of the KS10

- The MSEC counter on DPMC is a 12-bit counter clocked at 4.1 MHz **[manual]** (M8621-0-DPMC, E181, E189, E180; [`data-path.md`](data-path.md), "DBus and DBM", input 2).
- The KS10 time base increments at exactly 4.1 MHz, with bits above the low 12 measuring "(almost) milliseconds" **[its]** (`ksdefs.194`, `RDTIM`). Carry occurs every 4,096 counts (`4096 / 4.1 MHz = 999.024 µs`).
- On each tick, microcode adds `2^12` to the workspace time base **[microcode]** (`inout.50`, `TOCK`), and `RDTIME` adds the upper 10 bits of the 12-bit counter (`DBM` input 2).

## Design

### Two counters, one event

Time advances in lockstep on every timing event (each microcycle in device time, or host clock intervals in wall-clock mode) by adding exact rational increments to both counters:

| Counter | State | Increment per event |
|---|---|---|
| `time_ns` | 64-bit ns + 16-bit remainder | `Q + R/D` ns (`Q` 20 bits, `D` 16 bits, `R < D`) |
| MSEC counter | 12-bit count + 30-bit remainder | `A + B/M` counts of 4.1 MHz (`A` 12 bits, `M = 10,000 × D`, `B < M`) |

- On each event, add the integer part and numerator; if the remainder reaches the denominator, propagate a carry and subtract the denominator. Neither counter ever drifts beyond one LSB.
- Because one 4.1 MHz count equals `10,000 / 41` ns, `A + B/M = 41 × (Q × D + R) / (10,000 × D)`, derived directly from `Q`, `R`, and `D`.
- Carry out of the 12-bit MSEC counter generates the 1 ms tick, keeping tick and counter strictly in phase so `RDTIME` is monotonic and never steps backward.
- Requiring at most one tick per event (`A + 1 ≤ 4096`) bounds `Q + R/D ≤ 999,024` ns. `2^64` ns spans ~584 years.

Examples:

| Mode | `time_ns` increment | MSEC increment |
|---|---|---|
| Device time, `ucycle_ns = 40` | `40` | `1640 / 10,000` |
| Device time, `ucycle_ns = 250` | `250` | `1 + 250 / 10,000` |
| Device time, `ucycle_ns = 10/3` | `3 + 1/3` | `410 / 30,000` |
| 100 MHz clock | `10` | `410 / 10,000` |
| 150 MHz clock | `6 + 2/3` | `820 / 30,000` |

### Device time and the wall clock

| Mode | Event source | Deterministic |
|---|---|---|
| Device time (tests, `--record`, `--replay`, `--pace fast` / `realtime`) | Each microcycle (`T` field and memory waits excluded) | Yes |
| Wall clock (`--pace normal`) | Host wall clock | No |

`ucycle_ns` accepts any fraction `Q + R/D` ns with `D ≤ 65,535` (from `1/65,535` ns to `999,024` ns). The default is `40` ns (chosen to approximate the ~42.6 ns/microcycle measured on the archived microcode core; smaller values yield a faster guest clock).

### Who reads the counters

- **1 ms APR timer:** fires in the exact microcycle where the MSEC counter carries, latching into `DPMC E1` at microcycle end after `E3 ← E1` and `CLR 1 MSEC` ([`data-path.md`](data-path.md), "1 ms timer"), so a tick coinciding with `SPEC/CLRCLK` stays pending and ticks can arrive mid-`BLT`.
- **`DBM` input 2:** reads bits 24–33 of the MSEC counter.
- **Devices and 8080 console:** scheduled in `time_ns` and serviced at the first instruction boundary (`SPEC/NICOND`) at or after their deadline, keeping DMA and device interrupts at instruction boundaries.

### DSKDA

`DSKDA` waits for a 1 ms tick, enables the timer interrupt, and expects the next tick during a `2001`-word (octal) `BLT` taking 6,166 microcycles **[measured]** (2026-12-01, V117 at 40 ns, `BLT` at `034273`). Passing requires `ucycle_ns` above the threshold where the `BLT` exceeds `999,024` ns.

**[measured]** 2026-11-30, `DSKDA` on V117 with switches = 0 (`emu/pdp10/ks10-core-uop/tests/diag.rs`, `dskda_limit_of_ucycle_ns`):

| `ucycle_ns` | Result |
|---|---|
| 40, 150, 155, 159 ns | Fails: `INTERRUPT DID NOT OCCUR DURING BLT` |
| 160–170 ns | Passes (`END PASS 1.` in 122.4M–122.6M instructions) |
| 250 ns | Passes (`END PASS 1.` in 124.6M instructions) |

- The threshold falls between 159 ns and 160 ns (slightly below `999,024 / 6166 = 162.0` ns because instructions between the first tick and `BLT` also accrue time **[estimate]**).
- Default `DSKDA` runs at 40 ns keep switch `INHBLT`, while `dskda_all_switches_0_at_250_ns` tests switches = 0 at 250 ns (failing on an instruction-count time base).
- Mid-instruction tick delivery is independently verified by `ks10-core-uop` unit tests `the_carry_of_the_msec_counter_is_the_tick` and `a_tick_in_a_clrclk_word_stays_pending`.
- `DSKEC` at 40 ns also hits the page-fault tick path (`SKIP/-1 MS`, `PFTICK`, `CLRCLK`, `TOCK`) **[measured]** (2026-11-30, `dskec_takes_the_tick_in_a_page_fail`: 3, 3, and 2 hits on V117, V123, V130).

### Units of the constants

- `ks10-core-uop` uses `ucycle_ns` (`--ucycle-ns`, `[machine] ucycle_ns`, and recording event `UcycleNs`). `ks10-core-soft` and the PL core use `--mips` / `[machine] instructions_per_ms` and recording event `rate`.
- All `ks10-machine` device and CTY delays (`OUTPUT_DELAY`, `INPUT_GAP`, RH11, TM03, CH11, IMP) are in nanoseconds (derived from earlier instruction-count estimates at 1,000 ns/instruction, [`unknowns.md`](unknowns.md)); DZ11 derives character timing from line baud settings.
- Timestamps wrap modulo `2^64` ns (`Io::shift_time` and `Console::shift_time` clamp when rebasing checkpoints).

### Records and checkpoints

- `ks10-core-uop` recordings start with `UcycleNs` and reject recordings missing it. Input timestamps and script waits (`ITS_BUILD_WAIT`, `QUIET`) remain in instruction counts for all processors.
- Checkpoints store instruction count, `time_ns`, MSEC counter, remainders, increments, and `per_ms` (for `ks10-core-soft`), plus `ks10-core-uop`'s page table and 1 ms flag latch ([`checkpoint.md`](checkpoint.md), decision 4). Loading a `ks10-core-soft` checkpoint whose rate does not evenly divide `1,000,000` ns rounds time slightly on `ks10-core-uop`.

### The software processor

Because `ks10-core-soft` (and the pipelined PL core) has no microcycles, it retains instruction-count timing with `--mips` ([`emulator.md`](emulator.md), decision 29; [`core.md`](core.md), "PS integration"). Each instruction advances device time by 1,000 ns for `ks10-machine` delays, and the 1 ms timer ticks once per millisecond of that time base (0.0976% slower than real KS10 hardware).

## Open questions

1. Whether mid-instruction DMA is ever needed (real KS10 hardware allows DMA mid-instruction, while `ks10-core-uop` runs devices at instruction boundaries; no test currently requires it).

## Points decided

Design decisions of 2026-11-30:

1. In device time, each microcycle adds rational `ucycle_ns` (default 40 ns), ignoring the `T` field and memory waits (`--mips` remains for `ks10-core-soft`).
2. Wall-clock mode runs uncapped for daily use.
3. Use paired exact-remainder counters (`time_ns` and 12-bit 4.1 MHz MSEC counter) whose carry drives the 1 ms tick, preventing both the 0.0976% drift and ~976 ns `RDTIME` backward jumps **[measured]** (2026-11-30) as well as binary-fraction drift at non-integer periods (for example, 195 ppm with 8-bit fractions at 150 MHz).
4. Express `ks10-machine` device delays in nanoseconds (mapped at 1,000 ns/instruction on `ks10-core-soft` to preserve existing runs).
5. Keep `INHBLT` on default 40 ns `DSKDA` runs and verify switches = 0 at 250 ns as a regression test.
