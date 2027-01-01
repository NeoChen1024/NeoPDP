#!/usr/bin/env python3
"""Builds libfm.a with the assembler of 2.11BSD (neokb11-exec), and compares its results with those of 60 digits, for `make libfm-pdp11`.

Usage: libfm.py [--out DIR] [--exec PROGRAM] [--root DIR] [--sources DIR] [--count N] [--seed S]
       libfm.py [--out DIR] --clocks LIBRARY KB11-MCA [OPTION...]

The functions of libfm.a are those of libm.a in 2.11BSD for NeoKB11, and --sources is /usr/src of this system. --root is the system of
the distribution. The same arguments go to libfm.a and to libm.a of the distribution. It is an error if the worst result of libfm.a is worse
than that of libm.a, or more than LIMIT units of the last bit away. The library and its tape stay in DIR.

With --clocks, kb11-mca gives the clocks of a call on the core for random arguments, for both libraries. LIBRARY has
/usr/lib/libm.a and /lib/libc.a of the distribution.
"""

import argparse
import io
import math
import random
import shutil
import struct
import subprocess
import sys
import tarfile
import threading
from concurrent.futures import ThreadPoolExecutor
from decimal import Decimal as D
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "211bsd"))

import guest  # noqa: E402
from constants import GROUPS, LN2, PI, atan, cos, number, sin, words  # noqa: E402

LIMIT = D("3")
EDOM, ERANGE = 33, 34
HUGE = number((1 << 63) - 1)


def quadrant(x):
    n = (x * 2 / PI).to_integral_value()
    return int(n) % 4, x - n * PI / 2


def sine(x, more=0):
    n, r = quadrant(x)
    n = (n + more) % 4
    y = cos(r) if n & 1 else sin(r)
    return -y if n & 2 else y


def arc(y, x):
    if x == 0:
        return PI.copy_sign(y) / 2 if y else D(0)
    a = atan(y / x)
    return a if x > 0 else a + PI.copy_sign(y)


def hyperbolic(x, sign):
    return (x.exp() + sign * (-x).exp()) / 2


def power(x, y):
    return (y * x.ln()).exp()


EXACT = {
    "sqrt": lambda x: x.sqrt(),
    "floor": lambda x: x.to_integral_value("ROUND_FLOOR"),
    "ceil": lambda x: x.to_integral_value("ROUND_CEILING"),
    "exp": lambda x: x.exp(),
    "log": lambda x: x.ln(),
    "log10": lambda x: x.log10(),
    "sin": sine,
    "cos": lambda x: sine(x, 1),
    "tan": lambda x: sine(x) / sine(x, 1),
    "atan": atan,
    "atan2": arc,
    "asin": lambda x: arc(x, (1 - x * x).sqrt()),
    "acos": lambda x: arc((1 - x * x).sqrt(), x),
    "sinh": lambda x: hyperbolic(x, -1),
    "cosh": lambda x: hyperbolic(x, 1),
    "tanh": lambda x: hyperbolic(x, -1) / hyperbolic(x, 1),
    "pow": power,
    "hypot": lambda x, y: (x * x + y * y).sqrt(),
}


def even(low, high):
    return lambda r: (r.uniform(low, high),)


def scaled(low, high, sign=True):
    """Numbers whose exponent is random."""
    return lambda r: (math.ldexp(r.uniform(0.5, 1) * (r.choice((-1, 1)) if sign else 1), r.randint(low, high)),)


def pair(a, b=None):
    return lambda r: a(r) + (b or a)(r)


def powers(base):
    """Arguments of pow whose result is not too large or too small."""

    def one(r):
        (x,) = base(r)
        return x, r.uniform(-1, 1) * min(1e30, 87 / abs(math.log(x)))

    return one


