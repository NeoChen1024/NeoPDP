"""Commands in 2.11BSD on the emulator, with files that go in and come back on tapes."""

import io
import shutil
import struct
import subprocess
import sys
import tarfile

RECORD = 10240  # of a tape
# The commands to the console of the emulator, up to the first prompt.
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


def commands(lines):
    """The lines of a script that type each command and wait for the prompt."""
    return "".join(f'cty send "{c}\\r"\nexpect "\\r\\nok:" --steps 900000000000\n' for c in lines)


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


def run(neokb11, disk, work, lines, files=None, results=None, keep=None, limit=None):
    """2.11BSD does the commands on a copy of `disk`, in the new directory `work`. The result is the output.

    The directory `files` goes to /usr/b, where the commands run. The commands can write an archive to /dev/rmt0: its
    files go into the new directory `results`. `keep` is the name for the disk after the run.
    A run ends with an error after `limit` seconds."""
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    shutil.copyfile(disk, work / "system.dsk")
    tape, script = "", commands(["PS1=ok:"])
    if files:
        with tarfile.open(work / "files.tar", "w", format=tarfile.USTAR_FORMAT) as t:
            t.add(files, ".", filter=lambda i: i.replace(uid=0, gid=0, uname="root", gname="wheel", deep=False))
        write_tape(work / "files.tap", (work / "files.tar").read_bytes())
        tape = "tape 0 mount files.tap\n"
        script += commands(["mkdir /usr/b; cd /usr/b; tar xf /dev/rmt0"])
    if results:
        script += "tape 0 mount new.tap --create\n"
    end = 'cty send "cd /; sync; sync; halt\\r"\nexpect "halting" --steps 9000000000\nquit\n'
    (work / "script").write_text(LOGIN.format(disk="system.dsk", tape=tape) + script + commands(lines) + end)
    command = [neokb11, "--no-control", "--script", "script"]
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
            t.extractall(part, filter="data")
        shutil.rmtree(results, ignore_errors=True)
        part.rename(results)
    if keep:
        (work / "system.dsk").rename(keep)
    shutil.rmtree(work)
    return text[text.index("PS1=ok:") :]
