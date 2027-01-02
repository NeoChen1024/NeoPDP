#!/usr/bin/env python3
"""The clocks of common programs of 2.11BSD on the core, by function, for `make perf-exec-pdp11`.

Usage: perf.py --out DIR --exec PROGRAM --root DIR [--samples N] [--jobs N] [NAME...]

Each workload of the file `workloads` runs in neokb11-exec with N samples. The table has the instructions of each one in
millions, the instructions for each clock, the clocks of the complete run in millions, and the functions with the most
clocks. Then come the functions of the libraries: the mean of their part of the clocks, in which all workloads have the same
weight, and the number of the workloads in which the part is 1 % or more. The complete reports stay in DIR.
"""

import argparse
import re
import shutil
import subprocess
import sys
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
TEXT = 200_000
SAMPLE = 100_000  # instructions to fill the caches, and those that count


def workloads():
    lines = (HERE / "workloads").read_text().splitlines()
    return dict(line.split(": ", 1) for line in lines if line and not line.startswith("#"))


def table(parts, count):
    """The functions by the mean of their part of the clocks in `count` workloads."""
    print(f"\n{'function':16}{'mean %':>7}{'in':>4}  most in")
    order = sorted(parts, key=lambda f: -sum(parts[f].values()))
    for function in order[:40]:
        found = parts[function]
        most = sorted(found.items(), key=lambda f: -f[1])[:3]
        many = sum(c >= 1 for c in found.values())
        print(f"{function:16}{sum(found.values()) / count:7.2f}{many:4}  " + ", ".join(f"{w} {c:.0f}" for w, c in most))


def files(work, root):
    """The input of a workload, in a new directory."""
    shutil.rmtree(work, ignore_errors=True)
    skip = shutil.ignore_patterns("*.py", "__pycache__", "commands", "workloads", "words")
    shutil.copytree(HERE, work, ignore=skip)
    text = b"".join(f.read_bytes() for f in sorted((root / "usr/include").glob("*.h")) if f.is_file())[:TEXT]
    lines = text.splitlines(keepends=True)
    (work / "text").write_bytes(b"".join(lines))
    lines[100::97] = [b"another line\n"] * len(lines[100::97])
    (work / "text2").write_bytes(b"".join(lines))
    shutil.copy(root / "usr/dict/words", work)


def run(a, name, commands):
    work = a.out / name
    files(work, a.root)

    def execute(*options):
        command = [a.exec, "--root", a.root, "--work", work, *options, "sh", "-c", commands]
        with open(work / "stdout", "wb") as out:
            return subprocess.run(command, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.PIPE).stderr.decode("latin1")

    # The first run gives the number of the instructions, for the distance of the samples.
    text = execute("--stats")
    if stop := re.search(r"^\w*sh: \d+ .*|.*core dumped.*", text, re.M):
        sys.exit(f"{name}: a program did not end as it should: {stop[0]}")
    total = int(re.search(r"^neokb11-exec: (\d+) instructions", text, re.M)[1])
    period = max(total // a.samples, 2 * SAMPLE)
    files(work, a.root)
    # Each sample is in the middle of its part of the run. The start of a program is not like the rest of it.
    first = (period - 2 * SAMPLE) // 2
    report = execute("--detail", "--lines", "100000", "--sample", f"{SAMPLE},{SAMPLE},{period},{first}")
    (a.out / f"{name}.txt").write_text(report)
    if "Instructions for each clock" not in report:
        sys.exit(f"{name}: {report[-1000:]}")
    return report


def functions(report):
    part = report.split("The functions, in %")[1].split("The instructions with")[0]
    for clocks, name, program in re.findall(r"^ +([\d.]+) +[\d.]+ +[\d.]+  (.+?)  \((.*)\)$", part, re.M):
        yield float(clocks), name, program


def main():
    p = argparse.ArgumentParser(usage=__doc__.replace("%", "%%"))
    for name in "--out", "--exec", "--root":
        p.add_argument(name, type=Path, required=True)
    p.add_argument("--samples", type=int, default=12)
    p.add_argument("--jobs", type=int, default=2)
    p.add_argument("names", nargs="*")
    a = p.parse_args()
    a.out, a.exec, a.root = a.out.resolve(), a.exec.resolve(), a.root.resolve()
    work = {k: v for k, v in workloads().items() if not a.names or k in a.names}
    with ThreadPoolExecutor(a.jobs) as pool:
        reports = dict(zip(work, pool.map(lambda w: run(a, *w), work.items())))

    print(f"{'workload':10}{'million':>9}{'rate':>6}{'clocks':>8}{'libraries':>11}  the functions with the most clocks, in %")
    parts = defaultdict(dict)
    for name, report in reports.items():
        part, total = map(int, re.search(r"^Instructions in them: (\d+) of (\d+)", report, re.M).groups())
        rate = part / int(re.search(r"^Clocks of these: (\d+)", report, re.M)[1])
        sums = defaultdict(float)
        for clocks, function, _ in functions(report):
            sums[function] += clocks
        own = sums.pop("no name", 0)
        for function, clocks in sums.items():
            parts[function][name] = clocks
        best = sorted(sums.items(), key=lambda f: -f[1])[:5]
        top = ", ".join(f"{f} {c:.0f}" for f, c in best if c >= 1)
        print(f"{name:10}{total / 1e6:9.1f}{rate:6.2f}{total / rate / 1e6:8.1f}{100 - own:11.0f}  {top}")
    table(parts, len(reports))


if __name__ == "__main__":
    main()
