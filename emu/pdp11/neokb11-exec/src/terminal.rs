//! The terminal of the program. The terminal of the host gives each key at once, and this module does what the kernel of
//! 2.11BSD does with them: the lines, the echo and the signals (`/usr/src/sys/sys/tty.c`, `/usr/include/sys/ioctl.h`).

use std::collections::VecDeque;
use std::io::{IsTerminal, Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use crate::process::{SIGINT, SIGQUIT};

const CBREAK: u16 = 0x2;
const ECHO: u16 = 0x8;
const CRMOD: u16 = 0x10;
const RAW: u16 = 0x20;
const ANYP: u16 = 0xc0;
/// These are in the high word of the flags.
const CRTBS: u16 = 0x1;
const CRTERA: u16 = 0x4;
const LITOUT: u16 = 0x20;
const CRTKIL: u16 = 0x400;
const CTLECH: u16 = 0x1000;
/// The number for 9600 bits each second. With it, `vi` uses the complete screen.
const SPEED: u8 = 13;
const LINE_DISCIPLINE: u16 = 2;

const fn control(c: u8) -> u8 {
    c & 0o37
}

/// What a program can change with `ioctl`.
#[derive(Clone)]
pub struct Modes {
    pub speeds: [u8; 2],
    pub erase: u8,
    pub kill: u8,
    pub flags: u16,
    pub local: u16,
    /// The keys for the signals, for stop and start, for the end of the file, and for the end of a line.
    pub keys: [u8; 6],
    /// The keys to suspend, to print the line again, to erase a word, and so on.
    pub more_keys: [u8; 6],
    pub discipline: u16,
    /// The processes that get the signals.
    pub group: u16,
}

impl Modes {
    fn new(group: u16) -> Self {
        Self {
            speeds: [SPEED; 2],
            erase: 0o177,
            kill: control(b'U'),
            flags: ECHO | CRMOD | ANYP,
            local: CRTBS | CRTERA | CRTKIL | CTLECH,
            keys: [
                control(b'C'),
                control(b'\\'),
                control(b'Q'),
                control(b'S'),
                control(b'D'),
                0o377,
            ],
            more_keys: b"ZYROWV".map(control),
            discipline: LINE_DISCIPLINE,
            group,
        }
    }
}

/// The keys, without the terminal of the host.
pub struct Line {
    pub modes: Modes,
    /// The line that is not complete.
    line: Vec<u8>,
    /// One read gets no more than one of these. An empty one is the end of the file.
    ready: VecDeque<Vec<u8>>,
    /// The next key has no special function.
    literal: bool,
}

impl Line {
    pub fn new(group: u16) -> Self {
        Self {
            modes: Modes::new(group),
            line: Vec::new(),
            ready: VecDeque::new(),
            literal: false,
        }
    }

    /// The bytes for the screen.
    pub fn output(&self, bytes: &[u8]) -> Vec<u8> {
        let modes = &self.modes;
        if modes.flags & RAW != 0 || modes.local & LITOUT != 0 || modes.flags & CRMOD == 0 {
            return bytes.to_vec();
        }
        let mut all = Vec::with_capacity(bytes.len() + 16);
        for &byte in bytes {
            if byte == b'\n' {
                all.push(b'\r');
            }
            all.push(byte);
        }
        all
    }

    fn echo(&self, byte: u8, screen: &mut Vec<u8>) {
        if self.modes.flags & ECHO != 0 {
            match byte {
                b'\n' | b'\t' => screen.extend(self.output(&[byte])),
                0..0o40 | 0o177 if self.modes.local & CTLECH != 0 => {
                    screen.extend([b'^', byte ^ 0o100])
                }
                _ => screen.push(byte),
            }
        }
    }

    /// Takes the last byte of the line away, also from the screen.
    fn erase(&mut self, screen: &mut Vec<u8>) {
        if let Some(byte) = self.line.pop()
            && self.modes.flags & ECHO != 0
        {
            let width = if byte < 0o40 || byte == 0o177 { 2 } else { 1 };
            screen.extend(b"\x08 \x08".repeat(width));
        }
    }

    /// One key. The result is the signal that it sends. `screen` gets the echo.
    pub fn key(&mut self, byte: u8, screen: &mut Vec<u8>) -> Option<usize> {
        let modes = &self.modes;
        if modes.flags & RAW != 0 {
            self.ready.push_back(vec![byte]);
            return None;
        }
        let byte = if byte == b'\r' && modes.flags & CRMOD != 0 {
            b'\n'
        } else {
            byte
        };
        let literal = std::mem::take(&mut self.literal);
        let is = |key: u8| !literal && key != 0o377 && byte == key;
        let [suspend, _, _, _, word, next] = modes.more_keys;
        let signal = if is(modes.keys[0]) {
            Some(SIGINT)
        } else if is(modes.keys[1]) {
            Some(SIGQUIT)
        } else {
            None
        };
        if signal.is_some() {
            self.echo(byte, screen);
            self.line.clear();
            self.ready.clear();
            return signal;
        }
        // No process can stop, and the output does not wait.
        if is(suspend) || is(modes.keys[2]) || is(modes.keys[3]) {
            return None;
        }
        if modes.flags & CBREAK != 0 {
            self.echo(byte, screen);
            self.ready.push_back(vec![byte]);
            return None;
        }
        if is(next) {
            self.literal = true;
        } else if is(modes.erase) || is(0o10) {
            self.erase(screen);
        } else if is(modes.kill) {
            while !self.line.is_empty() {
                self.erase(screen);
            }
        } else if is(word) {
            while self.line.last() == Some(&b' ') {
                self.erase(screen);
            }
            while self.line.last().is_some_and(|&b| b != b' ') {
                self.erase(screen);
            }
        } else if is(modes.keys[4]) {
            self.ready.push_back(std::mem::take(&mut self.line));
        } else {
            self.echo(byte, screen);
            self.line.push(byte);
            if byte == b'\n' || is(modes.keys[5]) {
                self.ready.push_back(std::mem::take(&mut self.line));
            }
        }
        None
    }

    /// The mode changed: a program that reads each key also gets the part of a line.
    pub fn changed(&mut self, flush: bool) {
        if flush {
            self.line.clear();
            self.ready.clear();
        } else if self.modes.flags & (RAW | CBREAK) != 0 && !self.line.is_empty() {
            self.ready.push_back(std::mem::take(&mut self.line));
        }
    }

    /// The bytes that a read gets now.
    pub fn read(&mut self, count: usize) -> Option<Vec<u8>> {
        let first = self.ready.front_mut()?;
        let rest = first.split_off(count.min(first.len()));
        let bytes = std::mem::replace(first, rest);
        if first.is_empty() {
            self.ready.pop_front();
        }
        Some(bytes)
    }

    pub fn count(&self) -> usize {
        self.ready.iter().map(Vec::len).sum()
    }
}

/// The terminal of the host.
pub struct Terminal {
    pub line: Line,
    keys: Receiver<Vec<u8>>,
    closed: bool,
}

impl Terminal {
    /// The terminal, if the input of this program is one.
    pub fn open(group: u16) -> Option<Self> {
        if !std::io::stdin().is_terminal() || crossterm::terminal::enable_raw_mode().is_err() {
            return None;
        }
        let (send, keys) = channel();
        std::thread::spawn(move || {
            let mut buffer = [0; 256];
            while let Ok(count @ 1..) = std::io::stdin().read(&mut buffer) {
                if send.send(buffer[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        Some(Self {
            line: Line::new(group),
            keys,
            closed: false,
        })
    }

    /// Takes the new keys, and waits for them for some time. The result is the signals that they send, or nothing without
    /// a new key.
    pub fn keys(&mut self, wait: Option<Duration>) -> Option<Vec<usize>> {
        let bytes = match wait {
            None => self.keys.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(time) => self.keys.recv_timeout(time),
        };
        match bytes {
            Ok(bytes) => {
                let mut screen = Vec::new();
                let signals = bytes
                    .iter()
                    .filter_map(|&b| self.line.key(b, &mut screen))
                    .collect();
                let _ = self.show(&screen);
                Some(signals)
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                let first = !std::mem::replace(&mut self.closed, true);
                first.then(Vec::new)
            }
        }
    }

    /// No more keys come.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    fn show(&self, bytes: &[u8]) -> std::io::Result<()> {
        let mut out = std::io::stdout().lock();
        out.write_all(bytes)?;
        out.flush()
    }

    pub fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        self.show(&self.line.output(bytes))
    }

    /// The lines and the columns.
    pub fn size() -> [u16; 2] {
        crossterm::terminal::size().map_or([24, 80], |(columns, lines)| [lines, columns])
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(line: &mut Line, text: &[u8]) -> (Vec<u8>, Vec<usize>) {
        let mut screen = Vec::new();
        let signals = text
            .iter()
            .filter_map(|&b| line.key(b, &mut screen))
            .collect();
        (screen, signals)
    }

    #[test]
    fn a_line() {
        let mut line = Line::new(2);
        let (screen, _) = keys(&mut line, b"ax\x7fbc de\x17\x16\x03");
        assert_eq!(line.read(10), None);
        assert_eq!(screen, b"ax\x08 \x08bc de\x08 \x08\x08 \x08^C");
        assert_eq!(keys(&mut line, b"\r").0, b"\r\n");
        assert_eq!(keys(&mut line, b"wrong\x15ok\x04\x04").1, []);
        assert_eq!(line.read(4).unwrap(), b"abc ");
        assert_eq!(line.read(10).unwrap(), b"\x03\n");
        assert_eq!(line.read(10).unwrap(), b"ok");
        assert_eq!(line.read(10).unwrap(), b"");
        assert_eq!(line.read(10), None);
    }

    #[test]
    fn signals_and_modes() {
        let mut line = Line::new(2);
        assert_eq!(keys(&mut line, b"abc\x03\x1c").1, [SIGINT, SIGQUIT]);
        keys(&mut line, b"xy");
        line.modes.flags = CBREAK | CRMOD;
        line.changed(false);
        assert_eq!(keys(&mut line, b"\r\x7f").0, b"");
        assert_eq!(
            [10; 4].map(|n| line.read(n)),
            [
                Some(b"xy".to_vec()),
                Some(vec![b'\n']),
                Some(vec![0o177]),
                None
            ]
        );
        line.modes.flags = RAW | ECHO;
        assert_eq!(keys(&mut line, b"\x03\r"), (vec![], vec![]));
        assert_eq!(
            [1; 2].map(|n| line.read(n)),
            [Some(vec![3]), Some(vec![b'\r'])]
        );
        assert_eq!(line.output(b"a\n"), b"a\n");
    }
}
