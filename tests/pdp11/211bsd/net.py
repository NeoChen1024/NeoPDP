"""`make bsd-net` (docs/pdp11/architecture.md, "Tests").

Usage: net.py NEOKB11 DISK DIR INTERFACE

2.11BSD has a network on INTERFACE: `slip`, the line of the second DL11, or `deuna`.
Programs of this computer and 2.11BSD connect to each other. All connections stay on the
loopback interface. The TCP of 2.11BSD and that of the host are the two ends, so each checks
the NAT between them.
"""

import ftplib
import io
import json
import shutil
import socket
import sys
import threading
import time
from pathlib import Path

from guest import copy_disk

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "common"))

from live import TIMEOUT, Live, fail, free_port, read_until  # noqa: E402

# The ports of the services of 2.11BSD that the NAT forwards.
SERVICES = {"echo": 7, "ftp": 21, "telnet": 23, "finger": 79}
# The name of each interface in 2.11BSD, and the command that starts it. /etc/netstart
# starts the DEUNA.
INTERFACES = {
    "slip": ("sl0", "slattach /dev/ttyl1 9600; ifconfig sl0 10.0.2.15 10.0.2.2; route add default 10.0.2.2 1"),
    "deuna": ("de0", ""),
}
PROMPT = "\nok:"
PASSWORD = "Massbus-70"
ROUND_TRIPS = 200
IAC, DONT, DO, WONT, WILL = 255, 254, 253, 252, 251
ECHO, SUPPRESS_GO_AHEAD = 1, 3


def login(bsd):
    """Boots, and logs in on the console."""
    bsd.expect("Boot from ")
    bsd.expect(": ")
    bsd.type("\\r", "\n# ")
    bsd.type("\\x04", "\nlogin: ")
    bsd.type("root\\r", "\n# ")
    bsd.type("PS1=ok:\\r", PROMPT)


def boot(bsd, start):
    login(bsd)
    if start:
        bsd.type(start + "\\r", "add net default: gateway 10.0.2.2\nok:")
    bsd.type("ping -c 3 10.0.2.2\\r", "3 packets received, 0% packet loss")
    bsd.expect(PROMPT)


def echo(port):
    """All values of a byte, in the two directions at the same time."""
    data = bytes(k * k % 257 % 256 for k in range(100_000))
    back = b""
    with socket.create_connection(("127.0.0.1", port), TIMEOUT) as s:
        threading.Thread(target=s.sendall, args=(data,), daemon=True).start()
        while len(back) < len(data):
            b = s.recv(65536)
            if not b:
                break
            back += b
    if back != data:
        fail(f"echo: {len(data)} bytes, {len(back)} other bytes back")


def round_trips(port):
    """2.11BSD handles a packet when it comes. If it waits for the next tick of its clock, each round trip takes 1/60 s.

    The best of three, because the host can have other work."""
    best = TIMEOUT
    with socket.create_connection(("127.0.0.1", port), TIMEOUT) as s:
        s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        for _ in range(3):
            start = time.monotonic()
            for k in range(ROUND_TRIPS):
                s.sendall(bytes([k]))
                if s.recv(1) != bytes([k]):
                    fail("echo: another byte back")
            best = min(best, time.monotonic() - start)
    if best > ROUND_TRIPS / 60 / 2:
        fail(f"{ROUND_TRIPS} round trips took {best:.2f} s: 2.11BSD waits for its clock")
    return best / ROUND_TRIPS


def telnet(port, name):
    """A login. The client takes the two usual options of the server. If it refuses ECHO, the
    server sets the mode of the terminal, and that removes the text on its way."""
    with socket.create_connection(("127.0.0.1", port), TIMEOUT) as s:
        text = b""
        while b"login: " not in text:
            text += s.recv(4096)
            while (k := text.find(IAC)) >= 0 and len(text) >= k + 3:
                verb, option = text[k + 1], text[k + 2]
                if verb == DO:
                    s.sendall(bytes([IAC, WONT, option]))
                elif verb == WILL:
                    s.sendall(bytes([IAC, DO if option in (ECHO, SUPPRESS_GO_AHEAD) else DONT, option]))
                text = text[:k] + text[k + 3 :]
        s.sendall(b"root\r")
        read_until(s, b"# ")
        s.sendall(f"stty -echo; netstat -in | grep {name}; tty\r".encode())
        # One read can have the output of both programs.
        text = read_until(s, b"/dev/ttyp")
        if b"10.0.2.15" not in text:
            fail(f"netstat does not show the address: {text!r}")


