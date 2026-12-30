# The memory word, ECC and watch registers

This document describes:

- the 64-bit layout storing each 36-bit KS10 word in PS DDR3 memory;
- KS10 memory controller (MMC) ECC semantics in software (`ks10_machine::memory`) and in the PL memory bridge (`pdp10_mem.sv`);
- debug watchpoints and breakpoints.

ECC is implemented in software (`ks10_machine::memory`, with `mem inject`) and in the PL memory bridge (`rtl/pdp10/core/pdp10_mem.sv`, check-bit generation on writes and detection on refills). Debug breakpoints and watchpoints run in `ks10-core-soft` ([`emulator.md`](emulator.md), "Debug stops").

## Design decisions

1. 2026-11-28: Store KS10 ECC check bits in the spare bits of each 64-bit DDR word.
2. 2026-11-28: Implement debug watches with address comparators rather than per-word memory tag bits to reduce complexity.
3. 2026-11-28: Keep debug watches strictly operator-visible and invisible to the guest.
4. 2026-11-29: Use the real KS10 MMC ECC code ("The code") so the memory status register reports authentic hardware values.
5. 2026-11-29: Require every writer (PL, devices, console, checkpoint loader) to write valid check bits through `ks10_machine::memory`, so uninitialized check bits never exist and no scrub pass is needed.
6. 2026-11-29: Model full KS10 MMC ECC semantics (status register, error injection, traps) in software so co-simulation validates memory-error handling end to end.

## The DDR controller of the PS has no ECC on this board

- The Zynq-7000 DDR controller supports hardware ECC only with 26 data lines (16 data + 10 check bits) **[manual]** (UG585 v1.7, 10.8, page 310).
- The PYNQ-Z2 populates a single 16-bit DDR3 chip with `DQ16`–`DQ31` unconnected (`3rdparty/PYNQ-Z2/docs/ps.md`, "DDR3").

Linux RAM therefore has no ECC; only guest PDP-10 words carry check bits in their spare bits.

## What the KS10 has

The KS10 memory controller (MMC) implements 7-bit SEC-DED ECC **[manual]** (EK-OKS10-TM-002 5.7.7–5.7.8, pp. 5-64–5-69; EK-0KS10-TM-001 5.6, pp. 5-54–5-61):

- Each MOS word holds 36 data bits and 7 check bits (`CP`, `C40`, `C20`, `C10`, `C4`, `C2`, `C1`) in MOS bits 36–42 **[manual]** (KSREF rev 4, p. 2-18).
- Writes store check bits computed by the parity network; reads recompute and XOR them to obtain the syndrome (0 = no error).
- **Single-bit error:** odd-parity syndrome. If the syndrome maps to a data bit, the controller flips that bit before returning the word; a single-bit check error needs no data correction.
- **Double-bit error:** nonzero even-parity syndrome. The controller returns the word with `BUS BAD DATA CYCLE`.
- **Three or more bit errors:** undefined behavior (Table 5-6).
- Any nonzero syndrome delays the data cycle by 150 ns (Figure 5-28).
- Corrected words are not written back to MOS RAM **[estimate]** (no write-back appears in read or read-pause-write descriptions).
- On a read-pause-write with an uncorrectable error, the controller aborts without writing (5.7.6).

Memory status register (I/O address `100000`; Figure 5-30; [`devices.md`](devices.md), `memctl`):

