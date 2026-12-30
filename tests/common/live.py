"""For the tests that connect to a machine that runs with `--pace normal`."""

import random
import socket
import subprocess
import sys
import time
from pathlib import Path

# In seconds, also for a computer with much other work.
TIMEOUT = 90


def fail(text):
    sys.exit(f"{Path(sys.argv[0]).stem}: {text}")


class Live:
    """The running machine, with its console through the control socket."""

    def __init__(self, program, where, *arguments):
        self.program = program
        self.where = where
        self.start = 0
        with open(where / "out.txt", "wb") as out:
            command = [program, "run", *arguments, "--pace", "normal"]
            self.process = subprocess.Popen(command, cwd=where, stdin=subprocess.DEVNULL, stdout=out)

    def wait(self):
        """Until the control socket answers."""
        command = [self.program, "ctl", "cpu", "show"]
        end = time.monotonic() + TIMEOUT
        while subprocess.run(command, cwd=self.where, capture_output=True).returncode != 0:
            if self.process.poll() is not None or time.monotonic() > end:
                fail(f"the machine did not start: {self.where / 'out.txt'}")
            time.sleep(0.1)

    def control(self, *command):
        r = subprocess.run([self.program, "ctl", *command], cwd=self.where, capture_output=True, text=True)
        if r.returncode != 0:
            fail(f"{command}: {r.stdout}{r.stderr}")
        return r.stdout

    def output(self):
        return (self.where / "out.txt").read_bytes().replace(b"\r", b"")

    def type(self, text, answer):
        """Type `text`, then wait for `answer` in the new output of the console."""
        self.start = len(self.output())
        self.control("cty", "send", text)
        self.expect(answer)

    def expect(self, answer):
        """Wait for `answer` in the output after the last `type`."""
        end = time.monotonic() + TIMEOUT
        while answer.encode() not in self.output()[self.start :]:
            if time.monotonic() > end:
                fail(f"no {answer!r}: {self.output()[self.start:]!r}")
            time.sleep(0.05)


def read_until(s, text):
    s.settimeout(TIMEOUT)
    data = b""
    while text not in data:
        try:
            b = s.recv(4096)
        except TimeoutError:
            b = b""
        if not b:
            fail(f"the connection gave no {text!r}: {data!r}")
        data += b
    return data


# The ports that this program gave already. Nobody has them until the machine starts, so the host can
# give one of them again.
given = set()


def free_port():
    """A port that nobody has, and another one for each call.

    Linux gives the ports from 32768 on to outgoing connections. Another program could then get the port before the emulator
    opens it, so this one is below them."""
    while True:
        port = random.randrange(20000, 32768)
        if port in given:
            continue
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", port))
            except OSError:
                continue
        given.add(port)
        return port
