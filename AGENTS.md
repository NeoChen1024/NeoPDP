# Rules for work in this repository

This file is a workflow guide. It is not a specification. Do not copy
instruction semantics, bit layouts or other numbers from this file into code.
Get them from the sources below.

`README.md` gives the goal and the state of the project. The repository NeoPDP has
two machines: NeoKS10, a PDP-10 (KS10), and NeoKB11, a PDP-11/70.
`docs/pdp10/architecture.md` and `docs/pdp11/architecture.md` give the parts, the
verification levels and the plan of each one. Read `README.md` and the
architecture of your machine first.

## Status

For NeoKS10, the emulator, the microcode-level model and the pipelined core in the
PL (`docs/pdp10/core.md`) run ITS. An earlier core in the PL is in
`archive/ucode-core/`. `docs/pdp10/architecture.md`, "Status", summarizes what is built.
For NeoKB11, the emulator and the out-of-order core in the PL (`docs/pdp11/core.md`) run RT-11,
Unix V5 and 2.11BSD.
For the parts that do not exist yet, the layout and the commands in this
file are a plan. When you create a directory or a command, use the name
that is given here. If a different name is necessary, change this file in
the same commit.

## Sources of truth

Use the sources in this order. A lower source cannot overrule a higher
source.

1. The ITS KS10 microcode sources: `src/kshack/` in
   <https://github.com/PDP-10/its>. The files of the assembly are `its`,
   `ks10`, `simple`, `flt`, `extend`, `inout`, `itspag` and `pagef`.
   For the devices and the console, the same rank has the ITS system
   sources (`src/system/`, for example `ksdefs` and the device drivers) and
   the 8080 front-end sources (`src/kshack/*.m80`): they give what ITS and
   the boot process expect.
   A microcode step does what the KS10 data path does with it. The field
   definitions of `ks10` and the DEC KS10 hardware documents (rank 3)
   give the data path. A model of the data path that runs the assembled
   microcode is the executable form of this rank.
   If the control RAM has a DEC microcode, its listing (`KS10.MCR`) has
   this rank for the steps of that microcode. It does not decide the
   behaviour of the ITS microcode. A DEC microcode that runs on the model
   tests the data path: an error there is an error of the data path.
2. The expected values of the DEC KS10 diagnostics: recorded data of the
   machine. A value applies only if the ITS microcode takes the path of
   the DEC microcode, and only to the class of operands of the test.
3. The manuals: the ITS notes in `doc/kshack/` of the same repository, and
   the DEC manuals on <https://bitsavers.org/pdf/dec/pdp10/>. A statement
   for the whole PDP-10 family applies to the KS10 only if no KS10 source
   differs.
4. The behaviour of other implementations: the emulators KLH10 and
   `pdp10-ks`, and KS10FPGA (`3rdparty/KS10FPGA`), which implements the
   data path of the DEC schematics. They find cases to examine. Their
   agreement does not decide a case. A data path detail from KS10FPGA
   has the mark [emulator] until a DEC schematic or manual gives it.
5. Inside this repository:
   - `spec/pdp10/instructions.*` is the only definition of the instruction set.
   - `spec/pdp10/devices.*` is the only definition of the I/O device registers, apart from
     the devices of `spec/common/unibus.toml`.
   - `spec/pdp10/regmap.*` is the only definition of the PS/PL interface.
   - `spec/pdp10/state.*` is the only list of the processor state of a
     checkpoint.
   - `spec/pdp10/ecc.*` is the only definition of the check bits of the
     memory controller.
   - `spec/pdp10/panel.*` is the only definition of the lamps and the layout of
     the front panel.
   - `spec/pdp10/impldef.*` is the only list of the behaviours in which the
     implementations differ, with the choice of each core
     (`docs/pdp10/conformance.md` gives the levels A, B and C).
   - `ks10-core-soft` is the reference of the pipelined core.
     `ks10-core-uop` is the executable form of the microcode; it gets only
     corrections. `docs/pdp10/conformance.md`, "Comparisons", defines each
     comparison.
   - The masks of each comparison come from `spec/pdp10/impldef.toml` through a
     generator (`pdp10::impldef`). Do not write a mask by hand.

The order above is for the KS10. `docs/pdp11/architecture.md`, "Sources", gives the order
for the PDP-11/70, and `spec/pdp11/` has the only definitions of its
instruction set (`instructions.toml`), its device registers (`devices.toml`), its
PS/PL interface (`regmap.toml`) and its front panel (`panel.toml`).

