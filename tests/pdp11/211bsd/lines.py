"""`make bsd-lines` (docs/pdp11/architecture.md, "Tests").

Usage: lines.py NEOKB11 DISK DIR

2.11BSD has a login on each of the 8 lines of the DZ11. A Telnet client on each line logs in and
sends a text. 2.11BSD echoes it, and tee(1) sends each row back and writes it into a file. Then
the client gets the file. All lines work at the same time. All connections stay on the loopback
interface.
"""

import json
import random
import shutil
import socket
import string
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from guest import copy_disk
from net import login

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "common"))

from live import TIMEOUT, Live, fail  # noqa: E402

# The speed of each line. The machine does a million instructions in a second of its devices, so it
# cannot take the input of 8 lines with 9600 bits per second.
SPEEDS = (2400, 1200, 1800, 2400, 1200, 1800, 2400, 1200)
LINES = len(SPEEDS)
IAC = 255
PROMPT = b"\r\nok:"


class Client:
    """A client that accepts all options of the server without an answer."""

    def __init__(self, line, port):
        self.line = line
        self.data = b""
        self.socket = socket.create_connection(("127.0.0.1", port), TIMEOUT)

    def send(self, text):
        self.socket.sendall(text)

    def until(self, text):
        """The output up to the end of `text`."""
        while (end := self.data.find(text)) < 0:
            try:
                b = self.socket.recv(4096)
            except TimeoutError:
                b = b""
            if not b:
                fail(f"line {self.line}: no {text!r}: {self.data[-300:]!r}")
            self.data += b
            while (k := self.data.find(IAC)) >= 0 and len(self.data) >= k + 3:
                self.data = self.data[:k] + self.data[k + 3 :]
        end += len(text)
        got, self.data = self.data[:end], self.data[end:]
        return got


def checksum(data):
    """That of sum(1) of 2.11BSD."""
    s = 0
    for b in data:
        s = ((s >> 1) + ((s & 1) << 15) + b) & 0xFFFF
    return s


def work(line, port):
    r = random.Random(line)
    rows = ["".join(r.choices(string.ascii_letters + string.digits + " .,:;+-*/=()", k=70)).encode() for _ in range(60)]
    c = Client(line, port)
    c.until(b"login: ")
    c.send(b"root\r")
    c.until(b"\n# ")
    c.send(b"PS1=ok:; stty " + str(SPEEDS[line]).encode() + b"; tty\r")
    if f"\r\n/dev/tty{line:02}\r\n".encode() not in (got := c.until(PROMPT)):
        fail(f"line {line}: another terminal: {got!r}")
    name = f"/tmp/line{line}".encode()
    c.send(b"tee " + name + b"\r")
    c.until(b"\r\n")
    for row in rows:
        c.send(row + b"\r")
        # 2.11BSD has room for 255 characters that no program has read, and its XON can come too early
        # (ttread looks only at the row that is not complete). So the next row waits for tee.
        for source in "the terminal", "tee":
            if (got := c.until(b"\r\n")) != row + b"\r\n":
                fail(f"line {line}: {row!r} comes back from {source} as {got!r}")
    c.send(b"\x04")
    c.until(b"ok:")
    c.send(b"sum " + name + b"; cat " + name + b"\r")
    c.until(b"\r\n")
    got = c.until(PROMPT)
    text = b"".join(row + b"\n" for row in rows)
    if int(got.split()[0]) != checksum(text):
        fail(f"line {line}: the sum is {got.split()[0]}, not {checksum(text)}")
    if got[got.index(b"\n") + 1 : -len(b"ok:")] != text.replace(b"\n", b"\r\n"):
        fail(f"line {line}: another text comes back: {got!r}")
    return c, len(text)


def main():
    neokb11, disk, where = sys.argv[1], sys.argv[2], Path(sys.argv[3])
    shutil.rmtree(where, ignore_errors=True)
    where.mkdir(parents=True)
    (where / "bsd.toml").write_text('[disk.0]\nimage = "system.dsk"\n[boot]\ndevice = "disk"\nunit = 0\n')
    copy_disk(disk, where / "system.dsk")
    bsd = Live(neokb11, where, "bsd.toml")
    try:
        bsd.wait()
        for line in range(LINES):
            bsd.control("dz", "line", str(line), "listen", "127.0.0.1:0")
        show = json.loads(bsd.control("--json", "dz", "show"))["result"]
        ports = [int(line["listen"].rsplit(":", 1)[1]) for line in show["lines"]]
        login(bsd)
        start = time.monotonic()
        with ThreadPoolExecutor(LINES) as pool:
            clients, sizes = zip(*pool.map(work, range(LINES), ports))
        seconds = time.monotonic() - start
        # Without its client, the line has no carrier: the session ends, and the next client gets a new
        # login. The driver of 2.11BSD looks at the carrier one time in a second.
        clients[3].socket.close()
        clients[4].send(b"while who | grep tty03 > /dev/null; do sleep 1; done; who | grep -c tty0\r")
        clients[4].until(b"\r\n7\r\nok:")
        Client(3, ports[3]).until(b"login: ")
        if b"overflow" in bsd.output():
            fail(f"2.11BSD lost characters: {where / 'out.txt'}")
        bsd.control("quit")
        bsd.process.wait(TIMEOUT)
    finally:
        bsd.process.kill()
    (where / "system.dsk").unlink()
    print(f"bsd-lines: {LINES} logins, {sum(sizes)} characters to 2.11BSD, and back three times, in {seconds:.0f} s")


if __name__ == "__main__":
    main()
