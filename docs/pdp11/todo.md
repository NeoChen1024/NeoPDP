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
program. `src/tmpmem.c` of kb11cc pages a pool of strings to a temporary file. `klto` and `kld` keep their names in it. Rather
than using the 2.11BSD-only `libvmf`, a proposed portable C89 library (`libtmpmem`) extends this to other tables and programs:

- **Append-only blob pool (`tm_blob`).** The pool of `tmpmem.c` can also store macro bodies, inline IR, and debug strings.
- **Fixed-size paged array (`tm_vec`).** Stores symbol and relocation tables with elements aligned inside a page so no entry
  crosses a boundary. Separate read (`tm_ro`) and write (`tm_mut`) calls mark dirty pages automatically, with a small tag
  cache for fast hits.
- **Portability and safety.** The library unlinks its backing file on open so crashes leave no temporary files. On a host
  computer, a large cache avoids swapping, while a 1-page stress mode with AddressSanitizer catches stale pointers.
- **Scope.** Targets large symbol tables, string pools, macro stores, and ports. Hot arrays in `k2` and `k4` keep plain
  memory and statement-level splitting (`piece.c`).

### Open questions

- If the kernel is built with `-lto`. A trial has 0.8 % fewer clocks for the 19 workloads, and it needs more steps in the build
  ([`docs/linker.md`](https://github.com/NeoChen1024/kb11cc/blob/master/docs/linker.md), "The kernel").
- Where the ports are: in this repository, or in that of 2.11BSD.
- Which ports are first.

## A debugger

The goal is a debugger for the kernel and the programs of 2.11BSD, on the emulator and on the core in the PL. The scope, the
commands and the order of the steps are a proposal. This work comes before the changes of the kernel ("HPC 2.11BSD"), because
an error of a kernel is easier to find with it.

[`debugger.md`](debugger.md) describes what is built. The rest is here.

Principles:

- The emulator knows addresses, pages and stops, but no names and no operating system. All that is of a program or of its
  system is in `kdb`, which uses the JSON control socket ([`engine.md`](../common/engine.md)). A stub for GDB is not the first step: separate I and D spaces, the overlays of
  2.11BSD and words of 36 bits do not fit it well. An adapter for the Debug Adapter Protocol can use the socket later.
- The guest does not see the debugger. It changes no state of the guest and nothing in a record. If it is off, the software
  processor must not be slower.
- Both machines have the same names for the same commands, as `break set` and `watch set`.
- The commands need few keys: a frequent one has a short form, for example `b` for `break set`.

### 1. `neokb11-exec`

`kb11-debug` has no part of an emulator, so `neokb11-exec` can use it too: `bt` at an error of a program, the same commands and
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

The structures of a system, for example the processes of 2.11BSD or the monitor of RT-11, are for `kdb` or for a front end of
their own, and stay out of the emulator.

### 4. `kdb` in 2.11BSD

kb11cc has a `kdb` that runs in 2.11BSD
([`docs/kdb.md`](https://github.com/NeoChen1024/kb11cc/blob/master/docs/kdb.md)). It debugs a program with `ptrace`, and reads the
same file `PROGRAM.kdbg` as `kdb` on the host ([`debugger.md`](debugger.md)). `kdb -k` shows the running kernel.

These parts are proposed for both:

- **Variables with the optimizer:** the table has them only for `-O0`. With `-O`, a variable can be in a register, in the frame or
  nowhere, and this changes in the function. The table then needs the ranges of the addresses for each place.
- **The calls from the supervisor mode:** `bt PID` ends where the part for the network calls the kernel. The next calls are on
  the stack of that mode.
- **Another display:** windows, or an adapter for the Debug Adapter Protocol.

## The core

- **A longer ring for the stores.** With 8 places in place of 16, five of seven small C programs are 4 % to 17 % slower
  **[measured]** (2026-12-30, Verilator). The effect and the size of 32 places are not known.
- **The programs of `tests/pdp11/core-seeds.txt`.** A change of the timing can make a program useless: that for `MUL`
  did not find its error any more after the second integer unit. The other ones need a check with their old errors.

## Memory above 4 MiB

The PDP-11/70 addresses 4 MiB with 22 bits, leaving 3,840 KiB of RAM below the 256 KiB Unibus space. The reserved DDR
region of the PL interface has 16 MiB ([`regmap.md`](regmap.md)), so 12.25 MiB stay unused. This section proposes two
complementary extensions: larger MMU clicks for guest RAM, and a PS memory device outside the PL region.

### 1. Larger MMU clicks

An unused bit of `MMR3` (bits 15 to 6, or bit 3) selects a wider click size without changing the 16-bit `PAR`
registers. If this bit is clear, the core and the emulator keep 64-byte clicks for unmodified systems and DEC
diagnostics. `PDR` length checks keep their 64-byte granularity, so page bounds work as before.

The proposal considers two click sizes:

- **512-byte clicks (`PAR << 9`, 25 bits, primary proposal).** This gives 32 MiB of physical address space and
  matches the 512-byte disk sector size. It keeps headroom if a future board interface widens the reserved DDR region.
  Inside the current 16 MiB PL region, guest RAM caps at 15.75 MiB (16,128 KiB) below the 256 KiB Unibus space.
  Because `0x1F000000` is aligned to 16 MiB, accesses below 16 MiB concatenate `base[31:24]` with the physical address
  without an adder.
- **256-byte clicks (`PAR << 8`, 24 bits, timing fallback).** If 25-bit addresses miss 100 MHz timing in the PL core,
  256-byte clicks cover the 16 MiB PL region directly.

Impact on the hardware and on 2.11BSD:

- **Caches and branch tables.** Both caches have 1024 sets (`kb11_fetch.sv`, `kb11_dcache.sv`). Valid plus tag bits
  grow from 8 to 10 (24-bit) or 11 (25-bit), fitting in the same 1024x18 RAMB18 blocks. In `kb11_fetch.sv`, `goal_t`
  grows from 32 bits to 34 or 35 bits and still fits in one 1024x36 RAMB36 for `indirect`. If the speculative BTB
  `tag` stays 9 bits, `target_t` grows from 49 to 52 bits at 25 bits. This adds no BRAM and avoids widening the tag
  comparator.
- **Store queue.** Address translation still leaves bits 5:0 unchanged, so the X-stage pre-compare in
  [`core.md`](core.md) keeps working.
- **PS/PL registers.** `WATCH0` and `WATCH1` grow from 23 bits to 25 or 26 bits, fitting in 32 bits. `memory_top` in
  `STATE` slot 10 holds 16-bit units of 64 bytes today and must scale or widen for memory above 4 MiB. `FORGET` uses
  30 bits today: 17 line bits and 13 count bits. 24-bit addresses fit in 32 bits (19 line bits and 13 count bits).
  25-bit addresses need 20 line bits, so shrinking `LINES` to 12 bits (4,095 lines per write) keeps `FORGET` in 32
  bits.
- **DMA.** `RH70` `BAE` (`017776750`) and the high words of the Unibus map already have 10 unused upper bits.
  Unmasking them covers up to 32-bit physical addresses without new device registers.
- **2.11BSD.** Kernel click numbers (`memaddr`, `coremap`, `p_addr`) stay 16 bits wide. An optional system call can
  map one 8 KiB user D-space page (for example page 7) as a bank window into extended RAM. Programs near the 64 KiB
  limit (`kld`, `klto`, `kcpp`, `kdb`, or ports) can use this window for large tables.

### 2. A PS memory device

A memory device on the PS allocates backing storage from Linux RAM (`3rdparty/PYNQ-Z2/docs/pl-interface.md`), outside
the 16 MiB DDR region of the PL. The guest transfers blocks by DMA into guest RAM, in the same way as an `RH70` disk.
This adds no logic to the PL core and does not affect 100 MHz timing.

In 2.11BSD, this device can host `/tmp` (currently a 1 MiB RAM disk in guest RAM) and optional swap or scratch space.
Moving `/tmp` off guest RAM frees main memory and scales temporary storage to tens of MiB for `-lto`, `libtmpmem`,
and ports.

### Open questions

- Which `MMR3` bit enables extended clicks, and whether 25-bit addresses close 100 MHz timing (`-2` setup, `-1` hold)
  in `kb11_core.sv` and `kb11_fetch.sv`.
- If the design uses 25-bit clicks, whether `FORGET` shrinks `LINES` from 13 to 12 bits or splits into two registers.
- Whether guest RAM reserves the top 256 KiB Unibus space (15.75 MiB RAM) or only the 8 KiB I/O page (16,376 KiB
  RAM).
- Whether the PS memory device exposes a block interface (like a disk) or also a register window for small accesses.
