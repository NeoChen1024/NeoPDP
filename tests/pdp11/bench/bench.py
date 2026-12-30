"""The benchmarks of docs/pdp11/benchmarks.md, for `make bench-pdp11`.

Usage: bench.py [--out DIR] [--neokb11 PROGRAM] [--disk NET.DSK] [--gcc DIR] COMMAND
  fetch TEXT...        gets the files of sources.lock whose URL has one of the texts
  disk [ROUNDS]        makes bench.dsk, with the programs of the two compilers, and bench.script
  run [OPTION...]      runs them on this computer, with the options of neokb11, and prints the table
  table FILE           prints the table of a run on another computer, from its output
  random FIRST LAST    compiles random programs with GCC, and compares their results with this computer
"""

import argparse
import gzip
import hashlib
import re
import shutil
import statistics
import struct
import subprocess
import sys
import tarfile
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import random_c
from knr import convert

HERE = Path(__file__).resolve().parent
SOURCES = HERE.parents[2] / "references" / "bench"
RECORD = 10240  # of a tape
LEVELS = {"o2": "-O2", "o3": "-O3"}
# -fno-defer-pop and gcc.patch: docs/pdp11/benchmarks.md, "The compilers". The libraries of 2.11BSD keep no
# register of the FP11. The headers of 2.11BSD have parameters with the name `restrict`.
GCC_FLAGS = "-std=gnu89 -Drestrict= -m45 -mfpu -mint16 -msplit -mac0 -fno-defer-pop -w -nostdinc".split()
GCC_FLAGS += [f"-fcall-used-ac{n}" for n in range(1, 6)]
LOGIN = """disk 0 attach {disk}
{tape}boot disk 0
expect ": " --steps 1000000000
cty send "\\r" --when-quiet
expect "\\r\\n# " --steps 3000000000
cty send "\\x04"
expect "login: " --steps 9000000000
cty send "root\\r"
expect "# " --steps 1000000000
"""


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


def commands(lines):
    """The lines of a script that type each command and wait for the prompt."""
    lines = ["PS1=ok:", *lines]
    return "".join(f'cty send "{c}\\r"\nexpect "\\r\\nok:" --steps 900000000000\n' for c in lines)


