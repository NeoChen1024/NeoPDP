# Rules for work in this repository

This file is a workflow guide, not a specification. Do not copy instruction
semantics, bit layouts, or constants from here into code; take them from the
sources below.

NeoPDP contains two machines: **NeoKS10** (a PDP-10 / KS10) and **NeoKB11**
(a PDP-11/70). Read `README.md` and the architecture document of your machine
(`docs/pdp10/architecture.md` or `docs/pdp11/architecture.md`) first.

## Status

- **NeoKS10:** the emulator, the microcode-level model, and the pipelined PL
  core (`docs/pdp10/core.md`) run ITS. An earlier PL core is archived in
  `archive/ucode-core/`.
- **NeoKB11:** the emulator and the out-of-order PL core (`docs/pdp11/core.md`)
  run RT-11, Unix V5, and 2.11BSD.
- When you add or rename a directory or command described here, update this
  file in the same commit.

## Sources of truth

Use sources in ranked order; a lower source never overrules a higher one. If
two sources disagree, record both statements in `discrepancies.md` and follow
the higher source.

- **Board data:** pinned in submodule `3rdparty/PYNQ-Z2`
  (<https://github.com/NeoChen1024/PYNQ-Z2>). Refer to it instead of copying
  pin tables or measurements.
- **Shared devices:** `spec/common/unibus.toml` is the single definition of
  Unibus devices shared across machines.

### NeoKS10 (PDP-10)

1. **ITS KS10 microcode and system sources** (`src/kshack/`, `src/system/`,
   `src/kshack/*.m80` in <https://github.com/PDP-10/its>). The microcode
   assembly files are `its`, `ks10`, `simple`, `flt`, `extend`, `inout`,
   `itspag`, and `pagef`. Data-path semantics come from the field definitions
   of `ks10` and DEC KS10 hardware manuals; `ks10-core-uop` is the executable
   form of this rank. DEC microcode (`KS10.MCR`) holds this rank only for its
   own steps and tests the data path.
2. **DEC KS10 diagnostic expected values:** recorded machine data, applicable
   only when ITS microcode takes the same path for that operand class.
3. **Manuals:** ITS notes in `doc/kshack/` and DEC PDP-10 manuals on
   <https://bitsavers.org/pdf/dec/pdp10/>. Family-wide statements apply to the
   KS10 only when no KS10 source differs.
4. **Other implementations:** KLH10, SIMH `pdp10-ks`, and `3rdparty/KS10FPGA`
   (which mirrors DEC schematics). They surface cases to inspect but never
   decide behavior; mark details from them `[emulator]` until confirmed by a
   DEC schematic or manual.
5. **Repository specs (`spec/pdp10/`):** single definitions of instructions,
   devices, PS/PL `regmap`, checkpoint `state`, `ecc`, `panel`, and `impldef`
   (masks come from `pdp10::impldef`, never hand-written). `ks10-core-soft` is
   the reference for the pipelined core; `ks10-core-uop` receives only
   corrections. See `docs/pdp10/conformance.md` for conformance levels and
   comparisons.

### NeoKB11 (PDP-11/70)

`docs/pdp11/architecture.md` ("Sources") defines the external source hierarchy.
Inside this repository, `spec/pdp11/` (`instructions.toml`, `devices.toml`,
`regmap.toml`, `panel.toml`) and `spec/common/unibus.toml` are the sole
definitions.

## Layout

`spec/`, `emu/`, `rtl/`, `tb/`, `fpga/`, `tests/`, and `docs/` share a
three-way split:

- `common/`: machine-agnostic code and specs. Keep machine-specific facts out.
- `pdp10/`: NeoKS10 parts.
- `pdp11/`: NeoKB11 parts (must not depend on anything in `pdp10/`).
- `vax/`: NeoVAX, a planned third machine. So far only the design in
  `docs/vax/architecture.md` exists.

| Path | Contents |
|---|---|
| `mk/` | Modular `Makefile` fragments (`rtl.mk`, `pdp10.mk`, `pdp11.mk`, `oracle.mk`) |
| `spec/` | Machine-readable specs and code/doc generators (`common/`, `pdp10/`, `pdp11/`) |
| `emu/common/` | `plio` (board/Verilator PL I/O), `sljit` (SLJIT wrapper and executable code arena), `engine` (loop, console, socket, scripts, record/replay, NAT), `unibus-devices` (DZ11, RH11/RH70, UDA50, DEUNA, tape images), `front-panel`, `front-panel-window` |
| `emu/pdp10/` | `pdp10`, `ks10-machine`, `ks10-core-soft`, `ks10-core-uop`, `ks10-core-pl`, `ks10-perf`, `ks10-cosim`, `ks10-csl`, `neoks10`, `ks10-panel`, `neoks10-panel` |
| `emu/pdp11/` | `kb11-core-soft`, `kb11-soft-jit`, `kb11-machine`, `kb11-core-pl`, `kb11-perf`, `kb11-cosim`, `kb11-debug`, `kdb`, `kb11-mca`, `neokb11-exec`, `neokb11`, `kb11-panel`, `neokb11-panel` |
| `rtl/` | SystemVerilog cores (`pdp10/core/`, `pdp11/core/`, `pdp11/core-path/`), shared parts (`common/unibus/`, `common/pl/` for the registers of the PS, `common/panel/`), and generated packages (`*/gen/`) |
| `tb/` | Verilator co-simulation testbenches, mutation testing (`tb/mutate.py`), SymbiYosys proofs, cache model (`pdp10/cachesim/`), and generated headers |
| `fpga/` | Vivado build scripts and constraints for the PYNQ-Z2 |
| `archive/` | Retired work (`ucode-core/`, `memprobe/`, `core-path/`). Do not maintain or build on it in place; copy anything needed into a live directory |
| `oracle/` | Pinned commits (`*.pin`) and trace patches for reference emulators |
| `3rdparty/` | Git submodules: `its`, `PYNQ-Z2`, `KS10FPGA`, `kb11cc`, `sljit` (`kb11cc` must stay independent of NeoPDP and receive external tool/image paths via environment variables) |
| `its/` | Support files needed by PDP-10/its under `build/<emulator>/` |
| `tests/` | Guest programs, scripts, saved failing random seeds, expected traces |
| `docs/` | Design docs, references, measurements, and `todo.md` (`common/`, `pdp10/`, `pdp11/`) |
| `references/` | Downloaded third-party manuals from `third-party.lock` (gitignored) |
| `third-party.lock` | Source URLs and SHA-256 hashes of external files (benchmarks use `tests/pdp11/bench/sources.lock`) |

Keep build outputs and downloads outside the repository or in gitignored paths.

**Generated files.** `make gen` generates Rust tables/regmaps, SystemVerilog
packages/hex files, testbench headers, and reference docs (`regmap.md`,
`devices.md`, `instructions.md`, `impldef.md`, `state.md`, `console.md`,
`kdb.md`) from `spec/` and CLI command tables. Generated files are committed so
builds do not require the generators. Never edit them by hand; `make check`
fails if they are stale.

## Build and verification

Run `make` to list all targets. If a test needs more than a few lines of shell,
put it in a script under `tests/`.

| Change | Run before commit |
|---|---|
| Any file in `spec/` | `make gen`, then all applicable rows below |
| KS10 software processor or device | `make check` |
| KS10 microcode model or microcode | `make check`, `make microcode` |
| CSL board model (`emu/pdp10/ks10-csl`) | `make check`, `make csl` |
| PDP-11/70 (`emu/pdp11`) | `make -j verify-pdp11` |
| Any file in a `common/` directory | Required rows for both machines |
| Any file in `rtl/` | `make check`, `make cosim`, and `make formal` for the changed module |
| New behavior in `rtl/` | Also `make mutate MODULE=<file>` for the changed module |
| Before a merge | `make -j verify` |
| Milestone or possible full-system fault | `make its-build` |
| Any file in `fpga/`, or any timing claim | `make synth` or `make synth-pdp11` (100 MHz), and read the timing reports |

Local proprietary disk images are not in git; set these variables on the
command line or in gitignored `local.mk`:

| Variable | Contents |
|---|---|
| `KS10_ITS_DISK` | `rp0.dsk` from the ITS build (tapes alongside it) |
| `KB11_XXDP` | RL01 image of XXDP+ |
| `KB11_RT11` | RK05 image of RT-11 |
| `KB11_UNIX` | RK05 image of Unix V5 |
| `NEOKB11_TAPE` | Optional: an installation tape of 2.11BSD in place of the released one |

2.11BSD tests need no local images: `make references` downloads the TUHS
distribution tape and the NeoKB11 release tape from
<https://github.com/NeoChen1024/2.11BSD> (pinned in `third-party.lock`).

Key verification rules:

- `make -j verify` runs `verify-pdp10` (`check`, `microcode`, `diag-pdp10`,
  `its-boot`) and `verify-pdp11` (`check`, `diag-pdp11`, `rt11-boot`,
  `unix-boot`, `bsd-boot`, `bsd-ra92`, `bsd-net`, `bsd-lines`, `bsd-inodes`,
  `exec-pdp11`).
  Commit messages may name these umbrella targets instead of listing each row.
- `make check` runs formatting, lints, unit tests, generated-file checks, and
  short random oracle comparisons. Without built oracles (`make oracle-pdp10`,
  `make oracle-pdp11`), oracle tests print `SKIPPED`; a skip is never a pass.
- `make synth-pdp11` optimizes for `-1`, requires `-1` hold timing, and signs
  off 100 MHz setup timing at speed grade `-2` (`timing-2.rpt`; see
  `docs/pdp11/core.md`).
- For speed changes, report before-and-after measurements from the relevant
  benchmark target (`make mips`, `make perf-exec-pdp11`,
  `make perf-kernel-pdp11`, `make libfm-clocks-pdp11`, etc.).
- After changes to `kb11cc` or 2.11BSD libraries, run the corresponding targets
  (`system-pdp11`, `native-pdp11`, `libc-pdp11`, `libfm-pdp11`). Use
  `make cross` to cross-build and test ARMv7 board binaries under `qemu-arm`.
- Run CPU-heavy jobs (synthesis, formal proofs, ITS build) with `nice -n 19`.
- Never modify files that a running test or synthesis job is reading.
- State in the commit message which verification rows actually ran. Never claim
  a result you did not observe.

## Tests

- Expected results must come from an independent implementation or recorded
  data, never from the code under test alone.
- Agreement between the software processor and RTL does not by itself prove
  correctness; both can share the same bug.
- Confirm that a regression test fails without its fix before committing.
- Do not edit a test to make it pass unless the test itself is wrong, and cite
  the source proving it wrong.
- Never add special cases for test inputs.
- Save failing random test seeds in `tests/`.
- For new RTL behavior, run mutation tests (`tb/mutate.py`); a test suite that
  kills no mutants of the new logic is insufficient.
- Report formal proof timeouts as timeouts, never as passes or failures.
- Keep reference emulators and `KS10FPGA` external (pinned in `oracle/` with
  trace patches). You may read their source, never copy it.

## Rules for the emulator (Rust)

- Guest code must never panic or crash the emulator; handle guest errors as
  guest traps or console messages.
- Test modes (`--pace fast`, `--pace realtime`, and the machine/core libraries)
  must stay deterministic: all time-varying input (clock, terminal, network)
  goes through the record/replay layer.
- Interactive mode (`--pace normal`) does not need to be repeatable and is not
  used by deterministic tests.
- One `Machine` struct owns all state; do not use `Rc<RefCell<_>>`.
- `unsafe` is permitted only in `plio::mmio` (for `mmap` and PL register I/O)
  and `emu/common/sljit` (for SLJIT FFI, executable arena `mmap`, and invoking
  generated code).
- Do not add crate dependencies without approval. Do not use an async runtime.
- Generate decoders and register constants from `spec/`; never hand-duplicate
  them.
- Disk I/O uses `pread` and `pwrite` directly on guest memory, without
  `O_DIRECT`.
- **NeoKS10:** keep 36-bit words as a dedicated type (not bare `u64`); store
  disk images as 8 bytes per word and tape images in ITS format.
- **NeoKB11:** `neokb11` knows no symbols and no operating system. Names, types,
  backtraces, and kernel structures belong in `kdb` and `kb11-debug`
  (`docs/pdp11/debugger.md`).

## Rules for the logic (SystemVerilog)

### Common

- Generate register maps from `spec/<machine>/regmap.*`.
- The PS maps guest memory uncached; changing this requires proving PS/PL
  coherence.
- PL cache reads must never bypass an older queued store to the same address.
- The front panel is display-only and must not affect processor state.
- Co-simulate every RTL core instruction-by-instruction against its software
  reference core (`ks10-cosim`, `kb11-cosim`).

### NeoKS10

- The PL core is a custom pipelined PDP-10 meeting levels A and B of
  `docs/pdp10/conformance.md` (no microcode, no KS10 timing/internal-state
  cloning).
- Target ITS first while keeping TOPS-10/TOPS-20 cleanly separated
  (`docs/pdp10/architecture.md`, decision 4).
- The console lives on the PS (`docs/pdp10/console-interface.md`); the DEC 8080
  console runs only in `ks10-csl` tests.

### NeoKB11

- The PL core is a custom out-of-order PDP-11/70 with FP11-C FPU
  (`docs/pdp11/core.md`).
- Optimize synthesis for `-1`, close `-1` hold timing, and close 100 MHz setup
  timing at `-2`.

## Conventions

- **Bit numbering:** follow each architecture's convention — **PDP-10** uses
  MSB-first (bit 0 is MSB, bit 35 is LSB); **PDP-11** uses LSB-first (bit 0 is
  LSB, bit 15 is MSB).
- **Numbers and units:** use octal for guest addresses and guest values. Use
  IEC binary units (`KiB`, `MiB`, `GiB`) for memory and SI decimal units (`KB`,
  `MB`, `GB`) for mass storage. Specify whether a size is in words or bytes.
- **Language:** write all code, comments, commit messages, and documentation in
  English.

## Board, privacy, and third-party material

- Load PL bitstreams via JTAG or Linux; do not write configuration flash unless
  explicitly asked.
- Actions with effects outside the board (real LAN, public Chaosnet, writing a
  storage medium) require explicit permission in that session. Automated tests
  must stay offline.
- You may commit and push after running the required verification checks.
- **Privacy:** never put real host names, user names, home directory paths,
  real/LAN IP or MAC addresses, or serial numbers into repository files or
  commit messages. (Virtual guest/NAT addresses used in documentation and tests
  are permitted where needed.)
- **Third-party files:** keep manuals, diagnostics, OS images, and vendor tool
  outputs out of git. Record external URLs and SHA-256 hashes in
  `third-party.lock` (prefer `bitsavers.org`). Never write a URL you did not
  open.

## Documentation and commits

### Commits

- Format subjects as `type(scope): summary` in the imperative mood, with no
  trailing period.
- Explain *why* in the body, include before/after figures for performance work,
  and list the verification rows that ran.

### Style and voice

- Write clear, direct, idiomatic technical English optimized for human readers.
  Do not follow Simplified Technical English or artificial word-count rules.
- Prefer active voice, present tense, standard hardware/CS terminology
  (`retire`, `flush`, `redirect`, `invalidate`, `mispredict`, `stall`), and
  concise paragraphs. Give every number its unit.
- Public files (`README.md`, `docs/`, code comments) are written in the project
  author's voice. Never write "the owner", "the agent", "the session", or
  "approved by". Record decisions as design decisions with their date and
  rationale.
- Documents describe the **current** design and state, not a chronological log
  of prototypes or superseded builds (history belongs in git). Update or remove
  old text when designs change; keep past numbers or constraints only when they
  still govern current design.
- Give each topic one primary document and link to it instead of restating it.
  Do not repeat rules from this file inside docs.

### Document roles

Keep each document strictly within its role:

| Document | Belongs here | Does NOT belong here |
|---|---|---|
| `README.md` | Short visitor overview: photo/diagram, what is built, quick start, headline measurements, links to `docs/`. Plain engineering tone; first person is fine. | Implementation details, long specs. |
| `architecture.md` | System map and index: subsystems, bus/device addresses, verification overview, links to component docs. | Deep subsystem internals (link instead). |
| Component docs (`core.md`, `libc.md`, `debugger.md`, `exec.md`, `mca.md`, etc.) | Current design, invariants, key trade-offs, known limits, and brief notes on evaluated/rejected alternatives that constrain future work. | Dev logs, unstarted backlog items, superseded drafts. |
| `benchmarks.md`, `verification.md` | Current measured results and test matrix (date, method, workload, baseline). | Multi-month historical run logs (git holds history). |
| `todo.md` | **Concise bulleted backlog of open work to try next** (1–3 lines per item, grouped by area). | Completed work, rejected ideas, benchmark/profile tables, multi-paragraph design specs. Delete an item once done (moving results to the right doc) or rejected. |
| `unknowns.md`, `discrepancies.md` | Unverified machine values and conflicting sources. | Resolved items (remove once settled). |
| Generated docs (`regmap.md`, `devices.md`, `console.md`, `kdb.md`, etc.) | Output of `make gen` only. | Manual edits. |

### Evidence marks

Tag factual claims about machine behavior, hardware specs, and measured results
in design/reference docs and code comments with one of the following marks:

| Mark | Meaning |
|---|---|
| **[microcode]** | Read from microcode source (cite file and label) |
| **[its]** | Read from ITS system or 8080 front-end source (cite file and label) |
| **[manual]** | Read from a manual (cite document and page/section) |
| **[emulator]** | Observed in another emulator (cite emulator and commit) |
| **[measured]** | Measured on hardware or in a test (cite date and method) |
| **[estimate]** | Derived estimate (state its basis) |

- Do not invent plausible values. Unknown hardware values go in `unknowns.md`,
  not into code as facts.
- Speedup claims require before-and-after measurements and the method used.
- Do not clutter `todo.md` with evidence marks or pasted data tables.
