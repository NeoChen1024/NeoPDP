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

[2.11BSD for NeoKB11](https://github.com/NeoChen1024/2.11BSD) has the changes that are done.

**[measured]** 2026-12-31, `kernel.py --samples 96` with the system of `make bsd-install`: the kernel has 33 % of the clocks as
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
compiles itself and the kernel (`make native-pdp11`), and it takes the place of `cc` and builds the system again (`make bsd-cc`).

Its linker, `kld`, writes the same programs as `ld`. With `-lto`, it optimizes a complete program: it removes functions that the
program does not reach, and gives functions with known callers a faster convention. All programs of 2.11BSD fit then.
Its preprocessor, `kcpp`, takes the place of `/lib/cpp`, and its assembler, `kas`, that of `/bin/as`.
[`docs/linker.md`](https://github.com/NeoChen1024/kb11cc/blob/master/docs/linker.md) has the measurements and the other steps.

### 5. Temporary paged memory (`libtmpmem`)

Large programs or ports can exceed the 64 KiB data space of a toolchain pass (`kld`, `klto`, `kcpp`, or `kas`) or user
program. Rather than using the 2.11BSD-only `libvmf`, a proposed portable C89 library (`libtmpmem`) pages large tables to a
temporary file. On 2.11BSD, this file uses the 1 MiB `/tmp` RAM disk (or `TMPDIR` as fallback):

- **Append-only blob pool (`tm_blob`).** Stores string pools, macro bodies, inline IR, and debug strings. Full pages flush
  sequentially and become read-only, avoiding dirty tracking and writeback.
- **Fixed-size paged array (`tm_vec`).** Stores symbol and relocation tables with elements aligned inside a page so no entry
  crosses a boundary. Separate read (`tm_ro`) and write (`tm_mut`) calls mark dirty pages automatically, with a small tag
  cache for fast hits.
- **Portability and safety.** The library unlinks its backing file on open so crashes leave no temporary files. On a host
  computer, a large cache avoids swapping, while a 1-page stress mode with AddressSanitizer catches stale pointers.
- **Scope.** Targets large symbol tables, string pools, macro stores, and ports. Hot arrays in `k2` and `k4` keep plain
  memory and statement-level splitting (`piece.c`).

### Open questions

- Where the ports are: in this repository, or in that of 2.11BSD.
- Which ports are first.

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

### 4. Debug tables and `kdb`

The debugger of `neokb11` shows no source lines and no C types, and 2.11BSD itself has only `adb`. A proposed debug format and
two `kdb` front ends address both with no runtime cost to the guest.

**Shared `a.out` tail sections.** Behind the string table of an `a.out` file, `kld` can append tagged `(magic, length)`
sections beside any LTO IR section. The 2.11BSD kernel and `/boot` ignore this tail, so guest RAM and runtime overhead are
zero. `kb11cc -g` and `kas` supply two incremental tables:

- **Compact line table.** Delta-encoded `(PC, file, line)` records enable source listing, `file:line` breakpoints, and line
  stepping under both `-O0` and `-O`.
- **Mini-BTF type and variable table.** A compact C type table (structs, fields, offsets, and bitfields) plus variable
  locations enables typed display (`p *bp`). Local locations are exact under `-O0` (frame slots). Tracking register live
  ranges under `-O` is a later step.

What these tables need, and where they are:

- **The line table goes through `kas`.** The output of the front end has no line numbers now, and `as` of 2.11BSD has no way to
  put them into an object.
- **`strip` cuts everything behind the string table,** and most Makefiles of `/usr/src` install with `install -s`. So `kld`, or
  a `strip` of `kb11cc`, can write the tables to a file of their own, `PROGRAM.kdbg`. The installed program stays small, and
  both `kdb` read this file. A checksum in it shows if it belongs to the program.
- **An unwind table is not necessary.** `bt` and `cpu finish` calculate the depth of the stack from the code of a function
  ([`debugger.md`](debugger.md), "The calls"). A native `kdb` can do the same.

`kas` is there. The order of the rest is the line table, `kdb` on the host, and then the types and the native `kdb`.

**Two `kdb` front ends sharing the format:**

- **Host/PS `kdb` (control socket).** Connects to `neokb11` over the JSON control socket to debug both the kernel and
  userland with hardware breakpoints, watchpoints, and trace. It keeps 2.11BSD kernel views (`ps`, buffers, overlays)
  outside the emulator, and can provide a TUI or a Debug Adapter Protocol adapter.
- **Native 2.11BSD `kdb` (`ptrace`).** Runs inside 2.11BSD as a replacement for `adb` on userland programs and `/dev/kmem`.
  It reads the `a.out` tail tables on demand with `lseek` and binary search to fit inside 64 KiB D-space.

## The core

- **A longer ring for the stores.** With 8 places in place of 16, five of seven small C programs are 4 % to 17 % slower
  **[measured]** (2026-12-30, Verilator). The effect and the size of 32 places are not known.
- **The programs of `tests/pdp11/core-seeds.txt`.** A change of the timing can make a program useless: that for `MUL`
  did not find its error any more after the second integer unit. The other ones need a check with their old errors.