ARGUMENTS = [
    ("sqrt", "all", scaled(-126, 127, False)),
    ("floor", "all", scaled(-3, 60)),
    ("ceil", "all", scaled(-3, 60)),
    ("exp", "-88 to 88", even(-88, 88)),
    ("exp", "-1 to 1", even(-1, 1)),
    ("log", "all", scaled(-126, 127, False)),
    ("log", "0.5 to 2", even(0.5, 2)),
    ("log10", "all", scaled(-126, 127, False)),
    ("sin", "-10 to 10", even(-10, 10)),
    ("sin", "up to 2^12", scaled(-20, 12)),
    ("sin", "2^12 to 2^30", scaled(13, 30)),
    ("cos", "-10 to 10", even(-10, 10)),
    ("cos", "up to 2^12", scaled(-20, 12)),
    ("cos", "2^12 to 2^30", scaled(13, 30)),
    ("tan", "-10 to 10", even(-10, 10)),
    ("tan", "up to 2^30", scaled(-20, 30)),
    ("atan", "-20 to 20", even(-20, 20)),
    ("atan", "all", scaled(-30, 60)),
    ("atan2", "-10 to 10", pair(even(-10, 10))),
    ("asin", "all", even(-1, 1)),
    ("asin", "small", scaled(-20, 0)),
    ("acos", "all", even(-1, 1)),
    ("sinh", "-88 to 88", even(-88, 88)),
    ("sinh", "-2 to 2", even(-2, 2)),
    ("cosh", "-5 to 5", even(-5, 5)),
    ("tanh", "-3 to 3", even(-3, 3)),
    ("tanh", "up to 16", scaled(-20, 4)),
    ("pow", "0.1 to 20", powers(even(0.1, 20))),
    ("pow", "near 1", powers(even(0.9, 1.1))),
    ("pow", "all", powers(scaled(-120, 120, False))),
    ("hypot", "-10 to 10", pair(even(-10, 10))),
    ("hypot", "all", pair(scaled(-120, 120))),
]

# FUNCTION, arguments, the exact result, errno. The bounds of the format: 2^-128, and a number below 2^127.
SPECIAL = [
    ("sqrt", (0,), 0, 0),
    ("sqrt", (-1,), 0, EDOM),
    ("sqrt", (144,), 12, 0),
    ("floor", ("-0.5",), -1, 0),
    ("floor", (-3,), -3, 0),
    ("ceil", ("-0.5",), 0, 0),
    ("ceil", ("0.5",), 1, 0),
    ("exp", (0,), 1, 0),
    ("exp", ("88.1",), HUGE, ERANGE),
    ("exp", (1000,), HUGE, ERANGE),
    ("exp", (-1000,), 0, 0),
    ("exp", ("1e30",), HUGE, ERANGE),
    ("exp", ("-88.8",), 0, 0),
    ("log", (1,), 0, 0),
    ("log", (0,), -HUGE, EDOM),
    ("log", (-1,), -HUGE, EDOM),
    ("sin", (0,), 0, 0),
    ("cos", (0,), 1, 0),
    ("tan", (0,), 0, 0),
    ("sin", ("1e20",), 0, 0),
    ("atan", (0,), 0, 0),
    ("atan2", (0, 1), 0, 0),
    ("atan2", (0, 0), 0, 0),
    ("asin", (2,), 0, EDOM),
    ("acos", (-2,), 0, EDOM),
    ("acos", (1,), 0, 0),
    ("sinh", (0,), 0, 0),
    ("sinh", (-100,), -HUGE, ERANGE),
    ("cosh", (100,), HUGE, ERANGE),
    ("cosh", (0,), 1, 0),
    ("tanh", (0,), 0, 0),
    ("tanh", (-50,), -1, 0),
    ("pow", (2, 10), 1024, 0),
    ("pow", (10, 15), 10**15, 0),
    ("pow", (3, 2), 9, 0),
    ("pow", (3, "-0.0"), 1, 0),
    ("pow", (1, "1e30"), 1, 0),
    ("pow", (2, "1e30"), HUGE, ERANGE),
    ("pow", (2, "-1e30"), 0, 0),
    ("pow", ("0.5", "1e30"), 0, 0),
    ("pow", ("0.5", "-1e30"), HUGE, ERANGE),
    ("pow", (2, 126), 2**126, 0),
    ("pow", (2, 127), HUGE, ERANGE),
    ("pow", (2, -128), D(2) ** -128, 0),
    ("pow", (0, 3), 0, 0),
    ("pow", (0, 0), 1, 0),
    ("pow", (0, -1), 0, EDOM),
    ("pow", (-2, 3), -8, 0),
    ("pow", (-2, 4), 16, 0),
    ("pow", (-2, "0.5"), 0, EDOM),
    ("pow", ("1e30", 2), HUGE, ERANGE),
    ("hypot", (0, 0), 0, 0),
    ("hypot", (3, -4), 5, 0),
    ("hypot", ("1.5e38", "1.5e38"), HUGE, ERANGE),
]
# Results that are not exact, at the bounds.
NEAR = [
    ("exp", ("88.02",)),
    ("exp", ("-88.7",)),
    ("sinh", ("88.6",)),
    ("sinh", ("-88.2",)),
    ("cosh", ("88.7",)),
    ("atan2", (0, -1)),
    ("atan2", (1, 0)),
    ("atan2", (-1, 0)),
    ("atan2", ("-1e-30", "1e30")),
    ("atan2", ("1e30", "-1e-30")),
    ("atan", ("1e30",)),
    ("acos", (-1,)),
    ("asin", (1,)),
    ("log", ("1.7e38",)),
    ("tanh", ("20.9",)),
]


