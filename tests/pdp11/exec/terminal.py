"""neokb11-exec at a terminal, for exec.py: the shell with its keys for corrections and signals, and `vi`."""

import fcntl
import os
import pty
import select
import signal
import struct
import sys
import termios
import time


class Session:
    """A program at a terminal of 24 lines."""

    def __init__(self, command):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("4H", 24, 80, 0, 0))
            os.execv(command[0], command)
        self.screen = b""

    def expect(self, text, limit=10):
        """Waits for a text behind the last one."""
        end = time.monotonic() + limit
        while text not in self.screen:
            if not select.select([self.fd], [], [], max(0, end - time.monotonic()))[0]:
                sys.exit(f"no {text!r} in {self.screen!r}")
            try:
                self.screen += os.read(self.fd, 4096)
            except OSError:
                sys.exit(f"the end, without {text!r} in {self.screen!r}")
        before, self.screen = self.screen.split(text, 1)
        return before

    def type(self, keys):
        os.write(self.fd, keys)

    def status(self, limit=10):
        """The status at the end. Until then, the program can write."""
        end = time.monotonic() + limit
        while time.monotonic() < end:
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                return os.waitstatus_to_exitcode(status)
            if select.select([self.fd], [], [], 0.05)[0]:
                try:
                    self.screen += os.read(self.fd, 4096)
                except OSError:
                    time.sleep(0.01)
        os.kill(self.pid, signal.SIGKILL)
        sys.exit(f"the program does not end: {self.screen[-600:]!r}")


def shell(command, work):
    s = Session(command + ["sh"])
    s.expect(b"# ")
    s.type(b"echo wrogn\x7f\x7fng; stty\r")
    s.expect(b"\r\nwrong\r\n")
    s.expect(b"speed 9600 baud")
    s.expect(b"# ")
    # The signal ends the program, and not the shell.
    s.type(b"cat\r")
    s.type(b"one\r")
    s.expect(b"one\r\none\r\n")
    s.type(b"\x03")
    s.expect(b"# ")
    s.type(b"while :; do :; done\r")
    s.type(b"\x03")
    s.expect(b"# ")
    s.type(b"cat >typed\rtwo\r\x04")
    s.expect(b"# ")
    # In this shell, `exit` ends only a script (`exitsh` in /usr/src/bin/sh/error.c).
    s.type(b"(exit 5)\r")
    s.expect(b"# ")
    s.type(b"\x04")
    if s.status() != 5:
        sys.exit("the shell gave a wrong status")
    if (work / "typed").read_text() != "two\n":
        sys.exit("the file of cat is wrong")
    (work / "typed").unlink()


# Joins two lines, changes a word, deletes lines, deletes one more and takes that back, adds a line, and does commands of ex.
VI = r"Jwcwchanged\x1b50G3dddduGonew\x1b:1,5s/line/LINE/\r:wq\r"


def vi(command):
    """`vi` changes the file `text` with the keys above. exec.py does the same in 2.11BSD."""
    s = Session(command + ["vi", "text"])
    # The complete screen, and then the name and the size of the file in the last line.
    screen = s.expect(b"line 23") + b"\r"
    if not all(b"line %d\r" % n in screen for n in range(2, 23)):
        sys.exit(f"vi shows {screen!r}")
    s.expect(b'"text" 100 lines')
    s.type(VI.encode().decode("unicode_escape").encode())
    if s.status() != 0:
        sys.exit("vi gave a wrong status")
