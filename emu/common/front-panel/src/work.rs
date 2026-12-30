//! The lamps of the devices, and the number with the rate of the instructions
//! (docs/common/front-panel.md).

use std::time::{Duration, Instant};

use crate::{MAX_LAMPS, Sample, Signal};

/// A lamp of a device is on for this time after its last work, so that one
/// short command shows.
const ON: Duration = Duration::from_millis(40);
/// The time between two numbers of a [`Rate`].
const SECOND: Duration = Duration::from_secs(1);

/// The last work of the device of each lamp.
pub struct Activity {
    last: [Option<Instant>; MAX_LAMPS],
    counts: [Option<u32>; MAX_LAMPS],
}

impl Default for Activity {
    fn default() -> Self {
        Activity {
            last: [None; MAX_LAMPS],
            counts: [None; MAX_LAMPS],
        }
    }
}

impl Activity {
    /// Lamp `k` of a signal: the device did something.
    pub fn note(&mut self, s: Signal, k: usize) {
        self.last[s.first + k] = Some(Instant::now());
    }

    /// The device of lamp `k` counts its work, and `count` is the number now. The first
    /// look only gets the number.
    pub fn count(&mut self, s: Signal, k: usize, count: u32) {
        if self.counts[s.first + k]
            .replace(count)
            .is_some_and(|old| old != count)
        {
            self.note(s, k);
        }
    }

    /// Show the lamps of these signals.
    pub fn show(&self, signals: &[Signal], s: &mut Sample, now: Instant) {
        for &d in signals {
            let on = (d.first..d.first + d.count).fold(0, |v, n| {
                let on = self.last[n].is_some_and(|t| now.duration_since(t) < ON);
                v << 1 | u64::from(on)
            });
            s.set(d, on);
        }
    }
}

/// The instructions in each second, as a number that changes once in a second.
#[derive(Default)]
pub struct Rate {
    /// The time and the count at the start of this second.
    start: Option<(Instant, u64)>,
    lamps: u64,
}

impl Rate {
    /// The lamps of the number, for `count` instructions so far. They are off until the end
    /// of the first second.
    pub fn show(&mut self, count: u64, now: Instant) -> u64 {
        let Some((start, before)) = self.start else {
            self.start = Some((now, count));
            return self.lamps;
        };
        let time = now.duration_since(start);
        if time < SECOND {
            return self.lamps;
        }
        self.start = Some((now, count));
        // Without a panel there are no looks, and a restored state can have a smaller count.
        self.lamps = match count.checked_sub(before) {
            Some(n) if time < 2 * SECOND => {
                number((n as f64 / time.as_secs_f64() / 1e5).round() as u64)
            }
            _ => 0,
        };
        self.lamps
    }
}

/// The lamps of a number to 199.9, in tenths: the 1 of the hundreds, the segments a to g
/// of the tens and of the ones, the point, and those of the tenths (`number` in
/// spec/common/gen_panel.py). A larger number shows as 199.9.
pub fn number(tenths: u64) -> u64 {
    const DIGITS: [u64; 10] = [
        0b1111110, 0b0110000, 0b1101101, 0b1111001, 0b0110011, 0b1011011, 0b1011111, 0b1110000,
        0b1111111, 0b1111011,
    ];
    let n = tenths.min(1999);
    let digit = |unit: u64| DIGITS[(n / unit % 10) as usize];
    let tens = if n < 100 { 0 } else { digit(100) };
    (n / 1000) << 22 | tens << 15 | digit(10) << 8 | 1 << 7 | digit(1)
}
