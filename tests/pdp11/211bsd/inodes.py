"""`make bsd-inodes` (docs/pdp11/architecture.md, "Tests").

Usage: inodes.py NEOKB11 DISK DIR [SEED]

inodes.c opens files in 2.11BSD while the kernel gives its last numbers of inodes and starts again. Each file must have the
contents of its own name. Only the single-user mode can write /dev/kmem.
"""

import shutil
import sys
from pathlib import Path

from guest import run

FILES, OPENS, ROUNDS = 600, 500, 150


def main():
    neokb11, disk, work = (Path(a).resolve() for a in sys.argv[1:4])
    seed = int(sys.argv[4]) if len(sys.argv) > 4 else 1
    files = work.with_name(work.name + ".files")
    shutil.rmtree(files, ignore_errors=True)
    files.mkdir(parents=True)
    shutil.copy(Path(__file__).with_name("inodes.c"), files)
    lines = ["cc -O -o inodes inodes.c && mkdir d && cd d", f"../inodes {FILES} {OPENS} {ROUNDS} {seed}"]
    text = run(neokb11, disk, work, lines, files=files, limit=600, single=True)
    shutil.rmtree(files)
    if f"{ROUNDS} of {ROUNDS} rounds passed the end, 0 with a wrong file" not in text:
        sys.exit(f"2.11BSD opened a wrong file: {text[-800:]}")
    print(f"inodes: {ROUNDS * OPENS} opens, each one with the right file")


main()
