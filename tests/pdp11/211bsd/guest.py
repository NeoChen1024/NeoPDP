"""Commands in 2.11BSD on the emulator, with files that go in and come back on tapes."""

import io
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import time
from pathlib import Path

RECORD = 10240  # of a tape
TIME = 1577836800  # of the files on a tape: 2020-01-01
# The rate of the clock of 2.11BSD. It is above the speed of neokb11, so no file gets a date in the future, which `make` takes as
# complete (docs/pdp11/architecture.md, "Time").
MIPS = "100"
# The commands to the console of the emulator, up to the first prompt: of the single-user mode, and then of the multi-user mode.
BOOT = """disk 0 attach {disk}
{tape}boot disk 0
expect ": " --steps 1000000000
cty send "\\r" --when-quiet
expect "\\r\\n# " --steps 3000000000
"""
LOGIN = """cty send "\\x04"
expect "login: " --steps 9000000000
cty send "root\\r"
expect "# " --steps 1000000000
"""


def commands(lines):
    """The lines of a script that type each command and wait for the prompt. A pair has the keys and the text to wait for."""
    pairs = [c if isinstance(c, tuple) else (c + "\\r", "\\r\\nok:") for c in lines]
    return "".join(f'cty send "{keys}"\nexpect "{text}" --steps 900000000000\n' for keys, text in pairs)


def archive(directory):
    """The files of a directory as an archive. The same files always give the same archive: the owner and the time are fixed."""
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w", format=tarfile.USTAR_FORMAT) as t:
        t.add(directory, ".", filter=lambda i: i.replace(uid=0, gid=0, uname="root", gname="wheel", mtime=TIME, deep=False))
    return data.getvalue()


def copy_disk(disk, to):
    """A copy of the image of a disk that keeps its holes: an RA92 has 1.5 GB, and most of it is empty."""
    subprocess.run(["cp", "--reflink=auto", "--sparse=always", "--no-preserve=mode", disk, to], check=True)


def write_tape(path, data):
    data += bytes(-len(data) % RECORD)
    size = struct.pack("<I", RECORD)
    path.write_bytes(b"".join(size + data[k : k + RECORD] + size for k in range(0, len(data), RECORD)) + bytes(8))


def read_tape(path):
    """The records of the first file."""
    data, file, k = path.read_bytes(), b"", 0
    while (n := struct.unpack_from("<I", data, k)[0]) != 0:
        file += data[k + 4 : k + 4 + n]
        k += 8 + n + n % 2
    return file


def run(neokb11, disk, work, lines, files=None, results=None, keep=None, limit=None, links="data", single=False):
    """2.11BSD does the commands on a copy of `disk`, in the new directory `work`. The result is the output.

    The directory `files` goes to /usr/b, where the commands run. The commands can write an archive to /dev/rmt0: its
    files go into the new directory `results`. `keep` is the name for the disk after the run.
    A run ends with an error after `limit` seconds. With `links` = "tar", a file of the archive can be a link to an absolute
    name. With `single`, the commands run in the single-user mode, with /usr and /usr/src of an RA92."""
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    copy_disk(disk, work / "system.dsk")
    tape, script = "", "" if single else LOGIN
    script += commands(["PS1=ok:"] + ["mount /dev/ra0e /usr; mount /dev/ra0h /usr/src"] * single)
    if files:
        write_tape(work / "files.tap", archive(files))
        tape = "tape 0 mount files.tap\n"
        script += commands(["mkdir /usr/b; cd /usr/b; tar xf /dev/rmt0"])
    if results:
        script += "tape 0 mount new.tap --create\n"
    end = 'cty send "cd /; sync; sync; halt\\r"\nexpect "halting" --steps 9000000000\nquit\n'
    (work / "script").write_text(BOOT.format(disk="system.dsk", tape=tape) + script + commands(lines) + end)
    command = [neokb11, "--no-control", "--mips", MIPS, "--script", "script"]
    try:
        r = subprocess.run(command, cwd=work, stdin=subprocess.DEVNULL, capture_output=True, timeout=limit)
    except subprocess.TimeoutExpired as e:
        sys.exit(f"2.11BSD does not end after {limit} s: {(e.stdout or b'').decode('latin1')[-1500:]}")
    text = r.stdout.decode("latin1").replace("\r", "")
    if r.returncode:
        sys.exit(f"2.11BSD: {text[-500:]}\n{r.stderr.decode()[-500:]}")
    if results:
        if (work / "new.tap").stat().st_size == 0:
            sys.exit(f"2.11BSD wrote no tape: {text[-3000:]}")
        part = results.with_name(results.name + ".part")
        shutil.rmtree(part, ignore_errors=True)
        with tarfile.open(fileobj=io.BytesIO(read_tape(work / "new.tap"))) as t:
            # The clock of 2.11BSD can be ahead of that of this computer, and `make` in neokb11-exec compares both.
            files, now = t.getmembers(), time.time()
            for f in files:
                f.mtime = min(f.mtime, now)
            t.extractall(part, files, filter=links)
        shutil.rmtree(results, ignore_errors=True)
        part.rename(results)
    if keep:
        (work / "system.dsk").rename(keep)
    shutil.rmtree(work)
    return text[text.index("PS1=ok:") :]


def errors(text):
    """The lines of a log of `make` with an error. A Makefile can say that a command is permitted to fail."""
    text = re.sub(r"^Undefined:\n(?:_\w+\n)+(?=\*\*\* Exit \d+ \(ignored\))", "", text, flags=re.M)
    pattern = r"\*\*\* .*(?<!\(ignored\))$|^Undefined|not remade|: too (big|large|long)|: not found$|cannot open"
    pattern += "|no optimization of the program|file system full"
    return [line for line in text.splitlines() if re.search(pattern, line)]


def root(neokb11, disk, directory):
    """The files of 2.11BSD that neokb11-exec needs, in the new directory `directory`."""
    # /usr/include/sys is a link to /sys/h, and /sys one to /usr/src/sys.
    sources = "man/man1 lib/libc usr.lib/libom " + " ".join(
        f"sys/{d}" for d in "h pdp pdpif pdpuba net netinet netns netimp".split()
    )
    names = "bin lib sbin etc usr/bin usr/ucb usr/lib usr/include usr/libexec usr/share usr/local usr/sbin usr/new usr/old usr/libdata usr/dict sys"
    # A line for the terminal of 2.11BSD has less than 256 characters.
    lines = ["cd /", f"n='{names}'", f'for i in {sources}; do n=\\"$n usr/src/$i\\"; done', "tar cf /dev/rmt0 $n"]
    run(neokb11, disk, directory.with_name(directory.name + ".guest"), lines, results=directory, links="tar")
    for name in "tmp", "usr/tmp", "var/tmp", "dev":
        (directory / name).mkdir(parents=True, exist_ok=True)
    # Some programs can only be executed. In 2.11BSD, root can read them, but the user of this computer cannot.
    for f in directory.rglob("*"):
        if f.is_file(follow_symlinks=False) and not f.stat().st_mode & 0o400:
            f.chmod(f.stat().st_mode & 0o7777 | 0o400)


if __name__ == "__main__":
    match sys.argv[1:]:
        case "root", neokb11, disk, directory:
            root(*(Path(a).resolve() for a in (neokb11, disk, directory)))
        case _:
            sys.exit("usage: guest.py root NEOKB11 DISK DIRECTORY")
