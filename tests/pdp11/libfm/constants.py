#!/usr/bin/env python3
"""The constants of libfm, as the data of the .s files. Usage: constants.py [NAME...]

Each polynomial is the best one for its interval (the exchange algorithm of Remez, with 60 digits). `weight` says which
error counts: that of the function, not that of the polynomial.
"""

import sys
from decimal import Decimal as D
from decimal import getcontext

getcontext().prec = 60
BITS = 56  # of the fraction in the double format of the FP11


def words(x, bits=BITS):
    """The words of a number, rounded: four for a double, and two for a float (24 bits)."""
    x, count = D(x), 4 if bits == BITS else 2
    if x == 0:
        return (0,) * count
    sign, x, exponent = x < 0, abs(x), 0
    while x >= 1:
        x, exponent = x / 2, exponent + 1
    while x < D("0.5"):
        x, exponent = x * 2, exponent - 1
    fraction = int((x * 2**bits).to_integral_value())
    if fraction == 1 << bits:
        fraction, exponent = fraction >> 1, exponent + 1
    value = sign << 8 + bits - 1 | exponent + 128 << bits - 1 | fraction & (1 << bits - 1) - 1
    return tuple(value >> 16 * n & 0xFFFF for n in reversed(range(count)))


def number(value):
    """The value of a double from its 64 bits."""
    if value >> 55 & 0xFF == 0:
        return D(0)
    fraction = D((1 << 55) | value & (1 << 55) - 1)
    return (-1 if value >> 63 else 1) * fraction * D(2) ** ((value >> 55 & 0xFF) - 128 - BITS)


def series(term, first):
    """The sum of `first` and the terms that follow: term(n, last)."""
    total, last, n = D(first), D(first), 1
    while abs(last) > abs(total) * D(10) ** -58:
        last = term(n, last)
        total, n = total + last, n + 1
    return total


def sin(x):
    return series(lambda n, t: -t * x * x / (2 * n * (2 * n + 1)), x) if x else D(0)


def cos(x):
    return series(lambda n, t: -t * x * x / (2 * n * (2 * n - 1)), 1)


def atan(x):
    halvings = 0
    while abs(x) > D("0.05"):
        x, halvings = x / (1 + (1 + x * x).sqrt()), halvings + 1
    power, total, n = x, x, 1
    while abs(power) > D(10) ** -58 * abs(total) and x:
        power, n = -power * x * x, n + 2
        total += power / n
    return total * 2**halvings


PI = 4 * atan(D(1))
LN2 = D(2).ln()


def solve(rows):
    """The solution of linear equations: each row has its right side at the end."""
    size = len(rows)
    for i in range(size):
        pivot = max(range(i, size), key=lambda k: abs(rows[k][i]))
        rows[i], rows[pivot] = rows[pivot], rows[i]
        rows[i] = [a / rows[i][i] for a in rows[i]]
        for k in range(size):
            if k != i:
                rows[k] = [a - rows[k][i] * b for a, b in zip(rows[k], rows[i])]
    return [row[-1] for row in rows]


def remez(function, terms, start, end, weight):
    """The coefficients c0, c1, ... of the best polynomial for function(z) from `start` to `end`, and its largest error."""
    grid = [start + (end - start) * (1 - cos(PI * k / 601)) / 2 for k in range(1, 601)]
    values, weights = [function(z) for z in grid], [weight(z) for z in grid]
    at = [round((len(grid) - 1) * (1 - float(cos(PI * k / terms))) / 2) for k in range(terms + 1)]
    for _ in range(12):
        rows = [[grid[i] ** n for n in range(terms)] + [(-1) ** k / weights[i], values[i]] for k, i in enumerate(at)]
        *c, level = solve(rows)
        errors = [(values[i] - sum(a * z**n for n, a in enumerate(c))) * weights[i] for i, z in enumerate(grid)]
        # The largest error between two changes of the sign.
        new, start = [], 0
        for i in range(1, len(grid) + 1):
            if i == len(grid) or (errors[i] > 0) != (errors[start] > 0):
                new.append(max(range(start, i), key=lambda k: abs(errors[k])))
                start = i
        if len(new) != terms + 1 or new == at:
            break
        at = new
    return c, max(map(abs, errors))


def part(x, bits):
    """The first bits of x, and the rest."""
    scale = D(2) ** (bits - 1 - (abs(x).ln() / LN2).to_integral_value(rounding="ROUND_FLOOR"))
    high = (x * scale).to_integral_value(rounding="ROUND_DOWN") / scale
    return high, x - high


def data(x, bits=BITS):
    return "; ".join(f"0{w:o}" if w else "0" for w in words(x, bits))


def show(label, x):
    print(f"{label}:\t{data(x)}\t/ {float(x):.17g}")


