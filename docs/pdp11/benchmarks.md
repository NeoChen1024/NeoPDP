# Benchmarks of NeoKB11

Four benchmark programs run in 2.11BSD. They come from three compilers:

- `cc -O` is the original C compiler of 2.11BSD (`/usr/old/cc` in 2.11BSD for NeoKB11). It shows the speed of the software of that time.
- [`kb11cc`](https://github.com/NeoChen1024/kb11cc) is the compiler of this project. It also runs in 2.11BSD.
- GCC is a modern cross-compiler.

## Results

**[measured]** 2027-01-01, PL core at 100 MHz, median of three runs:

| Program | `cc -O` | `kb11cc -O` | `kb11cc -O -lto` | GCC `-O2` | GCC `-O3` |
|---|---|---|---|---|---|
| CoreMark (iterations/s) | 57.8 | 251.6 | 273.3 | 238.1 | 227.1 |
| Dhrystone 2.2 (Dhrystones/s) | 151899 | 187500 |  | 295567 | 295567 |
| Dhrystone, not by its rules |  | 188679 | 307692 | 431655 | 444444 |
| Whetstone, old `libm` (MWIPS) | 32.6 | 35.6 | 51.9 | 54.4 | 54.4 |
| Whetstone, `libfm` (MWIPS) | 44.2 | 49.9 | 92.3 | 102.1 | 102.3 |
| `mnist test` (s) | 12.2 | 8.4 | 8.2 | 6.8 | 6.3 |

The same programs on a PC (Ryzen 7 5700X3D) with `kb11-core-soft`, median of three runs:

| Program | `cc -O` | `kb11cc -O` | `kb11cc -O -lto` | GCC `-O2` | GCC `-O3` |
|---|---|---|---|---|---|
| CoreMark (iterations/s) | 30.0 | 114.9 | 125.8 | 112.5 | 106.9 |
| Dhrystone 2.2 (Dhrystones/s) | 62630 | 68027 |  | 114068 | 114504 |
| Dhrystone, not by its rules |  | 71006 | 115385 | 168539 | 175439 |
| Whetstone, old `libm` (MWIPS) | 25.9 | 28.4 | 41.8 | 43.9 | 43.7 |
| Whetstone, `libfm` (MWIPS) | 36.9 | 42.4 | 83.0 | 90.9 | 90.5 |
| `mnist test` (s) | 22.7 | 19.0 | 18.2 | 14.2 | 12.4 |

A lower number is better only for `mnist test`. All programs write the right results, for example 9855 of 10000 correct digits.

- **Libraries.** All programs use the `libc.a` of 2.11BSD for NeoKB11. Only Whetstone calls mathematical functions. It has one row
  with the `libm.a` of the distribution and one with [`libfm`](libfm.md), which is the `libm.a` of 2.11BSD for NeoKB11.
- **CoreMark.** The best result is 2.73 CoreMark/MHz, from `kb11cc -O -lto`.
- **Dhrystone.** Its rules do not permit inlining and optimization across functions. So its row has the options `-O -ninl` for
  `kb11cc`, and `-fno-inline -fno-ipa-cp -fno-ipa-sra -fno-ipa-icf` for GCC. `cc` does neither. The next row is without these
  options: `kb11cc -O` has inlining, and `-lto` has more of it and also passes arguments in registers. Do not compare this row with other results of
  Dhrystone. The result also depends on the addresses of the code: if they move by some bytes, the front end of the core gives
  more or fewer pairs of instructions. Between two versions of `kb11cc`, the speed changed by -4 % and +7 % with the same
  number of instructions (**[measured]** 2027-01-01, board and RTL model).
- **Whetstone.** The arguments of the procedure in module 8 do not change. GCC removes the whole loop, and `kb11cc -lto` moves the
  calculation out of it: 45130 of its 519431 instructions for one Whetstone loop are for the 8990 turns of this loop
  (**[measured]** 2027-01-01, `neokb11-exec --stats` with and without it). `cc` and `kb11cc -O` calculate each time. So this row
  does not compare only the floating point code of the compilers.
- **Real machines.** With `cc -O`, a PDP-11/44 has 738 Dhrystones/s (`BENCHMARK-RESULTS-20261019.txt`), and a PDP-11/73 has about
  1.1 MWIPS (`whetstone/README.md`). Both numbers are from the repository of these programs ("The programs").

All programs measure their time with the line clock of 60 Hz, so they need `--pace normal`.

### Instructions

**[measured]** 2027-01-01, user instructions for one unit of work in [`neokb11-exec`](exec.md), and the instructions for each clock
that follow from them and the results of the board:

| Program | `cc -O` | `kb11cc -O` | `kb11cc -O -lto` | GCC `-O2` | GCC `-O3` |
|---|---|---|---|---|---|
| CoreMark, one iteration | 1.558 million (0.90) | 0.498 million (1.25) | 0.459 million (1.25) | 0.477 million (1.14) | 0.497 million (1.13) |
| Dhrystone, one pass | 756 (1.15) | 734 (1.38) | | 440 (1.34) | 440 (1.30) |
| Dhrystone, not by its rules | | 705 (1.33) | 453 (1.39) | 315 (1.36) | 308 (1.37) |
| Whetstone, one loop, old `libm` | 1.472 million (0.48) | 1.474 million (0.53) | 0.943 million (0.49) | 0.907 million (0.49) | 0.908 million (0.49) |
| Whetstone, one loop, `libfm` | 1.049 million (0.46) | 1.050 million (0.52) | 0.519 million (0.48) | 0.484 million (0.49) | 0.485 million (0.50) |
| `mnist test` | 1077 million (0.88) | 1001 million (1.18) | 955 million (1.16) | 726 million (1.07) | 634 million (1.02) |

The time of `mnist test` includes the kernel and the disk, so its real number of instructions for each clock is a little higher.

## The programs

`tests/pdp11/bench/sources.lock` pins the URL and SHA-256 hash of every source file.

- **CoreMark** is version 1.02 from <https://github.com/eembc/coremark>, ported via `core_portme.h` and `core_portme.c`. For `kb11cc` and GCC, the upstream CoreMark sources are unmodified and pass the validation run. In the format of CoreMark, the results are `CoreMark 1.0 : 275.2 / kb11cc 25ee3da -O -lto -i / STATIC` and `CoreMark 1.0 : 238.3 / GCC16.2.0 -O2 -fno-defer-pop, with gcc.patch / STATIC`.
- **Dhrystone, Whetstone, and `mnist`** come from <https://github.com/davepl/pdpsrc/tree/403fa682942882b6c35775e90aeb99845af52c02/bsd>. The real PDP-11 reference figures and the expected accuracy of 9855/10000 test digits come from that repository.
- **Whetstone units.** One outer loop of `whetstone.c` executes the Netlib reference counts (<https://www.netlib.org/benchmark/whetstone.c>) with `LOOP=10`, which equals 1 million Whetstone instructions. Because `davepl/pdpsrc`'s `whetstone.c` treats one loop as 10,000 Whetstone instructions, its printed output is 100× too low. The table above reports true MWIPS by the Netlib definition, including for the real PDP-11/73.

## The compilers

**`cc -O`** is the native C compiler from 2.11BSD patch level 500. It accepts ANSI prototypes and definitions, but does not support aggregate initializers on automatic variables. `bench.py` rewrites the one automatic struct initializer in `core_list_join.c`, so the `cc -O` CoreMark score is not an official CoreMark result.

**`kb11cc`** is commit `25ee3da`. `bench.py` runs it on the host, where it gives the same programs as in 2.11BSD. `-ninl` switches inlining off.

**GCC** is GCC 16.2.0 targeting `pdp11-aout`. GNU `ld` links its object files against 2.11BSD's `crt0.o`, `libc.a`, and `libm.a`, so Whetstone calls the same math library as with `cc`. Unpatched GCC's PDP-11 backend emits miscompiled code (crashing CoreMark or failing CRC validation). `tests/pdp11/bench/gcc.patch` fixes five backend bugs:

- Signed 32-bit (`long`) comparisons mistakenly used signed comparisons on the low 16-bit word.
- `mulhisi3` multiplied the wrong register when the operand sat in the low register of the destination pair.
- Loading a 32-bit `long` could clobber its own base address register before loading the second word.
- Right shifts were lowered as negative left shifts, allowing later passes to strip needed bits.
- Variable-count unsigned right shifts dropped the last bit when the shift count was 0.

Two compiler flags are also required: `-fno-defer-pop` prevents wrong stack offsets while outgoing call arguments remain on the stack, and `-fcall-used-ac1` through `-fcall-used-ac5` inform GCC that 2.11BSD library routines do not preserve FP11 accumulators.

Additional GCC PDP-11 backend bugs remain. `make check-gcc-pdp11` compiles 150 random test programs: out of 1788 functions at `-O2`, 4 produce wrong results (and 1 program fails to compile); out of 1800 functions at `-O3`, 6 produce wrong results. Because every benchmark here self-checks its output and `bench.py` rejects any mismatch, these scores are verified, but do not use this compiler without independent verification.

## How to run them

| Command | Result |
|---|---|
| `make gcc-pdp11` | Downloads and builds `pdp11-aout` GCC and binutils in `build/pdp11-gcc/` (one-time build, ~7 minutes with 24 jobs via `GCC_JOBS`) |
| `make bench-pdp11` | Runs the suite locally and prints the table (`BENCH_ROUNDS` sets round count; `BENCH_OPTIONS` passes flags to `neokb11`) |
| `make bench-disk-pdp11` | Builds only `bench.dsk` and `bench.script` in `build/pdp11-bench/` for copying to another host or board |
| `make check-gcc-pdp11` | Tests GCC-compiled random programs in [`neokb11-exec`](exec.md) against native host execution (`BENCH_SEEDS` sets the seed range) |

To run on the board, copy `bench.dsk` and `bench.script` to a directory on the board, execute `neokb11`, and format the results on the PC:

```shell
neokb11 --no-control --pace normal --cpu pl --script bench.script > out     # on the board, 16 minutes
python3 tests/pdp11/bench/bench.py table out                                # on the PC
```
