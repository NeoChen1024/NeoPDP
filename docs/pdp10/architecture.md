# NeoKS10: architecture and map

This document maps NeoKS10, the PDP-10 (KS10) machine in NeoPDP: its PS/PL split, design decisions, components, target configuration, verification hierarchy, status, and document index. See [`docs/pdp11/architecture.md`](../pdp11/architecture.md) for NeoKB11, the PDP-11/70.

## Parts

The Zynq-7000 SoC on the PYNQ-Z2 splits the machine across two halves: the programmable logic (PL) runs the processor and HDMI front panel, while the processing system (PS) runs Linux and `neoks10`, providing main memory and all peripherals.

| Part | Location | Contents |
|---|---|---|
| Processor | PL | Custom 6-stage pipelined PDP-10 running ITS on the board ([`core.md`](core.md), [`conformance.md`](conformance.md)) |
| Console | PS, software | High-level model of the 8080 console: communication words, boot, examine, deposit, halt, and continue ([`console-interface.md`](console-interface.md)); accesses the PL through the PS/PL register block |
| Main memory | PS DDR3 | 512 Ki 36-bit words **[its]** (`TSYSM==512.`, ITS machine `DB`), stored as 8 bytes per word (4 MiB) |
| Memory bridge | PL | Dual-copy 16 Ki-word write-through cache (2-way, 8-word lines), 16-word write queue, and KS10 ECC check-bit logic ([`core.md`](core.md), "Memory bridge"; [`memory-word.md`](memory-word.md)) |
| Devices | PS, software | Disk (RH11, RP06), tape (RH11, TM03), terminal lines (DZ11), Chaosnet (CH11), and IMP (`SSIMP`) |
| Front panel | PL to HDMI | Display-only KI10-style lamp panel driven directly by PL video logic ([`front-panel.md`](../common/front-panel.md)) |
| Operation | PS, software | `neoks10` operator console (CLI, TOML config, control socket, scripts; escape key `Ctrl-]`), replacing the 8080 `KS10>` prompt (`msg.m80`, `KSPRMT`) **[its]** |

The pipelined core runs ITS (ITS paging and I/O instructions) while keeping TOPS-10 and TOPS-20 possible ("Design decisions", decision 4). `ks10-core-uop`, the microcode-level model, already executes DEC microcode ([`microcode-model.md`](microcode-model.md), "DEC microcode") using the nanosecond / 4.1 MHz MSEC time base ([`time.md`](time.md)). `ks10-core-soft` implements the ITS instruction set directly without microcode and serves as the reference for the pipelined core (decision 6).

An earlier microcode-executing PL core reached step R2f before being retired to [`archive/ucode-core`](../../archive/ucode-core/README.md) (decision 3).

The PS maps guest DDR3 memory uncached so PS and PL remain coherent without cache maintenance. Board testing (`memprobe consistency`) verified 1,000,341,504 words in each direction with 0 mismatches **[measured]** (2026-11-26, [`mem-path-experiment.md`](mem-path-experiment.md), "M1"); uncached PS reads cost ~133 ns per word **[measured]** (2026-11-26, "B8").

## Reasons for the division

- **36-bit words fit FPGA hardware better than 32-bit ARM.** DSP slices and 36-bit-wide block RAMs naturally match the PDP-10 word width.
- **Peripherals belong in software.** Devices are slow and state-heavy; implementing them on the PS simplifies debugging and testing.
- **Clean-room emulator.** `neoks10` is written from scratch with its own CLI, config, and disk format; SIMH and KLH10 serve solely as external test oracles.
- **Usable without hardware.** `ks10-core-soft` runs the full machine on any host computer.
- **Executable microcode settles ISA disputes.** `ks10-core-uop` runs the real ITS microcode on a schematic-level data path to resolve disagreements between sources.
- **Real 8080 firmware validates the console.** Daily use runs the high-level console, while `ks10-csl` executes the real DEC 8080 console ROMs in tests ([`console-interface.md`](console-interface.md)).

## Design decisions

