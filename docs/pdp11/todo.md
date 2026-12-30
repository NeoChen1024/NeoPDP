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
as the mean of 19 workloads with the same weight, and the workloads in which a function has 1 % or more:

| Function | Mean | Workloads | Largest part |
|---|---|---|---|
| `__svfprintf`, the work of `printf` | 12.7 % | 12 | `ls -lR` 47 %, `wc` and `od` 41 % |
| `cret` and `csv` | 14.4 % | 19 | `nroff` 25 %, `sh` 25 %, `csh` 23 % |
| The divisions of `long`, such as `ulrem` and `uldiv` | 4.3 % | 12 | `diff` 22 % |
| `fputc` | 2.7 % | 9 | `find` 12 % |
| `fgets` | 1.8 % | 3 | `sort` 30 % |
| `strlen` | 0.7 % | 3 | `sort` 8 % |
| `memcpy` and `bcopy` | 1.1 % | 5 | `spell` 8 % |

**[measured]** 2026-12-30, `time` in 2.11BSD on the emulator, where each instruction takes 1 µs: the kernel has 24 % of the
time as the mean of the same workloads. It has less than 10 % for `sort`, `sed`, `awk` and `diff`, and more than 60 % for
`sh`, `tar` and `find`.

### 1. `libc`

The order is that of the table.

- `printf` compares each character of the format, also of normal text, with a table from its start. This loop has almost
  half of the clocks of `__svfprintf` in `ls -lR`. It writes normal text character by character, and it does two
  divisions of `long` for each digit.
- A division of `long` can use `DIV` if the numbers are small enough.
- `fgets` can look for the end of the line in the buffer, and copy the line in one part.
- `csv` and `cret` have 19 instructions for each call of a function. A program needs them because `cc` calls them.
- [`libfm`](libfm.md) has the faster functions of `libm`. `gamma`, `erf` and the Bessel functions are still those of the
  system.

A program of the system gets a faster function only if it is linked again.

### 2. The kernel

The candidates are `copy`, `fmove` and `clear`, `csv` and `cret`, and `namei`. **[measured]** 2026-12-30, `kb11-core-soft`: in
a build of the 2.11BSD kernel, 17 % of the instructions are in the kernel. Of those, 30 % copy or clear memory, 14 % are
the entry and exit of C functions and the change of overlays, and 14 % look up file names. The patch of the disk driver in `tests/pdp11/211bsd/kernel.script` is an example.

### 3. Ports

A list of sources with their hashes, a patch for each program, and a script that builds and installs it. 2.11BSD already
has third-party programs in `/usr/src/new` and `/usr/src/local`.

### 4. A C compiler (HPCC)

An optimizing compiler that runs on 2.11BSD itself and can compile the complete system. It is the largest item. The user
mode of a build is the compiler and its tools, so a compiler that compiles itself better makes a build faster. The old
`cc` has three registers for variables, and `c2` is only a peephole optimizer.

### Open questions

- Where the patches and the ports are: in this repository, or in a separate repository for 2.11BSD.
- Whether faster functions of `libc` replace those in `libc.a`, or are in a second library as `libfm`. Which programs of the
  system are then linked again.
- Which ports are first.

## The core

- **A longer ring for the stores.** With 8 places in place of 16, five of seven small C programs are 4 % to 17 % slower
  **[measured]** (2026-12-30, Verilator). The effect and the size of 32 places are not known.
- **The programs of `tests/pdp11/core-seeds.txt`.** A change of the timing can make a program useless: that for `MUL`
  did not find its error any more after the second integer unit. The other ones need a check with their old errors.
