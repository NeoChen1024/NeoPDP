# NeoKB11: proposed work

This document lists work that is proposed and not started. The order is a proposal too. When an item is done, its
result goes into the document of that part, and the item leaves this list.

## HPC 2.11BSD

The goal is a 2.11BSD that uses the core in the PL as well as possible. The guest changes, not the core.

[`kb11-mca`](mca.md) gives the clocks of a function on this core.

**[measured]** 2026-12-30, the clocks of one call with warm caches, on the Verilator model of the core. The functions are those of `libc.a` of patch level 500:

| Function | Instructions | Clocks | IPC |
|---|---|---|---|
| `strlen`, 1000 bytes | 2006 | 1016 | 1.97 |
| `bcopy`, 1000 bytes, even addresses | 654 | 617 | 1.06 |
| `memcpy`, 1000 bytes | 3029 | 1528 | 1.98 |
| Entry and exit of a function of `cc` (`csv`, `cret`) | 19 | 12 | 1.58 |

The number of instructions is a bad measure: `bcopy` has a third of the instructions of `strlen`, but 61 % of its clocks.

**[measured]** 2026-12-30, `make perf-exec-pdp11`: the part of the functions of the libraries in the clocks of the user mode,
as the mean of 19 workloads with the same weight. The first column has the system of patch level 500, and the other ones the
same system with the functions of [`libc.md`](libc.md) and [`libfm.md`](libfm.md):

| Function | Original | New | Workloads with 1 % or more | Largest part |
|---|---|---|---|---|
| `cret` and `csv` | 14.4 % | 13.6 % | 19 | `nroff` 24 %, `sh` and `tbl` 23 % |
| The work of `printf` | 13.4 % | 11.1 % | 11 | `diff` 47 %, `ls -lR` 43 % |
| The divisions of `long` | 3.1 % | 0.6 % | 3 | `spell` 3 % |
| `fputc` | 2.7 % | 0.0 % | 0 | |
| `fgets` | 1.4 % | 0.6 % | 2 | `spell` 7 %, `sort` 5 % |
| `memcpy` and `bcopy` | 0.7 % | 1.0 % | 6 | `tar` 9 % |
| `strlen` | 0.6 % | 0.7 % | 6 | `sort` 4 % |
| `offtime`, for the date of a file | 0.5 % | 0.9 % | 2 | `ls -lR` 13 % |

### 1. `libc`

[`libc.md`](libc.md) has the functions that are done: `printf`, the divisions, `fgets`, `fputc` and `putc`. The next ones:

- `csv` and `cret` have 19 instructions for each call of a function. A program needs them because `cc` calls them, so only
  the compiler can make them unnecessary.
- `offtime` calculates a date with divisions of `long`.
- `memcpy`, `bcopy` and `strlen` are short, and their parts are small.
- `malloc` uses circular next-fit with a 2-byte header and does not merge a trailing free block into an `sbrk` growth. It
  also aligns each `sbrk` growth to 1024 bytes without a smaller retry, and never shrinks the heap with a negative `sbrk`.
  Its `realloc` frees the block first, so a failed growth loses the data, and `free(NULL)` is unsafe. Programs near 64 KiB,
  for example `cpp` or `kb11cc`, can fail because of this. Proposed directions, keeping the 2-byte header and low static
  data ([`libc.md`](libc.md), "Size"):
  - Measure call counts, clock share, and peak `brk` across the 19 workloads and heap-heavy tools (`kb11cc`, `cpp`, `awk`,
    `diff`, `sort`, `yacc`, `nroff`). Check whether any `/usr/src` program relies on `realloc` after `free`.
    **[measured]** 2026-12-31, the calls of ten programs in a model of `malloc` (`cpp` for two files, `awk`, `lex`, `make`,
    `ctags`, `diff`, `sort`, `ls -lR`, and the front end of `kb11cc`): a call looks at 2 to 11 blocks. With first-fit or
    best-fit from the first block, it looks at 5 to 650. The largest memory is then the same in most of them. It is 5 KiB
    smaller in `ls -lR`, and 4 KiB larger in `diff` with best-fit. The use of the free block at the end saves 1 or 2 KiB in
    `ls -lR`, `diff`, `lex` and `sort`. The part of the clocks, a smaller retry and a smaller heap are not measured.
  - Evaluate address-ordered best-fit with an exact-fit early exit, plus trailing free-block reuse, smaller-increment retry,
    and heap shrinking on `sbrk`.
  - Add `free(NULL)` safety, `realloc(NULL, n)`, and in-place or backward-sliding `realloc` that preserves data on failure.

### 2. The kernel