The data of the board is in <https://github.com/NeoChen1024/PYNQ-Z2>. The
submodule `3rdparty/PYNQ-Z2` pins the commit that this repository uses. Do not
copy pin tables or measurements from it. Refer to it.

If two sources disagree, do not select one silently. Add the case to
`docs/pdp10/discrepancies.md` with both statements, then use the higher source.

## Evidence marks

Each statement about the machine in `docs/` or in a code comment has a mark.

| Mark | Meaning |
|---|---|
| **[microcode]** | Read from the microcode source. Give the file and the label |
| **[its]** | Read from the ITS system sources or the 8080 front-end sources. Give the file and the label |
| **[manual]** | Read from a manual. Give the document and the page or section |
| **[emulator]** | Seen in another emulator. Give the emulator and its commit |
| **[measured]** | Measured on the board or in a test. Give the date and the method |
| **[estimate]** | An estimate. Give its basis |

- A value that has no source goes into `docs/pdp10/unknowns.md`, not into the code
  as a fact.
- Do not write a value that only looks correct.
- A speed increase is a measurement. Give the two numbers and the method.

## Layout

`spec/`, `emu/`, `rtl/`, `tb/`, `fpga/`, `tests/` and `docs/` have the same division:

- `common/` has what knows no machine. Do not put a fact of a machine into it.
- `pdp10/` has the parts of NeoKS10.
- `pdp11/` has the parts of NeoKB11. They use nothing of the KS10.

A directory of this division exists only if it has a file.

