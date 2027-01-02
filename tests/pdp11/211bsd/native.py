#!/usr/bin/env python3
"""kb11cc in 2.11BSD, for `make native-pdp11`: it compiles itself two times, and then the kernel.

Usage: native.py --neokb11 PROGRAM --disk DISK --kb11cc DIRECTORY --out NEW-DISK

The former compiler of 2.11BSD makes the first kb11cc. This one compiles its own sources, and the result does it again: the
second and the third compiler must be the same. NEW-DISK has the third compiler in /usr/local and a kernel from it, with the
whole-program optimization of NEOKB11 and with tables for a debugger (-g). The logs, the compiler, the kernel and its tables go
to a directory next to NEW-DISK. Then its debugger runs the program of `kdb/`, which has overlays, a signal and an error at its
end, and reads the core file of it.
"""

import argparse
import difflib
import re
import shutil
import sys
import tempfile
from pathlib import Path

import guest

KERNEL = "/usr/local/bin/kb11cc -trad -vol -g"
PASSES = "/usr/local/lib/kb11cc"
DEBUGGER = Path(__file__).parent / "kdb"
DEBUG = [
    "cd /usr/b/session; PATH=$PATH:/usr/local/bin",
    "for i in main one two; do kb11cc -g -O0 -c $i.c; done; kb11cc -g -i -o try main.o -Z one.o -Z two.o -Y",
    "kdb try <live >../kdb.log 2>&1; ./try; kdb try try.core <dead >>../kdb.log 2>&1",
    "kb11cc -g -O0 -o plain plain.c; ./plain; kdb plain plain.core <one >>../kdb.log 2>&1; cd ..",
]


def debugger(text):
    """The lines of a session that are not those of `kdb/said`. There, `#` is a place in the code or in the stack."""
    text = re.sub(r"(?m)(?<=[ (=])0[0-7]{3,}\b(?! \()|^0\d{5}(?=:)", "#", text)
    text = re.sub(r"(?<=\w\+)[0-7]{2,}", "#", text)
    return list(difflib.unified_diff((DEBUGGER / "said").read_text().splitlines(), text.splitlines(), lineterm="", n=0))


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--neokb11", "--disk", "--kb11cc", "--out":
        p.add_argument(name, type=Path, required=True)
    a = p.parse_args()
    out = a.out.resolve()
    logs = out.with_suffix(".logs")
    lines = [
        "(make CC=/usr/old/cc && sh three.sh -priv) >self.log 2>&1; echo status $?",
        "(cd three; make install) >>self.log 2>&1; echo status $?",
        "cd /usr/src/sys/conf; ./config NEOKB11 && cd ../NEOKB11; echo status $?",
        # The Makefile has the name of ld, and this is the one of the third compiler.
        f"mkdir /usr/b/ld; cp {PASSES}/kld /usr/b/ld/ld; PATH=/usr/b/ld:$PATH; export PATH",
        f'make CC=\\"{KERNEL}\\" AS=\\"{PASSES}/kas -g -V\\" >/usr/b/kernel.log 2>&1; echo status $?',
        "make install >/dev/null; echo status $?; size unix netnix; cp unix netnix unix.kdbg netnix.kdbg /usr/b; cp unix.kdbg /; make clean >/dev/null",
        *DEBUG,
        "cd /usr/b; tar cf /dev/rmt0 *.log unix netnix *.kdbg three/k? three/kb11cc; cd /; rm -r /usr/b",
    ]
    with tempfile.TemporaryDirectory() as files:
        shutil.copytree(a.kb11cc / "src", files, dirs_exist_ok=True)
        shutil.copytree(DEBUGGER, Path(files, "session"))
        text = guest.run(
            a.neokb11.resolve(),
            a.disk.resolve(),
            out.with_suffix(".guest"),
            lines,
            Path(files),
            logs,
            keep=out.with_suffix(".new"),
        )
    wrong = [f"{f.name}: {line}" for f in sorted(logs.glob("*.log")) for line in guest.errors(f.read_text("latin1"))]
    if text.count("\nstatus 0\n") != 5 or "the second and the third compiler are the same" not in (logs / "self.log").read_text():
        wrong.append("a command failed")
    wrong += [f"kdb: {line}" for line in debugger((logs / "kdb.log").read_text("latin1"))]
    if wrong:
        sys.exit("\n".join([*wrong[:20], text]))
    shutil.move(out.with_suffix(".new"), out)
    print("kb11cc compiles itself in 2.11BSD: the second and the third compiler are the same. The kernel from it:")
    print(text[text.index("text\t") if "text\t" in text else text.index("text ") :].split("\nok:")[0])


if __name__ == "__main__":
    main()
