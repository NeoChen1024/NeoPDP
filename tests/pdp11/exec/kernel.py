#!/usr/bin/env python3
"""The clocks of the kernel of 2.11BSD on the core, by function, for `make perf-kernel-pdp11`.

Usage: kernel.py --out DIR --neokb11 PROGRAM --kernel PROGRAM --testbench FILE --disk DISK [--samples N] [--jobs N] [NAME...]

Each workload of the file `workloads` runs in 2.11BSD on the complete machine, with N samples (kb11-kernel). The first table
has the part of the kernel in the clocks of each one. Then come the functions of the kernel: the mean of their part of all
clocks, in which all workloads have the same weight. The complete reports stay in DIR.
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
sys.path.insert(0, str(HERE.parent / "211bsd"))

import guest  # noqa: E402
import perf  # noqa: E402


def disk(a, work):
    """The disk with the input of all workloads in /usr/b, and the files of its kernel."""
    files = a.out / "files"
    root = a.out / "root"
    include = "tar cf /dev/rmt0 /usr/include /usr/dict/words"
    guest.run(a.neokb11, a.disk, a.out / "guest", [include], results=root, limit=60, links="tar")
    perf.files(files, root)
    for name, commands in work.items():
        (files / f"w.{name}").write_text(commands.replace("/work", "/usr/b") + "\n")
    lines = ["cd /; tar cf /dev/rmt0 unix netnix"]
    guest.run(a.neokb11, a.disk, a.out / "guest", lines, files, a.out / "kernel", keep=a.out / "work.dsk", limit=60)


def run(a, name):
    directory = a.out / name
    shutil.rmtree(directory, ignore_errors=True)
    directory.mkdir()
    (directory / "system.dsk").symlink_to(a.out / "work.dsk")
    lines = ["PS1=ok:", "cd /usr/b; sync", f"sh w.{name} >/dev/null 2>x.err"]
    script = directory / "script"
    script.write_text(guest.BOOT.format(disk="system.dsk", tape="") + guest.LOGIN + guest.commands(lines))
    files = [a.out / "kernel" / f for f in ("unix", "netnix")]
    command = [a.kernel, a.testbench, script, directory, *files, str(a.samples)]
    r = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True)
    report = r.stdout.decode("latin1")
    (a.out / f"{name}.txt").write_text(report)
    if r.returncode:
        sys.exit(f"{name}: {r.stderr.decode('latin1')[-2000:]}")
    return report


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--out", "--neokb11", "--kernel", "--testbench", "--disk":
        p.add_argument(name, type=Path, required=True)
    p.add_argument("--samples", type=int, default=16)
    p.add_argument("--jobs", type=int, default=6)
    p.add_argument("names", nargs="*")
    a = p.parse_args()
    for name in "out", "neokb11", "kernel", "testbench", "disk":
        setattr(a, name, getattr(a, name).resolve())
    a.out.mkdir(parents=True, exist_ok=True)
    work = perf.workloads()
    disk(a, work)
    names = [n for n in work if not a.names or n in a.names]
    with ThreadPoolExecutor(a.jobs) as pool:
        reports = dict(zip(names, pool.map(lambda n: run(a, n), names)))

    print(f"{'workload':10}{'million':>9}{'rate':>6}{'kernel %':>10}  its functions with the most clocks, in % of all clocks")
    parts = defaultdict(dict)
    for name, report in reports.items():
        part, total = map(int, re.search(r"^Instructions in them: (\d+) of (\d+)", report, re.M).groups())
        rate = part / int(re.search(r"^Clocks of these: (\d+)", report, re.M)[1])
        sums = {f: clocks for clocks, f, program in perf.functions(report) if program != "user"}
        for function, clocks in sums.items():
            parts[function][name] = clocks
        best = sorted(sums.items(), key=lambda f: -f[1])[:6]
        top = ", ".join(f"{f} {c:.0f}" for f, c in best if c >= 1)
        print(f"{name:10}{total / 1e6:9.1f}{rate:6.2f}{sum(sums.values()):10.0f}  {top}")
    perf.table(parts, len(reports))


if __name__ == "__main__":
    main()
