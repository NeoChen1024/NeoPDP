#!/usr/bin/env python3
"""Runs the scripts of `commands` in 2.11BSD on the emulator, with neokb11-exec, and with its translator (--jit), for
`make exec-pdp11`. All outputs and all files that they make must be the same.

Usage: exec.py [--out DIR] [--neokb11 PROGRAM] [--exec PROGRAM] [--disk NET.DSK] [--root DIR] [--no-compilers]

With --no-compilers, DIR is from a system with another compiler and other libraries. The scripts after the line COMPILERS do not run.
"""

import argparse
import difflib
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "211bsd"))

import guest  # noqa: E402
import terminal  # noqa: E402

COMPILERS = "# the compilers\n"


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--out", "--neokb11", "--exec", "--disk", "--root":
        p.add_argument(name, type=Path, required=True)
    p.add_argument("--no-compilers", action="store_true")
    a = p.parse_args()
    out = a.out.resolve()
    files, real = out / "files", out / "2.11bsd"
    runs = {"neokb11-exec": (out / "exec", []), "neokb11-exec --jit": (out / "exec-jit", ["--jit"])}
    text = (HERE / "commands").read_text()
    if a.no_compilers:
        text = text[: text.index(COMPILERS)]
    scripts = [p for p in text.split("\n\n") if any(not line.startswith("#") for line in p.strip().splitlines())]
    # with the same variables, the stack of a program has the same addresses
    run = ["PATH=/bin:/usr/bin:/usr/ucb; HOME=/; export PATH HOME"]
    run += [f"sh {n}.sh >{n}.out 2>{n}.err </dev/null; echo {n}: $? >>log" for n in range(len(scripts))]
    for d in files, *(d for d, _ in runs.values()):
        shutil.rmtree(d, ignore_errors=True)
        shutil.copytree(HERE, d, ignore=shutil.ignore_patterns("*.py", "__pycache__", "commands"))
        for n, script in enumerate(scripts):
            (d / f"{n}.sh").write_text(script.strip() + "\n")
        (d / "text").write_text("".join(f"line {n}\n" for n in range(1, 101)))
        (d / "run").write_text("\n".join(run) + "\n")
    vi = [("TERM=vt100 vi text\\r", "line 23"), (terminal.VI, "ok:")]
    lines = ["sh run", *vi, "tar cf /dev/rmt0 ."]
    text = guest.run(a.neokb11.resolve(), a.disk.resolve(), out / "guest", lines, files, results=real, limit=60)
    for own, options in runs.values():
        command = [str(a.exec.resolve()), *options, "--root", str(a.root.resolve()), "--work", str(own)]
        r = subprocess.run(command + ["sh", "run"], stdin=subprocess.DEVNULL, capture_output=True, timeout=300)
        print(r.stderr.decode("latin1"), end="", file=sys.stderr)
        terminal.shell(command, own)
        terminal.vi(command)

    if not (real / "log").exists():
        sys.exit(text)
    wrong = 0
    for program, (own, _) in runs.items():
        names = sorted({p.relative_to(d).as_posix() for d in (real, own) for p in d.rglob("*") if p.is_file()})
        for name in names:
            one, two = ((d / name).read_bytes() if (d / name).exists() else None for d in (real, own))
            if one == two:
                continue
            wrong += 1
            number = name.split(".")[0]
            print(f"{name} is different: {scripts[int(number)].strip() if number.isdigit() else ''}")
            lines = [(d or b"(no file)").decode("latin1").splitlines() for d in (one, two)]
            print("\n".join(list(difflib.unified_diff(*lines, "2.11BSD", program, lineterm=""))[2:14]))
    print(f"{len(scripts)} scripts, {len(runs)} times {len(names)} files, {wrong} different")
    sys.exit(bool(wrong))


if __name__ == "__main__":
    main()
