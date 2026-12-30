"""Random C programs for a test of a compiler.

Each step of an expression has a cast to a type with a size, so a computer with an `int` of 16 bits
and one with 32 bits give the same results. The programs have no undefined behaviour with -fwrapv.
"""

import random

BITS = {"U8": 8, "S8": 8, "U16": 16, "S16": 16, "U32": 32, "S32": 32}
NUMBERS = [0, 1, 2, 3, 7, 10, 100, 127, 128, 255, 256, 1000, 32767]
COMPARE = "< <= > >= == !=".split()
HEAD = """#ifdef __pdp11__
typedef unsigned U16; typedef int S16; typedef unsigned long U32; typedef long S32;
#else
typedef unsigned short U16; typedef short S16; typedef unsigned U32; typedef int S32;
#endif
typedef unsigned char U8; typedef signed char S8;
#include <stdio.h>
S32 in[] = {0, 1, -1, 5, 127, 128, -128, 255, 256, 0x1234, 32767, 32768, -32768, 65535, 65536, 0x12345678, -0x12345678,
    0x7fffffff};
#define N (sizeof in / sizeof in[0])
U8 g8[16]; U16 g16[16]; U32 g32[16];
"""


def expression(r, names, depth):
    t = r.choice(list(BITS))
    if depth == 0 or r.random() < 0.15:
        return f"({t}){r.choice(names) if r.random() < 0.75 else r.choice(NUMBERS)}"

    def part(kind=t):
        return f"({kind})({expression(r, names, depth - 1)})"

    a, k = part(), r.random()
    # A shift to the left of a negative number is not defined.
    shift = "<<" if t[0] == "U" and r.random() < 0.5 else ">>"
    if k < 0.50:
        return f"({t})({a} {r.choice('+-*&|^+-')} {part()})"
    if k < 0.62:
        return f"({t})({a} {shift} {r.randrange(BITS[t])})"
    if k < 0.72:
        return f"({t})({a} {shift} ({part('U16')} & {BITS[t] - 1}))"
    if k < 0.80:
        u = "U" + t[1:]
        return f"({u})(({u}){a} {r.choice('/%')} ({u})({part(u)} | 1))"
    if k < 0.84:
        return f"({t})({a} {r.choice('/%')} ({t}){r.choice([3, 5, 7, 10, 13, 100])})"
    if k < 0.88:
        return f"({t}){r.choice('-~!')}{a}"
    compare = f"{a} {r.choice(COMPARE)} {part()}"
    return f"({t})({compare} ? {part()} : {part()})" if k < 0.95 else f"({t})({compare})"


def function(r, number):
    types = [r.choice(list(BITS)) for _ in "abc"]
    lines = [f"__attribute__((noinline)) U32 f{number}({', '.join(f'{t} {v}' for t, v in zip(types, 'abc'))})", "{"]
    lines += ["    U16 i; U32 s = 0; U8 x = a; S16 y = b; S32 z = c;"]
    names = list("abcxyzs")
    for _ in range(r.randrange(1, 4)):
        lines += [f"    {r.choice('xyzs')} {r.choice(['=', '+=', '^='])} {expression(r, names, 3)};"]
    names += ["i", "g8[i & 15]", "g16[i & 15]", "g32[i & 15]"]
    targets = [*"xyzs", "g8[(i + 3) & 15]", "g16[(i + 5) & 15]", "g32[(i + 7) & 15]"]
    lines += [f"    for (i = 0; i < {r.randrange(1, 12)}; i++) {{"]
    for _ in range(r.randrange(1, 4)):
        lines += [f"        {r.choice(targets)} {r.choice(['=', '+=', '^=', '-='])} {expression(r, names, 2)};"]
    if r.random() < 0.5:
        lines += [f"        if ({expression(r, names, 1)}) s += i; else z ^= s;"]
    return "\n".join([*lines, "    }", "    return s ^ (U32)x ^ (U32)y * 3 ^ (U32)z;", "}", ""])


def program(seed, functions):
    """It prints one line for each function, with a hash of its results."""
    r = random.Random(seed)
    text = HEAD + "".join(function(r, n) for n in range(functions)) + "int main()\n{\n    U16 i, j; U32 h;\n"
    for n in range(functions):
        text += "    for (h = 0, i = 0; i < N; i++) for (j = 0; j < N; j++)\n"
        text += f"        h = h * 31 + f{n}(in[i], in[j], in[(i + j) % N]);\n"
        text += f'    printf("f{n} %lx\\n", (unsigned long)h);\n'
    return text + "    return 0;\n}\n"