| Path | Contents |
|---|---|
| `mk/` | The parts of the `Makefile`: the logic, each machine, and the reference emulators |
| `spec/common/` | The generators of a front panel (`gen_panel.py`, `panel_font.txt`) and of a register map (`gen_regmap.py`), and the registers of the Unibus devices that more than one machine has (`unibus.toml`, `gen_unibus.py`) |
| `spec/pdp10/` | Instruction table, register map (`regmap.toml`), the implementation differences (`impldef.toml`), the processor state of a checkpoint (`state.toml`), the check bits of the memory (`ecc.toml`), the front panel (`panel.toml`), and their generators. `micro.py` is the microcode assembler |
| `spec/pdp11/` | Instructions, device registers, register map, front panel, and their generator |
| `emu/` | The Rust workspace of all machines |
| `emu/common/` | `plio` is the access to the PL, with the trait `Regs` for a register window, `plio::sim` for the Verilator model of a design, and `plio::place` for the choice between the board and a model. `engine` is the program around a machine: the loop, the operator console, the control socket, the scripts, record and replay, and the NAT of a network interface (`docs/common/engine.md`). `unibus-devices` has the devices of the Unibus that know no machine: the DZ11, the RH11 and RH70 with RP06 and RP07 disks, the UDA50 with MSCP disks, the DEUNA, and the image of a tape. `front-panel` has the lamps, the times of the samples and the picture of a front panel, `front-panel-window` the program that shows it |
| `emu/pdp10/` | `pdp10` has the word type, the instruction tables and the implementation differences from `spec/`. `ks10-machine` is the machine around the processor: the memory size, the Unibus adapters, the devices, the 8080 console and boot commands. `ks10-core-soft` is the software processor. `ks10-core-uop` is the microcode-level model. `ks10-core-pl` is the driver of the pipelined core in the PL, on the board or on its Verilator model, with the register map. `ks10-perf` is the performance model of the pipelined core. `ks10-cosim` compares that core with `ks10-core-soft`. `ks10-csl` is the CSL board with the DEC 8080 console program, for tests only. `neoks10` is the program `neoks10`: `engine` with the KS10, its configuration, commands and network. `ks10-panel` and `neoks10-panel` are its front panel |
| `emu/pdp11/` | `kb11-core-soft` is the software processor, `kb11-machine` the machine around it, `neokb11` the program (`engine` with the PDP-11/70), `kb11-core-pl` the driver of the core in the PL, with the register map, `kb11-perf` the performance model of the core in the PL, `kb11-cosim` the comparison of that core with `kb11-core-soft`, `kb11-debug` the names, the lines, the types and the calls of a program of 2.11BSD or Unix, `kdb` the debugger with them, over the control socket (`docs/pdp11/debugger.md`; `neokb11` itself knows no names and no operating system), `kb11-mca` the clocks of a piece of assembly and of the kernel of 2.11BSD on that core (`docs/pdp11/mca.md`), `neokb11-exec` the program that runs a program of 2.11BSD without its kernel (`docs/pdp11/exec.md`), `kb11-panel` and `neokb11-panel` its front panel |
| `rtl/` | SystemVerilog. `rtl/pdp10/core/` is the pipelined core with its memory bridge. `rtl/pdp11/core/` is the core of the PDP-11 with its memory bridge and its registers (`docs/pdp11/core.md`), `rtl/pdp11/core-path/` its timing experiment. `rtl/common/unibus/` is the copy of the device registers for a core. `rtl/common/panel/` is the front panel on HDMI. `rtl/pdp10/gen/` and `rtl/pdp11/gen/` have generated files |
| `tb/` | Verilator co-simulation, mutation scripts (`tb/mutate.py`), SymbiYosys proofs. `tb/pdp10/cachesim/` is the cache model of Part A of the memory path experiment. `tb/pdp10/core/` is the testbench of `rtl/pdp10/core/` for `ks10-cosim`, `tb/pdp11/core/` that of `rtl/pdp11/core/` for `kb11-cosim`, `tb/common/panel/` that of `rtl/common/panel/`. `tb/common/pl/` is the testbench of a core with its registers, for the driver of the PS. `tb/pdp10/gen/` has generated files |
| `fpga/` | Vivado scripts and constraints for the PYNQ-Z2. `fpga/pdp10/core/` builds `rtl/pdp10/core/` with `rtl/common/panel/`, `fpga/pdp11/core/` builds `rtl/pdp11/core/` with the same, `fpga/pdp11/core-path/` the timing experiment |
| `archive/` | Work that ended. `archive/ucode-core/` is the core with the KS10 data path, its tests, its driver and its documents. `archive/memprobe/` is the test of the memory path, `archive/core-path/` the timing experiment of the pipelined core. Do not maintain them, and do not build on their files in place: copy what a live part needs |
| `oracle/` | Pinned commits and patch files for the reference emulators |
| `3rdparty/` | Git submodules: `its` is the PDP-10/its fork with the build changes, `PYNQ-Z2` is the board data, `KS10FPGA` is the FPGA KS10 that is a reference for the data path (shallow), `kb11cc` is the C compiler for 2.11BSD. `kb11cc` must not need NeoPDP: its tests get the paths of `neokb11-exec` and of the files of 2.11BSD from outside |
| `its/` | The files that PDP-10/its needs under `build/<emulator>/` |
| `tests/` | Guest programs, scripts, saved random seeds, expected traces |
| `docs/` | The design documents, the proposals, the references, the records and the lists. `docs/pdp10/architecture.md`, "Documents", is the index. Among those of the KS10: `verification.md` (the tests and their results), `machine.md` (`ks10-machine`), `csl-model.md` (`ks10-csl`), `data-path.md` (the KS10 data path), `unknowns.md`, `discrepancies.md`, and the generated `regmap.md` |
| `references/` | Third-party manuals from `third-party.lock`, made by `make references`. Git ignores it |
| `third-party.lock` | Source URL and SHA-256 of each external file. The benchmarks have their own list, `tests/pdp11/bench/sources.lock`, because their GCC is large and only they need it |

Build output and downloaded files stay outside the repository tree, or in a
directory that `.gitignore` excludes.

