# NeoKB11: `libfm`

`libfm` is the functions of `libm.a` of 2.11BSD, written in assembly for the FP11 of the core in the PL. They are faster, and their
errors are smaller. Thus they replace those of the distribution (a design decision of 2026-12-30). The sources are only in
[2.11BSD for NeoKB11](https://github.com/NeoChen1024/2.11BSD), in `usr/src/usr.lib/libom`. Their design, their measurements and
their tests are here.

The functions are `sqrt`, `floor`, `ceil`, `exp`, `log`, `log10`, `sin`, `cos`, `tan`, `atan`, `atan2`, `asin`, `acos`,
`sinh`, `cosh`, `tanh`, `pow`, `hypot` and `cabs`. The other functions of `libm.a` (`gamma`, `erf`, `erfc` and the Bessel
functions) stay those of the system.

## Use

2.11BSD for NeoKB11 has them in `libm.a` and in all its programs.

If another system must keep its `libm.a`, the functions can be a second library, `libfm.a`. `make libfm-pdp11` builds it in
[`neokb11-exec`](exec.md), tests it, and writes `build/libfm/libfm.tap`. This tape installs it:

```
tar xf /dev/rmt0
cd libfm; make install
cc x.c -lfm -lm
```

`-lfm` comes before `-lm`, so that the linker finds these functions first. The library is in `/usr/local/lib`. It needs an
FP11, and the double mode of the FPS, which each C program has.

## Clocks and errors

**[measured]** 2026-12-30: the clocks are the mean of 32 calls with random arguments and warm caches, without the call itself
(`make libfm-clocks-pdp11`). The errors are the largest ones of 1500 random arguments, in units of the last bit
(`libfm.py --count 1500`). An argument of `pow` has an exponent from -87 / |log(x)| to 87 / |log(x)|.

| Function | Arguments | Clocks | Clocks in `libm` | Error | Error in `libm` |
|---|---|---|---|---|---|
| `sqrt` | all | 112 | 299 | 0.75 | 0.75 |
| `floor` | all | 14 | 64 | 0.00 | 0.00 |
| `exp` | -88 to 88 | 136 | 287 | 0.70 | 129 |
| `log` | all | 124 | 212 | 0.62 | 2.05 |
| `log10` | all | 133 | 246 | 1.94 | 2.75 |
| `sin` | -10 to 10 | 135 | 226 | 1.39 | 218,000 |
| `cos` | -10 to 10 | 137 | 233 | 1.47 | 5,250 |
| `tan` | -10 to 10 | 203 | 272 | 2.33 | 2,160 |
| `atan` | -20 to 20 | 114 | 242 | 0.62 | 1.79 |
| `atan2` | -10 to 10 | 155 | 282 | 1.22 | 2.67 |
| `asin` | all | 308 | 623 | 1.88 | 3.11 |
| `acos` | all | 312 | 668 | 1.72 | 336 |
| `sinh` | -2 to 2 | 167 | 520 | 1.72 | 5.12 |
| `cosh` | -5 to 5 | 170 | 631 | 1.08 | 8.84 |
| `tanh` | -3 to 3 | 168 | 1246 | 0.86 | 3.66 |
| `pow` | 0.1 to 20 | 425 | 544 | 1.27 | 145 |
| `hypot` | -10 to 10 | 139 | 405 | 1.29 | 2.03 |

**[measured]** 2026-12-30, Whetstone on the board at 100 MHz, in MWIPS ([`benchmarks.md`](benchmarks.md) gives the unit):

| Compiler | `-lm` | `-lfm -lm` |
|---|---|---|
| `cc -O` of 2.11BSD | 32.3 | 44.1 |
| GCC `-O2` | 53.9 | 98.4 |

## Differences to `libm`

- `pow(x, 0)` is 1 for each `x`. The old function has a domain error for `pow(0, 0)`.
- `atan2(0, 0)` is 0. The old result is pi/2.
- `cosh`, `sinh` and `hypot` give a result up to the largest number of the format.
- `sin`, `cos` and `tan` are exact up to an argument of 2^31. From there on, the argument has no fraction that has a
  meaning, and the result is that for 0.

A result that is too large is the largest number, with `ERANGE` in `errno`. A result that is too small is 0. An argument
that is not in the domain gives `EDOM`, as in the old functions.

## Design

The core needs about 5 clocks for an addition or a multiplication in double precision, and 18 clocks for a division. No two
of them run at the same time. Thus the clocks depend on the number of the operations, and a division costs as much as two
terms of a polynomial.

- **Argument reduction.** Constants such as pi/2 and log(2) have two or three parts. The product of the first part with the
  integer is exact, so that the reduced argument has no error from the cancellation.
- **Tables.** `exp` has 32 powers of 2 (384 bytes), `log` has 16 intervals (256 bytes), and `atan` has 32 (512 bytes). The
  reduced arguments are small, and the polynomials have 3 to 5 terms.
- **Two parts for a result.** The last operation adds a small correction to a large term. Its rounding is most of the error.
- **`pow`.** `exp` makes the error of its argument up to 88 times larger. `pow` thus calculates the logarithm in two parts,
  with 24 bits in the first one.

`tests/pdp11/libfm/constants.py` calculates all constants: the tables, and the polynomials with the exchange algorithm of Remez. It uses 60
digits and has no input from another library.

## Test

`make libfm-pdp11` takes the sources of the installed system, or those in `BSD_SOURCES` ([`libc.md`](libc.md), "Test").
`tests/pdp11/libfm/libfm.py` gives the same random arguments to `libfm.a` and to `libm.a` of the distribution. It calculates the exact results with 60
digits, from the `decimal` module of Python and its own series. The test fails in these cases:

- The largest error of `libfm.a` is larger than 3 units of the last bit, or larger than that of `libm.a`.
- One of the special cases is wrong: the limits of the domain, `errno`, exact powers, and results at the limits of the format.
- A function changes a register that belongs to the C program.
- A constant in a source file is not that of `constants.py`.
