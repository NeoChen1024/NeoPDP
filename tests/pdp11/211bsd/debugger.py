"""The second part of `make native-pdp11`: kdb with a kernel from `kb11cc -g`.

Usage: debugger.py NEOKB11 KDB DISK KERNEL DIR

KERNEL is the file unix of the disk, with its table unix.kdbg next to it. The types of the kernel must give the same processes as
ps(1) of 2.11BSD, which has the structures from the compiler of the headers. For each process that waits, the calls in the kernel
must go from swtch() back to the start. The `kdb -k` of kb11cc, which runs in 2.11BSD, must show the same processes and calls.
"""

import re
import shutil
import subprocess
import sys
from pathlib import Path

from net import PROMPT, login

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "common"))

from live import Live, fail  # noqa: E402

# F S UID PID PPID CPU PRI NICE ADDR SZ WCHAN TTY TIME COMMAND
SYSTEM = re.compile(r"\s*[0-7]+ (\S)\s+(\d+)\s+(\d+)\s+(\d+)\s+\d+\s+(-?\d+)\s+-?\d+\s+[0-7]+\s+\d+ (.{8})")
# PID PPID UID PRI STATE ADDRESS COMMAND WAITS FOR
OURS = re.compile(r"[ >]\s*(\d+)\s+(\d+)\s+(\d+)\s+(-?\d+)\s+(\S+)\s+[0-7]{6}(.*)")
# The last process can have the processor, which then waits in idle(). The calls end at the start of the kernel, at a system call, or at a call from the part for the network in the supervisor mode.
CALLS = re.compile(
    r"\n(#0 +\d+  _idle.*\n)?#\d +\d+  _swtch\+.*\n(#\d+ .*\n)*#\d+ +\d+  ((start|syscall)\+\d+\(\)|Kretu\(\)\n    the calls before this one are not known)\n*$"
)


def inside(bsd, ours, calls_of):
    """The same from the debugger in 2.11BSD. The first line of `bt` has another sign there."""
    before = len(bsd.output())
    bsd.type(
        f"(echo ps; for i in {' '.join(map(str, calls_of))}; do echo p $i; echo bt $i; done) | /usr/local/bin/kdb -k; echo EN''D\\r",
        "\nEND\n",
    )
    text = bsd.output()[before:].decode("latin1").replace("\r", "")
    processes, *calls = re.split(r"^(\d+)\n(?=>0)", text, flags=re.M)
    for pid, there in zip(map(int, calls[::2]), calls[1::2]):
        line = next((x for x in processes.splitlines() if re.match(rf"[ >] +{pid} ", x)), None)
        # `>` is before the process that has the processor: here, the kernel waits in idle() with it.
        if line is None or line[1:].split() != ours[pid][0][1:].split():
            fail(f"process {pid}: here {ours[pid][0]!r}, in 2.11BSD {line!r}")
        # cron wakes up at each minute, and acctd after the end of some processes, which can be between the two. Then the next time to
        # sleep is another one, and the system call has other flags in the old PS, other registers and another value in `dev`.
        calls_of[pid], there = (re.sub(r"\b(timo|dev|nps|r0|r1)=-?[0-9]+", r"\1=#", t) for t in (calls_of[pid], there))
        # The memory changes between the two, so what is at an address does not count.
        plain = [re.sub(r' (<[^>]*>|"(\\.|[^"\\])*"(\.\.\.)?)(?=[,)])', "", t.replace(">0", "#0")) for t in (calls_of[pid], there)]
        one, two = ([x.split() for x in re.findall(r"#\d+ .*", t)] for t in plain)
        if one != two and ours[pid][0][0] != ">":
            fail(f"process {pid}: here {calls_of[pid]}, in 2.11BSD {there}")
    if len(calls) != 2 * len(calls_of):
        fail(f"only {len(calls) // 2} processes in 2.11BSD: {text}")


def main():
    neokb11, kdb, disk, kernel, where = map(Path, sys.argv[1:])
    where = where.resolve()
    shutil.rmtree(where, ignore_errors=True)
    where.mkdir(parents=True)
    subprocess.run(["cp", "--reflink=auto", disk, where / "system.dsk"], check=True)
    (where / "bsd.toml").write_text('[disk.0]\nimage = "system.dsk"\n[boot]\ndevice = "disk"\nunit = 0\n')
    bsd = Live(neokb11.resolve(), where, "bsd.toml")
    program = kdb.resolve()

    def debug(*commands):
        command = [program, kernel.resolve(), *(x for c in commands for x in ("-c", c))]
        r = subprocess.run(command, cwd=where, capture_output=True, text=True)
        if r.returncode != 0:
            fail(f"{commands}: {r.stdout}{r.stderr}")
        return r.stdout

    try:
        bsd.wait()
        login(bsd)
        bsd.type("cat /dev/ptyp0 | cat -u &\\r", PROMPT)
        # The names of a new kernel for ps
        bsd.type("ps -U; ps axl; echo EN''D\\r", "\nEND\n")
        system = {int(m[3]): m for m in map(SYSTEM.match, bsd.output().decode("latin1").splitlines()) if m}
        text = debug("cpu halt", "ps", "p nproc", "p u.u_procp->p_pid")
        ours = {int(m[1]): m for m in map(OURS.match, text.splitlines()) if m}
        same, calls_of = 0, {}
        # The shell waited for ps, and now it waits for the terminal.
        shells = {int(s[4]) for s in system.values() if s[1] == "R"}
        for pid, s in system.items():
            if pid in shells or s[1] != "S" or pid not in ours or ours[pid][5] != "sleep":
                continue
            k = ours[pid]
            event, name = s[6].strip(), k[6].split()[-1].lstrip("_")
            if (s[4], s[2], s[5]) != (k[2], k[3], k[4]) or not re.fullmatch(
                r"\d*|" + re.escape(name.split("+")[0][: len(event)]), event
            ):
                fail(f"process {pid}: ps gives {s[0]!r}, and kdb {k[0]!r}")
            same += 1
            calls = calls_of[pid] = debug(f"bt {pid}")
            if not CALLS.search(calls):
                fail(f"process {pid}: {calls}")
        if same < 8:
            fail(f"only {same} processes: {text}{system}")
        buffers = debug("buf").splitlines()
        if len([b for b in buffers if re.match(r"[0-7]{6} +5,\d+ +\d+ +1024  .*done", b)]) < 20:
            fail("\n".join(buffers))
        debug("emu cpu continue")
        bsd.type("sync\\r", PROMPT)
        inside(bsd, ours, calls_of)
    finally:
        bsd.process.terminate()
        bsd.process.wait()
    print(f"kdb shows the same {same} processes as ps, with all their calls in the kernel. So does kdb -k in 2.11BSD")


if __name__ == "__main__":
    main()
