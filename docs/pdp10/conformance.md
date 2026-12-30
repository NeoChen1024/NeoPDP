# Conformance

This document defines the correctness contract for every NeoKS10 processor running ITS. It defines three conformance levels. The microcode-level model (`ks10-core-uop`) executes the ITS microcode on the KS10 data path and therefore matches the microcode across all three levels. The pipelined PL core uses its own microarchitecture and conforms to levels A and B only.

## The behaviour of the KS10

No two external sources agree completely on KS10 behavior: the microcode with schematics, the PRM, SIMH, KLH10, and KS10FPGA each diverge on edge cases ([`discrepancies.md`](discrepancies.md)). Real hardware also varied across board revisions and microcode releases, so KS10 behavior is not a single monolithic spec.

DEC defined two parts of the behavior: the PRM specification and what the DEC diagnostics test. Everything outside those two boundaries is implementation-defined. For `ks10-core-uop`, NeoKS10 targets one pinned machine configuration ([`architecture.md`](architecture.md), "Target").

## Level A: exact at each instruction boundary

Every processor must match exactly at each instruction boundary on:

- Results and processor flags defined by the PRM.
- Behaviors required by ITS: ITS paging and the page fail word, traps, interrupts, ITS I/O instructions, one-proceed (`its.15`, `.SET/1PROC=1`) **[microcode]**, and `XCTR` (`ksdefs`, opcode 103) **[its]**.
- Results verified by the applicable DEC diagnostics ([`verification.md`](verification.md), "Diagnostics").
- Self-modifying code and instructions executing out of the ACs.
- Observable ordering between page faults and flag updates. At `AREAD`, before executing the instruction body, the microcode checks memory access to `E` according to DROM fields `READ`, `TEST`, and `WRITE` **[microcode]** (`ks10.47`, fields `READ`, `TEST`, `WRITE`, macro `AREAD`). A page fault therefore precedes any flag modification ([`emulator.md`](emulator.md), "Processor model").
- Interruptible indirect and `XCT` chains. A pending interrupt causes the next virtual read in the chain to page-fail, and the page-fail handler takes the interrupt **[manual]** (M8621-0-DPM6 rev C, E9) **[microcode]** (`itspag`, `PAGE-FAIL`, `PF-INT`). The instruction restarts after the interrupt returns.

`FDV` with normalized operands is Level A and remains open until a primary source settles bit 35 ([`impldef.md`](impldef.md), `fdv-quotient`).

## Level B: implementation-defined

[`impldef.md`](impldef.md) (generated from `spec/pdp10/impldef.toml`) catalogs all Level B cases and records each core's choice. The same table also tracks Level A cases where a reference emulator (SIMH or KLH10) diverges, because differential test masks are generated exclusively from `impldef.toml`.

## Open cases

Cases marked `open` in `spec/pdp10/impldef.toml` are not yet classified. The table still records each core's current choice, and `ks10-core-uop` always follows the microcode. Once a source classifies a case, it becomes either Level A or Level B (with the required evidence under "Rules for the levels").

## Level C: not kept

A processor need not replicate:

- Microcode-internal temporaries in the halt status block (`inout.50`, `DUMP`: `AR`, `ARX`, `BR`, `BRX`, `FLG`, `T0`, `VMA`) **[microcode]**. Their contents depend on microcode steps preceding the halt; the 8080 reads only words 0 and 1 (`cmds.m80`, `HLTCM`, `SMVER`) **[its]**. `emu/pdp10/ks10-core-soft` writes 0 to these fields.
- Instruction cycle timing.
- The exact microcode step at which a long instruction takes an interrupt (for example, `BLT` checks in `CLEANUP AND TRAP` **[microcode]**, `itspag`, `PF-INT`).
- Partial progress retained after an intra-instruction page fault, provided the instruction restarts cleanly with the correct result (for example, `emu/pdp10/ks10-core-soft` restores `EXTEND` ACs to their initial values, whereas microcode preserves partial progress **[microcode]**, `extend.4`, "PAGE FAIL CLEANUP").

Any state left by an interrupted instruction must remain valid for restart.

## Rules for the levels

- Demoting a behavior from Level A to Level B or C requires evidence that the PRM does not define it and no DEC diagnostic tests it; Level B entries record this proof in `level_b`.
- Applying this rule to the flag cases from the 2026-11-28 design decision:
  - `trap-flags-clear`, `dmul-carry`, and `dmovn-carry` meet the rule and are Level B (`DSKCC` tests only low words `0` and `400000,,0` for `DMOVN`; [`impldef.md`](impldef.md)).
  - `ash-trap-last-step` and `dmul-trap-old-overflow` do not meet the rule because the PRM defines them (PRM 1982, pp. 2-41 and 2-78). They remain Level A; by the source priority order, `ks10-core-soft` follows the microcode (design decision 2026-11-28).
- **No copy of an accident** (design decision 2026-12-25). Some KS10 outputs arise solely from leftover register bits (for example, bit 35 of an unrounded negative floating-point product). When no DEC diagnostic and no known program depends on such an artifact, NeoKS10 follows the PRM or exact arithmetic, classifies the case as Level B, and records the difference (`float-negative-unrounded`, `float-unnormalized`).
- When the PRM and a KS10 source disagree on a Level A case, the source hierarchy in [`AGENTS.md`](../../AGENTS.md) ("Sources of truth") decides KS10 behavior for all cores; reference emulators following the PRM are masked in differential runs.
- `ks10-core-uop` resolves contract questions versus pipelined-core bugs by executing the exact microcode on the same instruction stream.
- Memory errors occur only via explicit injection, guest force-check-bits, or genuine hardware faults ([`memory-word.md`](memory-word.md)). Every core reproduces KS10 behavior for injected errors at Level A; uninjected errors are faults, not architectural behavior.

## Comparisons

- `ks10-core-soft` is the instruction-level reference for the pipelined core under this contract. Both cores take every interrupt and device event at the same instruction count.
- `ks10-core-uop` and `ks10-core-soft` are compared at instruction boundaries. Every discrepancy must be a documented Level B entry in [`impldef.md`](impldef.md), a Level C item, or a bug in one of the models.
- All comparison masks are generated from `spec/pdp10/impldef.toml` (`pdp10::impldef`). Hand-written masks are forbidden ([`verification.md`](verification.md), "Masks of the differential runs").

## A test on a real KS10

This test harness is planned but not yet built:

- A single guest program executes the minimal MIDAS test snippet for every processor case in [`impldef.md`](impldef.md), printing the case name and differing words (ACs, `JSP` flags, memory) in octal on the CTY.
- It requires no device besides the CTY; cases needing paging build their own ITS page tables.
- Each report records the microcode version (`APRID`) and hardware board revisions. Differing results across real machines are both valid evidence and update matching entries in `impldef.toml` to state `confirmed`.