class Ftp(ftplib.FTP):
    """2.11BSD opens the data connections. 127.0.0.1 is its own loopback interface, so the
    client gives the address of the gateway."""

    def makeport(self):
        listener = socket.create_server(("127.0.0.1", 0))
        listener.settimeout(TIMEOUT)
        self.sendport("10.0.2.2", listener.getsockname()[1])
        return listener


def files(bsd, port):
    """A file to 2.11BSD and back."""
    data = bytes(k * k % 251 for k in range(200_000))
    # Its FTP server takes no user without a password, and not the users of a list.
    bsd.type("cp /dev/null /etc/ftpusers; passwd\\r", "New password:")
    bsd.type(PASSWORD + "\\r", "Retype new password:")
    bsd.type(PASSWORD + "\\r", PROMPT)
    with Ftp() as f:
        f.connect("127.0.0.1", port, timeout=TIMEOUT)
        f.login("root", PASSWORD)
        f.set_pasv(False)
        f.storbinary("STOR /tmp/x", io.BytesIO(data))
        back = io.BytesIO()
        f.retrbinary("RETR /tmp/x", back.write)
    if back.getvalue() != data:
        fail(f"FTP: {len(data)} bytes, {len(back.getvalue())} other bytes back")


def from_bsd(bsd):
    """Connections of 2.11BSD: to the gateway, which is this computer, and to a port
    without a program."""
    with socket.create_server(("127.0.0.1", 0)) as listener:
        port = listener.getsockname()[1]

        def serve():
            with listener.accept()[0] as s:
                s.sendall(b"hello from the host\r\n")
                read_until(s, b"\n")
                s.sendall(b"goodbye\r\n")

        threading.Thread(target=serve, daemon=True).start()
        bsd.type(f"telnet 10.0.2.2 {port}\\r", "hello from the host")
        bsd.type("hello\\r", "goodbye\nConnection closed by foreign host.\nok:")
    bsd.type(f"telnet 10.0.2.2 {port}\\r", "Connection refused")


def main():
    neokb11, disk, where, interface = sys.argv[1], sys.argv[2], Path(sys.argv[3]), sys.argv[4]
    name, start = INTERFACES[interface]
    shutil.rmtree(where, ignore_errors=True)
    where.mkdir(parents=True)
    ports = {name: free_port() for name in SERVICES}
    forward = "".join(f"{ports[k]} = {p}\n" for k, p in SERVICES.items())
    (where / "bsd.toml").write_text(
        '[disk.0]\nimage = "system.dsk"\n[boot]\ndevice = "disk"\nunit = 0\n' f"[{interface}]\n[{interface}.forward]\n{forward}"
    )
    copy_disk(disk, where / "system.dsk")
    bsd = Live(neokb11, where, "bsd.toml")
    try:
        bsd.wait()
        boot(bsd, start)
        with socket.create_connection(("127.0.0.1", ports["finger"])) as s:
            s.sendall(b"root\r\n")
            read_until(s, b"Shell: /bin/sh")
        echo(ports["echo"])
        trip = round_trips(ports["echo"]) if interface == "deuna" else None
        telnet(ports["telnet"], name)
        files(bsd, ports["ftp"])
        from_bsd(bsd)
        show = json.loads(bsd.control("--json", interface, "show"))["result"]
        bsd.control("quit")
        bsd.process.wait(TIMEOUT)
    finally:
        bsd.process.kill()
    (where / "system.dsk").unlink()
    print(
        f"bsd-net, {interface}: FINGER, echo, TELNET and FTP to 2.11BSD, TELNET from 2.11BSD;",
        f"{show['from_guest']} datagrams from 2.11BSD, {show['to_guest']} to 2.11BSD"
        + (f"; a round trip of {trip * 1000:.1f} ms" if trip else ""),
    )


if __name__ == "__main__":
    main()
