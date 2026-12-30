//! The tests of the crate, with the layout of the PDP-11/70.

use std::time::{Duration, Instant};

use front_panel::{
    Activity, Brightness, HEIGHT, Layout, MAX_LAMPS, Meter, Picture, Rate, Sample, Shares, Signal,
    WIDTH, number,
};
use table::{ADDRESS, ADDRESS_SELECT, D_SPACE, DATA, DATA_SELECT, LAMPS, LAYOUT, MIPS, SLIP, TAPE};

#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../../../pdp11/kb11-panel/src/table.rs"]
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

// The segments of the number 47.2: the tens are b c f g, the ones a b c, the tenths a b d e g.
#[test]
fn a_number_has_its_segments() {
    let segments = |n: u64| {
        let v = number(n);
        (v >> 22, v >> 15 & 0x7f, v >> 8 & 0x7f, v >> 7 & 1, v & 0x7f)
    };
    let (four, seven, two) = (0b0110011, 0b1110000, 0b1101101);
    assert_eq!(segments(472), (0, four, seven, 1, two));
    // No 0 before the ones.
    assert_eq!(segments(2), (0, 0, 0b1111110, 1, two));
    assert_eq!(segments(1888), (1, 0x7f, 0x7f, 1, 0x7f));
    assert_eq!((number(1888), number(5000)), ((1 << 23) - 1, number(1999)));
}

#[test]
fn the_rate_changes_once_in_a_second() {
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut r = Rate::default();
    // 47.2 million in 1 s, then 11.8 million in 2 looks of the next one.
    let looks = [
        (0, 0, 0),
        (999, 47_000_000, 0),
        (1000, 47_200_000, number(472)),
        (1500, 59_000_000, number(472)),
        (2000, 59_000_000, number(118)),
        // No looks for a long time, and a smaller count.
        (9000, 60_000_000, 0),
        (10_000, 61_000_000, number(10)),
        (11_000, 1000, 0),
    ];
    for (ms, count, lamps) in looks {
        assert_eq!(r.show(count, at(ms)), lamps, "after {ms} ms");
    }
}

#[test]
fn a_lamp_of_a_device_is_on_for_40_ms() {
    let mut w = Activity::default();
    let show = |w: &Activity, ms: u64| {
        let mut s = Sample::default();
        w.show(
            &[TAPE, SLIP],
            &mut s,
            Instant::now() + Duration::from_millis(ms),
        );
        (s.get(TAPE), s.get(SLIP))
    };
    // The first count is only the start.
    w.count(TAPE, 1, 5);
    w.count(TAPE, 1, 5);
    assert_eq!(show(&w, 0), (0, 0));
    w.count(TAPE, 1, 6);
    w.note(SLIP, 0);
    assert_eq!((show(&w, 0), show(&w, 60)), ((0b01, 0b10), (0, 0)));
}

/// The number is at the cell 132, 38. Its digits have 40 x 64 pixels, and each lamp changes only its own.
#[test]
fn a_segment_changes_only_its_own_pixels() {
    let dark = Picture::new(&LAYOUT);
    let mut seen = vec![false; WIDTH * HEIGHT];
    for n in MIPS.first..MIPS.first + MIPS.count {
        let mut on: Shares = [0; MAX_LAMPS];
        on[n] = 255;
        let mut p = Picture::new(&LAYOUT);
        assert!(p.show(&on));
        let mut count = 0;
        for k in (0..WIDTH * HEIGHT).filter(|&k| p.pixels()[k] != dark.pixels()[k]) {
            let (x, y) = (k % WIDTH, k / WIDTH);
            assert!((132 * 8..152 * 8).contains(&x) && (38 * 16..42 * 16).contains(&y));
            assert!(
                !std::mem::replace(&mut seen[k], true),
                "lamp {n} at {x}, {y}"
            );
            assert_eq!(
                (dark.pixels()[k], p.pixels()[k]),
                (LAYOUT.segment[0], LAYOUT.segment[1])
            );
            count += 1;
        }
        assert!(count >= 32, "lamp {n} has {count} pixels");
    }
}