class Bench:
    def __init__(self, a):
        self.out, self.neokb11, self.net, self.gcc = a.out.resolve(), a.neokb11.resolve(), a.disk.resolve(), a.gcc.resolve()

    def guest(self, lines, files=None, keep=None, tape=None):
        """2.11BSD does the commands. It has the directory `files` in /usr/b. `keep` is the name for its disk, and `tape`
        that for a new tape. The result is the output."""
        work = self.out / "guest"
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir(parents=True)
        shutil.copyfile(self.net, work / "system.dsk")
        mount = ""
        if files:
            with tarfile.open(work / "files.tar", "w", format=tarfile.USTAR_FORMAT) as t:
                t.add(files, ".", filter=lambda i: i.replace(uid=0, gid=0, uname="root", gname="wheel", deep=False))
            data = (work / "files.tar").read_bytes()
            data += bytes(-len(data) % RECORD)
            size = struct.pack("<I", RECORD)
            records = (size + data[k : k + RECORD] + size for k in range(0, len(data), RECORD))
            (work / "files.tap").write_bytes(b"".join(records) + bytes(8))
            mount = "tape 0 mount files.tap\n"
            lines = ["mkdir /usr/b; cd /usr/b; tar xf /dev/rmt0", *lines]
        elif tape:
            mount = "tape 0 mount new.tap --create\n"
        end = 'cty send "cd /; sync; sync; halt\\r"\nexpect "halting" --steps 9000000000\nquit\n'
        (work / "script").write_text(LOGIN.format(disk="system.dsk", tape=mount) + commands(lines) + end)
        command = [self.neokb11, "--no-control", "--script", "script"]
        r = subprocess.run(command, cwd=work, stdin=subprocess.DEVNULL, capture_output=True)
        text = r.stdout.decode("latin1").replace("\r", "")
        if r.returncode:
            fail(f"2.11BSD: {text[-500:]}\n{r.stderr.decode()[-500:]}")
        if keep:
            (work / "system.dsk").rename(keep)
        if tape:
            (work / "new.tap").rename(tape)
        shutil.rmtree(work)
        return text[text.index("PS1=ok:") :]

    def library(self):
        """The C library and the headers of 2.11BSD."""
        where = self.out / "library"
        if not where.exists():
            tape = self.out / "library.tap"
            self.guest(["tar chf /dev/rmt0 /lib/crt0.o /lib/libc.a /usr/lib/libm.a /usr/include"], tape=tape)
            data, archive, k = tape.read_bytes(), b"", 0
            while (n := struct.unpack_from("<I", data, k)[0]) != 0:
                archive += data[k + 4 : k + 4 + n]
                k += 8 + n + n % 2
            (self.out / "library.tar").write_bytes(archive)
            part = self.out / "library.part"
            shutil.rmtree(part, ignore_errors=True)
            with tarfile.open(self.out / "library.tar") as t:
                t.extractall(part, filter="data")
            part.rename(where)
        return where

    def tool(self, name, *arguments):
        r = subprocess.run([self.gcc / "bin" / f"pdp11-aout-{name}", *arguments], capture_output=True, text=True)
        if r.returncode:
            raise RuntimeError(r.stderr[-1000:])
        return r.stdout.strip()

    def compile(self, program, sources, *flags):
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
        libraries = [library / "usr/lib/libm.a", libc, libgcc, libc]
        # `cc` also names fltused if a program has floating point. Without it, printf writes no such number.
        self.tool("ld", "-u", "fltused", "--imagic", "-o", program, library / "lib/crt0.o", *objects, *libraries)
        shutil.rmtree(where)

    def disk(self, rounds):
        """NAME.cc is from the compiler of 2.11BSD, and NAME.o2 and NAME.o3 are from GCC. `dryi` is Dhrystone with
        functions that go into others, which its rules do not permit."""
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
        self.library()
        with ThreadPoolExecutor() as pool:
            list(pool.map(lambda j: self.compile(*j), jobs))
        # The sources for the compiler of 2.11BSD. knr.py needs only some names of the headers.
        stub = self.out / "stub"
        (stub / "sys").mkdir(parents=True, exist_ok=True)
        for name in "stdio.h", "stdlib.h", "string.h", "sys/types.h":
            (stub / name).write_text("")
        (stub / "sys/times.h").write_text("struct tms { long tms_utime, tms_stime, tms_cutime, tms_cstime; };\n")
        for f in [*core, HERE / "core_portme.c"]:
            if f.suffix == ".c":
                (files / "s" / f.name).write_text(convert(f, stub, core[0].parent, HERE))
        shutil.copy(dry, files / "s/dry")
        for f in unistd, whetstone, mnist:
            shutil.copy(f, files / "s")
        shutil.copy(source("/mnist.dat"), files)
        for f in fetch(["/t10k-"]):
            (files / ("t10k.im" if "images" in f.name else "t10k.lb")).write_bytes(gzip.decompress(f.read_bytes()))
        lines = [
            "cd s; cc -O -i -o ../cm.cc core_*.c; cc -O -o ../wh.cc whetstone.c -lm; cc -O -i -o ../mn.cc mnist.c",
            "cd dry; cc -O -o ../../dry.cc dry.c; cd ../..; rm -r s",
            "test -f cm.cc -a -f dry.cc -a -f mn.cc -a -f wh.cc && echo all are there",
        ]
        text = self.guest(lines, files, self.out / "bench.dsk")
        if "\nall are there\n" not in text:
            fail(f"cc: {text[-1500:]}")
        lines = ["cd /usr/b"]
        for _ in range(rounds):
            for k in "cc", *LEVELS:
                count = 1500 if k == "cc" else 4000
                lines += [f"echo == cm.{k}; ./cm.{k} 0 0 0x66 {count}"]
                lines += [f"echo == {d}.{k}; ./{d}.{k} 1000000 2>&1" for d in (["dry"] if k == "cc" else ["dry", "dryi"])]
                lines += [f"echo == wh.{k}; ./wh.{k} 300 2>&1", f"echo == mn.{k}; time ./mn.{k} test t10k.im t10k.lb"]
        lines += [f"echo == validate cm.{k}; ./cm.{k} 0x3415 0x3415 0x66 {1500 if k == 'cc' else 4000}" for k in ("cc", *LEVELS)]
        (self.out / "bench.script").write_text(LOGIN.format(disk="bench.dsk", tape="") + commands(lines) + "quit\n")

    def run(self, options):
        work = self.out / "run"
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir()
        shutil.copyfile(self.out / "bench.dsk", work / "bench.dsk")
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

        def one(seed):
            c, here = sources / f"{seed}.c", sources / str(seed)
            c.write_text(random_c.program(seed, functions))
            subprocess.run(["cc", "-w", "-O1", "-fwrapv", "-o", here, c], check=True)
            (files / f"{seed}.ref").write_bytes(subprocess.run([here], check=True, capture_output=True).stdout)
            for level, flag in LEVELS.items():
                try:
                    self.compile(files / f"{seed}.{level}", [c], flag, "-fwrapv")
                except RuntimeError:
                    print(f"seed {seed}: GCC {flag} makes no program")
                    shutil.rmtree(files / f"{seed}.{level}.o")

        with ThreadPoolExecutor() as pool:
            list(pool.map(one, range(first, last + 1)))
        built = {k: len(list(files.glob(f"*.{k}"))) for k in LEVELS}
        loop = "for i in *.o[23]; do s=`echo $i | sed 's/.o[23]//'`; ./$i > x 2>&1; diff x $s.ref | sed -n 's/^</DIFF '$i'/p'; done"
        text = self.guest([loop], files)
        wrong = re.findall(r"^DIFF (\d+)\.(o\d) (\w+)", text, re.M)
        for seed, level, function in wrong:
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
        elif kind == "wh" and "PASS" in part and "MISMATCH" not in part:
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
        "dryi": "Dhrystone, one function in another",
        "wh": "Whetstone, MWIPS",
        "mn": "`mnist test`, s",
    }
    print("| Program | `cc -O` | GCC `-O2` | GCC `-O3` |\n|---|---|---|---|")
    for row, title in rows.items():
        cells = [found.get(f"{row}.{k}") for k in ("cc", *LEVELS)]
        print(f"| {title} | " + " | ".join(f"{statistics.median(c):.6g}" if c else "" for c in cells) + " |")
    print(f"\nRounds: {min(map(len, found.values()))}. All results are right")


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--out", "--neokb11", "--disk", "--gcc":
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
