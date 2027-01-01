#!/usr/bin/env python3
"""A kernel of 2.11BSD with the whole-program optimization of kb11cc, for `make kernel-lto-pdp11`.

Usage: kernel_lto.py --neokb11 PROGRAM --exec PROGRAM --disk DISK --root DIRECTORY --kb11cc DIRECTORY --out DIRECTORY

This kernel is a test of kb11cc, and no other target uses it. OUT/lto.dsk is a copy of DISK with this kernel. The steps are those
of "The kernel" in docs/linker.md of kb11cc: the objects, the units of both halves of the kernel, and the links with them.
"""

import argparse
import re
import shutil
import struct
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import guest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "system"))

import system  # noqa: E402

KERNEL = "usr/src/sys/NEOKB11"
COMPILER = "/usr/local/bin/kb11cc -trad -vol -lto"
PASSES = "/usr/local/lib/kb11cc"
# The Makefiles send the assembly of each file through sed, which has no place for the second form of an object.
DIRECT = r"sed -e 's/ -S \$\*.c/ -c $*.c/' -e '/SPLFIX \$\*.s/d' -e '/rm -f \$\*.s/d'"
# autoconfig looks for these names of each driver in the symbols of the kernel
DRIVERS = re.compile(r"_[a-z]{2,3}(attach|probe|Vec)")
LINK = """ld -q -r -d -X -i -o unix.o {unix} && ld -q -r -d -X -i -o netnix.o {net} && ./netbind unix.o netnix.o &&
{passes}/kas - -o d.unix.o d.unix.s && {passes}/kas - -o d.netnix.o d.netnix.s &&
ld -X -i -o unix {unix} d.unix.o && ld -X -i -o netnix {net} d.netnix.o || exit 1
for i in unix netnix; do symcompact $i; symorder ../pdp/symbols.sort $i; strcompact $i; done
size unix netnix; ./checksys unix
"""


