# Benchmarks of NeoKB11

Four programs run in 2.11BSD, from two compilers: that of the system, and a current GCC. The first one shows
what the machine gives to its own software. The second one shows more of the processor.

## Results

**[measured]** 2026-12-30, 2.11BSD on `net.dsk`, the core in the PL with 100 MHz, the middle of three runs. The PC has a
Ryzen 7 5700X3D and runs `kb11-core-soft`. Its numbers for CoreMark and for GCC are from one run.

| Program | The core, `cc -O` | The core, GCC `-O2` | The core, GCC `-O3` | PC, `cc -O` | PC, GCC `-O2` | A real PDP-11, `cc -O` |
|---|---|---|---|---|---|---|
| CoreMark, iterations in each second | 57.2 | 235.5 | 223.9 | 30.8 | 113.5 | Not known |
| Dhrystone 2.2, passes in each second | 153453 | 291262 | 291262 | 64795 | 118343 | PDP-11/44: 738 (`BENCHMARK-RESULTS-20261019.txt`) |
| Whetstone | 31.5 MWIPS | 52.8 MWIPS | 52.8 MWIPS | 26.7 MWIPS | 43.7 MWIPS | PDP-11/73: approximately 1.1 MWIPS (`whetstone/README.md`) |
| `mnist test`, 9855 of 10000 correct | 12.5 s | 7.1 s | 6.5 s | 22.1 s | 14.1 s | Not known |

With GCC `-O2`, the core has 2.36 CoreMark/MHz. The rules of Dhrystone do not permit a compiler to put one procedure
into another, so its numbers are those with `-fno-inline`. Without this option, `-O3` gives 437956 passes in each
second.

GCC needs fewer instructions for the same work. The counters of the core (`--stats`), without the boot of the system:

| Program | Instructions, `cc -O` | Instructions, GCC | In each clock, `cc -O` | In each clock, GCC |
|---|---|---|---|---|
| CoreMark, one iteration, `-O2` | 1.59 million | 0.49 million | 0.90 | 1.12 |
| Dhrystone, one pass, `-O2 -fno-inline` | 775 | 452 | 1.16 | 1.27 |
| Whetstone, one loop, `-O2` | 1.54 million | 0.95 million | 0.47 | 0.49 |
| `mnist test`, `-O3` | 1124 million | 672 million | 0.90 | 1.03 |

The programs measure their time with the line clock, so they need `--pace normal`.

## The programs

`tests/pdp11/bench/sources.lock` has the URL and the hash of each file.

- **CoreMark** is the version 1.02 of <https://github.com/eembc/coremark>. `core_portme.h` and `core_portme.c` are the port. With
  GCC, the other files have no change, and the validation run is correct. This is a result by its rules:
  `CoreMark 1.0 : 235.5 / GCC16.2.0 -O2 -fno-defer-pop, with gcc.patch / STATIC`.
- **Dhrystone, Whetstone and `mnist`** are from
  <https://github.com/davepl/pdpsrc/tree/403fa682942882b6c35775e90aeb99845af52c02/bsd>. The numbers of the real machines and the
  number of the right digits, 9855, are from the author of these files. `mnist` reads the 10000 images of the
  test set.
- **The unit of Whetstone.** One loop of `whetstone.c` has the counts of the program of Netlib
  (<https://www.netlib.org/benchmark/whetstone.c>) with `LOOP=10`, which are 1 million Whetstone instructions. `whetstone.c`
  takes them as 10000, so it prints a hundredth of the rate. The table has the rates of the definition, also for the
  real machine.

## The compilers

**`cc -O`** is the compiler of 2.11BSD, patch level 500. It takes the function definitions and the prototypes of ANSI C, but
no initialization of an automatic structure or array. CoreMark has one of these, and `bench.py` changes that line. So this is
not a result by the rules of CoreMark.

**GCC** is GCC 16.2.0 for `pdp11-aout`. GNU `ld` links its programs with `crt0.o`, `libc.a` and `libm.a` of 2.11BSD, so
Whetstone has the same mathematical functions as with `cc`. The part of GCC for the PDP-11 makes wrong code, for example a
CoreMark that stops. `gcc.patch` corrects five errors:

- A signed comparison of two long numbers used the signed order for the low words also.
- `mulhisi3` multiplied the high register of its result if the operand was in the low one.
- A load of a long number could change its own address register before the second word.
- A shift to the right was a left shift by a negative number. Later steps then removed bits that it needed.
- An unsigned shift to the right by a variable lost the last bit if the variable was 0.

Two options are also necessary. Without `-fno-defer-pop`, an operand on the stack can have a wrong offset while the
arguments of a call are still there. The libraries of 2.11BSD keep no register of the FP11, so
`-fcall-used-ac1` to `-fcall-used-ac5` tell this to GCC.

The compiler still has other errors. `make check-gcc-pdp11` compiles 150 random programs: of 1788 functions with `-O2`,
4 give a wrong result, and of 1800 with `-O3`, 6. One program does not compile with `-O2`. Each benchmark
checks its own results, and `bench.py` accepts no wrong ones. Do not use this compiler for a program without such a check.

## How to run them

| Command | Result |
|---|---|
| `make gcc-pdp11` | GCC and binutils from the network in `build/pdp11-gcc/`, one time: 7 minutes with 24 jobs (`GCC_JOBS`) |
| `make bench-pdp11` | The table for this computer. `BENCH_ROUNDS` gives the number of the runs, and `BENCH_OPTIONS` has options of `neokb11` |
| `make bench-disk-pdp11` | Only `bench.dsk` and `bench.script` in `build/pdp11-bench/`, for another computer |
| `make check-gcc-pdp11` | Random programs from GCC in 2.11BSD, against the same programs on this computer. `BENCH_SEEDS` gives the first and the last seed |

On the board, copy the two files into a directory. Then run `neokb11` there, and print the table on the PC:

```shell
neokb11 --no-control --pace normal --cpu pl --script bench.script > out     # on the board, 8 minutes
python3 tests/pdp11/bench/bench.py table out                                # on the PC
```
