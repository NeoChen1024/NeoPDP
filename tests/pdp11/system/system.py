#!/usr/bin/env python3
"""The complete 2.11BSD from another C compiler, for `make system-pdp11`. All of it runs in neokb11-exec.

Four systems build all programs of /usr/src: `cc` with the compiler of 2.11BSD, `new` with kb11cc, `lto` with kb11cc -lto and
its linker, and `tools` with the compiler of 2.11BSD again, but with the programs of `new`: its shell, make, compiler,
assembler, linker, yacc and so on. Then:

1. `new` and `lto` have each program that `cc` has.
2. The scripts of `scripts` and of ../exec give the same output and the same files with the programs of `cc`, `new` and `lto`.
3. `tools` has the same files as `cc`, byte for byte.

Usage: system.py --out DIR --neokb11 PROGRAM --exec PROGRAM --disk DSK --root DIR --kb11cc DIR [--jobs N] [--only STEP...]

DSK and DIR are from `make bsd-world`, and --kb11cc is the repository of the compiler after its `make`. The steps are
sources, compiler, cc, new, tools, check (the first three systems), lto, and check-lto. Without --only, all of them run, in some minutes on a computer with many cores.
"""

import argparse
import os
import re
import shutil
import signal
import struct
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent / "211bsd"), str(HERE.parent / "exec")]

import guest  # noqa: E402
import perf  # noqa: E402

PATH = "PATH=/bin:/usr/bin:/usr/ucb:/sbin:/usr/sbin:/etc"
TIME = 567993600  # for all files of a script
MAGIC = (0o405, 0o407, 0o410, 0o411, 0o430, 0o431)

# Lines that kb11cc does not take, or that depend on what is on the stack.
EDITS = [
    ("ucb/tn3270/datastream.c", "count - = (1 + i);", "count -= (1 + i);"),
    ("ucb/pascal/pxp/pmon.c", "inf.bp -= inf.off;", "inf.bp -= (int)inf.off;"),
    ("ucb/pascal/pxp/pmon.c", "pxp.buf -= inf.off;", "pxp.buf -= (int)inf.off;"),
    # one argument too few: the kernel writes the time zone to an address from the stack
    ("bin/dd.c", "gettimeofday(&tstart);", "gettimeofday(&tstart, (struct timezone *)0);"),
    # 8 words into a structure of 7: the word behind it is another variable, and which one depends on the linker
    ("ucb/pascal/pxp/yycopy.s", "$8.,r2", "$7.,r2"),
]

# Programs with overlays that have no room for a larger text (`Known limits` in docs/design.md of kb11cc).
FULL = {
    "ucb/ex/a.out",
    "bin/csh/csh",
    "games/warp/warp",
    "new/jove/xjove",
    "ucb/ex/ex",
    "usr.bin/f77/f77pass1",
    "usr.bin/uucp/uucico",
}

# Files with a date, and a program for which `cc` needs a little more free memory ("Known limits" of kb11cc).
DATES = re.compile(r"usr\.lib/lib[FIU]77/|usr\.sbin/named/named/version\.c|ucb/pascal/pi/(Version|pi$)")
LIMITS = re.compile(r"games/boggle/boggle$")

# The programs of /usr/src with another name in the system.
INSTALLED = {
    "lib/c0": "lib/ccom/c0",
    "lib/c1": "lib/ccom/c1",
    "lib/c2": "lib/c2/c2",
    "lib/cpp": "lib/cpp/cpp",
    "usr/ucb/mkstr": "ucb/mkstr/mkstr",
}
PLACES = """bin sbin lib etc libexec usr/bin usr/ucb usr/sbin usr/lib usr/libexec usr/local usr/local/bin usr/new usr/lib/uucp
    usr/share/misc""".split()


def magic(p):
    """The first word of a program or an object, or 0."""
    if p.is_symlink() or not p.is_file():
        return 0
    with open(p, "rb") as f:
        word = f.read(2)
    return struct.unpack("<H", word)[0] if len(word) == 2 and struct.unpack("<H", word)[0] in MAGIC else 0


def programs(src):
    """The programs that are complete: ld makes them executable at the end."""
    return {
        p.relative_to(src).as_posix()
        for p in src.rglob("*")
        if p.stat(follow_symlinks=False).st_mode & 0o100 and magic(p) and p.suffix != ".o"
    }


