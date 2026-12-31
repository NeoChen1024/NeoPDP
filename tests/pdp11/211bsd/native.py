#!/usr/bin/env python3
"""kb11cc in 2.11BSD, for `make native-pdp11`: it compiles itself two times, and then the kernel.

Usage: native.py --neokb11 PROGRAM --disk DISK --kb11cc DIRECTORY --out NEW-DISK

The compiler of 2.11BSD makes the first kb11cc. This one compiles its own sources, and the result does it again: the second and
the third compiler must be the same. NEW-DISK has the third compiler in /usr/local and a kernel from it, with tables for a
debugger (-g). The logs, the compiler, the kernel and its tables go to a directory next to NEW-DISK.
"""

import argparse
import shutil
import sys
from pathlib import Path

import guest
from world import errors

KERNEL = "/usr/local/bin/kb11cc -trad -vol -g"
PASSES = "/usr/local/lib/kb11cc"


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--neokb11", "--disk", "--kb11cc", "--out":
        p.add_argument(name, type=Path, required=True)
    a = p.parse_args()
    out = a.out.resolve()
    logs = out.with_suffix(".logs")
    lines = [
        "sh three.sh -priv >self.log 2>&1; echo status $?",
        "(cd three; make install) >>self.log 2>&1; echo status $?",
        "cd /usr/src/sys/conf; ./config NEOKB11 && cd ../NEOKB11; echo status $?",
        # The Makefile has the name of ld, and kld writes the tables.
        f"mkdir /usr/b/ld; cp {PASSES}/kld /usr/b/ld/ld; PATH=/usr/b/ld:$PATH; export PATH",
        f'make CC=\\"{KERNEL}\\" AS=\\"{PASSES}/kas -g -V\\" >/usr/b/kernel.log 2>&1; echo status $?',
        "make install >/dev/null; echo status $?; size unix netnix; cp unix netnix unix.kdbg netnix.kdbg /usr/b; make clean >/dev/null",
        "cd /usr/b; tar cf /dev/rmt0 *.log unix netnix *.kdbg three/k? three/kb11cc; cd /; rm -r /usr/b",
    ]
    text = guest.run(
        a.neokb11.resolve(),
        a.disk.resolve(),
        out.with_suffix(".guest"),
        lines,
        a.kb11cc / "src",
        logs,
        keep=out.with_suffix(".new"),
    )
    wrong = [f"{f.name}: {line}" for f in sorted(logs.glob("*.log")) for line in errors(f.read_text("latin1"))]
    if text.count("\nstatus 0\n") != 5 or "the second and the third compiler are the same" not in (logs / "self.log").read_text():
        wrong.append("a command failed")
    if wrong:
        sys.exit("\n".join([*wrong[:20], text]))
    shutil.move(out.with_suffix(".new"), out)
    print("kb11cc compiles itself in 2.11BSD: the second and the third compiler are the same. The kernel from it:")
    print(text[text.index("text\t") if "text\t" in text else text.index("text ") :].split("\nok:")[0])


if __name__ == "__main__":
    main()