`tests/pdp11/211bsd/kernel/` has the changes that are done ([2.11BSD](architecture.md#211bsd)).

**[measured]** 2026-12-31, `kernel.py --samples 96` with the system of `make bsd-world`: the kernel has 33 % of the clocks as
the mean of the 19 workloads with the same weight. It has less than 15 % for `awk` and `sed`, and more than 70 % for `find`,
`tar` and `yacc`. The functions with the most clocks:

| Function | Mean part of all clocks | Largest part | Cause |
|---|---|---|---|
| `fmove` | 3.8 % | `tar` 10 % | The copy between the kernel and a program |
| `namei` | 3.5 % | `find` 27 %, `ls -lR` 18 % | The work for each entry of a directory, with offsets of 32 bits |
| `copy` | 2.8 % | `yacc` 19 % | The copy of the memory of a process |
| `ovhndlr` | 1.8 % | `sh` 8 % | A call between overlays writes the two registers of the page, and the return does this again |
| `getblk` | 1.5 % | `find` 3 % | |
| `sureg` | 0.9 % | `tar` 4 % | The registers of the memory management for a process |

A write to a PAR or PDR costs 6 to 9 clocks **[measured]** (2026-12-30, a loop on the Verilator model). `namei` and the copies
between the kernel and a program are the next candidates.

A constant PDR for all overlays makes `sh` 2 % faster. This change is not used: the hardware then does not stop code that runs
past the end of an overlay. A change for speed must keep each check of the hardware and of the kernel.
[`debugger.md`](debugger.md) has the tools to find an error.

### 3. Ports

A list of sources with their hashes, a patch for each program, and a script that builds and installs it. 2.11BSD already
has third-party programs in `/usr/src/new` and `/usr/src/local`.

### 4. A C compiler and toolchain

[kb11cc](https://github.com/NeoChen1024/kb11cc) (`3rdparty/kb11cc`) is an optimizing C compiler for 2.11BSD that also runs on
2.11BSD. Its `docs/design.md` has the plan, the stages, the measurements and the known limits. It compiles all programs of
2.11BSD, and `make system-pdp11` ([`exec.md`](exec.md), "The complete system") compares them with those of `cc`. In 2.11BSD, it
compiles itself and the kernel (`make native-pdp11`). It does not yet take the place of `cc` in the system.

Proposed toolchain work after stages 3 and 4:

- **A modern preprocessor (`kcpp`).** Replace the pre-ANSI `/lib/cpp` of 2.11BSD with a C89/C99 preprocessor (`#`, `##`,
  `__VA_ARGS__`, and standard macro expansion). Keep a `-trad` mode for the older macros in `/usr/src`.
- **A new `a.out` linker (`kld`).** Replace `/bin/ld` with a linker for 2.11BSD `a.out` formats (`0407`, `0410`, `0411`,
  `0430`, and `0431` with overlays). The linker accepts both object files and `kb11cc` IR archives. Makefiles that call `ld`
  directly then need no changes, and cross-linking runs without `neokb11-exec`.
- **Static ThinLTO and dead-function elimination.** Because 2.11BSD has no dynamic linking, store `libc` and `libm` C
  functions as IR archives alongside hand-written `.s` objects. Before code generation, mark reachable functions and data
  objects from entry points (as `--gc-sections` and `--as-needed`), and drop unused code and library dependencies. Run
  summary-based ThinLTO within 64 KiB D-space for cross-file register arguments, callee clobber tracking, removal of unused
  ABI stubs, and optional overlay packing.

### Open questions

- Where the patches and the ports are: in this repository, or in a separate repository for 2.11BSD.
- Which ports are first.
- Whether `kcpp` and `kld` live in `kb11cc` or in a separate toolchain repository.

## A debugger

The goal is a debugger for the kernel and the programs of 2.11BSD, on the emulator and on the core in the PL. The scope, the
commands and the order of the steps are a proposal. This work comes before the changes of the kernel ("HPC 2.11BSD"), because
an error of a kernel is easier to find with it.

[`debugger.md`](debugger.md) describes what is built. The rest is here.

Principles:

- The debugger is in the operator console, with its commands also on the JSON control socket
  ([`engine.md`](../common/engine.md)). A stub for GDB is not the first step: separate I and D spaces, the overlays of
  2.11BSD and words of 36 bits do not fit it well. An adapter for the Debug Adapter Protocol can use the socket later.
- The guest does not see the debugger. It changes no state of the guest and nothing in a record. If it is off, the software
  processor must not be slower.
- Both machines have the same names for the same commands, as `break set` and `watch set`.
- The commands need few keys: a frequent one has a short form, for example `b` for `break set`.

### 1. `neokb11-exec`

`kb11-debug` has no part of `neokb11`, so `neokb11-exec` can use it too: `bt` at an error of a program, the same commands and
stops, and a stop at a system call.

### 2. A longer trace

- The software processor can keep more for each instruction, for example the registers and the references.
- The core in the PL can stop the ring at an event, so that it has what came before an error of a program.

### 3. Other systems

The debugger is also for RT-11, XXDP+, programs without a system, and later ITS on the KS10. Two parts are there: the names of
Unix V5, and an overlay is looked for only if the file of the names has overlays. These parts are proposed:

- **A table of names as text:** a line has an octal address, with a space before it if it is necessary, and a name. The output
  of `nm` is similar. RT-11, XXDP+ and ITS have other formats for their maps and listings. Before a parser, look at a real
  file of each one: a small converter outside of the emulator can be sufficient.
- **`bt scan`:** a search on the stack for words that are the address behind a `JSR` in the instructions of the mode. It is for
  assembly, which has no chain of R5. A word can look like a return address and be none, so the output says that it is a
  guess. For the KS10, `PUSHJ` has the part of `JSR`.
- **A common part for both machines:** the table of the names can move to `emu/common/` when the KS10 uses it. An address of
  the KS10 has 18 bits, and it has other spaces.

The structures of a system, for example the processes of 2.11BSD or the monitor of RT-11, stay out of the emulator. A script
can read them through the control socket, with `sym find` and `mem peek`.

## The core

- **A longer ring for the stores.** With 8 places in place of 16, five of seven small C programs are 4 % to 17 % slower
  **[measured]** (2026-12-30, Verilator). The effect and the size of 32 places are not known.
- **The programs of `tests/pdp11/core-seeds.txt`.** A change of the timing can make a program useless: that for `MUL`
  did not find its error any more after the second integer unit. The other ones need a check with their old errors.
