#!/usr/bin/env python3
"""Tests the functions that 2.11BSD for NeoKB11 has in its C library, for `make libc-pdp11` (docs/pdp11/libc.md).

Usage: libc.py --out DIR --exec PROGRAM --root DIR --sources DIR [--count N] [--seed S]

--root is the system of the distribution, and --sources is /usr/src of 2.11BSD for NeoKB11. neokb11-exec builds two programs: one
with the functions of these sources, and one with those of the distribution. Both get the same random
formats, numbers, lines and allocations. The expected results come from the C library of this computer and from Python. It is an error if
a result of the new functions is another one. The differences of the old ones are only counted.

It is also an error if the new functions are too large. A program of the system can be near the limit of its code or of its
data, and one with less memory for the buffers of its files does a system call for each character.
"""

import argparse
import ctypes
import math
import random
import shutil
import struct
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
OBJECTS = "vfprintf digits sput fputc putc fgets ldiv lrem aldiv alrem uldiv ulrem ftoul lassign"
IN_C = "vfprintf fgets"
OLD = "vfprintf fputc putc fgets ldiv lrem aldiv alrem uldiv ulrem"
# The bytes of code and of data that all functions together can have more than the old ones. All programs with overlays link
# with this code.
MORE = 154, 8
# The same for malloc, which nearly all programs have. The data here are also those without a first value.
MORE_MALLOC = 40, 2
BUILD = f"""
for i in *.s; do /lib/cpp -P $i | as -o `basename $i .s`.o || exit 1; done
for i in {IN_C}; do cc -O -I/usr/src/lib/libc/stdio -c $i.c || exit 1; done
o=; for i in {OBJECTS}; do o="$o $i.o"; done
for i in formats divide lines; do cc -O -o $i.new $i.c $o || exit 1; cc -O -o $i.old $i.c || exit 1; done
cc -O -c malloc.c && cc -O -o blocks.new blocks.c malloc.o && cc -O -o blocks.old blocks.c || exit 1
"""
# The functions that the system did not have. Their headers are those of the sources.
STANDARD = "stdio/exit.c stdlib/atexit.c stdlib/bsearch.c pdp/gen/strtod.c pdp/gen/atof.c pdp/gen/memmove.s pdp/gen/DEFS.h"
HEADERS = "stddef.h stdbool.h stdlib.h string.h"
BUILD_STANDARD = """
/lib/cpp -P memmove.s | as -o memmove.o || exit 1
for i in exit atexit bsearch strtod atof; do cc -O -I. -c $i.c || exit 1; done
ar cr new.a exit.o atexit.o bsearch.o strtod.o atof.o memmove.o && ranlib new.a
cc -O -I. -o standard standard.c new.a || exit 1
echo 'main() { exit(0); }' > empty.c; cc -O -o empty empty.c new.a && nm empty | grep ' _atexit$'
"""
host = ctypes.CDLL(None)


def c_format(text, *arguments):
    """What the C library of this computer prints."""
    buffer = ctypes.create_string_buffer(2000)
    n = host.snprintf(buffer, ctypes.c_size_t(2000), text.encode(), *arguments)
    return buffer.raw[:n]


def number(r, bits):
    """A number with a sign: all lengths have the same chance, and also the limits."""
    if r.random() < 0.1:
        return r.choice([0, 1, -1, 9, 10, 99, 100, 9999, 10000, 2 ** (bits - 1) - 1, -(2 ** (bits - 1))])
    return r.getrandbits(r.randint(1, bits - 1)) * r.choice([1, 1, 1, -1])


def long_number(r):
    if r.random() < 0.1:
        return r.choice([65535, 65536, 99999999, 100000000, 327679999, 327680000, 999999999, 1000000000, 2100000000, -327680000])
    return number(r, 32)


