//! The DZ11 asynchronous multiplexer, 8 lines.
//!
//! Source: **[manual]** DZ11 User's Guide, EK-DZ110-UG-002, 3.2 and 3.3 ("UG").
//!
//! - Receive: characters go into a silo of 64 entries. RBUF gives the oldest one.
//!   RDONE says that the silo is not empty. With SAE, the receiver interrupts after 16
//!   characters (SA) and not for each one.
//! - Transmit: the scanner finds the enabled line with the highest number that has an
//!   empty transmit buffer. Then TRDY is on, and TLINE has the number of the line. A
//!   write of TDR sends a character on it. Each line has two buffers: the transmit
//!   buffer is empty again when its character goes to the shift register.
//! - LPR gives the time of a character. The guide has no speed for the code 15. DSDZA,
//!   the diagnostic of the KS10, wants it to be faster than 9600. 19200 is a choice.
//! - Maintenance: each line gets its own output as input.
//!
//! Each line has a queue in each direction for a terminal of the host. A line without a
//! terminal has no carrier, and its output goes nowhere. The break bits of TDR do
//! nothing, and a character has no parity or framing error: the queues have only
//! characters.

use std::collections::VecDeque;

use crate::devregs::dz11 as d;

const SILO: usize = 64;
const ALARM: u8 = 16;
/// The speeds, in 0.1 bits per second (UG, Table 3-4).
const SPEEDS: [u64; 16] = [
    500, 750, 1100, 1345, 1500, 3000, 6000, 12000, 18000, 20000, 24000, 36000, 48000, 72000, 96000,
    192000,
];

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Line {
    /// Characters from the terminal that the receiver does not have.
    pub input: VecDeque<u8>,
    /// Characters for the terminal.
    pub output: Vec<u8>,
    /// A terminal is connected (carrier detect).
    pub carrier: bool,
    /// The terminal does not take more output (a flow control of the host, not of
    /// the DZ11): the scanner passes over the line.
    pub hold: bool,
    /// The line parameters as written, without the line number.
    pub lpr: u16,
    /// The transmit buffer is empty from this time on.
    pub empty_at: u64,
    /// The last character in the transmitter ends at this time.
    pub idle_at: u64,
    /// The characters in the transmitter in the maintenance mode, with their ends.
    looped: VecDeque<(u64, u8)>,
    /// The receiver can have the next character of the terminal at this time.
    receive_at: u64,
    /// The character in the receiver while the silo is full.
    waiting: Option<u16>,
}

impl Line {
    fn receiver_on(&self) -> bool {
        self.lpr & d::rbuf::LPR_RXON != 0
    }

    /// The number of data bits of a character.
    fn length(&self) -> u32 {
        5 + u32::from((self.lpr & d::rbuf::LPR_LEN) >> d::rbuf::LPR_LEN_LSB)
    }

