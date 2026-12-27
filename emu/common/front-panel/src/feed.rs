//! The samples of the lamps of a running machine, and the frames for its windows
//! (docs/common/front-panel.md, "On the host").

use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};

use crate::{Meter, Sample, Shares};

/// The time between two samples: a random one from the first to the second.
const SAMPLE_US: (u64, u64) = (700, 1300);
/// The time between two frames.
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 60);
/// The calls of [`Feed::due`] between two looks at the time, with `fast`.
const CALLS: u32 = 8;

/// The machine thread asks if a sample is due, takes it between two instructions,
/// and gives it to [`Feed::sample`]. A connection that is too slow loses frames;
/// the machine does not wait.
pub struct Feed {
    clients: Vec<SyncSender<Shares>>,
    meter: Meter,
    /// The last sample. The lamps have this state from `since` on.
    last: Sample,
    since: Instant,
    next_sample: Instant,
    /// The time of the next frame.
    pub next_frame: Instant,
    calls: u32,
    /// The state of the generator of the random times.
    random: u64,
}

impl Default for Feed {
    fn default() -> Self {
        let now = Instant::now();
        Feed {
            clients: Vec::new(),
            meter: Meter::default(),
            last: Sample::default(),
            since: now,
            next_sample: now,
            next_frame: now,
            calls: 0,
            random: 0x9e37_79b9_7f4a_7c15,
        }
    }
}

impl Feed {
    /// Send the frames to `s` from now on.
    pub fn connect(&mut self, s: SyncSender<Shares>) {
        if self.clients.is_empty() {
            self.meter = Meter::default();
            (self.last, self.since) = (Sample::default(), Instant::now());
        }
        self.clients.push(s);
    }

    /// There is a connection. Without one, no sample is necessary.
    pub fn watched(&self) -> bool {
        !self.clients.is_empty()
    }

    pub fn last(&self) -> Sample {
        self.last
    }

    /// The time, if a sample is due now, or in any case with `force`. With `fast`,
    /// the machine does not wait for the wall clock: there are many calls in a
    /// millisecond, and the time is not free.
    pub fn due(&mut self, fast: bool, force: bool) -> Option<Instant> {
        self.calls = self.calls.wrapping_add(1);
        if !force && fast && !self.calls.is_multiple_of(CALLS) {
            return None;
        }
        let now = Instant::now();
        if !force && now < self.next_sample {
            return None;
        }
        let (a, b) = SAMPLE_US;
        self.next_sample = now + Duration::from_micros(a + self.random(b - a + 1));
        Some(now)
    }

    /// A random number below `n`, for the place of a sample.
    pub fn random(&mut self, n: u64) -> u64 {
        // xorshift64
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random % n
    }

    /// The most time to the next sample, for the length of a batch.
    pub fn wait(&self) -> Duration {
        if self.watched() {
            self.next_sample.saturating_duration_since(Instant::now())
        } else {
            Duration::MAX
        }
    }

    /// The lamps have the state `s` from `now` on.
    pub fn sample(&mut self, s: Sample, now: Instant) {
        self.meter.add(&self.last, now - self.since);
        (self.last, self.since) = (s, now);
        if self.frame_due(now) {
            let f = self.meter.take();
            self.send(f);
        }
    }

    /// It is the time for a frame.
    pub fn frame_due(&mut self, now: Instant) -> bool {
        let due = self.watched() && now >= self.next_frame;
        if due {
            self.next_frame = (self.next_frame + FRAME).max(now);
        }
        due
    }

    pub fn send(&mut self, f: Shares) {
        self.clients
            .retain(|c| !matches!(c.try_send(f), Err(TrySendError::Disconnected(_))));
    }
}