- Any error sets `HOLD`, latching the first failing address and syndrome until cleared by writing bit 0 = 1 **[manual]** (KSREF rev 4, p. 2-17).
- `BAD DATA` (bit 1) indicates the latched error was uncorrectable **[manual]** (KSREF rev 4, p. 2-17).
- Bits 5–11 hold the read syndrome, not the stored check bits **[manual]** (EK-0KS10-TM-001, p. 5-57).
- Every status write loads `force check bits` (bits 28–34) and `ECC OFF` (bit 35) **[manual]** (MP00540 MMC3, E144, E131). Each force bit XOR-inverts its check bit on every subsequent memory write until overwritten **[manual]** (EK-0KS10-TM-001, p. 5-56).
- With `ECC OFF`, errors are still detected (any nonzero syndrome sets `HOLD`, even a single check bit) but neither corrected nor flagged as uncorrectable (`CORRECT EN` and `UNCORRECTABLE ERR` require `ECC ON`), so the raw word returns with normal `BUS DATA CYCLE` and `BAD DATA` remains 0 **[manual]** (KSREF rev 4; MP00540 MMC5 rev A2, MMC4 rev A1, MMCA rev B1).
- An odd-parity syndrome for a check bit (or unused code) flips no data bit but still asserts `CORRECTED DATA` **[manual]** (MP00540 MMC2 rev A1).

Processor interaction **[manual]** (EK-OKS10-TM-002 5.6, pp. 5-55–5-56; KSREF rev 4; MP00540 DPMC rev D, DPMB rev B):

- `MMCA CORRECTED DATA` presets APR flag 29 (`DPMB E147`); schematics show no CPU-only gating, so corrected device reads likely set it as well **[estimate]** (backplane wiring not traced).
- `BUS BAD DATA CYCLE` during a CPU memory cycle sets `BAD DATA ERR` (`DPMC E4`, `E10`), latching until `CLEAR MEM CYCLE`, triggering a page fault on cycle completion and presetting APR flag 28 (`DPMB E139`). Device reads do not set it (`BUS MEM CYCLE` is CPU-only, `DPMC E39`, `E45`).
- Microcode constructs a page-fail word with DEC bit 3 (`%PFPAR`, ITS bit 4.6) **[microcode]** (`itspag`, `PFD` code 3, `BADDATA`, `HARD`) and stores 0 into AC block 7 word 0 rather than the bad word ([`discrepancies.md`](discrepancies.md)).
- On an uncorrectable device read, the UBA sets `%UBBAD` and, if `%UBDXF` is set, withholds `SSYN` so the device times out **[estimate]** (MP00540 UBA4 rev C, E76, E85, E88; UBA2 rev C, E55, E71).

ITS behavior **[its]** (`its.1652`):

- Ignores APR flag 29 (`CLKKS1`).
- On APR flag 28, reads the memory status register and scans all RAM (`CLKB1E`, `PARSCN`). System-memory bad words trigger `BUG HALT`; user-job bad words send a parity interrupt (`%PIPAR`).
- A bad-data page fault outside the scan triggers `BUG AWFUL` (`PFAIL`, `"NXM OR PARITY ERROR DIDN'T INTERRUPT"`), because the CPU page fault fires before the APR interrupt.

## The code

**[manual]** EK-OKS10-TM-002 Figure 5-29 (p. 5-66) defines the parity matrix:

- For DEC data bit `n` (0–35), compute `h = n / 6 + 1` and `l = (n mod 6) + 1` (each 1–6).
- `C40`, `C20`, `C10` encode `h`; `C4`, `C2`, `C1` encode `l`.
- `CP` is 1 when `h` and `l` together contain an even number of 1-bits, giving every data bit odd weight across the 7 check bits.
- Each check bit has even parity over itself and its 18 covered data bits (p. 5-64), so word `0` has check bits `0`.

A single-bit data error at bit `n` yields octal syndrome `1hl` or `0hl`, matching ITS's decode table **[its]** (`ksdefs.194`, after `%KEECC`). Table 5-5 misprints bit 29 as `056`; Figure 5-29 gives `156` ([`discrepancies.md`](discrepancies.md)).

`spec/pdp10/ecc.toml` is the single definition generating both Rust and SystemVerilog code; its tests cross-check against `ksdefs.194` and Table 5-5.

## The 64-bit word

| Bits | Field | Contents |
|---|---|---|
| `35:0` | `DATA` | 36-bit PDP-10 word (bit 35 here = DEC bit 0) |
| `42:36` | `CHECK` | Stored check bits: `C1` (36), `C2` (37), `C4` (38), `C10` (39), `C20` (40), `C40` (41), `CP` (42) |
| `63:43` | Reserved | Must be 0 |