def value(x, bits=BITS):
    """x, rounded as `data` does."""
    w = words(x, bits) + (0, 0)
    return number(w[0] << 48 | w[1] << 32 | w[2] << 16 | w[3])


def polynomial(name, function, terms, end, weight, start=D(0)):
    c, error = remez(function, terms, start, end, weight)
    print(f"/ {terms} terms, error 2^{float(error.ln() / LN2):.1f}")
    for n in reversed(range(terms)):
        show(f"{name}{n + 1}", c[n])


def exponential():
    print("/ 2^(j/32): the double nearest to it, and as a float what is missing")
    powers = [D(2) ** (D(j) / 32) for j in range(32)]
    print("power:" + "".join(f"\t{data(x)}\n" for x in powers), end="")
    print("rest:" + "".join(f"\t{data(x - value(x), 24)}\n" for x in powers), end="")
    show("bias", D("8192.5"))
    show("log2e", 32 / LN2)
    high, low = part(LN2 / 32, 42)
    show("ln2hi", high)
    show("ln2lo", low)
    end = LN2 / 64 * D("1.001")
    # (exp(r) - 1 - r) / r^2
    polynomial("e", lambda r: series(lambda n, t: t * r / (n + 2), D(1) / 2), 5, end, lambda r: r * r, -end)


def logarithm():
    print("/ c = 1 + (2 i + 1) / 32 as a float, 40 bits of log(c) as a double, and as a float what is missing")
    for i in range(16):
        c = 1 + D(2 * i + 1) / 32
        high = (c.ln() * D(2) ** 42).to_integral_value() / D(2) ** 42
        print(("logc:" if i == 0 else "") + f"\t{data(c, 24)}; {data(high)}; {data(c.ln() - high, 24)}")
    high = (LN2 * D(2) ** 42).to_integral_value() / D(2) ** 42
    show("ln2hi", high)
    show("ln2lo", LN2 - high)
    show("lge", 1 / D(10).ln())

    def f(z):
        s = z.sqrt()
        return (((1 + s) / (1 - s)).ln() / s - 2) / z

    polynomial("l", f, 3, (D(1) / 64) ** 2, lambda z: z / 2)
    polynomial("m", f, 4, (D(1) / 31) ** 2, lambda z: z / 2)


def half_pi():
    show("bias", D("4096.5"))
    show("twopi", 2 / PI)
    high, low = part(PI / 2, 40)
    show("pi1", high)
    show("pi2", low)
    b, c = part(low, 40)
    show("pi2a", b)
    show("pi2b", c)
    rest = PI / 2
    for n in 1, 2, 3:
        x, rest = part(rest, 24)
        show(f"q{n}", x)
    show("q4", rest)


def sine():
    end = (PI / 4 * D("1.001")) ** 2
    polynomial("s", lambda z: (sin(z.sqrt()) / z.sqrt() - 1) / z, 6, end, lambda z: z)
    polynomial("c", lambda z: (cos(z.sqrt()) - 1 + z / 2) / z**2, 6, end, lambda z: z**2)


def tangent():
    # (1 - h / tan(h)) / z with z = h^2, and (1 - h / tanh(h)) / z with z = -h^2
    def f(z):
        h = abs(z).sqrt()
        if z > 0:
            return (1 - h * cos(h) / sin(h)) / z
        power = (2 * h).exp()
        return (1 - h * (power + 1) / (power - 1)) / z

    end = (PI / 8 * D("1.001")) ** 2
    polynomial("t", f, 8, end, abs, -end)


def arctangent():
    print("/ For four parts of each octave from 1/16 to 16: c as a float, atan(c) as a double, and as a float what is missing")
    for i in range(32):
        c = D(2) ** (i // 4 - 4) * (1 + D(2 * (i % 4) + 1) / 8)
        x = atan(c)
        print(("parts:" if i == 0 else "") + f"\t{data(c, 24)}; {data(x)}; {data(x - value(x), 24)}")
    show("pio2", PI / 2)
    show("pio2l", PI / 2 - value(PI / 2))
    show("pi", PI)

    def f(z):
        t = z.sqrt()
        return (atan(t) / t - 1) / z

    polynomial("a", f, 5, D("0.0645") ** 2, lambda z: z)


def hyperbolic():
    show("ehalf", D(1).exp() / 2)


GROUPS = {
    "exp": exponential,
    "log": logarithm,
    "pio2": half_pi,
    "sin": sine,
    "tan": tangent,
    "atan": arctangent,
    "sinh": hyperbolic,
}

if __name__ == "__main__":
    for group in sys.argv[1:] or GROUPS:
        print(f"/ {group}.s")
        GROUPS[group]()
