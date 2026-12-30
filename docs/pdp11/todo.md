# NeoKB11: proposed work

This document lists work that is proposed and not started. The order is a proposal too. When an item is done, its
result goes into the document of that part, and the item leaves this list.

## HPC 2.11BSD

The goal is a 2.11BSD that uses the core in the PL as well as possible. The guest changes, not the core.

**[measured]** 2026-12-30, the clocks of one call with warm caches, on the Verilator model of the core
(`build/tb/kb11/tb_core`). The functions are those of `libc.a` and `libm.a` of patch level 500:

| Function | Instructions | Clocks | IPC |
|---|---|---|---|
| `strlen`, 1000 bytes | 2006 | 1016 | 1.97 |
| `bcopy`, 1000 bytes, even addresses | 654 | 617 | 1.06 |
| `memcpy`, 1000 bytes | 3029 | 1528 | 1.98 |
| `sqrt` | 113 | 262 | 0.43 |
| `exp` | 120 | 295 | 0.41 |
| `sin` | 99 | 237 | 0.42 |
| Entry and exit of a function of `cc` (`csv`, `cret`) | 19 | 12 | 1.58 |

The number of instructions is a bad measure: `bcopy` has a third of the instructions of `strlen`, but 61 % of its clocks.

**[measured]** 2026-12-30, `kb11-core-soft`: in a build of the 2.11BSD kernel, 82 % of the instructions are in user
mode, and 17 % are in the kernel. Of those in the kernel, 30 % copy or clear memory, 14 % are the entry and exit of C
functions and the change of overlays, and 14 % look up file names.

### 1. `kb11-mca`

A tool in the shape of LLVM-MCA for this core. Its input is a piece of assembly, an object file or a function of a
library. Its output is the clocks of each iteration, the use of each unit, a timeline of the instructions, and the
bottleneck. The clocks come from the RTL in Verilator, not from the performance model. The timeline needs new
observation points in the testbench.

It can also be the test of the speed: at present, no test finds a change that only makes the core slower, for example
an error in the branch prediction.

### 2. `libm` and `libc`

- `libm.a` is the C code of `libom`. The proposal is to write the functions in assembly for the FP11.
- The expected results come from a calculation with a higher precision. No function can have a larger error than the old
  one. The worst error of the old `exp` is 29 units in the last place **[measured]** (2026-12-30, 100 arguments from
  -20 to 20).
- A first `sqrt` needs 100 clocks in place of 262.
- `memcpy` can use the word loop of `bcopy`.

### 3. The kernel

The candidates are `copy`, `fmove` and `clear`, `csv` and `cret`, and `namei`. The gain is limited: the kernel has 17 % of
the instructions of a build. The patch of the disk driver in `tests/pdp11/211bsd/kernel.script` is an example.

### 4. Ports

A list of sources with their hashes, a patch for each program, and a script that builds and installs it. 2.11BSD already
has third-party programs in `/usr/src/new` and `/usr/src/local`.

### 5. A C compiler (HPCC)

An optimizing compiler that runs on 2.11BSD itself and can compile the complete system. It is the largest item. The user
mode of a build is the compiler and its tools, so a compiler that compiles itself better makes a build faster. The old
`cc` has three registers for variables, and `c2` is only a peephole optimizer.

### Open questions

- Where the patches and the ports are: in this repository, or in a separate repository for 2.11BSD.
- Whether the new `libm` replaces that of the system, or is a second library.
- Which ports are first.

## The core

- **A longer ring for the stores.** With 8 places in place of 16, five of seven small C programs are 4 % to 17 % slower
  **[measured]** (2026-12-30, Verilator). The effect and the size of 32 places are not known.
- **The programs of `tests/pdp11/core-seeds.txt`.** A change of the timing can make a program useless: that for `MUL`
  did not find its error any more after the second integer unit. The other ones need a check with their old errors.
