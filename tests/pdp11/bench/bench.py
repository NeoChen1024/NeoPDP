"""The benchmarks of docs/pdp11/benchmarks.md, for `make bench-pdp11`.

Usage: bench.py [--out DIR] [--neokb11 PROGRAM] [--disk NET.DSK] [--gcc DIR] [--kb11cc DIR] [--libm FILE] COMMAND
  fetch TEXT...        gets the files of sources.lock whose URL has one of the texts
  disk [ROUNDS]        makes bench.dsk, with the programs of the three compilers, and bench.script
  run [OPTION...]      runs them on this computer, with the options of neokb11, and prints the table
  table FILE           prints the table of a run on another computer, from its output
  random FIRST LAST    compiles random programs with GCC, and compares their results with this computer
"""

import argparse
import gzip
import hashlib
import os
import re
import shutil
import statistics
import subprocess
import sys
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "211bsd"))

import guest  # noqa: E402
import random_c  # noqa: E402

HERE = Path(__file__).resolve().parent
SOURCES = HERE.parents[2] / "references" / "bench"
LEVELS = {"o2": "-O2", "o3": "-O3"}
KB11CC = {"kb": ["-O"], "lto": ["-O", "-lto"]}
# The columns of the table. The programs have these ends.
COLUMNS = {"cc": "`cc -O`", "kb": "`kb11cc -O`", "lto": "`kb11cc -O -lto`", "o2": "GCC `-O2`", "o3": "GCC `-O3`"}
# The others have both. -lto gives arguments in registers to the functions of Dhrystone, which its rules do not permit.
DHRYSTONES = {"cc": ["dry"], "lto": ["dryi"]}
# -fno-defer-pop and gcc.patch: docs/pdp11/benchmarks.md, "The compilers". The libraries of 2.11BSD keep no
# register of the FP11. The headers of 2.11BSD have parameters with the name `restrict`.
GCC_FLAGS = "-std=gnu89 -Drestrict= -m45 -mfpu -mint16 -msplit -mac0 -fno-defer-pop -w -nostdinc".split()
GCC_FLAGS += [f"-fcall-used-ac{n}" for n in range(1, 6)]


def fail(text):
    sys.exit(f"bench: {text}")