def one_format(r):
    """A case: its line for formats.c, and the expected text."""
    kind = r.choice("iiilllssf")
    flags = "".join(r.sample("-+ #0", r.choice([0, 0, 0, 1, 1, 2, 3])))
    stars, spec = [], ""
    if r.random() < 0.5:
        width = r.randint(1, 30)
        if r.random() < 0.2:
            stars.append(width * r.choice([1, 1, -1]))
            spec += "*"
        else:
            spec += str(width)
    if r.random() < 0.3:
        precision = r.randint(0, 12)
        if r.random() < 0.2:
            stars.append(precision)
            spec += ".*"
        else:
            spec += "." + (str(precision) if precision or r.random() < 0.5 else "")
    before, after = (r.choice(["", "", "x", "one ", "100%% of ", "a: "]) for _ in range(2))
    if kind in "il":
        letter = r.choice("dddiuuxXo")
        value = number(r, 16) if kind == "i" else long_number(r)
        bits = 16 if kind == "i" else 32
        given = value if letter in "di" else value % 2**bits
        argument = ctypes.c_int32(given) if letter in "di" else ctypes.c_uint32(given)
        letters = letter if kind == "i" else "l" + letter
        if "#" in flags and letter in "di":
            flags = flags.replace("#", "")
    elif kind == "s":
        letter = letters = r.choice("sssc")
        flags = flags if flags == "-" else ""
        value = "".join(r.choices("abc XYZ.,", k=r.randint(1, 40)))
        if letter == "c":
            kind, value, spec = "i", ord(value[0]), spec.split(".")[0]
            stars = stars[: spec.count("*")]
            argument = ctypes.c_int(value)
        else:
            argument = value.encode()
    else:
        letter = letters = r.choice("feg")
        # Not more than 14 digits, because the PDP-11 has 56 bits, and this computer 53. The last digit is not 5 or 0, so no
        # result is in the middle between two texts.
        value = f"{r.uniform(-1000, 1000) * 10 ** r.randint(-3, 5):.5f}" + r.choice("1379")
        argument = ctypes.c_double(float(value))
        flags = flags.replace("#", "")
        if "." not in spec or letter == "f":
            spec, stars = spec.split(".")[0] + ".4", stars[: spec.split(".")[0].count("*")]
    text = f"{before}%{flags}{spec}"
    expected = c_format(text + letter + after, *map(ctypes.c_int, stars), argument)
    a, b = [*map(str, stars), "", ""][:2]
    return f"{kind}\t{a}\t{b}\t{value}\t{text}{letters}{after}", expected


def fixed():
    """Cases that this computer does in another way."""
    return [
        ("i\t\t\t100\t%p", b"0144"),
        ("i\t\t\t0\t%#o", b"0"),
        ("i\t\t\t5\t%y", b"y"),
        ("l\t\t\t70000\t%D %%", b"70000 %"),
        ("l\t\t\t-1\t%U", b"4294967295"),
        ("l\t\t\t65536\t%O", b"200000"),
        ("n\t\t\t0\tseven c%n|", b"seven c|"),
        ("i\t\t\t12\t%d%", b"12"),
        ("i\t\t\t7\t%hd %", b"7 "),
        ("s\t\t\tlast\t", b""),
    ]