def variable(file, name):
    """The words of a variable of a Makefile."""
    text = re.sub(r"\\\n", " ", file.read_text("latin1"))
    m = re.search(rf"^{name}\s*=(.*)$", text, re.M)
    return re.sub(r"\$[{(](\w+)[)}]", lambda m: " ".join(variable(file, m[1])), m[1].split("#")[0]).split() if m else []


def run(command, limit, **more):
    """subprocess.run() with a time limit for the processes that the program starts, too."""
    with subprocess.Popen(command, stdin=subprocess.DEVNULL, start_new_session=True, **more) as p:
        try:
            out, err = p.communicate(timeout=limit)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
            p.communicate()
            raise
        return subprocess.CompletedProcess(command, p.returncode, out, err)


class System:
    def __init__(self, a, name):
        self.a, self.top = a, a.out / name
        self.root, self.src, self.logs = self.top / "root", self.top / "root/usr/src", self.top / "logs"

    def job(self, where, what="make -k"):
        """A command in a directory of /usr/src."""
        tag = where.replace("/", "_")
        work = self.top / "work" / tag
        work.mkdir(parents=True, exist_ok=True)
        command = [self.a.exec, "--root", self.root, "--work", work, "--env", PATH, "sh", "-c", f"cd /usr/src/{where} && {what}"]
        with open(self.logs / f"{tag}.log", "ab") as f:
            try:
                run(command, 1800, stdout=f, stderr=subprocess.STDOUT)
            except subprocess.TimeoutExpired:
                f.write(b"*** no end\n")

    def step(self, jobs):
        with ThreadPoolExecutor(self.a.jobs) as pool:
            list(pool.map(lambda j: self.job(*j), jobs))

    def build(self, compiler=None, tools=None, linker=False):
        """The system from its sources. `compiler` is the line of a shell script for /bin/cc. With `linker`, kld is /bin/ld."""
        start = time.time()
        shutil.rmtree(self.top, ignore_errors=True)
        self.logs.mkdir(parents=True)
        subprocess.run(["cp", "-a", self.a.root, self.root], check=True)
        shutil.rmtree(self.src)
        subprocess.run(["cp", "-a", self.a.out / "src", self.src], check=True)
        if compiler:
            library = self.root / "usr/local/lib/kb11cc"
            library.mkdir(parents=True)
            for p in "k1", "k2", "k3", "k4", "kld", "klto":
                shutil.copy(self.a.out / "compiler" / p, library)
            (self.root / "usr/local/bin").mkdir(exist_ok=True)
            shutil.copy(self.a.out / "compiler/kb11cc", self.root / "usr/local/bin")
            (self.root / "bin/cc").unlink()
            (self.root / "bin/cc").write_text(f"#!/bin/sh\n{compiler}\n")
            (self.root / "bin/cc").chmod(0o755)
        if linker:
            (self.root / "bin/ld").unlink()
            shutil.copy(self.a.out / "compiler/kld", self.root / "bin/ld")
        if tools:
            install(tools.src, self.root)
        libc = self.src / "lib/libc"
        parts = [f"lib/libc/{p}" for p in variable(libc / "Makefile", "ALL") if p != "pdp"] + ["lib/libc/net/named"]
        parts += [f"lib/libc/pdp/{p.name}" for p in (libc / "pdp").iterdir() if (p / "Makefile").exists()]
        self.step([(p,) for p in parts])
        self.job("lib/libc", "make -k libc.a libc_p.a install")
        libraries = self.src / "usr.lib"
        names = set(variable(libraries / "Makefile", "SUBDIR") + variable(libraries / "Makefile", "LIBDIR"))
        self.step([(f"usr.lib/{p}",) for p in sorted(names) if (libraries / p / "Makefile").exists()])
        self.job("usr.lib", "make -k install")
        jobs = [(f"lib/{p}",) for p in ("ccom", "c2", "cpp")]
        for d in "bin sbin ucb usr.bin usr.sbin libexec games local new share etc".split():
            jobs += [
                (f"{d}/{s}",) for s in variable(self.src / d / "Makefile", "SUBDIR") if (self.src / d / s / "Makefile").exists()
            ]
            # The programs of one file. There is no Makefile in /usr/include. `new` is different: it always does its directories.
            if re.search(r"(?m)^all:.*\$\{SUBDIR\}", (self.src / d / "Makefile").read_text("latin1")):
                jobs.append((d, "make -k SUBDIR=/usr/include"))
        self.step(jobs)
        print(f"{self.top.name}: {len(programs(self.src))} programs, {time.time() - start:.0f} s", flush=True)


