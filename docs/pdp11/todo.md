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

**[measured]** 2026-12-30, `kb11-core-soft`: in a build of the 2.11BSD kernel, 82 % of the instructions are in user
mode, and 17 % are in the kernel. Of those in the kernel, 30 % copy or clear memory, 14 % are the entry and exit of C
functions and the change of overlays, and 14 % look up file names.

### 1. `libc`

- `memcpy` can use the word loop of `bcopy`.
- [`libfm`](libfm.md) has the faster functions of `libm`. `gamma`, `erf` and the Bessel functions are still those of the
  system.

### 2. The kernel

The candidates are `copy`, `fmove` and `clear`, `csv` and `cret`, and `namei`. The gain is limited: the kernel has 17 % of
the instructions of a build. The patch of the disk driver in `tests/pdp11/211bsd/kernel.script` is an example.

### 3. Ports

A list of sources with their hashes, a patch for each program, and a script that builds and installs it. 2.11BSD already
has third-party programs in `/usr/src/new` and `/usr/src/local`.

### 4. A C compiler (HPCC)

An optimizing compiler that runs on 2.11BSD itself and can compile the complete system. It is the largest item. The user
mode of a build is the compiler and its tools, so a compiler that compiles itself better makes a build faster. The old
`cc` has three registers for variables, and `c2` is only a peephole optimizer.

### Open questions

- Where the patches and the ports are: in this repository, or in a separate repository for 2.11BSD.
- Whether the new `libm` replaces that of the system, or is a second library.
- Which ports are first.

## The detailed path of `neokb11-exec`

[`neokb11-exec`](exec.md) runs a program on `kb11-core-soft`. Design decision (2026-12-30): it gets a second path, on which
the RTL of the core does the instructions in Verilator with the observation points of [`kb11-mca`](mca.md). The detailed
path does about 120,000 instructions each second **[measured]** (2026-12-30, `kb11-mca`). So a run goes to the interesting
part on the fast path, and changes to the detailed path there: at a function, or for samples.

## The core

- **A longer ring for the stores.** With 8 places in place of 16, five of seven small C programs are 4 % to 17 % slower
  **[measured]** (2026-12-30, Verilator). The effect and the size of 32 places are not known.
- **The programs of `tests/pdp11/core-seeds.txt`.** A change of the timing can make a program useless: that for `MUL`
  did not find its error any more after the second integer unit. The other ones need a check with their old errors.