- Read syndrome is `CHECK ^ compute_check(DATA)`, matching the bit order of the status register's ECC field.
- Zeroing the guest DDR region initializes every word to a valid zero word with zero check bits.
- A nonzero reserved bit (`63:43`) indicates a software or bus bug (misaligned or non-word write), not a memory bit flip.

## The PS side

All PS code accesses guest memory through `ks10_machine::memory`, which supports two storage backends:

| Backend | Used by | Representation |
|---|---|---|
| Process RAM | Software processors | Array of 36-bit words plus a sparse map of corrupted words and their syndromes (empty on the fast path, costing one check per read) |
| Reserved DDR region | PL core | 64-bit words accessed via `plio::mmio` |

- Reads return corrected data and status (clean, corrected, uncorrectable) while updating the KS10 memory status register.
- Writes store check bits XORed with the status register's force-check-bits.
- Operator console examine and checkpoints read raw stored words and syndromes without modifying status registers.
- Check-bit computation (7 18-bit parities via `popcnt`) is negligible compared with uncached PS DDR reads (~133 ns/word, [`mem-path-experiment.md`](mem-path-experiment.md), B8) **[estimate]**.

## Errors and injection

- **Operator injection (`mem inject`):** flips data and/or check bits in a stored word; the next read observes the error, and a guest write clears it.
- **Guest injection:** writes `force check bits` and `ECC OFF` to I/O address `100000`, matching real KS10 hardware.
- **Test vs daily behavior:** In daily use, injected or real errors follow KS10 semantics (single-bit sets APR 29 and corrects; double-bit sets APR 28 and page-faults). Automated tests fail on any uninjected ECC error.

## The PL side

In the live pipelined core (`rtl/pdp10/core/pdp10_mem.sv`, [`core.md`](core.md), "Memory bridge"):

- **Write path:** The 16-word write queue encodes the 7 KS10 check bits on every AXI write.
- **Read path:** The 36-bit-wide cache BRAMs store `DATA` only (no check bits). On every 8-word AXI refill beat, the bridge recomputes check bits and compares against `CHECK` (`b_d[42:36]`).
- **Error handoff:** Rather than correcting inline or maintaining PL ECC status registers, any check-bit mismatch or AXI bus error invalidates the refill line and stops the core (`PS` stop) so `ks10-core-soft` on the PS executes the faulting instruction, updates the KS10 memory status register, and raises the exact APR flags or page fault.
- **Force-check-bits and `ECC OFF`:** `pdp10_mem.sv` does not take force-check-bits; whenever the guest enables force-check-bits or `ECC OFF`, `ks10-core-pl` delegates execution to `ks10-core-soft` until they are cleared.
- **Coverage:** ECC protects PS DDR3 and the AXI HP0 bus; it does not cover internal PL cache BRAMs or pipeline registers.

## Watch registers

Debug breakpoints, memory watchpoints, and instruction-count stops are defined in [`emulator.md`](emulator.md), "Debug stops".

- The live pipelined core implements instruction-count stops in hardware via `LIMIT` (`DONE == LIMIT`, [`regmap.md`](regmap.md), `Block core`).
- It does not implement hardware breakpoint or watchpoint comparators. Whenever a breakpoint or watchpoint is active, `ks10-core-pl` falls back to `ks10-core-soft` for every instruction ([`core.md`](core.md), "PS integration").
- Debug watches are operator-only and distinct from the PDP-10 MAR: the real KS10 has no hardware address break, and ITS compiles MAR support out on the KS10 **[its]** (`src/system/its.1652`, `"KS10 HAS NO MAR"`).

## Open items

1. **Device reads and APR flag 29.** Schematics show no CPU-only gate on `MMCA CORRECTED DATA`, but the backplane wiring from MMCA to DPMB has not been traced.