`make gen` writes files from `spec/`: `rtl/pdp10/gen/`, `tb/pdp10/gen/`,
`emu/pdp10/ks10-core-pl/src/regmap.rs`, `emu/pdp10/pdp10/src/instructions.rs`,
`emu/pdp10/pdp10/src/impldef/table.rs`,
`emu/pdp10/ks10-machine/src/devregs.rs`, `docs/pdp10/regmap.md`, `docs/pdp10/instructions.md` and
`docs/pdp10/devices.md`. It also writes `emu/pdp10/ks10-core-uop/src/fields.rs` from the
field definitions of the ITS microcode, and `emu/pdp10/ks10-core-uop/src/ucode.rs`
from the microcode that `spec/pdp10/micro.py` assembles. It writes
`docs/pdp10/impldef.md` from `spec/pdp10/impldef.toml`, and
`emu/pdp10/ks10-machine/src/state.rs` and `docs/pdp10/state.md` from `spec/pdp10/state.toml`,
and `emu/pdp10/ks10-machine/src/ecc.rs` and `rtl/pdp10/gen/ks10_ecc_pkg.sv` from
`spec/pdp10/ecc.toml`, and `emu/pdp10/ks10-panel/src/table.rs`,
`rtl/pdp10/gen/panel_pkg.sv`, `rtl/pdp10/gen/panel_map.hex` and `rtl/pdp10/gen/panel_tiles.hex` from
`spec/pdp10/panel.toml`, and `emu/pdp11/kb11-panel/src/table.rs` and the same files in `rtl/pdp11/gen/` from
`spec/pdp11/panel.toml`.
It writes `emu/common/unibus-devices/src/devregs.rs` from `spec/common/unibus.toml`.
It writes `emu/pdp11/kb11-core-soft/src/instructions.rs`,
`emu/pdp11/kb11-machine/src/devregs.rs`, `emu/pdp11/kb11-core-pl/src/regmap.rs`,
`rtl/pdp11/gen/regmap_pkg.sv`, `tb/pdp11/gen/` and `docs/pdp11/regmap.md` from `spec/pdp11/`.
It also writes `docs/pdp10/console.md`, `docs/pdp11/console.md` and `docs/pdp11/kdb.md` from the command tables
of `emu/pdp10/neoks10`, `emu/pdp11/neokb11` and `emu/pdp11/kdb`. These files are in git, so that a build does not need
the generators. Do not edit them. If they are not current, `make check`
fails.

## Build and verification

`make` lists the targets. `Makefile` has those for all machines, and `mk/` the
others: `rtl.mk`, `pdp10.mk`, `pdp11.mk` and `oracle.mk`. If a test needs more than
some lines of shell, make it a script in `tests/`.

| Change | Run before the commit |
|---|---|
| A file in `spec/` | `make gen`, then all rows below |
| The software processor of the KS10 or a device | `make check` |
| The microcode-level model or the microcode | `make check`, `make microcode` |
| The model of the CSL board (`emu/pdp10/ks10-csl`) | `make check`, `make csl` |
| The PDP-11/70 (`emu/pdp11`) | `make -j verify-pdp11` |
| A file in a `common/` directory | The rows of both machines |
| A file in `rtl/` | `make check`, `make cosim`, and `make formal` for the changed module |
| A new behaviour in `rtl/` | Also `make mutate` for the changed module |
| Before a merge | `make -j verify` |
| A milestone, or a possible fault in a full system | `make its-build` |
| A file in `fpga/`, or a timing claim | `make synth` or `make synth-pdp11` (100 MHz; other clocks optional), and read the timing report |

The local disk images are not in the repository. These variables name them, on the
command line or in `local.mk`, which git ignores:

| Variable | Contents |
|---|---|
| `KS10_ITS_DISK` | `rp0.dsk` of the ITS build. The tapes of the build are next to it |
| `KB11_XXDP` | An RL01 image of XXDP+ |
| `KB11_RT11` | An RK05 image of RT-11 |
| `KB11_UNIX` | An RK05 image of Unix V5 |

The tests of 2.11BSD need no such variable. `make references` gets two installation tapes: that of the distribution, and that
of <https://github.com/NeoChen1024/2.11BSD>, which has all changes of the system for this machine. `make bsd-install` makes
the disk from the second one. The other targets make the disks that they need. `third-party.lock` and the `Makefile` name the
release of this tape.

- `make -j verify` runs `make check` and the rows of both machines as parallel jobs,
  after one build of the test programs. It continues after a failure and prints the
  output of each job together. `make verify-pdp10` is `check`, `microcode`,
  `diag-pdp10` and `its-boot`; `make verify-pdp11` is `check`, `diag-pdp11`,
  `rt11-boot`, `unix-boot`, `bsd-boot`, `bsd-ra92`, `bsd-net`, `bsd-lines` and `exec-pdp11`. A commit message can name them in place of
  their rows.
- `make check` is: format, lint, unit tests, a check that the generated
  files are current, and short random runs against the reference emulators.
- `make oracle-pdp10` builds the reference emulators of the KS10 (SIMH `pdp10-ks` and
  KLH10 `kn10-ks-its`, pinned in `oracle/*.pin`) with the trace patches of `oracle/`
  into `build/`. `make oracle-pdp11` gets the PDP-11 of SIMH from the network and
  builds it in the same way. `make check` uses them. Without one, it prints
  SKIPPED for it: a skip is not a pass.
