//! A front panel (docs/common/front-panel.md): a sample of its lamps, the share
//! of time that each one is on, its brightness, and the picture.
//!
//! This crate has no knowledge of a machine. The lamps, their places and the
//! cells of the picture are a [`Layout`], which `spec/common/gen_panel.py` makes. The
//! picture has only cells, as the one that the PL makes.

mod feed;
mod work;

use std::time::Duration;

pub use feed::Feed;
pub use work::{Activity, Rate, number};

/// The picture in pixels, for each layout: the video mode of the PL.
pub const WIDTH: usize = 1280;
pub const HEIGHT: usize = 720;
/// The picture in cells of 8 × 16 pixels.
pub const COLS: usize = WIDTH / 8;
pub const ROWS: usize = HEIGHT / 16;
/// The most lamps of a layout: the PL has 8 bits for the number of a lamp.
pub const MAX_LAMPS: usize = 256;

/// The panel of one machine, from `spec/common/gen_panel.py`.
#[derive(Debug)]
pub struct Layout {
    /// The number of lamps.
    pub lamps: usize,
    /// The time constant of the brightness, in milliseconds.
    pub tau_ms: u32,
    /// The clocks between two looks of the PL at a lamp.
    pub sweep: usize,
    /// The signals, by name, in the order of the lamps.
    pub signals: &'static [(&'static str, Signal)],
    /// The colours of the cells: 0xRRGGBB.
    pub palette: &'static [u32],
    /// The colours of the parts of a lamp (`shape`), off and on.
    pub lamp_off: [u32; 4],
    pub lamp_on: [u32; 4],
    /// The colours of a segment of a number, off and on.
    pub segment: [u32; 2],
    /// The part of the lamp at each of its 16 × 16 pixels: outside, rim,
    /// body, centre.
    pub shape: [u8; 256],
    /// The level between the two colours for each share of time (0 to 255).
    pub level: [u8; 256],
    /// The files `panel_map.hex` and `panel_tiles.hex` of the PL.
    pub map: &'static str,
    pub tiles: &'static str,
}

impl Layout {
    /// The names and the sizes of the signals. Two programs with the same text
    /// have the same lamps.
    pub fn names(&self) -> String {
        let v: Vec<String> = self
            .signals
            .iter()
            .map(|(n, s)| format!("{n}:{}", s.count))
            .collect();
        v.join(" ")
    }

    /// A frame as text: two hexadecimal digits for each lamp.
    pub fn frame_text(&self, f: &Shares) -> String {
        f[..self.lamps].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The frame of a text of [`Layout::frame_text`].
    pub fn frame_of(&self, text: &str) -> Option<Shares> {
        if text.len() != 2 * self.lamps || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut f = [0; MAX_LAMPS];
        for (k, b) in f[..self.lamps].iter_mut().enumerate() {
            *b = u8::from_str_radix(&text[2 * k..2 * k + 2], 16).ok()?;
        }
        Some(f)
    }
}

/// The lamps of one signal: `count` lamps from lamp `first`, the most
/// significant bit first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    pub first: usize,
    pub count: usize,
}

/// One bit for each lamp.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sample([u64; MAX_LAMPS / 64]);

impl Sample {
    /// Show the low `count` bits of `value` on the lamps of `s`.
    pub fn set(&mut self, s: Signal, value: u64) {
        for k in 0..s.count {
            let n = s.first + k;
            let bit = value >> (s.count - 1 - k) & 1;
            self.0[n / 64] = self.0[n / 64] & !(1 << (n % 64)) | bit << (n % 64);
        }
    }

    pub fn get(&self, s: Signal) -> u64 {
        (s.first..s.first + s.count).fold(0, |v, n| v << 1 | u64::from(self.lamp(n)))
    }

    pub fn lamp(&self, n: usize) -> bool {
        self.0[n / 64] >> (n % 64) & 1 != 0
    }
}

/// The share of time that each lamp is on: 0 is never, 255 is always. The
/// numbers after the last lamp of the layout have no meaning.
pub type Shares = [u8; MAX_LAMPS];

/// The time that each lamp is on, since the last [`Meter::take`].
#[derive(Debug)]
pub struct Meter {
    on: [u64; MAX_LAMPS],
    total: u64,
}

impl Default for Meter {
    fn default() -> Self {
        Meter {
            on: [0; MAX_LAMPS],
            total: 0,
        }
    }
}

impl Meter {
    /// The lamps had the state `s` for the time `t`.
    pub fn add(&mut self, s: &Sample, t: Duration) {
        let ns = u64::try_from(t.as_nanos()).unwrap_or(u64::MAX) >> 8;
        self.total = self.total.saturating_add(ns);
        for (k, w) in s.0.iter().enumerate() {
            let mut w = *w;
            while w != 0 {
                let on = &mut self.on[64 * k + w.trailing_zeros() as usize];
                *on = on.saturating_add(ns);
                w &= w - 1;
            }
        }
    }

