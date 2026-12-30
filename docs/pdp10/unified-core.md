# Unified software processor (parked)

State (2026-12-24): set aside. `ks10-core-soft` remains a separate software processor and serves as the architectural reference for the pipelined PL core ([`architecture.md`](architecture.md), "Design decisions", decision 6). This document records the parked proposal to replace `ks10-core-soft` with a fast path inside `ks10-core-uop`.

## Original motivation (2026-11-29)

When the archived microcode PL core was active, maintaining two separate software processors (`ks10-core-soft` and `ks10-core-uop`) duplicated ECC, checkpoints, `impldef.md` masks, and replay support:

- `ks10-core-soft` lacked microcycles and could not match [`time.md`](time.md) device timing.
- `ks10-core-soft` intentionally differed from microcode on Level B cases ([`emulator.md`](emulator.md#design-decisions), decision 23), preventing it from acting as a cycle-exact reference for the microcode PL core.
- `ks10-core-uop` alone was slow: 20–22 s to boot ITS and list `SYS;` even with idle-loop fast-forwarding **[measured]** ([`microcode-model.md`](microcode-model.md), "Tests of the model", `its_boot.rs`).

## Summary of the parked proposal

- **Two modes in one processor:** `Reference` mode executes every microcycle (for diagnostics and PL replay); `Fast` mode runs simple instructions in Rust without stepping microcode, falling back to microcode for paging faults, interrupts, I/O, traps, `EXTEND`, or unverified microcode versions. Switching occurs cleanly at instruction boundaries.
- **Boundary exactness:** At `SPEC/NICOND`, the fast path must match every live microcode state element (ACs, workspace RAM, live Am2901 registers, flags, `VMA`, `MB`, `SC`, `FE`, APR/PI, page table, memory, and instruction/microcycle counts). Static data-flow analysis over `ucode.rs` would determine live vs dead registers per microcode version.
- **Exact microcycle timing:** Cache `(microcode_version, opcode, address/skip conditions) -> (microcycles, memory_cycles)` on first microcode execution so fast-path instructions advance [`time.md`](time.md) without guessing.
- **Shared page table:** Call `ks10-core-uop`'s page-table lookup directly; on any miss or fault, abort before modifying state and re-run the instruction in microcode.
- **Verification:** Shadow-mode execution comparing live state after every instruction on unit tests, DEC diagnostics, and ITS boot, plus fast-to-reference replay equivalence.
- **Impact on `ks10-core-soft`:** Its instruction handlers would become the fast path (reversing decision 24 of [`emulator.md`](emulator.md#design-decisions) to match microcode on `trap-flags-clear`, `dmovn-carry`, and `dmul-carry`), removing its separate page table, trap cycle, timer, and halt status block.

## Open questions (at the time of parking)

1. Expected speedup (depends on fast-path coverage vs guard overhead; the ITS instruction mix was later measured in [`perf-model.md`](perf-model.md)).
2. Initial instruction subset (moves, halfwords, Booleans, `ADD`/`SUB`, `AOS`/`SOS`, jumps, skips, tests; deferring stack-overflow and `FPD` byte ops).
3. Data-flow liveness analyzer tool (`spec/` or `tb/`) and its tests.
4. Keeping `Machine::step_idle` counts consistent with fast-path timing tables.

## Points decided

Design decisions of 2026-11-29 (superseded by setting the proposal aside on 2026-12-24):

1. Defer until the PL core runs ITS.
2. If unified, align the fast path with microcode on `impldef.md` cases where `ks10-core-soft` followed the PRM.