1. 2026-11-29: Keep non-ITS systems possible because the KS10 data path and `ks10-core-uop` execute DEC microcode.
2. 2026-11-30: Optimize for maximum speed rather than replicating real KS10 timing. Undefined or unobservable microarchitecture details use their simplest form.
3. 2026-12-24: Build a custom pipelined PL core and archive the microcode-executing PL core (`archive/ucode-core`). Executing ~10 microcycles per instruction capped the microcode core at 3.0–4.3 MIPS **[estimate]** (below the 4.5 MIPS target), missed timing at 2 clocks/microcycle, and forced cycle-exact fidelity on unobservable internal state already covered by `ks10-core-uop`.
4. 2026-12-24: Target ITS first while isolating ITS-specific mechanisms (paging, page-fail word, privileged I/O, process tables) behind a clean boundary so TOPS-10/TOPS-20 support can be added without redesigning the pipeline. `ks10-core-uop` with DEC microcode serves as the reference for DEC systems.
5. 2026-12-24: Implement frequent instructions (including single- and double-precision floating point) in PL hardware, stopping cleanly before rare instructions (such as `EXTEND`) so `ks10-core-soft` on the PS executes them on the core's state.
6. 2026-12-24: Make `ks10-core-soft` the instruction-level reference for the pipelined core ([`conformance.md`](conformance.md), "Comparisons"). Keep `ks10-core-uop` frozen (bug fixes only) as the executable microcode authority.

## Components

| Component | Path | Role |
|---|---|---|
| Shared specs | `spec/common/` | Shared Unibus register layouts (`unibus.toml`) and register-map / front-panel generators |
| Instruction table | `spec/pdp10/instructions.toml` | Single ISA definition generating decoders, tables, and [`instructions.md`](instructions.md) |
| Device register table | `spec/pdp10/devices.toml` | Single KS10 I/O register definition generating Rust constants and [`devices.md`](devices.md) |
| Register map | `spec/pdp10/regmap.toml` | Single PS/PL register interface definition (`Block core`, version 3) for the pipelined core and front panel ([`regmap.md`](regmap.md)) |
| Checkpoint state | `spec/pdp10/state.toml` | Processor state schema for checkpoints ([`state.md`](state.md), [`checkpoint.md`](checkpoint.md)) |
| ECC check bits | `spec/pdp10/ecc.toml` | KS10 memory controller check-bit generator for Rust and SystemVerilog ([`memory-word.md`](memory-word.md)) |
| Implementation differences | `spec/pdp10/impldef.toml` | Implementation-defined cases and differential test masks ([`impldef.md`](impldef.md)) |
| Microcode assembler | `spec/pdp10/micro.py` | Assembles the ITS microcode into `ks10-core-uop` tables |
| Shared runtime crates | `emu/common/engine`, `emu/common/unibus-devices`, `emu/common/plio` | Machine-independent loop/console/NAT ([`engine.md`](../common/engine.md)), shared DZ11/RH11/tape devices, and Linux PL MMIO / HP-port interface |
| Word and tables | `emu/pdp10/pdp10` | 36-bit word type, generated instruction tables, and `impldef` masks |
| Machine | `emu/pdp10/ks10-machine` | Memory, ECC, Unibus adapters, KS10 devices, 8080 console words, boot routines, checkpoints, and image formats ([`machine.md`](machine.md)) |
| Software processor | `emu/pdp10/ks10-core-soft` | Full ITS PDP-10 interpreter ([`emulator.md`](emulator.md), "Processor model") |
| Microcode-level model | `emu/pdp10/ks10-core-uop` | Schematic-level KS10 data path running ITS or DEC microcode ([`microcode-model.md`](microcode-model.md)) |
| CSL board model | `emu/pdp10/ks10-csl` | Test-only 8080 console board running DEC console firmware with `ks10-core-uop` ([`csl-model.md`](csl-model.md)) |
| Performance model | `emu/pdp10/ks10-perf` | Analytical CPI model for pipeline design exploration ([`perf-model.md`](perf-model.md)) |
| Pipelined core | `rtl/pdp10/core/`, `fpga/pdp10/core/`, `emu/pdp10/ks10-core-pl` | 6-stage pipelined core, memory bridge (`pdp10_mem.sv`), Vivado build, and PS driver ([`core.md`](core.md)) |
| Core co-simulation | `emu/pdp10/ks10-cosim`, `tb/pdp10/core/` | Verilator lockstep verification against `ks10-core-soft` |
| Emulator executable | `emu/pdp10/neoks10` | CLI, configuration, console, Chaosnet/IMP host backends, and image tools ([`emulator.md`](emulator.md)) |
| Front panel | `spec/pdp10/panel.toml`, `rtl/common/panel/`, `emu/common/front-panel*`, `emu/pdp10/ks10-panel`, `emu/pdp10/neoks10-panel` | Lamp tables, host window, and HDMI display ([`front-panel.md`](../common/front-panel.md)) |
| Differential tests | `emu/pdp10/ks10-core-soft/tests/oracle.rs`, `oracle/` | Random single-instruction differential tests against pinned SIMH and KLH10 builds ([`verification.md`](verification.md)) |
| Verification tools | `tb/` | Verilator testbenches, mutation testing, SymbiYosys formal proofs, and cache simulator |
| Archived work | `archive/ucode-core/`, `archive/memprobe/`, `archive/core-path/` | Retired microcode PL core and completed memory-path / timing experiments |