    /// The time of one character, if a second has `second` units.
    fn character(&self, second: u64) -> u64 {
        let on = |bit: u16| u64::from(self.lpr & bit != 0);
        // In half bits: 5 data bits with the stop code have 1.5 stop bits.
        let stop = match (on(d::rbuf::LPR_STOP), self.length()) {
            (0, _) => 2,
            (_, 5) => 3,
            _ => 4,
        };
        let halves = 2 * (1 + u64::from(self.length()) + on(d::rbuf::LPR_PAR)) + stop;
        let speed = (self.lpr & d::rbuf::LPR_SPEED) >> d::rbuf::LPR_SPEED_LSB;
        second * halves * 5 / SPEEDS[usize::from(speed)]
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Dz11 {
    /// CSR, without RDONE and SA.
    pub csr: u16,
    pub tcr: u16,
    pub silo: VecDeque<u16>,
    /// The characters that came into the silo after the last read of RBUF.
    alarm: u8,
    pub lines: [Line; 8],
    /// The interrupt requests: receive and transmit.
    pub rx_irq: bool,
    pub tx_irq: bool,
    /// The condition of the receive interrupt at the last look.
    rx_cond: bool,
    /// CLR is on up to this time, if it is not 0.
    clear_until: u64,
    /// The units of time in one second.
    second: u64,
}

impl Dz11 {
    pub fn new(second: u64) -> Self {
        Dz11 {
            csr: 0,
            tcr: 0,
            silo: VecDeque::new(),
            alarm: 0,
            lines: Default::default(),
            rx_irq: false,
            tx_irq: false,
            rx_cond: false,
            clear_until: 0,
            second,
        }
    }

    /// INIT of the bus. Only INIT clears the DTR bits (UG, 3.2.4).
    pub fn reset(&mut self) {
        self.clear();
        self.tcr = 0;
        self.clear_until = 0;
    }

    /// The Clear bit.
    fn clear(&mut self) {
        self.csr = 0;
        self.tcr &= d::tcr::DTR;
        self.silo.clear();
        self.alarm = 0;
        self.rx_irq = false;
        self.tx_irq = false;
        self.rx_cond = false;
        for l in &mut self.lines {
            l.lpr = 0;
            l.empty_at = 0;
            l.idle_at = 0;
            l.looped.clear();
            l.waiting = None;
        }
    }

    fn on(&self, bit: u16) -> bool {
        self.csr & bit != 0
    }

    /// CSR as a program reads it, without CLR.
    fn status(&self) -> u16 {
        let mut csr = self.csr;
        if !self.silo.is_empty() {
            csr |= d::csr::RDONE;
        }
        if self.on(d::csr::SAE) && self.alarm >= ALARM {
            csr |= d::csr::SA;
        }
        csr
    }

    fn msr(&self) -> u16 {
        let carrier = |(n, l): (usize, &Line)| u16::from(l.carrier) << n;
        self.lines.iter().enumerate().map(carrier).sum::<u16>() << d::msr::CD_LSB
    }

    /// The receive request starts when its condition becomes true, and ends with it.
    fn update_rx(&mut self) {
        let cause = if self.on(d::csr::SAE) {
            d::csr::SA
        } else {
            d::csr::RDONE
        };
        let cond = self.on(d::csr::RIE) && self.status() & cause != 0;
        self.rx_irq = cond && (self.rx_irq || !self.rx_cond);
        self.rx_cond = cond;
    }

    /// The line can get TRDY when its transmit buffer is empty.
    fn enabled(&self, n: usize) -> bool {
        self.tcr & 1 << n != 0 && !self.lines[n].hold
    }

    /// The scanner of the transmitters.
    fn update_tx(&mut self, now: u64) {
        // Without an enabled line, as ITS runs most of the time, there is no scan.
        if !self.on(d::csr::MSE) || self.on(d::csr::TRDY) || self.tcr & d::tcr::LINES == 0 {
            return;
        }
        let ready = |n: &usize| self.enabled(*n) && self.lines[*n].empty_at <= now;
        if let Some(n) = (0..8).rev().find(ready) {
            self.csr &= !d::csr::TLINE;
            self.csr |= d::csr::TRDY | (n as u16) << d::csr::TLINE_LSB;
            self.tx_irq = self.on(d::csr::TIE);
        }
    }

    fn end_ready(&mut self) {
        self.csr &= !d::csr::TRDY;
        self.tx_irq = false;
    }

    fn store(&mut self, word: u16) {
        self.silo.push_back(word);
        self.alarm = self.alarm.saturating_add(1);
    }

    /// The receiver of line `n` has a character. While the silo is full, it stays in the
    /// receiver, and the next one replaces it with Overrun (UG, Table 3-2).
    fn receive(&mut self, n: usize, character: u8) {
        let l = &mut self.lines[n];
        let character = u16::from(character) & ((1 << l.length()) - 1);
        let word = d::rbuf::VALID | (n as u16) << d::rbuf::LINE_LSB | character;
        if self.silo.len() < SILO {
            self.store(word);
        } else {
            let lost = l.waiting.is_some();
            l.waiting = Some(word | if lost { d::rbuf::OVR } else { 0 });
        }
    }

    /// The first time at which [`Dz11::event`] has work.
    pub fn next(&self) -> u64 {
        let clear = match self.clear_until {
            0 => u64::MAX,
            time => time,
        };
        if !self.on(d::csr::MSE) {
            return clear;
        }
        let (maintenance, ready) = (self.on(d::csr::MAINT), self.on(d::csr::TRDY));
        let times = self.lines.iter().enumerate().map(|(n, l)| {
            let receive = if maintenance {
                l.looped.front().map(|c| c.0)
            } else {
                (l.receiver_on() && !l.input.is_empty()).then_some(l.receive_at)
            };
            let transmit = (!ready && self.enabled(n)).then_some(l.empty_at);
            receive
                .unwrap_or(u64::MAX)
                .min(transmit.unwrap_or(u64::MAX))
        });
        times.min().unwrap_or(u64::MAX).min(clear)
    }

    /// The work that is due at the time `now`.
    pub fn event(&mut self, now: u64) {
        if self.clear_until <= now {
            self.clear_until = 0;
        }
        // Without MSE, the scanner takes nothing from the receivers.
        for n in 0..if self.on(d::csr::MSE) { 8 } else { 0 } {
            let maintenance = self.on(d::csr::MAINT);
            let l = &mut self.lines[n];
            if maintenance {
                while let Some((_, c)) = self.lines[n].looped.pop_front_if(|c| c.0 <= now) {
                    if self.lines[n].receiver_on() {
                        self.receive(n, c);
                    }
                }
            } else if l.receiver_on()
                && l.receive_at <= now
                && let Some(c) = l.input.pop_front()
            {
                l.receive_at = now.saturating_add(l.character(self.second));
                self.receive(n, c);
            }
        }
        self.update_rx();
        self.update_tx(now);
    }

    /// Moves the times of the device with `shift`.
    pub fn shift_time(&mut self, shift: impl Fn(u64) -> u64) {
        if self.clear_until != 0 {
            self.clear_until = shift(self.clear_until);
        }
        for l in &mut self.lines {
            for time in [&mut l.empty_at, &mut l.idle_at, &mut l.receive_at] {
                *time = shift(*time);
            }
            for c in &mut l.looped {
                c.0 = shift(c.0);
            }
        }
    }

    pub fn read(&mut self, offset: u32, now: u64) -> u16 {
        match offset {
            // The program can see that the reset of 15 µs is not at its end.
            d::CSR if now < self.clear_until => self.status() | d::csr::CLR,
            d::CSR => self.status(),
            d::RBUF => {
                let word = self.peek(offset);
                self.silo.pop_front();
                self.alarm = 0;
                if let Some(next) = self.lines.iter_mut().find_map(|l| l.waiting.take()) {
                    self.store(next);
                }
                // The next character makes a new request (UG, Table 3-1, RDONE).
                self.rx_cond = false;
                self.rx_irq = false;
                self.update_rx();
                word
            }
            _ => self.peek(offset),
        }
    }

    /// The word of a read, without its effects. It stays until the next write, read of RBUF, or event.
    pub fn peek(&self, offset: u32) -> u16 {
        match offset {
            d::CSR if self.clear_until != 0 => self.status() | d::csr::CLR,
            d::CSR => self.status(),
            d::RBUF => self.silo.front().copied().unwrap_or(0),
            d::TCR => self.tcr,
            _ => self.msr(),
        }
    }

    /// Writes the bits of `mask`: a byte or the word.
    pub fn write(&mut self, offset: u32, value: u16, mask: u16, now: u64) {
        match offset {
            d::CSR => {
                const WRITTEN: u16 =
                    d::csr::MAINT | d::csr::MSE | d::csr::RIE | d::csr::SAE | d::csr::TIE;
                if value & mask & d::csr::CLR != 0 {
                    self.clear();
                    self.clear_until = now.saturating_add(self.second * 15 / 1_000_000);
                    return;
                }
                let old = self.csr;
                let bits = WRITTEN & mask;
                self.csr = old & !bits | value & bits;
                if !self.on(d::csr::MAINT) {
                    self.lines.iter_mut().for_each(|l| l.looped.clear());
                }
                if !self.on(d::csr::MSE) {
                    // CZDZA, test 12: TRDY goes off with the scanner.
                    self.end_ready();
                    self.silo.clear();
                    self.alarm = 0;
                    self.lines.iter_mut().for_each(|l| l.waiting = None);
                }
                let on = old & d::csr::TIE == 0 && self.on(d::csr::TRDY);
                self.tx_irq = self.on(d::csr::TIE) && (self.tx_irq || on);
                self.update_rx();
                self.update_tx(now);
            }
            d::RBUF => {
                let lpr = value & mask;
                let line = usize::from(lpr & d::rbuf::LPR_LINE);
                self.lines[line].lpr = lpr & !d::rbuf::LPR_LINE;
            }
            d::TCR => {
                self.tcr = self.tcr & !mask | value & mask;
                // A line that is turned off frees the scanner (UG, 3.3.7).
                if self.on(d::csr::TRDY) && self.tcr & 1 << self.ready_line() == 0 {
                    self.end_ready();
                }
                self.update_tx(now);
            }
            _ => {
                if mask & d::msr::TDR_CHAR != 0 && self.on(d::csr::TRDY) {
                    self.send(self.ready_line(), value as u8, now);
                    self.end_ready();
                    self.update_tx(now);
                }
            }
        }
    }

    /// The line that has TRDY.
    fn ready_line(&self) -> usize {
        usize::from((self.csr & d::csr::TLINE) >> d::csr::TLINE_LSB)
    }

    fn send(&mut self, n: usize, character: u8, now: u64) {
        let maintenance = self.on(d::csr::MAINT);
        let l = &mut self.lines[n];
        l.empty_at = l.idle_at.max(now);
        l.idle_at = l.empty_at.saturating_add(l.character(self.second));
        let character = character & (0o377 >> (8 - l.length()));
        if maintenance {
            l.looped.push_back((l.idle_at, character));
        } else if l.carrier {
            l.output.push(character);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use d::{csr, rbuf, tcr};

    /// 1 µs is one unit.
    const SECOND: u64 = 1_000_000;
    /// LPR: 9600 bits per second, 8 data bits, the receiver is on.
    const LPR: u16 = 0o17030;
    /// 10 bits at 9600 bits per second.
    const CHARACTER: u64 = 1041;
    const WORD: u16 = 0o177777;

    fn device(csr: u16) -> Dz11 {
        let mut z = Dz11::new(SECOND);
        z.write(d::CSR, csr::MSE | csr, WORD, 0);
        for n in 0..8 {
            z.write(d::RBUF, LPR | n, WORD, 0);
            z.lines[usize::from(n)].carrier = true;
        }
        z
    }

    fn ready(z: &mut Dz11) -> Option<u16> {
        let csr = z.read(d::CSR, 0);
        (csr & csr::TRDY != 0).then_some((csr & csr::TLINE) >> 8)
    }

    // The end of CLR is an event, so that a copy of CSR outside of the device stays right up to it.
    #[test]
    fn the_end_of_a_reset_is_an_event() {
        let mut z = Dz11::new(SECOND);
        assert_eq!(z.next(), u64::MAX);
        z.write(d::CSR, csr::CLR, WORD, 100);
        assert_eq!(z.next(), 115);
        z.event(114);
        assert_eq!((z.peek(d::CSR), z.read(d::CSR, 114)), (csr::CLR, csr::CLR));
        z.shift_time(|t| t + 1000);
        assert_eq!(z.next(), 1115);
        z.event(1115);
        assert_eq!((z.peek(d::CSR), z.read(d::CSR, 1115)), (0, 0));
        z.shift_time(|t| t + 1000);
        assert_eq!(z.next(), u64::MAX);
    }

    // UG, 3.3.7: each line has two buffers, so TRDY comes again at once for the second
    // character, and after one character time for the third.
    #[test]
    fn a_line_has_two_buffers() {
        let mut z = device(csr::TIE);
        assert_eq!(z.next(), u64::MAX);
        z.write(d::TCR, 1 << 3, WORD, 0);
        assert_eq!(z.next(), u64::MAX, "the scanner waits for the program");
        for c in *b"AB" {
            assert_eq!(ready(&mut z), Some(3));
            assert!(std::mem::take(&mut z.tx_irq));
            z.write(d::MSR, c.into(), 0o377, 0);
        }
        assert_eq!(ready(&mut z), None);
        assert!(!z.tx_irq);
        assert_eq!(z.next(), CHARACTER);
        z.event(CHARACTER);
        assert_eq!(ready(&mut z), Some(3));
        z.write(d::MSR, b'C'.into(), 0o377, CHARACTER);
        assert_eq!(z.next(), 2 * CHARACTER);
        assert_eq!(z.lines[3].output, b"ABC");
    }

    // UG, 3.3.7: line 7 has the highest priority. A line that is turned off frees the
    // scanner.
    #[test]
    fn the_highest_line_is_first() {
        let mut z = device(csr::TIE);
        z.write(d::TCR, 1 << 2, WORD, 0);
        z.write(d::TCR, 1 << 2 | 1 << 5 | 1, WORD, 0);
        assert_eq!(ready(&mut z), Some(2));
        z.write(d::TCR, 1 << 5 | 1, WORD, 0);
        assert_eq!(ready(&mut z), Some(5));
        z.write(d::TCR, 0, WORD, 0);
        assert_eq!(ready(&mut z), None);
        assert!(!z.tx_irq);
    }

    #[test]
    fn the_scanner_passes_over_a_held_line() {
        let mut z = device(0);
        z.lines[3].hold = true;
        z.write(d::TCR, 1 << 3, WORD, 0);
        assert_eq!((ready(&mut z), z.next()), (None, u64::MAX));
        z.lines[3].hold = false;
        assert_eq!(z.next(), 0);
        z.event(10);
        assert_eq!((ready(&mut z), z.tx_irq), (Some(3), false));
    }

    // UG, Table 3-1, RDONE: with RIE and no SAE, each character that comes to the output
    // of the silo makes a request.
    #[test]
    fn each_character_makes_a_request() {
        let mut z = device(csr::RIE);
        z.lines[5].input.extend(b"xy");
        z.event(0);
        assert_eq!(z.next(), CHARACTER);
        z.event(CHARACTER);
        assert_eq!(z.next(), u64::MAX);
        for c in *b"xy" {
            assert!(std::mem::take(&mut z.rx_irq));
            assert_ne!(z.read(d::CSR, 0) & csr::RDONE, 0);
            z.event(CHARACTER);
            assert!(!z.rx_irq, "one request for a character");
            assert_eq!(
                z.read(d::RBUF, 0),
                rbuf::VALID | 5 << 8 | u16::from(c),
                "UG, Table 3-2"
            );
        }
        assert!(!z.rx_irq);
        assert_eq!(z.read(d::CSR, 0) & csr::RDONE, 0);
        assert_eq!(z.read(d::RBUF, 0) & rbuf::VALID, 0);
    }

    // UG, 3.3.5: SA comes when 16 characters came after the last read of RBUF, and a read
    // clears it with its counter.
    #[test]
    fn the_silo_alarm_counts_from_the_last_read() {
        let mut z = device(csr::RIE | csr::SAE);
        z.lines[0].input.extend([0; 40]);
        let mut now = 0;
        let mut receive = |z: &mut Dz11, count| {
            for _ in 0..count {
                z.event(now);
                now += CHARACTER;
            }
            (z.read(d::CSR, 0) & csr::SA != 0, z.rx_irq)
        };
        assert_eq!(receive(&mut z, 15), (false, false));
        assert_eq!(receive(&mut z, 1), (true, true));
        z.read(d::RBUF, 0);
        assert_eq!((z.read(d::CSR, 0) & csr::SA, z.rx_irq), (0, false));
        assert_eq!(z.silo.len(), 15);
        assert_eq!(receive(&mut z, 15), (false, false));
        assert_eq!(receive(&mut z, 1), (true, true));
        // CLR starts the counter again.
        z.write(d::CSR, csr::CLR, WORD, 0);
        z.write(d::CSR, csr::MSE | csr::SAE, WORD, 0);
        z.write(d::RBUF, LPR, WORD, 0);
        z.lines[0].input.extend([0; 16]);
        assert_eq!(receive(&mut z, 15), (false, false));
        assert_eq!(receive(&mut z, 1), (true, false));
    }

    // UG, Table 3-2, OVR: a character is lost, and the one in the silo is valid. The
    // receiver itself has place for one character.
    #[test]
    fn overrun() {
        for (count, last) in [(65, 64), (67, 66 | rbuf::OVR)] {
            let mut z = device(0);
            z.lines[1].input.extend(0..count);
            for n in 0..count {
                z.event(u64::from(n) * CHARACTER);
            }
            assert_eq!(z.silo.len(), 64);
            let word = |c| rbuf::VALID | 1 << 8 | c;
            for c in 0..64 {
                assert_eq!(z.read(d::RBUF, 0), word(c));
            }
            assert_eq!(z.read(d::RBUF, 0), word(last));
            assert_eq!(z.read(d::RBUF, 0) & rbuf::VALID, 0);
        }
    }

    // UG, 3.3.2.
    #[test]
    fn a_short_character_of_a_terminal() {
        let mut z = device(0);
        z.write(d::RBUF, LPR & !0o30 | 0o10 | 6, WORD, 0);
        z.lines[6].input.push_back(0o377);
        z.event(0);
        assert_eq!(z.read(d::RBUF, 0), rbuf::VALID | 6 << 8 | 0o77);
    }

    // UG, Table 3-1, MAINT, and 3.3.2: the high bits of a short character are 0.
    #[test]
    fn maintenance_loop() {
        let mut z = device(csr::MAINT);
        z.write(d::RBUF, LPR & !0o30 | 2, WORD, 0);
        z.lines[2].input.push_back(b'x');
        z.write(d::TCR, 1 << 2, WORD, 0);
        z.write(d::MSR, 0o377, 0o377, 0);
        z.write(d::TCR, 0, WORD, 0);
        // 7 bits at 9600 bits per second.
        assert_eq!(z.next(), 729);
        z.event(728);
        assert_eq!(z.read(d::RBUF, 0), 0);
        z.event(729);
        assert_eq!(z.read(d::RBUF, 0), rbuf::VALID | 2 << 8 | 0o37);
        assert!(z.lines[2].output.is_empty());
        // The terminal waits.
        assert_eq!((z.next(), z.lines[2].input.len()), (u64::MAX, 1));
    }

    // The end of the maintenance mode ends the loop, and a receiver that is off gets
    // nothing from it.
    #[test]
    fn no_maintenance_loop() {
        for on in [false, true] {
            let mut z = device(csr::MAINT);
            z.write(d::TCR, 1, WORD, 0);
            z.write(d::MSR, 0o101, 0o377, 0);
            if on {
                z.write(d::CSR, csr::MSE, WORD, 1);
                z.write(d::CSR, csr::MSE | csr::MAINT, WORD, 2);
            } else {
                z.write(d::RBUF, LPR & !rbuf::LPR_RXON, WORD, 1);
            }
            z.event(CHARACTER);
            assert_eq!(z.read(d::CSR, CHARACTER) & csr::RDONE, 0, "{on}");
        }
    }

    #[test]
    fn the_times_move_together() {
        let run = |shift: u64| {
            let mut z = device(0);
            z.lines[0].input.extend(b"ab");
            z.event(0);
            z.write(d::TCR, 1 << 4, WORD, 0);
            z.write(d::MSR, 0o101, 0o377, 0);
            z.write(d::MSR, 0o102, 0o377, 0);
            let mut y = device(csr::MAINT);
            y.write(d::TCR, 1 << 4, WORD, 0);
            y.write(d::MSR, 0o101, 0o377, 0);
            y.write(d::TCR, 0, WORD, 0);
            let mut x = device(0);
            x.write(d::CSR, csr::CLR, WORD, 0);
            for device in [&mut x, &mut y, &mut z] {
                device.shift_time(|t| t + shift);
            }
            z.write(d::TCR, 0, WORD, shift);
            let receive = z.next();
            z.lines[0].input.clear();
            z.write(d::TCR, 1 << 4, WORD, shift);
            let transmit = z.next();
            let clear = x.read(d::CSR, shift + 14) & csr::CLR;
            (receive - shift, transmit - shift, y.next() - shift, clear)
        };
        assert_eq!(run(0), (CHARACTER, CHARACTER, CHARACTER, csr::CLR));
        assert_eq!(run(5000), run(0));
    }

    // UG, Tables 3-3 and 3-4.
    #[test]
    fn the_time_of_a_character() {
        for (lpr, time) in [
            (0o00000, SECOND * 7 / 50),
            (0o00040, SECOND * 15 / 100),
            (0o00110, SECOND * 9 / 50),
            (0o01430, SECOND * 100 / 1345),
            (0o07170, SECOND * 12 / 9600),
        ] {
            let l = Line {
                lpr,
                ..Line::default()
            };
            assert_eq!(l.character(SECOND), time, "{lpr:o}");
        }
    }

    // UG, 3.2.4 and Table 3-1, CLR: CLR does not change DTR, INIT clears it.
    #[test]
    fn clear_and_init() {
        let mut z = device(csr::TIE | csr::RIE);
        z.write(d::TCR, 0o125 << 8 | 1, WORD, 0);
        z.lines[0].input.extend([0; 15]);
        for n in 0..15 {
            z.event(n * CHARACTER);
        }
        z.write(d::CSR, csr::CLR, WORD, 0);
        assert_eq!(z.read(d::CSR, 14), csr::CLR);
        assert_eq!((z.read(d::CSR, 15), z.read(d::TCR, 0)), (0, 0o125 << 8));
        assert_eq!((z.rx_irq, z.tx_irq, z.lines[0].lpr), (false, false, 0));
        assert_eq!(z.read(d::RBUF, 0), 0);
        assert_eq!(z.read(d::MSR, 0), 0o377 << 8, "the carrier stays");
        z.reset();
        assert_eq!(z.read(d::TCR, 0) & tcr::DTR, 0);
    }

    // UG, 3.2.2: without MSE, the silo is empty.
    #[test]
    fn no_master_scan() {
        let mut z = device(0);
        z.lines[0].input.extend(b"xy");
        z.event(0);
        z.write(d::CSR, 0, WORD, 0);
        z.write(d::TCR, 1, WORD, 0);
        assert_eq!((z.read(d::RBUF, 0), z.next()), (0, u64::MAX));
        // CZDZA, test 12: TRDY goes off with the scanner.
        z.write(d::CSR, csr::MSE, WORD, 0);
        assert_eq!(ready(&mut z), Some(0));
        z.write(d::CSR, 0, WORD, 0);
        z.event(10 * CHARACTER);
        assert_eq!((z.read(d::CSR, 0), z.lines[0].input.len()), (0, 1));
    }

    // A line without a terminal: the program sends as usual.
    #[test]
    fn no_carrier() {
        let mut z = device(0);
        z.lines[4].carrier = false;
        z.write(d::TCR, 1 << 4, WORD, 0);
        z.write(d::MSR, 0o101, WORD, 0);
        assert_eq!(z.read(d::MSR, 0), 0o357 << 8);
        assert_eq!(
            (z.lines[4].idle_at, z.lines[4].output.len()),
            (CHARACTER, 0)
        );
    }
}