def install(src, root):
    """Each program of `root` that `src` has too becomes that one."""
    have = {}
    for name in programs(src):
        have.setdefault(Path(name).name, []).append(src / name)
    links = {}
    for q in [q for d in PLACES if (root / d).is_dir() for q in sorted((root / d).iterdir()) if magic(q)]:
        name, status = q.relative_to(root).as_posix(), q.stat()
        new = [src / INSTALLED[name]] if name in INSTALLED else have.get(q.name, [])
        new = [links[status.st_ino]] if status.st_ino in links else new
        if len(new) != 1 or not new[0].exists():
            continue
        links[status.st_ino] = new[0]
        q.unlink()
        shutil.copyfile(new[0], q)
        q.chmod(status.st_mode)


def sources(a):
    """/usr/src of the disk."""
    guest.run(a.neokb11, a.disk, a.out / "guest", ["cd /usr/src; tar cf /dev/rmt0 ."], results=a.out / "src", links="tar")
    for f, old, new in EDITS:
        p = a.out / "src" / f
        text, times = p.read_text("latin1"), p.stat()
        if text.count(old) != 1:
            sys.exit(f"{f} does not have one time: {old}")
        p.chmod(0o644)
        p.write_text(text.replace(old, new), "latin1")
        os.utime(p, ns=(times.st_atime_ns, times.st_mtime_ns))


def compiler(a):
    """The passes of kb11cc for 2.11BSD, from the kb11cc of this computer."""
    to, build = a.out / "compiler", a.kb11cc / "build"
    shutil.rmtree(to, ignore_errors=True)
    to.mkdir()
    env = dict(os.environ, KB11_EXEC=str(a.exec), KB11_ROOT=str(a.root))
    sys.path.insert(0, str(a.kb11cc / "tests"))
    from run import SOURCES  # its table of the passes and their files

    def cc(*arguments):
        r = subprocess.run([build / "kb11cc", f"-B{build}/", "-O", *arguments], cwd=to, env=env, capture_output=True, text=True)
        if r.returncode:
            sys.exit(f"kb11cc {' '.join(arguments)}: {r.stdout}{r.stderr}")

    for f in (a.kb11cc / "src").iterdir():
        shutil.copy(f, to)
    with ThreadPoolExecutor(a.jobs) as pool:
        list(pool.map(lambda n: cc("-c", f"{n}.c"), sorted({n for names in SOURCES.values() for n in names})))
    for program, names in SOURCES.items():
        cc("-i", "-o", program, *(f"{n}.o" for n in names))


# ---- The checks ----


def complete(old, new, full):
    """The number of programs that only `old` has."""
    missing = sorted(programs(old.src) - programs(new.src) - full)
    print(f"programs: {len(programs(old.src))}, {len(missing)} missing: {' '.join(missing)}")
    return len(missing)


def plain(data):
    """Without what depends on the libraries: the contents of a linked program, a line of `size`, and the times of `pi` and `px`."""
    if len(data) >= 16 and struct.unpack("<H", data[:2])[0] in MAGIC and data[14:16] == b"\x01\x00":
        return b"a program"
    data = re.sub(rb"in [0-9.]+ seconds cpu|(?<=Version 1.2 )\(.*\)", b"", data)
    return re.sub(rb"^(\d+\t){4}[0-9a-f]+", b"the size", data, flags=re.M)


