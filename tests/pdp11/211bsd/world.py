#!/usr/bin/env python3
"""2.11BSD with kb11cc in the place of its compiler builds and installs all its libraries and programs again, for `make bsd-cc`.

Usage: world.py --neokb11 PROGRAM --disk DISK --out NEW-DISK

DISK is that of native.py. compiler.sh makes kb11cc the compiler of the system. Its name is then `cc`, so each `cc -O` optimizes
complete programs (-lto). The logs go to a directory next to NEW-DISK.
"""

import argparse
import re
import shutil
import sys
from pathlib import Path

import guest

LOGS = "clean.log build.log install.log"


def errors(text):
    """The lines of a log of `make` with an error. A Makefile can say that a command is permitted to fail."""
    text = re.sub(r"^Undefined:\n(?:_\w+\n)+(?=\*\*\* Exit \d+ \(ignored\))", "", text, flags=re.M)
    pattern = r"\*\*\* .*(?<!\(ignored\))$|^Undefined|not remade|: too (big|large|long)|: not found$|cannot open"
    pattern += "|no optimization of the program|file system full"
    return [line for line in text.splitlines() if re.search(pattern, line)]


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--neokb11", "--disk", "--out":
        p.add_argument(name, type=Path, required=True)
    a = p.parse_args()
    out = a.out.resolve()
    files, logs = out.with_suffix(".files"), out.with_suffix(".logs")
    shutil.rmtree(files, ignore_errors=True)
    files.mkdir(parents=True)
    shutil.copy(Path(__file__).with_name("compiler.sh"), files)
    lines = [
        "sh compiler.sh",
        "cd /usr/src",
        "(make clean) >/usr/clean.log 2>&1",
        "make -k build >/usr/build.log 2>&1",
        "make -k installsrc >/usr/install.log 2>&1",
        "make clean >/dev/null 2>&1",
        f"cd /usr; tar cf /dev/rmt0 {LOGS}; rm {LOGS}; rm -r /usr/b",
    ]
    text = guest.run(a.neokb11.resolve(), a.disk.resolve(), out.with_suffix(".guest"), lines, files, logs, keep=out)
    shutil.rmtree(files)
    if "the compiler is ready" not in text:
        sys.exit(text)
    wrong = [f"{log}: {line}" for log in LOGS.split() for line in errors((logs / log).read_text("latin1"))]
    print("\n".join([*wrong, f"{out}: {len(wrong)} errors in the logs"]))
    sys.exit(bool(wrong))


if __name__ == "__main__":
    main()
