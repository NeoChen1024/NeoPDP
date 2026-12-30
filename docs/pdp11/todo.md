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
| `cret` and `csv` | 14.7 % | 13.8 % | 19 | `nroff`, `sh` and `tbl` 24 % |
| The work of `printf` | 12.5 % | 9.6 % | 12 | `diff` 51 %, `ls -lR` 38 % |
| The divisions of `long` | 4.3 % | 1.2 % | 6 | `tar` 6 % |
| `fputc` | 2.7 % | 0.0 % | 0 | |
| `fgets` | 1.8 % | 0.7 % | 1 | `sort` 12 % |
| `memcpy` and `bcopy` | 1.1 % | 1.2 % | 7 | `tar` 9 % |
| `strlen` | 0.7 % | 0.7 % | 5 | `sort` 5 % |
| `offtime`, for the date of a file | 0.5 % | 1.1 % | 2 | `ls -lR` 16 % |

**[measured]** 2026-12-30, `time` in 2.11BSD on the emulator, where each instruction takes 1 µs: the kernel has 24 % of the
time as the mean of the same workloads. It has less than 10 % for `sort`, `sed`, `awk` and `diff`, and more than 60 % for
`sh`, `tar` and `find`.

### 1. `libc`

[`libc.md`](libc.md) has the functions that are done: `printf`, the divisions, `fgets`, `fputc` and `putc`. The next ones:

- `csv` and `cret` have 19 instructions for each call of a function. A program needs them because `cc` calls them, so only
  the compiler can make them unnecessary.
- `offtime` calculates a date with divisions of `long`.
- `memcpy`, `bcopy` and `strlen` are short, and their parts are small.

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
- Which ports are first.

## A debugger

The goal is a debugger for the kernel and the programs of 2.11BSD, on the emulator and on the core in the PL. The scope, the
commands and the order of the steps are a proposal. This work comes before the changes of the kernel ("HPC 2.11BSD"), because
an error of a kernel is easier to find with it.

NeoKS10 has a part of this: `break`, `watch` and `cpu stop-at` ([`console.md`](../pdp10/console.md)). NeoKB11 has only
`cpu step`.

Principles:

- The debugger is in the operator console, with its commands also on the JSON control socket
  ([`engine.md`](../common/engine.md)). A stub for GDB is not the first step: separate I and D spaces, the overlays of
  2.11BSD and words of 36 bits do not fit it well. An adapter for the Debug Adapter Protocol can use the socket later.
- The guest does not see the debugger. It changes no state of the guest and nothing in a record. If it is off, the software
  processor must not be slower.
- The names of the commands and their tables are in `emu/common/engine/`, so that both machines have the same ones.
- The commands need few keys:
  - The frequent ones have a short form of one or two letters, for example `s` for `cpu step`, `c` for `cpu continue`, `d` for
    `disasm`, `x` for `mem peek`, `b` for `break add` and `bt`. The table of the commands has these forms, so `help` shows
    them.
  - At the prompt, the start of each fixed word is sufficient, for example `mem ex 100`. If more than one word has this start,
    the answer lists them. A script needs the complete words, because a new command can have the same start.

### 1. Names and a look at a stopped machine

This works with both processors, and needs no change of the logic.

- `sym load FILE [kernel|user]`: the names of an executable file of 2.11BSD or Unix V5, with separate spaces and overlays.
  An address can then be `name` or `name+offset`. The reader of 2.11BSD files is in `kb11-mca` (`symbols.rs`).
- The overlay comes from the physical address of the page, or from `__ovno` of the kernel.
- `disasm [ADDRESS] [N]`, with the disassembler of `kb11-core-soft` and the names.
- `bt`: the calls, from the chain of R5. A function in an overlay has the number of the last overlay on its stack.
- `mmu show`: MMR0 to MMR3, the pages with their access, and the overlay.
- `mem peek`: a word of a space without an effect. It does not read a device register, does not set a bit of a page
  descriptor, and is not in a record. `mem examine` stays the key EXAM of the panel.

### 2. Stops

- **The software processor and `neokb11-exec`:** a list of breakpoints and watchpoints with numbers, conditions and counts,
  `cpu next` and `cpu finish`, and stops at a trap, an abort or an access to a device. In `neokb11-exec` also at a system
  call. `kb11-core-soft` has no test for a debugger yet: the one of `ks10-core-soft` is an example.
- **The core in the PL:** one or two breakpoints and one watchpoint in the logic. If a command needs more, or a condition, it
  gives an error that names `--cpu soft`.
  - Two registers in `regmap.toml`, `BREAK` and `WATCH`, and a new value of `STATUS.STATE`. This is a new version of the map.
  - The core can already stop before an instruction (`bad` in `kb11_core.sv`). To go on, the PS does this instruction, as
    after the other stops.
  - The comparison must not be in the path of the result of a load. Candidates are the stages B or K for a breakpoint, and
    the registers `m_pa` and `ms_pa` for a watchpoint. Only a synthesis shows if the setup time stays good.
  - Stops at an abort or an illegal instruction need no logic, because the PS does these instructions now. For a stop at a
    device access, the PS can clear the bits 16 and 17 of `CELLS`.
  - The PS compares the watchpoint with the transfers of the devices.

### 3. A trace of the past

- **The software processor and `neokb11-exec`:** a ring of the last instructions with their registers, the interrupts, the
  traps and the system calls. It is off by default.
- **The core in the PL:** the logic has the ring `TRACE` with 512 words of a PC and a PS. The driver shows it only after an
  error. With the names, `trace show` can be a command. A word is for one or two instructions, so the ring does not have
  each PC.

## The core

- **A longer ring for the stores.** With 8 places in place of 16, five of seven small C programs are 4 % to 17 % slower
  **[measured]** (2026-12-30, Verilator). The effect and the size of 32 places are not known.
- **The programs of `tests/pdp11/core-seeds.txt`.** A change of the timing can make a program useless: that for `MUL`
  did not find its error any more after the second integer unit. The other ones need a check with their old errors.