- `make microcode` extracts the listing of the microcode from the dump tape of the ITS
  build (`output.tape`) and compares it with the assembly of `spec/pdp10/micro.py`. It
  also runs the tests of `emu/pdp10/ks10-core-uop` that need the disk: the RAM file on
  the disk and the boot of ITS. The other tests of the model use the
  generated microcode (`ucode.rs`) and are part of `make check`.
- `make diag-pdp10` and `make its-boot` have parts for one processor each: `diag-soft`,
  `diag-uop` and `diag-core`, and the `its-*` targets that `make` lists.
- `make mips` runs the fixed workload of `tests/pdp10/mips/` three times and prints the
  rate of the software processor in MIPS. `MIPS_CPU=uop` measures the microcode-level
  model. Give its output before and after a change that is for speed.
- `make csl` extracts the DEC 8080 console program (the ROM images of
  version 5.2 and the tape with its listing) from `references/` and runs
  the tests of `emu/pdp10/ks10-csl`. With `KS10_ITS_DISK`, a test also boots ITS.
- `make mem-trace` records the main memory cycles of the ITS boot on the
  microcode-level model and runs the cache model of `tb/pdp10/cachesim/` on them
  (Part A of `docs/pdp10/mem-path-experiment.md`).
- `make perf` runs the workload of `make mips`, a MacLisp loop and the FORTRAN programs
  of `tests/pdp10/perf/` on the performance model of the pipelined core
  (`docs/pdp10/perf-model.md`). It fails if the decoder of the model does not agree with
  the processor.
- `make perf-pdp11` runs the build of the Unix V5 kernel and a session of 2.11BSD on the
  performance model of the PDP-11 core (`docs/pdp11/perf-model.md`).
- `make perf-core-pdp11` runs samples of the same workloads on the Verilator model of the
  core, and compares each instruction with `kb11-core-soft`.
- `make diag-core-pdp11` runs the DEC diagnostics on the Verilator model of the PDP-11 core, with
  the same comparison. It takes some minutes.
- `make bench-pdp11` runs CoreMark, Dhrystone, Whetstone and `mnist` in 2.11BSD, from its own compiler, from `kb11cc` and from
  GCC (`docs/pdp11/benchmarks.md`). `make gcc-pdp11` builds that GCC from the network with `tests/pdp11/bench/gcc.patch`, and
  `make check-gcc-pdp11` tests it with random programs. These targets are not rows of the table above.
- `make libc-pdp11` builds the faster functions of `libc` in `neokb11-exec` and tests them (`docs/pdp11/libc.md`). Their sources are
  only in the repository of 2.11BSD for NeoKB11. `BSD_SOURCES` is the `/usr/src` that has them (default: that of the release). Run
  it after a change there.
- `make libfm-pdp11` does this for the mathematical functions (`docs/pdp11/libfm.md`). `make libfm-clocks-pdp11` gives their clocks
  on the core.
- `make exec-pdp11` runs programs of 2.11BSD in `neokb11-exec` and in 2.11BSD on the emulator. Their outputs and files must be
  the same (`docs/pdp11/exec.md`).
- `make system-pdp11` builds all programs of 2.11BSD with `kb11cc` and compares their outputs with those of the programs from the
  compiler of 2.11BSD. Then they build the system again (`docs/pdp11/exec.md`). Run it after a change of `kb11cc`.
- `make native-pdp11` lets `kb11cc` compile itself and the kernel in 2.11BSD, and tests this kernel (`docs/pdp11/exec.md`). Run
  it after a change of `kb11cc`.
- `make kernel-lto-pdp11` builds the kernel with `kb11cc -lto` and tests it (`docs/pdp11/exec.md`). It is a stress test of `kb11cc`: no other
  target uses this kernel.
- `make bsd-cc` puts `kb11cc` in the place of the compiler of 2.11BSD, which then builds itself again (`docs/pdp11/exec.md`). It
  needs the disk of `make native-pdp11`.
- `make perf-exec-pdp11` gives the clocks of the user mode of 19 common workloads of 2.11BSD on the core, by function. Give its
  output before and after a change of a library of 2.11BSD that is for speed. `WORKLOADS` selects some of them.
- `make perf-kernel-pdp11` runs the same workloads in 2.11BSD on the complete machine and gives the clocks of the kernel on the
  core, by function (`docs/pdp11/mca.md`, "The kernel"). Give its output before and after a change of the kernel that is for
  speed.