def pack(x):
    return struct.pack("<4H", *words(x))


def unpack(data):
    a, b, c, d = struct.unpack("<4H", data)
    return number(a << 48 | b << 32 | c << 16 | d)


def error(result, exact):
    """In units of the last bit of the exact result."""
    if exact == 0:
        return D(0) if result == 0 else D("Infinity")
    exponent = int((abs(exact).ln() / LN2).to_integral_value("ROUND_FLOOR")) + 1
    return abs(result - exact) / D(2) ** max(exponent - 56, -127 - 56)


def clocks(a):
    """The mean of 32 calls with different arguments, without the clocks of a call of an empty function."""
    library, *command = a.clocks
    libm, libc = Path(library) / "usr/lib/libm.a", Path(library) / "lib/libc.a"

    def measure(name, values, libraries):
        push = " ldd (r3)+,ac0\n std ac0,-(sp)\n" * len(values[0])
        source = f"""body: mov $args,r3
 mov ${len(values)},r2
1:
{push} jsr pc,{name}
 add ${8 * len(values[0])},sp
 sob r2,1b
 jmp body
empty: rts pc
 .data
args:
"""
        source += "".join(f" .word {','.join(map(str, words(D(x))))}\n" for row in values for x in reversed(row))
        file = a.out / f"{name}-{threading.get_ident()}.s"
        file.write_text(source)
        r = subprocess.run(
            [*command, "--timeline", "0", "--warm", "10", "--iterations", "20", file, *libraries], capture_output=True, text=True
        )
        file.unlink()
        if r.returncode:
            sys.exit(r.stderr)
        return float(r.stdout.split("Clocks for each iteration: ")[1].split()[0]) / len(values)

    print(f"{'the clocks of a call':38}{'libfm':>8}{'libm':>8}")

    def line(row):
        name, interval, make = row
        r = random.Random(a.seed)
        values = [make(r) for _ in range(32)]
        none = measure("empty", values, [])
        new, old = (measure(f"_{name}", values, x) - none for x in ([a.out / "libfm.a", libm, libc], [libm, libc]))
        return f"{name:8}{interval:30}{new:8.0f}{old:8.0f}"

    with ThreadPoolExecutor() as pool:
        print("\n".join(pool.map(line, ARGUMENTS)))


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    p.add_argument("--out", type=Path, default=Path("build/libfm"))
    p.add_argument("--exec", type=Path, default=Path("emu/target/release/neokb11-exec"))
    p.add_argument("--root", type=Path, default=Path("build/211bsd-original-root"))
    p.add_argument("--sources", type=Path, default=Path("build/211bsd-root/usr/src"))
    p.add_argument("--count", type=int, default=500)
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--clocks", nargs=argparse.REMAINDER)
    a = p.parse_args()
    if a.clocks:
        return clocks(a)
    out, wrong = a.out.resolve(), []

    sources = sorted((a.sources / "usr.lib/libom").glob("*.s"))
    source = "".join(f.read_text("latin1") for f in sources)
    lines = subprocess.run([sys.executable, HERE / "constants.py"], check=True, capture_output=True, text=True).stdout
    for line in lines.splitlines():
        if not line.startswith("/") and line not in source:
            wrong.append(f"no file has the constant {line}")

    files = out / "files"
    shutil.rmtree(files, ignore_errors=True)
    files.mkdir(parents=True)
    for f in [*sources, HERE / "Makefile"]:
        shutil.copy(f, files)
    with tarfile.open(fileobj=(archive := io.BytesIO()), mode="w", format=tarfile.USTAR_FORMAT) as t:
        t.add(files, "libfm", filter=lambda i: i.replace(uid=0, gid=0, uname="root", gname="wheel", deep=False))
    guest.write_tape(out / "libfm.tap", archive.getvalue())
    shutil.copy(HERE / "values.c", files)

    r = random.Random(a.seed)
    tests = []
    for name, _, make in ARGUMENTS:
        values = []
        for _ in range(a.count):
            # All bits of the fraction are random.
            values.append([unpack(pack(D(x) * (1 + D(r.getrandbits(8)) / 2**56))) for x in make(r)])
        tests.append((name, values))
    for name in EXACT:
        rows = [row[1] for row in [*SPECIAL, *NEAR] if row[0] == name]
        tests.append((name, [[unpack(pack(D(x))) for x in row] for row in rows]))
    script = ["make && cc -O -o new values.c libfm.a -lm && cc -O -o old values.c -lm || exit 1"]
    for n, (name, values) in enumerate(tests):
        (files / f"{n}.in").write_bytes(b"".join(pack(x) for row in values for x in row))
        script += [f"./{v} {name} <{n}.in >{n}.{v} || echo {name}: error" for v in ("new", "old")]
    (files / "run").write_text("\n".join(script) + "\n")
    command = [a.exec, "--root", a.root, "--work", files, "sh", "run"]
    done = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=600)
    text = done.stdout + done.stderr
    if done.returncode or "rror" in text or "ndefined" in text or "register" in text:
        sys.exit(text)
    shutil.copy(files / "libfm.a", out / "libfm.a")

    def results(n, version):
        data = (files / f"{n}.{version}").read_bytes()
        if len(data) != 10 * len(tests[n][1]):
            sys.exit(f"{tests[n][0]}: {len(data)} bytes of results")
        return [(unpack(data[k : k + 8]), int.from_bytes(data[k + 8 : k + 10], "little")) for k in range(0, len(data), 10)]

    print(f"{'the errors in units of the last bit':38}{'libfm: worst':>12}{'mean':>7}{'libm: worst':>14}{'mean':>12}")
    for n, (name, interval, _) in enumerate(ARGUMENTS):
        worst = {}
        for version in "new", "old":
            errors = [error(y, EXACT[name](*x)) for x, (y, _) in zip(tests[n][1], results(n, version))]
            worst[version] = max(errors), sum(errors) / len(errors)
        (new, mean), (old, old_mean) = worst["new"], worst["old"]
        print(f"{name:8}{interval:30}{new:12.2f}{mean:7.2f}{float(old):14.3g}{float(old_mean):12.2g}")
        if new > LIMIT or new > old:
            wrong.append(f"{name}, {interval}: the error is too large")
    for n, name in enumerate(EXACT, len(ARGUMENTS)):
        rows = [row for row in SPECIAL if row[0] == name] + [row for row in NEAR if row[0] == name]
        for row, x, (y, errno) in zip(rows, tests[n][1], results(n, "new")):
            if len(row) == 4:
                good = y == unpack(pack(D(row[2]))) and errno == row[3]
            else:
                good = error(y, EXACT[name](*x)) <= LIMIT and errno == 0
            if not good:
                wrong.append(f"{name}{row[1]}: {float(y):.17g}, errno {errno}")
    print("\n".join(wrong) or f"All {len(SPECIAL) + len(NEAR)} special cases are right.")
    sys.exit(bool(wrong))


if __name__ == "__main__":
    main()
