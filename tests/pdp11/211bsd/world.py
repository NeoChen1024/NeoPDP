#!/usr/bin/env python3
"""2.11BSD with the functions of tests/pdp11/libc and tests/pdp11/libfm, in which all programs are built again, for
`make bsd-world`. It takes about half an hour.

Usage: world.py --neokb11 PROGRAM --disk DISK --out NEW-DISK [--original]

The sources of the system get the new functions (install.sh), and 2.11BSD then builds and installs itself. The logs go to a
directory next to NEW-DISK. It is an error if a command of a Makefile fails, or if `ld` must read the table of contents of the
new C library more often than that of the old one. With --original, the system stays as it is: its
programs are then the same as before, so a difference shows what the new functions do.
"""

import argparse
import re
import shutil
import struct
import sys
from pathlib import Path

import guest

TESTS = Path(__file__).resolve().parent.parent
LOGS = "clean.log build.log install.log"
LIBRARIES = "libc.a libc.a.orig"


def errors(text):
    """The lines of a log of `make` with an error. A Makefile can say that a command is permitted to fail."""
    text = re.sub(r"^Undefined:\n(?:_\w+\n)+(?=\*\*\* Exit \d+ \(ignored\))", "", text, flags=re.M)
    pattern = r"\*\*\* .*(?<!\(ignored\))$|^Undefined|not remade|: too (big|large|long)|: not found$|cannot open"
    pattern += "|differ:|EOF on"  # the library of the kernel is another one
    return [line for line in text.splitlines() if re.search(pattern, line)]


def members(archive):
    """The names that each file of an archive has and those that it needs, in the order of the table of contents."""
    at = len("!<arch>\n")
    while at < len(archive):
        size = int(archive[at + 48 : at + 58])
        file = archive[at + 60 : at + 60 + size]
        long = re.match(rb"#1/(\d+)", archive[at : at + 16])
        name, file = (file[: int(long[1])], file[int(long[1]) :]) if long else (archive[at : at + 16], file)
        at += 60 + size + size % 2
        if name.startswith(b"__.SYMDEF"):
            continue
        _, code, data, _, length, _, _, stripped = struct.unpack_from("<8H", file)
        first = 16 + (1 if stripped else 2) * (code + data)
        has, needs = [], []
        for high, low, kind, _, value in struct.iter_unpack("<HHBBH", file[first : first + length]):
            symbol = file[first + length + (high << 16) + low :].split(b"\0")[0]
            if kind & 0o40:
                (needs if kind == 0o40 and value == 0 else has).append(symbol)
        yield has, needs


def passes(archive):
    """How often `ld` reads the table of contents, for a program that needs only one function: for each function."""
    files = list(members(archive))
    table = [(name, n) for n, (has, _) in enumerate(files) for name in has]
    result = {}
    for start, _ in table:
        needed, known, taken, count = {start}, set(), set(), 0
        more = True
        while more:
            more = False
            count += 1
            for name, n in table:
                if name in needed and n not in taken:
                    more = True
                    taken.add(n)
                    known.update(files[n][0])
                    needed = (needed | set(files[n][1])) - known
        result[start] = count
    return result


def slower(new, old):
    """The functions for which `ld` reads the table of the new library more often."""
    new, old = passes(new), passes(old)
    return sorted(name.decode() for name in new.keys() & old.keys() if new[name] > old[name])


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--neokb11", "--disk", "--out":
        p.add_argument(name, type=Path, required=True)
    p.add_argument("--original", action="store_true")
    a = p.parse_args()
    out = a.out.resolve()
    files, logs = out.with_suffix(".files"), out.with_suffix(".logs")
    shutil.rmtree(files, ignore_errors=True)
    files.mkdir(parents=True)
    for f in [*TESTS.glob("libc/*.[cs]"), *TESTS.glob("libfm/*.s"), TESTS / "libc/install.sh"]:
        shutil.copy2(f, files)
    lines = [] if a.original else ["sh install.sh"]
    lines += [
        "cd /usr/src",
        "(make clean) >/usr/clean.log 2>&1",
        "make -k build >/usr/build.log 2>&1",
        "make -k installsrc >/usr/install.log 2>&1",
        "make clean >/dev/null 2>&1",
        "cd /tmp; mkdir old new; (cd old; ar x /usr/lib/libkern.a.orig); (cd new; ar x /usr/lib/libkern.a)",
        "for i in `ls old`; do cmp old/$i new/$i; done >>/usr/install.log 2>&1; rm -r old new",
        "cp /lib/libc.a /lib/libc.a.orig /usr" if not a.original else "true",
        f"cd /usr; tar cf /dev/rmt0 {LOGS} {'' if a.original else LIBRARIES}; rm {LOGS}; rm -r /usr/b",
        f"rm -f {LIBRARIES}",
    ]
    text = guest.run(a.neokb11.resolve(), a.disk.resolve(), out.with_suffix(".guest"), lines, files, logs, keep=out)
    shutil.rmtree(files)
    if not a.original and "the sources are ready" not in text:
        sys.exit(text)
    wrong = 0
    for log in LOGS.split():
        for line in errors((logs / log).read_text("latin1")):
            print(f"{log}: {line}")
            wrong += 1
    print(f"{out}: {wrong} errors in the logs")
    if not a.original:
        names = slower(*[(logs / name).read_bytes() for name in LIBRARIES.split()])
        print(f"{len(names)} functions for which ld needs more time to find all files in libc.a: {' '.join(names[:9])}")
        wrong += len(names)
    sys.exit(bool(wrong))


if __name__ == "__main__":
    main()