- `make cross` builds the programs of `emu/`, without those with a window, for the board
  (armv7, musl, static), and runs their lint and unit tests for that target (qemu-arm).
- `make cosim` has seven parts. `cosim-core` compares the pipelined core with
  `ks10-core-soft` on random programs (`CORE_RECORDS` instructions for each seed of
  `COSIM_SEEDS`). `cosim-pl` runs short programs with the driver of the PS on the
  Verilator model of the core with its registers. `cosim-panel` compares the picture
  of `rtl/common/panel/` with that of `emu/common/front-panel`, for two layouts. `cosim-pdp11`
  compares the core of the PDP-11 with `kb11-core-soft` on random programs, with floating point from the
  seed 100 on, the work of a system from the seed 200 on, writes into their own instructions from the seed 300 on and the stops of a debugger from the seed 400 on, and on those of
  `tests/pdp11/core-seeds.txt`, which found an error before. `cosim-pl-pdp11` runs random programs
  with devices with the driver of the PS on the Verilator model of the PDP-11 core with its
  registers. `clocks-pdp11` compares the clocks of the programs in `tests/pdp11/clocks/` with `clocks.txt`. It needs the
  assembler of `make gcc-pdp11`, and prints SKIPPED without it. `cosim-exec-pdp11` runs all instructions of some programs of
  2.11BSD, for example of its C compiler, with `neokb11-exec` on the core, with the same comparison.
- `make rt11-boot-pl`, `make unix-boot-pl` and `make bsd-boot-pl` run the sessions of the PDP-11 on that
  model and on the emulator. The last one takes about an hour.
- `make formal MODULE=<name>` runs `tb/pdp10/core/<name>.sby`: `pdp10_mem` and
  `pdp10_regs` have a proof. `make mutate MODULE=<file>` mutates
  `rtl/pdp10/core/<file>.sv`, `rtl/pdp11/core/<file>.sv` or `rtl/common/panel/<file>.sv`, for
  example `pdp10_core`.
- `make synth` builds the core with the front panel for each period in `PERIODS`
  (default: 10 ns), and for 10 ns the bitstream `core.bit`. Read `groups.rpt` and `timing.rpt`.
  `make synth-pdp11` does this for the core of the PDP-11 with its front panel. Its setup time must be right for the
  speed grade -2 (`timing-2.rpt`; `docs/pdp11/core.md`, "The speed grade").
- Run heavy jobs (synthesis, formal proofs, the ITS build) with `nice -n 19`.
- Do not change a file that a test or a synthesis in progress reads.
- State in the commit message which rows you ran. Do not state a result that
  you did not see.

## Tests

- An expected result comes from a different implementation or from recorded
  data. It does not come from the code under test alone.
- The software processor and the logic can have the same error. Their
  agreement is not evidence that one of them is correct.
- A regression test must fail without its fix. Make sure of this before the
  commit.
- Do not change a test to make it pass, unless the test is wrong. Then give
  the source that shows the error.
- Do not add a special case for the input of a test.
- A random test that fails goes into `tests/` with its seed.
- For a new behaviour in the logic, make mutants. A test set that kills no
  mutant of the new code is not sufficient.
- A formal proof has a time limit. A timeout is not a pass and not a fail.
  Report it as a timeout.
- The reference emulators and KS10FPGA are external. Pin them by commit
  in `oracle/`. Keep the trace hook as a patch file. You can read their
  source. Do not copy it.

## Rules for the emulator (Rust)

- A guest program can never cause a panic or a crash of the emulator. A
  guest error is a guest trap or a console message.
- The modes for tests are deterministic: the `ks10-machine` and `ks10-core-soft` libraries, and
  `neoks10 run --pace fast` or `realtime`. In them, all input that
  changes with time (clock, terminal, network) goes through one layer that
  can record and replay it. This layer must exist and work.
- The mode for daily use (`--pace normal`) does not need to be
  repeatable. Tests do not use it.
- One `Machine` structure owns all state. Do not use `Rc<RefCell<_>>`.
- A 36-bit word is its own type. Do not pass guest words as a bare `u64`.
- `unsafe` is permitted in one place only: the module for `mmap` and for
  the PL registers (`plio::mmio`).
- Do not add a dependency without the approval of the owner. Do not use an
  asynchronous runtime.