def outputs(a, old, new):
    """The number of scripts that do not give the same."""
    work = [
        (None, s)
        for f in (HERE / "scripts", HERE.parent / "exec/commands")
        for s in f.read_text().split("\n\n")
        if any(line and not line.startswith("#") for line in s.strip().splitlines())
    ]
    work += perf.workloads().items()
    roots = {}
    for s in old, new:
        roots[s] = s.top / "installed"
        shutil.rmtree(roots[s], ignore_errors=True)
        subprocess.run(["cp", "-a", a.root, roots[s]], check=True)
        shutil.rmtree(roots[s] / "usr/src")
        subprocess.run(["cp", "-a", s.src, roots[s] / "usr/src"], check=True)
        install(s.src, roots[s])

    def one(job):
        n, (name, script), s = job
        d = a.out / "scripts" / s.top.name / str(n)
        d.parent.mkdir(parents=True, exist_ok=True)
        if name:
            perf.files(d, roots[s])
        else:
            shutil.rmtree(d, ignore_errors=True)
            shutil.copytree(HERE.parent / "exec", d, ignore=shutil.ignore_patterns("*.py", "__pycache__", "commands", "workloads"))
            (d / "text").write_text("".join(f"line {k}\n" for k in range(1, 101)))
        (d / "o").mkdir()
        for f in "bin/sed/sed0.o", "bin/sed/sed1.o", "bin/ls/ls.o":
            shutil.copy(old.src / f, d / "o")
        for f in d.rglob("*"):
            os.utime(f, (TIME, TIME))
        (d / "script_").write_text(f"S=/usr/src M=/usr/src/man\n{script.strip()}\n")
        command = [
            a.exec,
            "--root",
            roots[s],
            "--work",
            d,
            "--env",
            "PATH=/bin:/usr/bin:/usr/ucb:/usr/local:/usr/new",
            "sh",
            "script_",
        ]
        try:
            r = run(command, 200, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            results = r.stdout, r.stderr, str(r.returncode).encode()
        except subprocess.TimeoutExpired:
            results = f"no end in {s.top.name}".encode(), b"", b""  # an error, also if it is so in both
        for f, data in zip(("stdout_", "stderr_", "code_"), results):
            (d / f).write_bytes(data)
        return {p.relative_to(d).as_posix(): plain(p.read_bytes()) for p in d.rglob("*") if p.is_file() and not p.is_symlink()}

    with ThreadPoolExecutor(a.jobs) as pool:
        made = list(pool.map(one, [(n, w, s) for n, w in enumerate(work) for s in (old, new)]))
    wrong = 0
    for n, (_, script) in enumerate(work):
        x, y = made[2 * n], made[2 * n + 1]
        names = [f for f in sorted(x.keys() | y.keys()) if x.get(f) != y.get(f)]
        if names:
            wrong += 1
            print(f"{a.out / 'scripts/*' / str(n)}: {' '.join(names)[:200]}: {script.strip()[:100]!r}")
    print(f"scripts: {len(work)}, {wrong} different")
    return wrong


def contents(p):
    """The file, without the dates of the members of a library."""
    data = p.read_bytes()
    if data[:8] != b"!<arch>\n":
        return data
    parts, at = [], 8
    while at + 60 <= len(data):
        head, size = data[at : at + 60], int(data[at + 48 : at + 58])
        parts += [head[:16], head[28:], data[at + 60 : at + 60 + size]]
        at += 60 + size + size % 2
    return b"".join(parts)


def files(old, new):
    """The number of files that are not the same, apart from those with a date."""
    a, b = (
        {p.relative_to(s.src).as_posix(): p for p in s.src.rglob("*") if p.is_file() and not p.is_symlink()} for s in (old, new)
    )
    different = [f for f in sorted(a.keys() | b.keys()) if f not in a or f not in b or contents(a[f]) != contents(b[f])]
    wrong = [f for f in different if not DATES.match(f) and not LIMITS.match(f)]
    limits = sum(bool(LIMITS.match(f)) for f in different)
    print(f"files: {len(a)}, {limits} different because of a known limit, {len(wrong)} others: {' '.join(wrong)[:3000]}")
    return len(wrong)


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--out", "--neokb11", "--exec", "--disk", "--root", "--kb11cc":
        p.add_argument(name, type=lambda s: Path(s).resolve(), required=True)
    p.add_argument("--jobs", type=int, default=max(1, len(os.sched_getaffinity(0)) - 2))
    p.add_argument("--only", nargs="*", default=["sources", "compiler", "cc", "new", "tools", "check", "lto", "check-lto"])
    a = p.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    old, new, tools, lto = (System(a, name) for name in ("cc", "new", "tools", "lto"))
    steps = {
        "sources": lambda: sources(a),
        "compiler": lambda: compiler(a),
        "cc": old.build,
        "new": lambda: new.build(compiler='exec /usr/local/bin/kb11cc -O -trad "$@"'),
        "tools": lambda: tools.build(tools=new),
        "lto": lambda: lto.build(compiler='exec /usr/local/bin/kb11cc -O -trad -lto "$@"', linker=True),
    }
    for name in a.only:
        if not name.startswith("check"):
            steps[name]()
    errors = 0
    if "check" in a.only:
        errors += complete(old, new, FULL) + outputs(a, old, new) + files(old, tools)
    if "check-lto" in a.only:
        errors += complete(old, lto, set()) + outputs(a, old, lto)
    sys.exit(bool(errors))


if __name__ == "__main__":
    main()
