# Benchmarks of NeoKB11

Four benchmark programs run under 2.11BSD using two compilers: the native 2.11BSD C compiler (`cc -O`) and a modern cross-compiling GCC. The native compiler measures performance on contemporary PDP-11 software, while GCC exposes more of the PL core's hardware throughput.

## Results

**[measured]** 2026-12-30, 2.11BSD with the libraries of the distribution, PL core at 100 MHz, median of three runs. The PC is a Ryzen 7 5700X3D running `kb11-core-soft` (PC numbers for CoreMark and GCC builds are from a single run).

| Program | PL core, `cc -O` | PL core, GCC `-O2` | PL core, GCC `-O3` | PC, `cc -O` | PC, GCC `-O2` | Real PDP-11, `cc -O` |
|---|---|---|---|---|---|---|
| CoreMark (iterations/s) | 57.1 | 233.9 | 222.6 | 30.8 | 113.5 | Not known |
| Dhrystone 2.2 (Dhrystones/s) | 152284 | 289855 | 288462 | 64795 | 118343 | PDP-11/44: 738 (`BENCHMARK-RESULTS-20261019.txt`) |
| Whetstone | 32.1 MWIPS | 53.7 MWIPS | 53.7 MWIPS | 26.7 MWIPS | 43.7 MWIPS | PDP-11/73: approximately 1.1 MWIPS (`whetstone/README.md`) |
| `mnist test` (9855 of 10000 correct) | 12.5 s | 7.1 s | 6.5 s | 22.1 s | 14.1 s | Not known |

With GCC `-O2`, the PL core reaches 2.34 CoreMark/MHz. Because Dhrystone rules forbid cross-function inlining and interprocedural optimization, the table reports builds with `-fno-inline -fno-ipa-cp -fno-ipa-sra -fno-ipa-icf`. Without those flags, GCC `-O3` reaches 434783 Dhrystones/s.

GCC's speedup comes primarily from emitting far fewer instructions for the same work. Core hardware counters (`--stats`, excluding OS boot):

| Program | Instructions, `cc -O` | Instructions, GCC | IPC, `cc -O` | IPC, GCC |
|---|---|---|---|---|
| CoreMark, one iteration (`-O2`) | 1.59 million | 0.49 million | 0.90 | 1.12 |
| Dhrystone, one pass (`-O2 -fno-inline ...`) | 775 | 452 | 1.16 | 1.27 |
| Whetstone, one loop (`-O2`) | 1.54 million | 0.95 million | 0.47 | 0.49 |
| `mnist test` (`-O3`) | 1124 million | 672 million | 0.90 | 1.03 |

All four programs time themselves against the 60 Hz line clock and therefore require `--pace normal`.

## The programs

`tests/pdp11/bench/sources.lock` pins the URL and SHA-256 hash of every source file.

- **CoreMark** is version 1.02 from <https://github.com/eembc/coremark>, ported via `core_portme.h` and `core_portme.c`. Under GCC, the upstream CoreMark sources are unmodified and pass full validation, giving a compliant result string: `CoreMark 1.0 : 235.5 / GCC16.2.0 -O2 -fno-defer-pop, with gcc.patch / STATIC`.
- **Dhrystone, Whetstone, and `mnist`** come from <https://github.com/davepl/pdpsrc/tree/403fa682942882b6c35775e90aeb99845af52c02/bsd>. The real PDP-11 reference figures and the expected accuracy of 9855/10000 test digits come from that repository.
- **Whetstone units.** One outer loop of `whetstone.c` executes the Netlib reference counts (<https://www.netlib.org/benchmark/whetstone.c>) with `LOOP=10`, which equals 1 million Whetstone instructions. Because `davepl/pdpsrc`'s `whetstone.c` treats one loop as 10,000 Whetstone instructions, its printed output is 100× too low. The table above reports true MWIPS by the Netlib definition, including for the real PDP-11/73.

## The compilers

**`cc -O`** is the native C compiler from 2.11BSD patch level 500. It accepts ANSI prototypes and definitions, but does not support aggregate initializers on automatic variables. `bench.py` rewrites the one automatic struct initializer in `core_list_join.c`, so the `cc -O` CoreMark score is not an official CoreMark result.

**GCC** is GCC 16.2.0 targeting `pdp11-aout`. GNU `ld` links its object files against 2.11BSD's `crt0.o`, `libc.a`, and `libm.a` so Whetstone calls the same math library as `cc`. [`libfm`](libfm.md) is a faster one, and these results do not use it. Unpatched GCC's PDP-11 backend emits miscompiled code (crashing CoreMark or failing CRC validation). `tests/pdp11/bench/gcc.patch` fixes five backend bugs:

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
neokb11 --no-control --pace normal --cpu pl --script bench.script > out     # on the board, 8 minutes
python3 tests/pdp11/bench/bench.py table out                                # on the PC
```