- Decoders and constants come from `spec/`. Do not write a second copy by
  hand.
- Device I/O reads and writes the guest memory directly with `pread` and
  `pwrite`. Do not use `O_DIRECT`.
- The disk image keeps 8 bytes for each word. The tape image keeps the
  format that the ITS tools write. A converter gives the formats of other
  emulators.

## Rules for the logic (SystemVerilog)

- The core in the PL is a pipelined PDP-10 of its own design. It follows
  levels A and B of `docs/pdp10/conformance.md`. It does not run microcode, and
  it does not copy the timing or the internal state of a KS10.
- The core runs ITS first. Keep TOPS-10 and TOPS-20 possible: put the
  functions that differ between the systems into parts with a clear
  boundary (`docs/pdp10/architecture.md`, "Design decisions", decision 4).
- The core gives a record at each completed instruction. The
  co-simulation compares it with `ks10-core-soft`.
- The console is the high-level console on the PS
  (`docs/pdp10/console-interface.md`). The DEC 8080 program runs only in a model
  of the 8080, in tests.
- The register map comes from `spec/pdp10/regmap.*`.
- The PS maps the guest memory without the CPU cache. If you change this,
  you must show how the PS and the PL see the same data.
- A read from the PL cache must not pass a queued write to the same address.
- The front panel is a display only. It must not change the state of the
  processor.

## Conventions

- Bits of a guest word have the DEC numbers: bit 0 is the most significant
  bit, and bit 35 is the least significant bit.
- Guest addresses and guest values are octal in logs, messages and
  documents. Use the helper functions for bit fields and for octal text.
- Memory sizes use IEC units (Ki, Mi, Gi). Mass storage uses SI units.
  State if a size is in words or in bytes.
- Code, comments, messages and documents are in English.

## Board and outside effects

- Load the PL through JTAG or from Linux. Do not write the configuration
  flash unless the owner tells you to do so.
- A command that has an effect outside the board needs the permission of the
  owner in that session. Examples: a connection to a real LAN, a connection
  to the public Chaosnet, a write to a storage medium.
- Automatic tests do not use an outside network.

## Publication and privacy

- You can commit and push without the permission of the owner. Run the
  checks of "Build and verification" first. The project is an experiment
  with no releases.

Do not put these items into a file of the repository or into a commit
message: host names, user names, home directory paths, IP addresses, MAC
addresses, serial numbers.

## Third-party material

- Manuals, diagnostics, system images, and the output of vendor tools stay
  out of the repository.
- For each such file, `third-party.lock` has the URL and the SHA-256. Use a
  bitsavers.org link when one exists.
- Do not invent a URL. If you did not open the link, do not write it.

## Writing

Commit subjects have the form `type(scope): summary`, in the imperative
mood, with no period at the end. The body tells why, and which tests ran.

Documents reflect the current design and state, not a chronological log of
development steps, intermediate prototypes, or superseded builds. Keep history
in git. When a design changes, remove or rewrite the old text; retain past
decisions or numbers only when they explain a constraint that still matters.

### Document language

Documents use simple technical English. Apply these sentence rules to
approximately 80% of the sentences, using standard technical terminology rather
than a restricted vocabulary:

- One statement in each sentence.
- A maximum of 25 words in a descriptive sentence, and 20 words in a step.
- Active voice and present tense.
- Put the condition first: "If the queue is full, the core stops."
- A maximum of 3 nouns together, and 6 sentences in a paragraph.
- Use standard hardware and CS terms (for example: retire, flush, redirect,
  invalidate, mispredict, stall) instead of awkward circumlocutions.
- No metaphors, no idioms, no Latin abbreviations.
- Numbers have units.
- Technical names stay as they are.

### Voice of the documents

`README.md`, `docs/` and the comments in code are public. They are in the
voice of the author of the project.

- Do not write "the owner", "the agent", "the session", or "approved by".
  These words belong to the work rules in this file.
- Write a decision as a design decision with its date. Give the reason,
  not the person who decided.
- Do not repeat a rule of this file in a document. If a document needs
  the rule, link to this file.
- `README.md` is for visitors. Keep it short: a picture, what is in the
  repository, a quick start, how it is tested, some numbers, and links.
  Details go to `docs/`. It has a plain engineering tone and can use the
  first person. The rules of "Document language" do not apply to it. Its
  numbers are measurements, or have a link to their source.