## Target

`ks10-core-uop` models one pinned KS10 configuration:

- **Microcode:** ITS build `KSHACK; MCR 262` ([`microcode-model.md`](microcode-model.md)). DEC microcodes V117, V123, and V130 also run for DEC diagnostic testing of the data path, but do not define ITS target behavior.
- **Data path:** MP00540 maintenance schematics (March 1981). Every citation records the board sheet revision ([`data-path.md`](data-path.md), "Drawings and revisions").
- **Implementation-defined behavior:** Behaviors outside the PRM and DEC diagnostics are cataloged in [`impldef.md`](impldef.md) under the rules of [`conformance.md`](conformance.md).

## Verification

Each layer checks against the layer above it ([`conformance.md`](conformance.md), "Comparisons"):

1. **External references:** Sources ranked in [`AGENTS.md`](../../AGENTS.md) ("Sources of truth"), plus booting and self-rebuilding ITS.
2. **`ks10-core-uop`:** Executable microcode authority for resolving source conflicts.
3. **`ks10-core-soft`:** Instruction-level reference for the pipelined PL core.
4. **Model cross-check:** Instruction-level comparison between `ks10-core-uop` and `ks10-core-soft` with masks generated strictly from `spec/pdp10/impldef.toml`.
5. **Console:** High-level console checked against the DEC 8080 firmware ([`console-interface.md`](console-interface.md), "Comparison").

[`verification.md`](verification.md) records the test suites and results. [`AGENTS.md`](../../AGENTS.md) ("Build and verification") specifies when each check runs.

## Status

All planned NeoKS10 components are built and running on the PYNQ-Z2:

- **Software stack:** `neoks10` boots ITS on `ks10-core-soft`, `ks10-core-uop`, and the PL core, and rebuilds ITS from source. `ks10-core-uop` also boots TOPS-10 7.04 to `Why reload:` on DEC microcode.
- **Pipelined PL core:** Runs ITS on the board at 100 MHz with 39.5 MIPS in hardware (35.4 MIPS including PS overhead on MacLisp, exceeding the original 4.5 MIPS Foonly F1 target; [`core.md`](core.md), "Board performance"). Deterministic PS-driven instruction limits let runs replay identically between `--cpu pl` and `--cpu soft`.
- **Networking and panel:** Chaosnet (CH11 over UDP), user-mode NAT TCP/IP (SSIMP), DZ11 Telnet lines, and the HDMI / host front panel all work on the board and host.
- **Parked studies:** Dual-issue in the pipelined core gained only ~1% in a prototype and missed 10 ns timing, so it is parked ([`dual-issue.md`](dual-issue.md)). Unifying `ks10-core-soft` into `ks10-core-uop` is also parked ([`unified-core.md`](unified-core.md)).