def divide(a, b):
    """The results of divide.c."""
    q, m = (abs(a) // abs(b), abs(a) % abs(b)) if b else (abs(a), abs(a))
    if b:
        q, m = (-q if (a < 0) != (b < 0) else q), (-m if a < 0 else m)
    else:
        q, m = a, a
    u, w = a % 2**32, b % 2**32
    v, x = (u // w, u % w) if w else (u, u)
    return [q % 2**32, m % 2**32] * 2 + [v, x] * 2


def words(n):
    """A long of the PDP-11: the high word first."""
    return struct.pack("<2H", n >> 16 & 0xFFFF, n & 0xFFFF)


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--exec", type=Path, required=True)
    p.add_argument("--root", type=Path, required=True)
    p.add_argument("--sources", type=Path, required=True)
    p.add_argument("--count", type=int, default=20000)
    p.add_argument("--seed", type=int, default=1)
    a = p.parse_args()
    out, r, wrong = a.out.resolve(), random.Random(a.seed), 0
    shutil.rmtree(out, ignore_errors=True)
    shutil.copytree(HERE, out, ignore=shutil.ignore_patterns("*.py", "__pycache__"))
    library = a.sources / "lib/libc"
    for name in OBJECTS.split():
        shutil.copy(library / (f"stdio/{name}.c" if name in IN_C.split() else f"pdp/crt/{name}.s"), out)
    shutil.copy(library / "pdp/crt/DEFS.h", out)
    shutil.copy(library / "gen/malloc.c", out)
    command = [a.exec.resolve(), "--root", a.root.resolve(), "--work", out]

    def execute(*program, data=b""):
        done = subprocess.run([*command, *program], input=data, capture_output=True, timeout=60)
        if done.returncode:
            sys.exit(f"{program}: {done.returncode} {done.stdout[-300:]!r} {done.stderr.decode('latin1')[-900:]}")
        return done.stdout

    execute("sh", "-c", BUILD)
    old = " ".join(f"{name}.o" for name in OLD.split())
    old = sizes(execute("sh", "-c", f"mkdir old; cd old; ar x /lib/libc.a {old}; size {old}"))
    new = sizes(execute("size", *(f"{name}.o" for name in OBJECTS.split())))
    large = any(n > o + more for n, o, more in zip(new, old, MORE))
    print(
        f"size: {new[0]} bytes of code and {new[1]} of data, the system has {old[0]} and {old[1]}: {'too large' if large else 'good'}"
    )
    wrong += large
    rows = [
        execute("sh", "-c", c).split(b"\n")[1].split()
        for c in ("size malloc.o", "cd old; ar x /lib/libc.a malloc.o; size malloc.o")
    ]
    (new, new_data), (old, old_data) = ((int(t), int(d) + int(b)) for t, d, b, *_ in rows)
    large = new > old + MORE_MALLOC[0] or new_data > old_data + MORE_MALLOC[1]
    print(
        f"malloc: {new} bytes of code and {new_data} of data, the system has {old} and {old_data}: {'too large' if large else 'good'}"
    )
    wrong += large

    cases = fixed() + [one_format(r) for _ in range(a.count)]
    data = "".join(line + "\n" for line, _ in cases).encode()
    for version in "new", "old":
        lines = execute(f"./formats.{version}", data=data).split(b"\n")
        bad = 0
        for (case, expected), line in zip(cases, lines):
            seen = b"7" if case[0] == "n" else b"-1"
            if line != b"%d %s %s|" % (len(expected), seen, expected):
                bad += 1
                if version == "new" and bad <= 10:
                    print(f"{case!r}: {line!r} and not {expected!r}")
        print(f"printf, {version}: {bad} of {len(cases)} cases are different")
        wrong += bad if version == "new" else 0

    pairs = [(long_number(r), long_number(r) if r.random() < 0.5 else number(r, 16)) for _ in range(a.count)]
    # C does not define the result of -(2**31) / -1.
    pairs = [p for p in pairs if p != (-(2**31), -1)]
    pairs += [(x, y) for x in (0, 1, -1, 65535, 65536, 2**31 - 1, -(2**31)) for y in (0, 1, 2, -3, 10, 32767, 32768, 65535, 65536)]
    data = b"".join(words(x) + words(y) for x, y in pairs)
    for version in "new", "old":
        results = execute(f"./divide.{version}", data=data)
        bad = 0
        for n, (x, y) in enumerate(pairs):
            expected = b"".join(map(words, divide(x, y)))
            if results[32 * n :][:32] != expected:
                bad += 1
                if version == "new" and bad <= 10:
                    print(f"{x} and {y}: {results[32 * n:][:32].hex()} and not {expected.hex()}")
        print(f"divisions, {version}: {bad} of {len(pairs)} pairs are different")
        wrong += bad if version == "new" else 0

    text = b"\n".join(r.randbytes(r.choice([0, 1, 3, 20, 70, 300])).replace(b"\n", b"x").replace(b"\0", b"y") for _ in range(1500))
    for version in "new", "old":
        bad = execute(f"./lines.{version}", data=text) != lines_of(text)
        print(f"fgets and fputc, {version}: {'different' if bad else 'good'}")
        wrong += bad if version == "new" else 0
    scripts = [allocations(r) for _ in range(a.count // 100)]
    for version in "new", "old":
        with ThreadPoolExecutor() as pool:
            bad = [b for b in pool.map(lambda script: blocks([*command, f"./blocks.{version}"], script), scripts) if b]
        print(f"malloc, {version}: {len(bad)} of {len(scripts)} programs are wrong{f', the first one: {bad[0]}' if bad else ''}")
        wrong += len(bad) if version == "new" else 0
    # The free block at the end has 3000 of the 5000 bytes, so the program needs 2000 more, up to the next multiple of 1024.
    script = b"".join(struct.pack("<HHH", ord(what), 0, size) for what, size in (("m", 3000), ("f", 0), ("m", 5000)))
    breaks = [b for _, b in struct.iter_unpack("<HH", execute("./blocks.new", data=script))]
    good = breaks[2] - breaks[0] <= 2000 + 1024
    print(f"malloc, the block at the end: {breaks[2] - breaks[0]} bytes more: {'good' if good else 'wrong'}")
    wrong += not good
    for file in [library / n for n in STANDARD.split()] + [a.sources.parent / "include" / n for n in HEADERS.split()]:
        (out / file.name).unlink(missing_ok=True)  # it can be read-only, as in the system
        shutil.copy(file, out)
    bad = standard(execute, r, a.count // 5)
    print(f"strtod, memmove, bsearch, atexit: {len(bad)} errors{''.join(chr(10) + b for b in bad[:10])}")
    wrong += len(bad)
    sys.exit(bool(wrong))


def allocations(r):
    """A random script for blocks.c, and the same without NULL for the old functions. At its end, all blocks are free, and one block
    gets most of the memory."""
    large, steps, live = r.choice([200, 1000, 4000, 12000]), [], set()
    after = r.choice(["f", "fr", "fro", "frop"])
    for _ in range(600):
        k = r.randrange(64)
        size = r.choice([1, 2, 7, 30, 100, 500, r.randrange(1, large), r.randrange(1, large)])
        what = r.choice(after) if k in live else r.choice("mmz")
        live.add(k)
        if what == "f":
            live.remove(k)
        # Requests for more than all memory
        steps.append((what, k, r.choice([50000, 65535]) if r.random() < 0.01 else size))
    return steps + [("f", k, 0) for k in range(64)] + [("m", 0, 30000)]


def blocks(command, script):
    """What is wrong: nothing, if each block keeps its contents and the memory of the free blocks is there again."""
    if command[-1].endswith("old"):
        script = [("m" if what == "z" else what, k, size) for what, k, size in script]
    data = b"".join(struct.pack("<HHH", ord(what), k, size) for what, k, size in script)
    try:
        done = subprocess.run(command, input=data, capture_output=True, timeout=60)
    except subprocess.TimeoutExpired:
        return "no end after 60 s"
    results = [x for x, _ in struct.iter_unpack("<HH", done.stdout)]
    if done.returncode or len(results) != len(script):
        return f"exit {done.returncode} after {len(results)} of {len(script)} requests"
    if 2 in results:
        return f"request {results.index(2)}: a block lost its contents"
    return None if results[-1] == 1 else "not all memory is free at the end"


def decimal(r):
    """A text for strtod, its value (None if it has no number), and the length of the number."""
    sign, digits = r.choice(["", "", "-", "+"]), lambda n: "".join(r.choice("0123456789") for _ in range(n))
    whole, part = digits(r.choice([0, 1, 1, 2, 5, 17, 18, 25, 45])), digits(r.choice([0, 0, 1, 3, 17, 30]))
    if r.random() < 0.2:
        part = "0" * r.choice([1, 20, 45, 60, 90]) + part
    number = whole + r.choice(["", "." + part] if whole else ["." + part])
    any_digit, tail = number.strip("."), r.choice(["", "", "", "x", "e", "E+", "e-", ".", " 1", "-", "e+x"])
    exponent = r.choice(
        [0, 1, -1, 22, -22, 24, 25, -25, 36, 38, 39, -38, -39, -40, -56, 60, -60, 999, -32768, 99999, r.randint(-45, 45)]
    )
    if r.random() < 0.6:
        number, power = f"{number}{r.choice('eE')}{exponent:{r.choice(['', '+', '03'])}}", exponent
        tail = tail if tail[:1] not in "eE" else ""
    else:
        power = 0
    if not any_digit:
        return number + tail, None, 0
    if tail == "." and "." not in number and "e" not in number.lower():
        number, tail = number + ".", ""
    blank = r.choice(["", "", " ", "\t \n", "\v\f\r"])
    w, _, p = number.lower().partition("e")[0].partition(".")
    value = Fraction(int(w + p or "0")) * Fraction(10) ** max(min(power - len(p), 400), -400)
    return blank + sign + number + tail, -value if sign == "-" else value, len(blank + sign + number)


def d_format(data):
    """The value of a double of the PDP-11."""
    a, b, c, d = struct.unpack("<4H", data)
    bits = a << 48 | b << 32 | c << 16 | d
    if not bits >> 55 & 255:
        return Fraction(0)
    value = Fraction((bits & (1 << 55) - 1) + (1 << 55)) * Fraction(2) ** ((bits >> 55 & 255) - 128 - 56)
    return -value if bits >> 63 else value


def standard(execute, r, count):
    """The errors of the functions that the system did not have."""
    wrong = []
    if execute("sh", "-c", BUILD_STANDARD + "true"):
        wrong.append("atexit is in each program")
    largest, smallest = (1 - Fraction(1, 1 << 56)) * (1 << 127), Fraction(1, 1 << 128)
    numbers = [decimal(r) for _ in range(count)]
    numbers += [(t, None, 0) for t in ("", " ", ".", "-", "+.e5", "e5", "- 1", "x1")]
    data = b"".join(b"d" + struct.pack("<H", len(t)) + t.encode() for t, _, _ in numbers)
    results, worst = execute("./standard", data=data), 0.0
    for n, (text, value, length) in enumerate(numbers):
        line = results[22 * n :][:22]
        (end, error, other), seen = struct.unpack("<3h", line[:6]), d_format(line[6:14])
        size = abs(value or 0)
        if size > largest:
            good = error == 34 and abs(seen) == largest and (seen > 0) == (value > 0)
        elif 0 < size < smallest:
            good = error == 34 and seen == 0
        else:
            unit = Fraction(2) ** (math.frexp(float(size))[1] - 56) if size else 1
            off = float(abs(seen - (value or 0)) / unit)
            worst = max(worst, off)
            # The former atof has errors up to 2.6 units, and ends the program for some small numbers.
            good = error == 0 and off < (2.6 if size else 1e-9)
        if not good or end != length or other or line[6:14] != line[14:]:
            wrong.append(f"strtod {text!r}: {float(seen)}, the end {end} and not {length}, errno {error}")
    print(f"strtod: {len(numbers)} numbers, the largest error is {worst:.3f} units in the last place")
    moves = [(r.randrange(120), r.randrange(120), r.choice([0, 1, 2, 9, 10, 11, 12, r.randrange(130)])) for _ in range(count)]
    results = execute("./standard", data=b"".join(b"m" + struct.pack("<3H", *m) for m in moves))
    for n, (start, to, length) in enumerate(moves):
        expected = bytearray(range(256))
        expected[to : to + length] = bytes(range(start, start + length))
        if results[258 * n :][:258] != struct.pack("<H", to) + expected:
            wrong.append(f"memmove of {length} bytes from {start} to {to}")
    searches = [(s, c, r.randrange(2 * c + 3)) for s in (1, 2, 3, 7) for c in range(65) for _ in range(6)]
    results = execute("./standard", data=b"".join(b"b" + struct.pack("<3H", *s) for s in searches))
    for (size, number, key), (place,) in zip(searches, struct.iter_unpack("<h", results), strict=True):
        if place != (key // 2 * size if key % 2 == 0 and key < 2 * number else -1):
            wrong.append(f"bsearch for {key} in {number} objects of {size} bytes: {place}")
    full = "".join(f"second {n}\n" for n in range(31)) + "first 31\n"
    for mode, status, n, lines in (
        ("exit", 3, None, "second 0\nfirst 1\n"),
        ("return", 4, None, "second 0\nfirst 1\n"),
        ("full", 3, 32, full),
        ("again", 9, None, "again 0\nsecond 1\nsecond 2\nfirst 3\n"),
    ):
        seen = execute("sh", "-c", f"./standard {mode}; echo $?").decode().split(" ", 4)
        # The places in the structure are those of cc: a double is at an even address.
        if [seen[0], *seen[2:]] != ["0", "12", "2", f"1{lines}{status}\n"] or n and int(seen[1]) != n:
            wrong.append(f"atexit, {mode}: {seen}")
    return wrong


def sizes(text):
    """The sums of the code and of the data, from the output of `size`."""
    rows = [line.split() for line in text.decode().splitlines() if line[:1].isdigit()]
    return [sum(int(row[k]) for row in rows) for k in (0, 1)]


def lines_of(text):
    """The expected output of lines.c."""
    out, sizes, k = [], [80, 2, 11, 500], 0
    while text:
        size = sizes[k % 4]
        end = text.find(b"\n") + 1 or len(text)
        part = text[: min(end, size - 1)]
        out.append(part + b"|%d\n" % len(part))
        text = text[len(part) :]
        k += 1
    return b"".join(out)


if __name__ == "__main__":
    main()
