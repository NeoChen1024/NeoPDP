//! DL11, a serial line (PH, pages 4-136 to 4-141): that of the console terminal, and a
//! second one. The addresses and the vectors here are those of the console.

use std::collections::VecDeque;

use crate::Time;
use crate::devregs::dl11::{RBUF, RCSR, VECTOR_RECEIVE, VECTOR_TRANSMIT, XBUF, XCSR, rcsr, xcsr};

/// The time of one character: 10 bits at 9600 bits per second, a speed of the
/// DL11 (PH, page 4-136).
const CHARACTER: Time = 1_000_000 * 10 / 9600;

#[derive(Default)]
pub struct Dl11 {
    /// The characters that the terminal sends. One goes away when the program reads it.
    input: VecDeque<u8>,
    /// The time of the next character. The terminal waits while DONE is on, so
    /// that no character is lost: there is no overrun.
    receive_at: Time,
    buffer: u8,
    /// The buffer has the first character of `input`, and the program has not read it. If
    /// the program clears DONE without a read, the character comes again.
    unread: bool,
    done: bool,
    receive_enable: bool,
    receive_request: bool,
    /// The end of the character in the transmitter.
    transmit_at: Option<Time>,
    transmitting: u8,
    transmit_enable: bool,
    transmit_request: bool,
    maintenance: bool,
    /// All characters that the terminal received.
    pub output: Vec<u8>,
    /// The time of the last one.
    pub output_at: Time,
}

impl Dl11 {
    pub(crate) fn type_text(&mut self, text: &[u8], now: Time) {
        if self.input.is_empty() {
            self.receive_at = self.receive_at.max(now + CHARACTER);
        }
        self.input.extend(text);
    }

    /// No character waits, and the program has read the last one.
    pub fn input_done(&self) -> bool {
        self.input.is_empty() && !self.done
    }

    /// The characters that wait for the program.
    pub fn waiting(&self) -> usize {
        self.input.len()
    }

    /// The time at which the next character of the terminal is complete.
    fn next_input(&self) -> Time {
        if self.input.is_empty() || self.done || self.maintenance {
            Time::MAX
        } else {
            self.receive_at
        }
    }

    pub(crate) fn next(&self) -> Time {
        self.next_input().min(self.transmit_at.unwrap_or(Time::MAX))
    }

    pub(crate) fn event(&mut self, now: Time) {
        if self.transmit_at.is_some_and(|t| now >= t) {
            self.transmit_at = None;
            self.transmit_request = self.transmit_enable;
            if self.maintenance {
                self.receive(self.transmitting, false);
            }
        }
        if now >= self.next_input()
            && let Some(&c) = self.input.front()
        {
            self.receive_at = now + CHARACTER;
            self.receive(c, true);
        }
    }

    fn receive(&mut self, c: u8, line: bool) {
        self.buffer = c;
        self.unread = line;
        self.done = true;
        self.receive_request = self.receive_enable;
    }

    fn clear_done(&mut self) {
        self.done = false;
        self.receive_request = false;
    }

    /// An access to RBUF.
    fn take(&mut self) {
        if std::mem::take(&mut self.unread) {
            self.input.pop_front();
        }
        self.clear_done();
    }

    /// The word of a read of RBUF, without its effect.
    pub(crate) fn peek_data(&self) -> u16 {
        self.buffer.into()
    }

    /// The status registers do not depend on the time: no character is on its way.
    pub(crate) fn is_quiet(&self) -> bool {
        !self.maintenance && self.input.is_empty()
    }

    /// A character is on the line to the receiver.
    fn active(&self, now: Time) -> bool {
        if self.maintenance {
            self.transmit_at.is_some()
        } else {
            self.next_input() < now + CHARACTER
        }
    }

    pub(crate) fn read(&mut self, address: u32, now: Time) -> u16 {
        let bit = |on: bool, mask: u16| if on { mask } else { 0 };
        match address {
            RCSR => {
                bit(self.active(now), rcsr::ACTIVE)
                    | bit(self.done, rcsr::DONE)
                    | bit(self.receive_enable, rcsr::IE)
            }
            RBUF => {
                self.take();
                self.buffer.into()
            }
            XCSR => {
                bit(self.transmit_at.is_none(), xcsr::READY)
                    | bit(self.transmit_enable, xcsr::IE)
                    | bit(self.maintenance, xcsr::MAINT)
            }
            _ => 0,
        }
    }

    pub(crate) fn write(&mut self, address: u32, word: u16, mask: u16, now: Time) {
        // All bits that a program writes are in the low byte.
        if mask & 1 == 0 {
            return;
        }
        match address {
            RCSR => {
                let enable = word & rcsr::IE != 0;
                if word & rcsr::ENABLE != 0 {
                    self.clear_done();
                }
                let on = enable && !self.receive_enable && self.done;
                self.receive_request = enable && (self.receive_request || on);
                self.receive_enable = enable;
            }
            RBUF => self.take(),
            XCSR => {
                let enable = word & xcsr::IE != 0;
                let on = enable && !self.transmit_enable && self.transmit_at.is_none();
                self.transmit_request = enable && (self.transmit_request || on);
                self.transmit_enable = enable;
                self.maintenance = word & xcsr::MAINT != 0;
            }
            XBUF => {
                self.transmitting = word as u8;
                self.transmit_at = Some(now + CHARACTER);
                self.transmit_request = false;
                if !self.maintenance {
                    self.output.push(self.transmitting);
                    self.output_at = now;
                }
            }
            _ => {}
        }
    }

    pub(crate) fn request(&self) -> bool {
        self.receive_request || self.transmit_request
    }

    /// The receiver has priority (PH, page 4-136).
    pub(crate) fn acknowledge(&mut self) -> u16 {
        if std::mem::take(&mut self.receive_request) {
            VECTOR_RECEIVE
        } else {
            self.transmit_request = false;
            VECTOR_TRANSMIT
        }
    }

    pub(crate) fn reset(&mut self) {
        self.clear_done();
        self.receive_enable = false;
        self.transmit_at = None;
        self.transmit_enable = false;
        self.transmit_request = false;
        self.maintenance = false;
    }
}
