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
  has a table with the kind of each character. Text goes into the buffer in one part. `DIV` gives two decimal digits at a
  time, in place of two divisions in floating point for each digit.
- **Divisions.** If the divisor and the result have 16 bits, one `DIV` does the work. Else it is done in floating point, as
  in the system.
- **`fgets`** looks for the end of the line in the buffer, in place of a `getc` for each character.

**[measured]** 2026-12-30, `neokb11-exec --detail`, the clocks of one call on the core:

| Call | System | New |
|---|---|---|
| `sprintf` of a line as in `ls -l` | 5105 | 1123 |
| `sprintf("%d")` | 833 | 200 |
| `sprintf` of text with one `%s` | 1379 | 304 |
| `sprintf("%06o %04x")` | 2197 | 468 |
| `sprintf("%.6f")` | 1544 | 917 |
| `/` and `%` of 123456 and 10, `unsigned long` | 116 | 43 |
| `/` and `%` of 1234567 and 10, `long` | 108 | 122 |

The last line has a result with more than 16 bits: `DIV` is then only an attempt that fails.

**[measured]** 2026-12-30, `make perf-exec-pdp11`: the clocks of the user mode in the original system, divided by those in the
system with the new functions. The geometric mean of all 19 workloads is 1.26:

| Workloads | Original / new |
|---|---|
| `diff` | 2.80 |
| `ls -lR` | 2.46 |
| `find` | 1.75 |
| `wc` and `od` | 1.53 |
| `yacc` | 1.43 |
| `tar` | 1.39 |
| `tbl`, `grep`, `sort` | 1.28, 1.26, 1.22 |
| The other 10, for example `cc`, `sh`, `awk` and `nroff` | 0.99 to 1.03 |

## Size

A program with overlays has a part that always stays in the memory, and its size must be below a multiple of 8 KiB. The
programs of the system are near this limit. For `csh`, 64 bytes are left. Thus a new function must not be much larger than
the old one:

| Functions | Original, in bytes of code | New |
|---|---|---|
| `printf` (`vfprintf.c`, `digits.s`, `sput.s`) | 1190 | 1382 |
| All divisions | 334 | 320 |
| `fgets`, `fputc` and `putc` | 256 | 232 |

The programs near the limit are `csh`, `tcsh`, `jove`, `uucico`, `sendmail`, `rogue` and `warp`. The data of `printf` has
308 bytes more, of which 200 are the table of the digits.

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
hour, and 13 minutes on the core in the PL **[measured]** (2026-12-30, 67.3 billion instructions). The target fails in these cases:

- A program does not compile or link.
- The library of the kernel is not the same as before.
- A program of the new system gives another output than that of the original system, in the scripts of
  [`make exec-pdp11`](exec.md).

## Test

`make libc-pdp11` builds the functions with the compiler of 2.11BSD in `neokb11-exec`, and gives them random input:

- 20,000 formats for `printf`. The C library of the host gives the expected text.
- 20,000 pairs of numbers for the divisions. Python gives the expected results.
- Lines of different lengths for `fgets` and `fputc`.

The same input goes to the functions of the system, and the test counts their differences.
