#!/usr/bin/env python3
"""Runs the scripts of `commands` in 2.11BSD on the emulator and with neokb11-exec, for `make exec-pdp11`. All outputs and
all files that they make must be the same.

Usage: exec.py [--out DIR] [--neokb11 PROGRAM] [--exec PROGRAM] [--disk NET.DSK] [--root DIR] [--libraries]

With --libraries, DIR is from a system with other libraries: a program that a script compiles, its size, and the number of
steps of a program can be different. Its output must be the same.
"""

import argparse
import difflib
import re
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "211bsd"))

import guest  # noqa: E402
import terminal  # noqa: E402


def compiled(data):
    """The file without what depends on the libraries: nothing of a linked program, no line of `size`, and no number of steps.

    /bin/echo takes its buffer from malloc, so another malloc changes its steps."""
    if data and data[:2] in (b"\x07\x01", b"\x08\x01", b"\x09\x01", b"\x18\x01", b"\x19\x01") and data[14:16] == b"\x01\x00":
        return b"a program"
    return data and re.sub(rb"^(\d+\t){4}[0-9a-f]+|after \d+ steps$", b"the size", data, flags=re.M)


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--out", "--neokb11", "--exec", "--disk", "--root":
        p.add_argument(name, type=Path, required=True)
    p.add_argument("--libraries", action="store_true")
    a = p.parse_args()
    out = a.out.resolve()
    files, real, own = out / "files", out / "2.11bsd", out / "exec"
    text = (HERE / "commands").read_text()
    scripts = [p for p in text.split("\n\n") if any(not line.startswith("#") for line in p.strip().splitlines())]
    # with the same variables, the stack of a program has the same addresses
    run = ["PATH=/bin:/usr/bin:/usr/ucb; HOME=/; export PATH HOME"]
    run += [f"sh {n}.sh >{n}.out 2>{n}.err </dev/null; echo {n}: $? >>log" for n in range(len(scripts))]
    for d in files, own:
        shutil.rmtree(d, ignore_errors=True)
        shutil.copytree(HERE, d, ignore=shutil.ignore_patterns("*.py", "__pycache__", "commands"))
        for n, script in enumerate(scripts):
            (d / f"{n}.sh").write_text(script.strip() + "\n")
        (d / "text").write_text("".join(f"line {n}\n" for n in range(1, 101)))
        (d / "run").write_text("\n".join(run) + "\n")
    vi = [("TERM=vt100 vi text\\r", "line 23"), (terminal.VI, "ok:")]
    lines = ["sh run", *vi, "tar cf /dev/rmt0 ."]
    text = guest.run(a.neokb11.resolve(), a.disk.resolve(), out / "guest", lines, files, results=real, limit=60)
    command = [str(a.exec.resolve()), "--root", str(a.root.resolve()), "--work", str(own)]
    r = subprocess.run(command + ["sh", "run"], stdin=subprocess.DEVNULL, capture_output=True, timeout=300)
    print(r.stderr.decode("latin1"), end="", file=sys.stderr)
    terminal.shell(command, own)
    terminal.vi(command)

    if not (real / "log").exists():
        sys.exit(text)
    names = sorted({p.relative_to(d).as_posix() for d in (real, own) for p in d.rglob("*") if p.is_file()})
    wrong = 0
    for name in names:
        one, two = ((d / name).read_bytes() if (d / name).exists() else None for d in (real, own))
        if one == two or a.libraries and compiled(one) == compiled(two):
            continue
        wrong += 1
        number = name.split(".")[0]
        print(f"{name} is different: {scripts[int(number)].strip() if number.isdigit() else ''}")
        lines = [(d or b"(no file)").decode("latin1").splitlines() for d in (one, two)]
        print("\n".join(list(difflib.unified_diff(*lines, "2.11BSD", "neokb11-exec", lineterm=""))[2:14]))
    print(f"{len(scripts)} scripts, {len(names)} files, {wrong} different")
    sys.exit(bool(wrong))


if __name__ == "__main__":
    main()