Note: `spec/pdp10/impldef.toml` still marks `pipelined = "open"` on 14 processor cases; the pipelined core follows `ks10-core-soft` in every case ([`core.md`](core.md)).

## Documents

**Design**

| Document | Contents |
|---|---|
| [`architecture.md`](architecture.md) | This map: parts, decisions, components, verification, status, and index |
| [`conformance.md`](conformance.md) | Conformance levels A, B, and C, and comparison rules |
| [`core.md`](core.md) | Pipelined PL core: stages, memory bridge, PS integration, timing, and board performance |
| [`emulator.md`](emulator.md) | `neoks10` executable and Rust workspace: time, console, socket, CRAM, stops, scripts, networking |
| [`machine.md`](machine.md) | `ks10-machine`: configuration `DB`, Unibus devices, 8080 console, and image formats |
| [`microcode-model.md`](microcode-model.md) | `ks10-core-uop`: ITS and DEC microcode execution, data path, and tests |
| [`perf-model.md`](perf-model.md) | `ks10-perf`: analytical CPI model and instruction mix |
| [`memory-word.md`](memory-word.md) | 64-bit guest memory word layout, KS10 ECC, and debug watches |
| [`time.md`](time.md) | Nanosecond and 4.1 MHz MSEC counter time base |
| [`checkpoint.md`](checkpoint.md) | Instruction-boundary checkpoints: format, loading, and test items |
| [`engine.md`](../common/engine.md) | Shared `engine` crate: loop, console, NAT, and `neokb11` configuration |
| [`front-panel.md`](../common/front-panel.md) | Shared front panel: lamps, cell renderer, host window, and HDMI output |
| [`console-interface.md`](console-interface.md) | High-level console vs DEC 8080 firmware comparison table |
| [`csl-model.md`](csl-model.md) | Test-only 8080 CSL board model (`ks10-csl`) |

**Reference and records**

| Document | Contents |
|---|---|
| [`data-path.md`](data-path.md) | KS10 hardware data path from microword fields and MP00540 schematics |
| [`csl-registers.md`](csl-registers.md) | M8616 CSL board registers and wiring from MP00540 schematics |
| [`verification.md`](verification.md) | Test harnesses, differential runs, DEC diagnostics, and measured results |
| [`mem-path-experiment.md`](mem-path-experiment.md) | Completed Zynq PS/PL memory-path benchmark (`docs/pdp10/data/`) |
| [`discrepancies.md`](discrepancies.md) | Conflicts between external sources and NeoKS10's adopted behavior |
| [`unknowns.md`](unknowns.md) | Unverified hardware/firmware behaviors |

**Parked studies**

| Document | Contents |
|---|---|
| [`dual-issue.md`](dual-issue.md) | Dual-issue exploration and prototype for the pipelined core (parked) |
| [`unified-core.md`](unified-core.md) | Merging `ks10-core-soft` into `ks10-core-uop` as a fast path (parked) |

**Generated (`make gen`)**

| Document | Source |
|---|---|
| [`instructions.md`](instructions.md) | `spec/pdp10/instructions.toml` |
| [`devices.md`](devices.md) | `spec/pdp10/devices.toml` |
| [`regmap.md`](regmap.md) | `spec/pdp10/regmap.toml` |
| [`impldef.md`](impldef.md) | `spec/pdp10/impldef.toml` |
| [`state.md`](state.md) | `spec/pdp10/state.toml` |
| [`console.md`](console.md) | `emu/pdp10/neoks10` command table |

**Archive and rules**

- [`archive/ucode-core`](../../archive/ucode-core/README.md): retired microcode PL core (`pl-core.md`, `pl-core-results.md`). Many comments cite `pl-core.md` decisions that also govern `ks10-core-uop`.
- [`AGENTS.md`](../../AGENTS.md): repository workflow rules. [`README.md`](../../README.md): visitor overview.
