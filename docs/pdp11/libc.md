# NeoKB11: faster functions for the C library of 2.11BSD

`tests/pdp11/libc/` has new functions for `libc.a` of 2.11BSD, in C and in assembly. They replace those of the system (a
design decision of 2026-12-30). `make perf-exec-pdp11` ([`exec.md`](exec.md)) gives the functions that need the most clocks
in common programs, and so the order of this work.

## The functions

| File | Functions |
|---|---|
| `vfprintf.c` | `__svfprintf`, the work of `printf`, `fprintf`, `sprintf` and the others |
| `digits.s` | The digits of a number, for `vfprintf.c` |
| `sput.s` | Text for the buffer of a file, for `vfprintf.c` |
| `fputc.s`, `putc.s` | `fputc` and `putc` |
| `fgets.c` | `fgets` |
| `ldiv.s`, `lrem.s`, `aldiv.s`, `alrem.s` | The divisions of `long`, which `cc` calls |
| `uldiv.s`, `ulrem.s` | Those of `unsigned long` |
| `lassign.s`, `ftoul.s` | Common parts of the divisions |

- **`printf`.** The function of the system compares each character of a format with a table, from its start on. The new one
  has a table with the kind of each character. Text goes into the buffer in one part. A decimal digit needs one
  `DIV`, in place of two divisions in floating point.
- **Divisions.** If the divisor and the result have 16 bits, one `DIV` does the work. Else it is done in floating point, as
  in the system.
- **`fgets`** looks for the end of the line in the buffer, in place of a `getc` for each character.

**[measured]** 2026-12-30, `neokb11-exec --detail`, the clocks of one call on the core:

| Call | System | New |
|---|---|---|
| `sprintf` of a line as in `ls -l` | 5105 | 1234 |
| `sprintf("%d")` | 833 | 234 |
| `sprintf` of text with one `%s` | 1379 | 299 |
| `sprintf("%06o %04x")` | 2197 | 576 |
| `sprintf("%.6f")` | 1544 | 928 |
| `/` and `%` of 123456 and 10, `unsigned long` | 116 | 45 |
| `/` and `%` of 1234567 and 10, `long` | 108 | 122 |

The last line has a result with more than 16 bits: `DIV` is then only an attempt that fails.

**[measured]** 2026-12-30, `make perf-exec-pdp11`: the clocks of the user mode in the original system, divided by those in the
system with the new functions. Both systems are built again in the same way. The geometric mean of all 19 workloads is 1.28:

| Workloads | Original / new |
|---|---|
| `diff` | 2.87 |
| `ls -lR` | 2.35 |
| `find` | 1.75 |
| `wc` and `od` | 1.61 |
| `tar` | 1.46 |
| `yacc` | 1.43 |
| `tbl`, `sort`, `grep` | 1.37, 1.25, 1.23 |
| `cc` and `make`, `nroff` | 1.12, 1.12 |
| The other 8, for example `sh`, `csh`, `awk` and `ex` | 0.99 to 1.02 |

With the clocks of the kernel, the geometric mean is 1.14 (`make perf-kernel-pdp11`, the same day). `diff` has 2.53 there and
`ls -lR` 1.52. `spell`, `ex`, `bc`, `csh` and `sh` have no difference larger than the error of the samples.

## Size

The new functions must not be much larger than the old ones, for two reasons:

- **Code.** A program with overlays has a part that always stays in the memory, and its size must be below a multiple of
  8 KiB. The programs near this limit are `csh`, `tcsh`, `jove`, `uucico`, `sendmail`, `rogue` and `warp`. For `csh`, 64
  bytes are left. A program over the limit does not link.
- **Data.** If a program has no memory for the buffer of a file, stdio works without one, and each character is a system
  call. The dictionary of `spell` leaves so little memory that 300 bytes more of data have this effect. Nothing shows an
  error: `spell` then needs 24 s in the kernel in place of 0.4 s, in the time of the emulator.

| Functions | Original, bytes of code | New | Original, bytes of data | New |
|---|---|---|---|---|
| `printf` (`vfprintf.c`, `digits.s`, `sput.s`) | 1190 | 1368 | 98 | 100 |
| All divisions | 334 | 320 | 0 | 0 |
| `fgets`, `fputc` and `putc` | 256 | 232 | 0 | 0 |

`make libc-pdp11` fails if the sums are larger than a limit.

## The order in the library

`ld` reads the table of contents of a library again and again, until it finds nothing new. A program links faster if each
file is before the files that it needs. The Makefile of the library puts `vfprintf.o` at a good place, and `install.sh` adds a
line that also puts it before `digits.o` and `sput.o`. Without this line, `ld` has 45 % more instructions for a small program
**[measured]** (2026-12-30, `neokb11-exec --stats`). `make bsd-world` compares the number of passes for each function with that
of the old library.

## The kernel

The library of the kernel, `libkern.a`, comes from the same sources. The kernel cannot use floating point, and the files of
the system have other code for it. `install.sh` thus gives the old files to `libkern.a`.

## Differences

- The result of a division of `unsigned long` is also right from 2147483648 on. The functions of the system then give 0, for
  example for `3000000000 % 4000000000`.
- `%#u` is the same as `%u`. The function of the system gives a 0 before the number. C does not define this format.
- A `%` at the end of a format prints nothing. The function of the system then reads behind the format.
- If the precision comes from an argument and is negative, there is no precision, as C defines it.
- `%c` and `%s` with the flag `0` write zeros before the text. The function of the system writes them into the memory
  before the argument.

## Installation

`install.sh` runs in 2.11BSD, in a directory with these files and those of [`libfm`](libfm.md). It puts them into the
sources of the system, `/usr/src/lib/libc` and `/usr/src/usr.lib/libom`. The old files go to directories with the name
`orig`. Then `make build` and `make installsrc` in `/usr/src` make the libraries and all programs again. This is necessary
because a program of 2.11BSD contains its copy of the functions.

`make bsd-world` does this in the emulator, on a copy of the disk, `build/211bsd-install/fast.dsk`. It takes about half an
hour, and 13 minutes on the core in the PL **[measured]** (2026-12-30, 67.4 billion instructions). The target fails in these cases:

- A program does not compile or link.
- `ld` needs more passes than with the old library.
- The library of the kernel is not the same as before.
- A program of the new system gives another output than that of the original system, in the scripts of
  [`make exec-pdp11`](exec.md).

## Test

`make libc-pdp11` builds the functions with the compiler of 2.11BSD in `neokb11-exec`, and gives them random input:

- 20,000 formats for `printf`. The C library of the host gives the expected text.
- 20,000 pairs of numbers for the divisions. Python gives the expected results.
- Lines of different lengths for `fgets` and `fputc`.

The same input goes to the functions of the system, and the test counts their differences.
