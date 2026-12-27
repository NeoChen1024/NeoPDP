//! The tests of the crate, with the layout of tests/panel/pdp1170/.

use std::time::Duration;

use front_panel::{
    Brightness, HEIGHT, Layout, MAX_LAMPS, Meter, Picture, Sample, Shares, Signal, WIDTH,
};
use table::{ADDRESS, ADDRESS_SELECT, D_SPACE, DATA, DATA_SELECT, LAMPS, LAYOUT};

#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../../../tests/panel/pdp1170/table.rs"]
mod table;

#[test]
fn the_signals_cover_the_lamps_once() {
    let mut next = 0;
    for (name, s) in LAYOUT.signals {
        assert_eq!(s.first, next, "{name}");
        next += s.count;
    }
    assert_eq!((next, LAYOUT.lamps), (LAMPS, LAMPS));
}

#[test]
fn a_sample_has_the_most_significant_bit_first() {
    let mut s = Sample::default();
    s.set(ADDRESS, 0o17_777_777);
    s.set(ADDRESS, 0o10_000_001);
    assert!(s.lamp(ADDRESS.first) && s.lamp(ADDRESS.first + 21));
    assert_eq!(s.get(ADDRESS), 0o10_000_001);
    assert_eq!((s.get(DATA), s.get(D_SPACE)), (0, 0));
}

#[test]
fn a_frame_as_text() {
    static SMALL: Layout = Layout {
        lamps: 3,
        signals: &[
            ("a", Signal { first: 0, count: 1 }),
            ("b", Signal { first: 1, count: 2 }),
        ],
        ..LAYOUT
    };
    let mut f = [0; MAX_LAMPS];
    (f[0], f[2]) = (255, 10);
    let t = SMALL.frame_text(&f);
    assert_eq!((t.as_str(), SMALL.names().as_str()), ("ff000a", "a:1 b:2"));
    assert_eq!(SMALL.frame_of(&t), Some(f));
    assert_eq!(SMALL.frame_of(&t[2..]), None);
    assert_eq!(SMALL.frame_of("+f000a"), None);
}

#[test]
fn the_meter_weighs_the_states_by_their_time() {
    let mut m = Meter::default();
    let mut s = Sample::default();
    s.set(DATA, 1);
    s.set(D_SPACE, 1);
    m.add(&s, Duration::from_millis(1));
    s.set(D_SPACE, 0);
    m.add(&s, Duration::from_millis(3));
    let t = m.take();
    assert_eq!(
        (t[DATA.first + 15], t[D_SPACE.first], t[ADDRESS.first]),
        (255, 64, 0)
    );
    assert_eq!(m.take(), [0; MAX_LAMPS], "no time, no light");
}

#[test]
fn the_brightness_goes_to_the_share_with_the_time_constant() {
    let mut on = [0; MAX_LAMPS];
    on[3] = 255;
    // One step of tau, and tau in ten steps, give 1 - 1/e.
    for n in [1, 10] {
        let mut b = Brightness::new(Duration::from_millis(100));
        for _ in 0..n {
            b.step(&on, Duration::from_millis(100 / n));
        }
        assert_eq!((b.get()[3], b.get()[4]), (161, 0), "{n} steps");
    }
    let mut b = Brightness::new(Duration::ZERO);
    b.step(&on, Duration::from_millis(1));
    assert_eq!(b.get(), on);
}

/// The lamp `n` changes only the 16 × 16 pixels at the cell `column`, `row`.
fn changes_only(n: usize, column: usize, row: usize) {
    let dark = Picture::new(&LAYOUT);
    let mut p = Picture::new(&LAYOUT);
    assert!(!p.show(&[0; MAX_LAMPS]), "nothing changes");
    let mut on: Shares = [0; MAX_LAMPS];
    on[n] = 255;
    assert!(p.show(&on));
    let (x0, y0) = (column * 8, row * 16);
    let changed: Vec<usize> = (0..WIDTH * HEIGHT)
        .filter(|&k| p.pixels()[k] != dark.pixels()[k])
        .collect();
    assert!(
        changed.iter().all(|k| {
            (x0..x0 + 16).contains(&(k % WIDTH)) && (y0..y0 + 16).contains(&(k / WIDTH))
        })
    );
    assert_eq!(p.pixels()[(y0 + 8) * WIDTH + x0 + 8], LAYOUT.lamp_on[3]);
    assert_eq!(p.ppm().len(), 16 + 3 * WIDTH * HEIGHT);
}

// The places are those of panel.toml, worked out by hand: a lamp column has 4
// cells from cell 8, with the lamp in its cells 1 and 2, 2 rows after the title.
#[test]
fn a_lamp_changes_only_its_own_pixels() {
    changes_only(ADDRESS.first, 8 + 1, 22);
    changes_only(DATA.first + 15, 8 + 4 * 21 + 1, 29);
    // SUPER I is the second position of the second column, 6 lamp columns on.
    changes_only(ADDRESS_SELECT.first + 5, 8 + 4 * 30 + 1, 17);
    changes_only(DATA_SELECT.first, 8 + 4 * 24 + 1, 29);
}
