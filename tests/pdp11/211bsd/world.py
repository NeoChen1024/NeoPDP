#!/usr/bin/env python3
"""2.11BSD with the functions of tests/pdp11/libc and tests/pdp11/libfm, in which all programs are built again, for
`make bsd-world`. It takes about half an hour.

Usage: world.py --neokb11 PROGRAM --disk DISK --out NEW-DISK [--original]

The sources of the system get the new functions (install.sh), and 2.11BSD then builds and installs itself. The logs go to a
directory next to NEW-DISK. It is an error if a command of a Makefile fails. With --original, the system stays as it is: its
programs are then the same as before, so a difference shows what the new functions do.
"""

import argparse
import re
import shutil
import sys
from pathlib import Path

import guest

TESTS = Path(__file__).resolve().parent.parent
LOGS = "clean.log build.log install.log"


def errors(text):
    """The lines of a log of `make` with an error. A Makefile can say that a command is permitted to fail."""
    text = re.sub(r"^Undefined:\n(?:_\w+\n)+(?=\*\*\* Exit \d+ \(ignored\))", "", text, flags=re.M)
    pattern = r"\*\*\* .*(?<!\(ignored\))$|^Undefined|not remade|: too (big|large|long)|: not found$|cannot open"
    pattern += "|differ:|EOF on"  # the library of the kernel is another one
    return [line for line in text.splitlines() if re.search(pattern, line)]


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
        f"cd /usr; tar cf /dev/rmt0 {LOGS}; rm {LOGS}; rm -r /usr/b",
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
    sys.exit(bool(wrong))


if __name__ == "__main__":
    main()