class Kernel:
    def __init__(self, a):
        self.a, self.root = a, a.out / "root"
        self.place = self.root / KERNEL

    def shell(self, command):
        path = "PATH=/usr/k:/bin:/usr/bin:/usr/ucb:/sbin:/usr/sbin:/etc"
        command = [self.a.exec, "--root", self.root, "--work", self.a.out / "work", "--env", path, "sh", "-c", command]
        r = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, text=True, errors="replace", timeout=900)
        if r.returncode:
            sys.exit(f"{command[-1][:300]}: status {r.returncode}\n{(r.stdout + r.stderr)[-3000:]}")
        return r.stdout

    def variable(self, name):
        """The words of a variable of the Makefile."""
        text = re.sub(r"\\\n", " ", (self.place / "Makefile").read_text("latin1"))
        found = re.search(rf"^{name}=(.*)$", text, re.M)
        return re.sub(r"\$\{(\w+)\}", lambda m: " ".join(self.variable(m[1])), found[1]).split() if found else []

    def symbols(self, arguments):
        """The external names that the objects refer to, and those that they define."""
        used, defined = set(), set()
        for name in arguments:
            if name.endswith(".o"):
                data = (self.place / name).read_bytes()
                head = struct.unpack("<8H", data[:16])
                start = 16 + (1 if head[7] & 1 else 2) * (head[1] + head[2])
                for k in range(start, start + head[4], 8):
                    high, low, kind, value = struct.unpack("<4H", data[k : k + 8])
                    if kind & 0o40:
                        text = data[start + head[4] + (high << 16 | low) :].split(b"\0")[0].decode("latin1")
                        (defined if kind & 0o37 or value else used).add(text)
        return used - defined, defined

    def second(self, name):
        """kb11cc made this object. The system changes param.c for each computer and links it last, so it stays as it is."""
        return name.endswith(".o") and name != "param.o" and b"klto" in (self.place / name).read_bytes()

    def units(self, name, arguments, keep, script):
        """The arguments with the units in the place of the objects."""
        shutil.copy(Path(__file__).parent / "units.sh", self.place)
        names = " ".join(f"-u {k}" for k in sorted(keep))
        # the line is too long for an argument of the shell
        (self.place / f"{name}.sh").write_text(f"sh units.sh {name} {script} {' '.join(arguments)} {names}\n")
        self.shell(f"cd /{KERNEL} && sh {name}.sh")
        made, out, last, overlay = {}, [], 0, 0
        for line in (self.place / f"{name}.l").read_text().splitlines():
            number, unit = line.split()
            made.setdefault(int(number, 8) & 127, []).append(unit)
        for word in arguments:
            if word == "-Z":
                last += 1
                overlay = last
            elif word == "-Y":
                overlay = 0
            out += made.pop(overlay, []) if self.second(word) else [word]
        if made:
            sys.exit(f"{name}: no place for the units of the overlays {sorted(made)}")
        return " ".join(out)

    def build(self):
        a = self.a
        shutil.rmtree(a.out, ignore_errors=True)
        (a.out / "work").mkdir(parents=True)
        subprocess.run(["cp", "-a", a.root, self.root], check=True)
        # --root has only a part of the sources of the kernel
        tar = ["cd /usr/src; tar cf /dev/rmt0 sys"]
        guest.run(a.neokb11, a.disk, a.out / "guest", tar, results=a.out / "sources", links="tar", limit=120)
        shutil.rmtree(self.root / "usr/src/sys")
        (a.out / "sources/sys").rename(self.root / "usr/src/sys")
        system.compiler(a)
        for where, names in ("lib/kb11cc", "kcpp k1 k2 k3 k4 kas kld klto".split()), ("bin", ["kb11cc"]):
            (self.root / "usr/local" / where).mkdir(parents=True, exist_ok=True)
            for n in names:
                shutil.copy(a.out / "compiler" / n, self.root / "usr/local" / where)
        # The Makefile has the name of ld.
        self.shell(f"mkdir /usr/k; cp {PASSES}/kld /usr/k/ld; cd /usr/src/sys/conf && ./config NEOKB11")
        # Without the sed script, no link of the first forms is possible: only the objects and the tools are necessary.
        self.shell(
            f"cd /{KERNEL} && for i in Make.*; do cp $i x && {DIRECT} x >$i; done; rm x; "
            f'make -k CC="{COMPILER}" AS="{PASSES}/kas -V" >make.log 2>&1; exit 0'
        )
        unix, net = self.variable("LD_KOBJ"), self.variable("NETOBJ") + ["-lkern"]
        missing = [f for f in [*unix, *net, "netbind", "checksys"] if f[0] != "-" and not (self.place / f).exists()]
        if missing:
            sys.exit(f"no {missing}: {(self.place / 'make.log').read_text('latin1')[-3000:]}")
        (unix_used, unix_has), (net_used, net_has) = self.symbols(unix), self.symbols(net)
        # ps and similar programs read these, and checksys calculates the size of the kernel
        known = set((self.place / "../pdp/symbols.sort").read_text().split())
        known |= set(re.findall(r'"(_\w+)"', (self.place / "../conf/checksys.c").read_text("latin1")))
        other = [{n for n in has if n in known or DRIVERS.fullmatch(n)} for has in (unix_has, net_has)]
        with ThreadPoolExecutor() as pool:
            one = pool.submit(self.units, "lunix", unix, net_used & unix_has | other[0], "SPLFIX")
            two = pool.submit(self.units, "lnet", net, unix_used & net_has | other[1], "NETSPLFIX")
            (self.place / "link.sh").write_text(LINK.format(unix=one.result(), net=two.result(), passes=PASSES))
        print(self.shell(f"cd /{KERNEL} && sh link.sh").strip())

    def disk(self):
        """The disk with this kernel, and a start from it."""
        a, files = self.a, self.a.out / "files"
        files.mkdir()
        for n in "unix", "netnix":
            shutil.copy(self.place / n, files)
        install = "cp unix /unix; cp netnix /netnix; chmod 744 /unix /netnix; chgrp kmem /unix /netnix; cd /; rm -r /usr/b"
        guest.run(a.neokb11, a.disk, a.out / "guest", [install], files, keep=a.out / "new.dsk", limit=120)
        text = guest.run(a.neokb11, a.out / "new.dsk", a.out / "guest", ["sum /unix /netnix; ps ax"], limit=120)
        if "swapper" not in text:
            sys.exit(text)
        (a.out / "new.dsk").rename(a.out / "lto.dsk")


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    for name in "--neokb11", "--exec", "--disk", "--root", "--kb11cc", "--out":
        p.add_argument(name, type=Path, required=True)
    a = p.parse_args()
    for name, value in vars(a).items():
        setattr(a, name, value.resolve())
    a.jobs = 8
    kernel = Kernel(a)
    kernel.build()
    kernel.disk()
    print("the kernel from kb11cc -lto starts")


if __name__ == "__main__":
    main()