    /// The shares of the time so far; the next time starts here.
    pub fn take(&mut self) -> Shares {
        let m = std::mem::take(self);
        let total = u128::from(m.total.max(1));
        m.on.map(|on| ((u128::from(on) * 255 + total / 2) / total) as u8)
    }
}

/// The brightness of the lamps: an exponential moving average of the shares,
/// for the lag of a filament.
#[derive(Clone, Debug)]
pub struct Brightness {
    tau: Duration,
    now: [f32; MAX_LAMPS],
}

impl Brightness {
    pub fn new(tau: Duration) -> Brightness {
        Brightness {
            tau,
            now: [0.0; MAX_LAMPS],
        }
    }

    /// The lamps have the shares `s` for the time `t`.
    pub fn step(&mut self, s: &Shares, t: Duration) {
        let k = if self.tau.is_zero() {
            1.0
        } else {
            1.0 - (-t.as_secs_f32() / self.tau.as_secs_f32()).exp()
        };
        for (b, &s) in self.now.iter_mut().zip(s) {
            *b += (f32::from(s) - *b) * k;
        }
    }

    pub fn get(&self) -> Shares {
        self.now.map(|b| b.round() as u8)
    }
}

/// The picture, as 0x00RRGGBB for each pixel, line by line.
pub struct Picture {
    layout: &'static Layout,
    pixels: Vec<u32>,
    /// The cells of each lamp.
    lamps: Vec<Vec<Cell>>,
    /// The level that each lamp shows.
    shown: Vec<Option<u8>>,
}

/// A cell of a lamp.
struct Cell {
    /// The place of its left upper pixel.
    at: usize,
    /// The part of the lamp at each of its pixels, as in [`Layout::shape`], or 4 for a pixel
    /// of a segment.
    parts: [u8; 128],
}

/// The numbers of a file in the form of `$readmemh`.
fn hex(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.split_ascii_whitespace()
        .map(|w| usize::from_str_radix(w, 16).expect("a generated file"))
}

/// The colour at `level` between two colours.
fn mix(off: u32, on: u32, level: u8) -> u32 {
    [16, 8, 0].iter().fold(0, |v, &s| {
        let (a, b, l) = (off >> s & 0xff, on >> s & 0xff, u32::from(level));
        v | ((a * (255 - l) + b * l + 127) / 255) << s
    })
}

impl Picture {
    /// The picture with all lamps off.
    pub fn new(layout: &'static Layout) -> Picture {
        let map: Vec<usize> = hex(layout.map).collect();
        let tiles: Vec<usize> = hex(layout.tiles).collect();
        assert_eq!(map.len(), COLS * ROWS, "a generated file");
        let mut pixels = vec![0; WIDTH * HEIGHT];
        let mut lamps: Vec<Vec<Cell>> = (0..layout.lamps).map(|_| Vec::new()).collect();
        for (k, &c) in map.iter().enumerate() {
            let at = (k / COLS) * 16 * WIDTH + (k % COLS) * 8;
            if c & 0x8000 != 0 {
                let (right, tile) = (c >> 14 & 1, c >> 8 & 0x3f);
                let parts = std::array::from_fn(|k| match tile {
                    0 => layout.shape[k / 8 * 16 + 8 * right + k % 8],
                    n => (tiles[n * 16 + k / 8] >> (7 - k % 8) & 1) as u8 * 4,
                });
                lamps[c & 0xff].push(Cell { at, parts });
                continue;
            }
            let (fore, back) = (layout.palette[c >> 12 & 7], layout.palette[c >> 9 & 7]);
            for y in 0..16 {
                let line = tiles[(c & 0x1ff) * 16 + y];
                for x in 0..8 {
                    let one = line >> (7 - x) & 1 != 0;
                    pixels[at + y * WIDTH + x] = if one { fore } else { back };
                }
            }
        }
        let mut p = Picture {
            layout,
            pixels,
            lamps,
            shown: vec![None; layout.lamps],
        };
        p.show(&[0; MAX_LAMPS]);
        p
    }

    /// Draw the lamps. Returns true if a pixel changed.
    pub fn show(&mut self, b: &Shares) -> bool {
        let (l, mut changed) = (self.layout, false);
        for (n, &b) in b[..l.lamps].iter().enumerate() {
            let level = l.level[usize::from(b)];
            if self.shown[n].replace(level) == Some(level) {
                continue;
            }
            changed = true;
            let colours: [u32; 5] = std::array::from_fn(|k| match k {
                4 => mix(l.segment[0], l.segment[1], level),
                _ => mix(l.lamp_off[k], l.lamp_on[k], level),
            });
            for cell in &self.lamps[n] {
                for (k, &part) in cell.parts.iter().enumerate() {
                    self.pixels[cell.at + k / 8 * WIDTH + k % 8] = colours[usize::from(part)];
                }
            }
        }
        changed
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// The picture as a PPM file.
    pub fn ppm(&self) -> Vec<u8> {
        let mut out = format!("P6\n{WIDTH} {HEIGHT}\n255\n").into_bytes();
        out.extend(
            self.pixels
                .iter()
                .flat_map(|p| [16, 8, 0].map(|s| (p >> s) as u8)),
        );
        out
    }
}
