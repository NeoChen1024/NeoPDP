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

### 2. The kernel

**[measured]** 2026-12-30, `make perf-kernel-pdp11` with the system of `make bsd-world`: the kernel has 36 % of the clocks as
the mean of the 19 workloads with the same weight. It has less than 15 % for `awk` and `sed`, and more than 65 % for `find`,
`tar`, `yacc` and `sh`. The functions with the most clocks:

| Function | Mean part of all clocks | Largest part | Cause |
|---|---|---|---|
| `copy` | 3.9 % | `yacc` 29 % | It writes two registers of the memory management for each 64 bytes |
| `fmove` | 3.8 % | `grep` 9 % | The copy between the kernel and a program |
| `namei` | 3.5 % | `find` 27 %, `ls -lR` 20 % | It maps the buffer of the directory again for each entry |
| `ovhndlr` and `cret` | 3.5 % | `sh` 18 % | A call between overlays writes the two registers of the page, and the return does this again |
| `getblk` | 1.4 % | `tar` 4 % | |
| `sureg` and `mapin` | 1.8 % | `find` 6 % | Registers of the memory management |

A write to such a register needs about 20 clocks on the core, because all instructions before it must end first. So `copy` and
`namei` are the first candidates, and then the changes of overlays. [`debugger.md`](debugger.md) has the tools to find an
error. The patch of the disk driver in `tests/pdp11/211bsd/kernel.script` is an example of a change.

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

[`debugger.md`](debugger.md) describes what is built: the names, and the commands that look at the machine. NeoKB11 has no
breakpoints yet. NeoKS10 has `break`, `watch` and `cpu stop-at` ([`console.md`](../pdp10/console.md)).

Principles:

- The debugger is in the operator console, with its commands also on the JSON control socket
  ([`engine.md`](../common/engine.md)). A stub for GDB is not the first step: separate I and D spaces, the overlays of
  2.11BSD and words of 36 bits do not fit it well. An adapter for the Debug Adapter Protocol can use the socket later.
- The guest does not see the debugger. It changes no state of the guest and nothing in a record. If it is off, the software
  processor must not be slower.
- The names of the commands and their tables are in `emu/common/engine/`, so that both machines have the same ones.
- The commands need few keys: a frequent one has a short form, for example `b` for `break add`.

### 1. Stops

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

### 2. A trace of the past

- **The software processor and `neokb11-exec`:** a ring of the last instructions with their registers, the interrupts, the
  traps and the system calls. It is off by default.
- **The core in the PL:** the logic has the ring `TRACE` with 512 words of a PC and a PS. The driver shows it only after an
  error. With the names, `trace show` can be a command. A word is for one or two instructions, so the ring does not have
  each PC.

### 3. `neokb11-exec`

`kb11-debug` has no part of `neokb11`, so `neokb11-exec` can use it too: `bt` at an error of a program, and the same commands
at a stop.

### 4. Other systems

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