def fetch(texts):
    """The files with their paths in SOURCES."""
    files = []
    for line in (HERE / "sources.lock").read_text().splitlines():
        if line.startswith("#") or not any(t in line for t in texts):
            continue
        digest, url = line.split()
        file = SOURCES / url.split("//")[1]
        if not file.exists():
            print(f"bench: {url}", file=sys.stderr)
            file.parent.mkdir(parents=True, exist_ok=True)
            part = file.with_name(file.name + ".part")
            with urllib.request.urlopen(url) as r, open(part, "wb") as f:
                shutil.copyfileobj(r, f)
            part.rename(file)
        with open(file, "rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != digest:
                fail(f"{file} does not have the hash of sources.lock")
        files.append(file)
    return files


def source(name):
    (file,) = fetch([name])
    return file


class Bench:
    def __init__(self, a):
        self.out, self.neokb11, self.net, self.gcc = a.out.resolve(), a.neokb11.resolve(), a.disk.resolve(), a.gcc.resolve()
        self.exec = [a.exec.resolve(), "--root", a.root.resolve()]
        self.kb11cc, self.libm = a.kb11cc.resolve(), a.libm.resolve()

    def guest(self, lines, files=None, **more):
        """2.11BSD does the commands (guest.run)."""
        return guest.run(self.neokb11, self.net, self.out / "guest", lines, files, **more)

    def library(self):
        """The C library and the headers of 2.11BSD, again if the disk is a newer one."""
        where, stamp = self.out / "library", self.out / "library.stamp"
        if not stamp.exists() or stamp.stat().st_mtime < self.net.stat().st_mtime:
            shutil.rmtree(where, ignore_errors=True)
            self.guest(["tar chf /dev/rmt0 /lib/crt0.o /lib/libc.a /usr/lib/libm.a /usr/include"], results=where)
            stamp.touch()
        return where

    def tool(self, name, *arguments):
        r = subprocess.run([self.gcc / "bin" / f"pdp11-aout-{name}", *arguments], capture_output=True, text=True)
        if r.returncode:
            raise RuntimeError(r.stderr[-1000:])
        return r.stdout.strip()

    def compile_kb11cc(self, program, sources, *flags, libm="-lm"):
        """A program for 2.11BSD with kb11cc and the library of the system."""
        where = program.with_name(program.name + ".o")
        where.mkdir(parents=True)
        build = self.kb11cc / "build"
        command = [build / "kb11cc", f"-B{build}/", *flags, "-i", "-o", program, *sources, libm]
        environment = dict(os.environ, KB11_ROOT=str(self.library()))
        r = subprocess.run(command, cwd=where, env=environment, capture_output=True, text=True)
        if r.returncode or "no optimization" in r.stdout:
            raise RuntimeError(f"{program.name}: {(r.stdout + r.stderr)[-1000:]}")
        shutil.rmtree(where)

    def compile(self, program, sources, *flags, libm=None):
        """A program for 2.11BSD with GCC and the library of the system."""
        library, objects = self.library(), []
        include = ["-isystem", library / "usr/include", "-isystem", self.tool("gcc", "-print-file-name=include")]
        where = program.with_name(program.name + ".o")
        where.mkdir(parents=True)
        # GCC calls this for the constructors of C++.
        (where / "main.c").write_text("void __main(void) {}\n")
        for s in [*sources, where / "main.c"]:
            objects.append(where / f"{len(objects)}.o")
            self.tool("gcc", *GCC_FLAGS, *include, *flags, "-c", "-o", objects[-1], s)
        libc, libgcc = library / "lib/libc.a", self.tool("gcc", "-m45", "-mfpu", "-print-libgcc-file-name")
        libraries = [libm or library / "usr/lib/libm.a", libc, libgcc, libc]
        # `cc` also names fltused if a program has floating point. Without it, printf writes no such number.
        self.tool("ld", "-u", "fltused", "--imagic", "-o", program, library / "lib/crt0.o", *objects, *libraries)
        shutil.rmtree(where)

    def disk(self, rounds):
        """NAME.cc is from the compiler of 2.11BSD, NAME.kb and NAME.lto are from kb11cc, and NAME.o2 and NAME.o3 are from GCC.
        `dryi` is Dhrystone with an optimization over more than one function, which its rules do not permit. `who` is Whetstone
        with the libm of the distribution, and `wh` has that of the system."""
        files = self.out / "files"
        shutil.rmtree(files, ignore_errors=True)
        (files / "s" / "dry").mkdir(parents=True)
        core = fetch(["/coremark/"])
        # dry.c includes ../pdp11_unistd.h.
        unistd, dry, whetstone, mnist = map(source, ("/pdp11_unistd.h", "/dry.c", "/whetstone.c", "/mnist.c"))
        includes = [f"-I{core[0].parent}", f"-I{HERE}"]
        jobs = []
        for level, flag in LEVELS.items():
            sources = [f for f in core if f.suffix == ".c"] + [HERE / "core_portme.c"]
            jobs += [
                (files / f"cm.{level}", sources, flag, f'-DFLAGS_STR="{flag} -fno-defer-pop"', *includes),
                (files / f"dry.{level}", [dry], flag, "-fno-inline", "-fno-ipa-cp", "-fno-ipa-sra", "-fno-ipa-icf"),
                (files / f"dryi.{level}", [dry], flag),
                (files / f"wh.{level}", [whetstone], flag),
                (files / f"mn.{level}", [mnist], flag),
            ]
        if self.libm.read_bytes() == (self.library() / "usr/lib/libm.a").read_bytes():
            fail(f"{self.libm} is the libm of the system")
        commit = subprocess.run(["git", "-C", self.kb11cc, "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout
        own = []
        for level, flags in KB11CC.items():
            text = f'-DFLAGS_STR="{" ".join(flags)} -i"', f'-DCOMPILER_VERSION="kb11cc {commit.strip()}"'
            own += [
                (files / f"cm.{level}", sources, *flags, *text, *includes),
                (files / f"dryi.{level}", [dry], *flags),
                (files / f"wh.{level}", [whetstone], *flags),
                (files / f"mn.{level}", [mnist], *flags),
            ]
        own.append((files / "dry.kb", [dry], "-O", "-ninl"))
        with ThreadPoolExecutor() as pool:
            made = [pool.submit(self.compile, *j) for j in jobs] + [pool.submit(self.compile_kb11cc, *j) for j in own]
            made += [pool.submit(self.compile, files / f"who.{k}", [whetstone], f, libm=self.libm) for k, f in LEVELS.items()]
            made += [
                pool.submit(self.compile_kb11cc, files / f"who.{k}", [whetstone], *f, libm=self.libm) for k, f in KB11CC.items()
            ]
            for m in made:
                m.result()
        shutil.copy2(self.libm, files / "s/libmo.a")
        for f in [*core, HERE / "core_portme.c", HERE / "core_portme.h"]:
            text = f.read_text()
            if f.name == "core_list_join.c":
                # The compiler of 2.11BSD has no initialization of an automatic structure. The two members get their
                # values before their use.
                text, n = re.subn(r"list_data(\s+)info\s*=\s*\{\s*0\s*\};", r"list_data\1info;", text)
                assert n == 1
            (files / "s" / f.name).write_text(text)
        shutil.copy(dry, files / "s/dry")
        for f in unistd, whetstone, mnist:
            shutil.copy(f, files / "s")
        shutil.copy(source("/mnist.dat"), files)
        for f in fetch(["/t10k-"]):
            (files / ("t10k.im" if "images" in f.name else "t10k.lb")).write_bytes(gzip.decompress(f.read_bytes()))
        lines = [
            "PATH=/usr/old:$PATH; cd s; cc -O -i -o ../cm.cc core_*.c; cc -O -o ../wh.cc whetstone.c -lm; cc -O -i -o ../mn.cc mnist.c",
            "ranlib libmo.a; cc -O -o ../who.cc whetstone.c libmo.a",
            "cd dry; cc -O -o ../../dry.cc dry.c; cd ../..; rm -r s",
            "test -f cm.cc -a -f dry.cc -a -f mn.cc -a -f wh.cc -a -f who.cc && echo all are there",
        ]
        text = self.guest(lines, files, keep=self.out / "bench.dsk")
        if "\nall are there\n" not in text:
            fail(f"cc: {text[-1500:]}")
        lines = ["cd /usr/b"]
        for _ in range(rounds):
            for k in COLUMNS:
                count = 1500 if k == "cc" else 4000
                lines += [f"echo == cm.{k}; ./cm.{k} 0 0 0x66 {count}"]
                lines += [f"echo == {d}.{k}; ./{d}.{k} 1000000 2>&1" for d in DHRYSTONES.get(k, ["dry", "dryi"])]
                lines += [f"echo == {w}.{k}; ./{w}.{k} 300 2>&1" for w in ("who", "wh")]
                lines += [f"echo == mn.{k}; time ./mn.{k} test t10k.im t10k.lb"]
        lines += [f"echo == validate cm.{k}; ./cm.{k} 0x3415 0x3415 0x66 {1500 if k == 'cc' else 4000}" for k in COLUMNS]
        (self.out / "bench.script").write_text(
            guest.BOOT.format(disk="bench.dsk", tape="") + guest.LOGIN + guest.commands(["PS1=ok:", *lines]) + "quit\n"
        )

    def run(self, options):
        work = self.out / "run"
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir()
        guest.copy_disk(self.out / "bench.dsk", work / "bench.dsk")
        command = [self.neokb11, "--no-control", "--pace", "normal", "--script", self.out / "bench.script", *options]
        with open(work / "out", "wb") as out:
            r = subprocess.run(command, cwd=work, stdin=subprocess.DEVNULL, stdout=out)
        (work / "bench.dsk").unlink()
        if r.returncode:
            fail(f"neokb11 failed: {work / 'out'}")
        table((work / "out").read_bytes())

    def random(self, first, last):
        """The results of this computer are the reference. Each step of a program has a cast, so the size of `int` has
        no effect."""
        files = self.out / "random"
        shutil.rmtree(files, ignore_errors=True)
        files.mkdir(parents=True)
        self.library()
        sources = self.out / "random.c"
        shutil.rmtree(sources, ignore_errors=True)
        sources.mkdir()
        functions = 12
        wrong = []

        def one(seed):
            c, here = sources / f"{seed}.c", sources / str(seed)
            c.write_text(random_c.program(seed, functions))
            subprocess.run(["cc", "-w", "-O1", "-fwrapv", "-o", here, c], check=True)
            expected = subprocess.run([here], check=True, capture_output=True).stdout.splitlines()
            for level, flag in LEVELS.items():
                try:
                    self.compile(files / f"{seed}.{level}", [c], flag, "-fwrapv")
                except RuntimeError:
                    print(f"seed {seed}: GCC {flag} makes no program")
                    shutil.rmtree(files / f"{seed}.{level}.o")
                    continue
                command = [*self.exec, "--work", files, f"./{seed}.{level}"]
                r = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
                found = r.stdout.splitlines()
                found += [b"(nothing)"] * (len(expected) - len(found))
                wrong.extend((seed, level, line.split()[0].decode()) for line, own in zip(expected, found) if line != own)

        with ThreadPoolExecutor() as pool:
            list(pool.map(one, range(first, last + 1)))
        built = {k: len(list(files.glob(f"*.{k}"))) for k in LEVELS}
        for seed, level, function in sorted(wrong):
            print(f"seed {seed}: GCC {LEVELS[level]} gives a wrong result for {function}")
        for level, flag in LEVELS.items():
            print(f"GCC {flag}: {sum(w[1] == level for w in wrong)} of {functions * built[level]} functions are wrong")


def table(data):
    """The middle of the rounds. Each program must have the right results."""
    text = data.decode("latin1").replace("\r", "")
    found = {}
    for name, part in re.findall(r"^== (.*)\n((?:(?!== |ok:).*\n)*)", text, re.M):
        kind = name.split(".")[0]
        if kind.startswith("validate"):
            if "Correct operation validated" not in part or "ERROR" in part:
                fail(f"{name}: {part}")
            continue
        value = None
        if kind == "cm" and (m := re.search(r"^CoreMark 1\.0 : ([\d.]+)", part, re.M)) and "ERROR" not in part:
            value = float(m[1])
        elif kind in ("wh", "who") and "PASS" in part and "MISMATCH" not in part:
            # The program prints a hundredth of the rate, in thousands (docs/pdp11/benchmarks.md).
            value = float(re.search(r"KWIPS\): +([\d.]+)", part)[1]) / 10
        elif kind == "mn" and "9855/10000 correct" in part:
            value = float(re.search(r"([\d.]+) real", part)[1])
        elif kind.startswith("dry"):
            pairs = re.findall(r": +(.*\S)\n +should be: +(.*\S)", part)
            fixed = [(a, b) for a, b in pairs if "implementation" not in b and "Number_Of_Runs" not in b]
            if len(fixed) > 10 and all(a == b for a, b in fixed):
                value = float(re.search(r"Dhrystones per Second: +(\d+)", part)[1])
        if value is None:
            fail(f"{name}: {part}")
        found.setdefault(name, []).append(value)
    rows = {
        "cm": "CoreMark, iterations in each second",
        "dry": "Dhrystone 2.2, passes in each second",
        "dryi": "Dhrystone, not by its rules",
        "who": "Whetstone, `libm` of the distribution, MWIPS",
        "wh": "Whetstone, `libfm`, MWIPS",
        "mn": "`mnist test`, s",
    }
    print(f"| Program | {' | '.join(COLUMNS.values())} |\n|---{'|---' * len(COLUMNS)}|")
    for row, title in rows.items():
        cells = [found.get(f"{row}.{k}") for k in COLUMNS]
        print(f"| {title} | " + " | ".join(f"{statistics.median(c):.6g}" if c else "" for c in cells) + " |")
    print(f"\nRounds: {min(map(len, found.values()))}. All results are right")


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--out", "--neokb11", "--disk", "--gcc", "--exec", "--root", "--kb11cc", "--libm":
        p.add_argument(name, type=Path, default=Path("."))
    p.add_argument("command", choices=["fetch", "disk", "run", "table", "random"])
    p.add_argument("rest", nargs=argparse.REMAINDER)
    a = p.parse_args()
    if a.command == "fetch":
        print("\n".join(map(str, fetch(a.rest))))
    elif a.command == "table":
        table(Path(a.rest[0]).read_bytes())
    elif a.command == "disk":
        Bench(a).disk(int(a.rest[0]) if a.rest else 3)
    elif a.command == "run":
        Bench(a).run(a.rest)
    else:
        Bench(a).random(int(a.rest[0]), int(a.rest[1]))


if __name__ == "__main__":
    main()
