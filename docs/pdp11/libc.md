# NeoKB11: faster functions for the C library of 2.11BSD

[2.11BSD for NeoKB11](https://github.com/NeoChen1024/2.11BSD) has faster functions in its `libc.a`, in C and in assembly. They
replace those of the distribution (a design decision of 2026-12-30). `make perf-exec-pdp11` ([`exec.md`](exec.md)) gives the
functions that need the most clocks in common programs, and so the order of this work.

The sources are only in that repository: `usr/src/lib/libc/stdio` and `usr/src/lib/libc/gen` have the files in C, and
`usr/src/lib/libc/pdp/crt` those in assembly. Their design, their measurements and their tests are here.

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
| `malloc.c` | `malloc`, `free` and `realloc` |
| `strtod.c`, `atof.c` | `strtod`, and `atof` from it |
| `atexit.c`, `exit.c`, `bsearch.c`, `memmove.s` | Standard functions that the system did not have |

- **`printf`.** The function of the system compares each character of a format with a table, from its start on. The new one
  has a table with the kind of each character. Text goes into the buffer in one part. A decimal digit needs one
  `DIV`, in place of two divisions in floating point.
- **`strtod`** has the method of the former `atof`: the digits as one number, times or divided by a power of 5, then
  `ldexp`. It uses only exact powers of 5, up to 5^24. The former `atof` used larger ones: for some small numbers with many
  digits, the power was too large for a `double`, and the program ended with a division by zero. The largest error of 4,441
  random numbers is 2.0 units in the last place, and 2.6 for the former `atof` **[measured]** (2027-01-02, `neokb11-exec`,
  against exact fractions).
- **`atexit`.** `exit` calls the functions through a pointer, so a program without `atexit` does not get its code.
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

## `malloc`

The changes to `malloc.c` are about correctness, not speed. The allocator is still circular first-fit with a 2-byte header
per block.

- **Recovery after a failed request.** While searching, `malloc` merges adjacent free blocks. In the original, the block where
  the next search starts could end up inside a larger merged block; after a failed request, the next small request was carved
  out of it and a later one received the same bytes again. The search now restarts at the beginning of the arena.
- **`realloc` keeps the block on failure.** It still frees first and then allocates, so a block can grow in place, but if that
  fails it takes the old block back with its contents intact.
- **`NULL` arguments.** `free(NULL)` does nothing and `realloc(NULL, n)` behaves like `malloc(n)`.
- **Huge sizes.** Requests above 63,488 bytes fail. In the original, a size near 65,536 wrapped around and returned an empty
  block.
- **Growing the arena.** If the last block is free, only the missing bytes are requested from the system (rounded up to
  1,024 bytes).

`tests/pdp11/libc/blocks.c` runs random allocations, including ones that cannot succeed, and checks the contents of every
block. The original fails 183 of 200 such runs **[measured]** (2027-01-01).

`tests/pdp11/libc/standard.c` does the same for `strtod`, `atof`, `memmove`, `bsearch` and `atexit`. The expected results come from
exact fractions and byte strings in Python.

Other search strategies are not worth it: replaying the calls of ten programs, circular first-fit inspects 2 to 11 blocks per
call, while first-fit or best-fit from the start inspects 5 to 650 for about the same peak memory **[measured]** (2026-12-31).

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
| `malloc`, `free` and `realloc` | 522 | 562 | 12 | 14 |

`make libc-pdp11` fails if the sums are larger than a limit. `malloc` has its own limit, because nearly all programs have it.

## The order in the library

`ld` reads the table of contents of a library again and again, until it finds nothing new. A program links faster if each
file is before the files that it needs. The Makefile of the library puts `vfprintf.o` before `digits.o` and
`sput.o`, too. If these two come first, `ld` has 45 % more instructions for a small program **[measured]** (2026-12-30,
`neokb11-exec --stats`).

## The kernel

The library of the kernel, `libkern.a`, comes from the same sources. The kernel cannot use floating point, so the files have the
divisions of the distribution for it (`#ifdef KERNEL`).

## Differences

- The result of a division of `unsigned long` is also right from 2147483648 on. The functions of the system then give 0, for
  example for `3000000000 % 4000000000`.
- `%#u` is the same as `%u`. The function of the system gives a 0 before the number. C does not define this format.
- A `%` at the end of a format prints nothing. The function of the system then reads behind the format.
- If the precision comes from an argument and is negative, there is no precision, as C defines it.
- `%c` and `%s` with the flag `0` write zeros before the text. The function of the system writes them into the memory
  before the argument.

## Installation

All programs of 2.11BSD for NeoKB11 are built with these functions and those of [`libfm`](libfm.md), because a program of
2.11BSD contains its copy of the functions. `make bsd-install` installs this system.

`make exec-pdp11` ([`exec.md`](exec.md)) compares the output of its programs with that of the programs of the distribution.

## Test

`make libc-pdp11` takes the sources of the installed system, or those in another `/usr/src`, for example
`make libc-pdp11 BSD_SOURCES=../2.11BSD/usr/src`. `tests/pdp11/libc/libc.py` builds the functions with the compiler of the
distribution in `neokb11-exec`, and gives them random input:

- 20,000 formats for `printf`. The C library of the host gives the expected text.
- 20,000 pairs of numbers for the divisions. Python gives the expected results.
- Lines of different lengths for `fgets` and `fputc`.

The same input goes to the functions of the distribution, and the test counts their differences.
