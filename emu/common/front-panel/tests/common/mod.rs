//! The picture that the PL makes (rtl/common/panel/), in the simulation of
//! tb/common/panel/tb_panel.cpp, against the picture of this crate, for one layout.
//! `make cosim-panel` gives the program for the layout in `PANEL_MODEL`.

use std::path::PathBuf;
use std::process::Command;

use front_panel::{Layout, MAX_LAMPS, Picture, WIDTH};

/// Lamp n is on for the first `on` clocks of each `period` clocks.
fn lamps(count: u32) -> Vec<(u32, u32)> {
    (0..count)
        .map(|n| match n {
            // Loops of a few clocks, as those of a program.
            0..=19 => (n + 2, 1),
            20..=39 => (n - 18, n - 19),
            // Long times.
            40..=59 => (1009, 50 * (n - 40)),
            // Each brightness, also the first and the last one.
            _ => (count - 61, n - 60),
        })
        .collect()
}

/// The least and the largest brightness that a filter without rounding has for such a lamp, after its
/// start. It looks at the lamp once in a sweep. If some sweeps are almost some periods, the looks go
/// slowly through the period, and with the short time constant of the simulation the brightness goes
/// up and down.
fn brightness(period: u32, on: u32, sweep: usize) -> (f64, f64) {
    // The step of the filter in panel_sim.sv, and enough sweeps for each place of the looks.
    const STEP: f64 = 1.0 / 256.0;
    let share = 255.0 * f64::from(on) / f64::from(period);
    let (mut b, mut least, mut most) = (share, share, share);
    for k in 0..8 * 1024 {
        let lit = k * sweep as u64 % u64::from(period) < u64::from(on);
        b += (if lit { 255.0 } else { 0.0 } - b) * STEP;
        if k > 2048 {
            (least, most) = (least.min(b), most.max(b));
        }
    }
    (least, most)
}

pub fn the_picture_of_the_pl_is_the_picture_of_the_host(layout: &'static Layout) {
    let Some(model) = std::env::var_os("PANEL_MODEL") else {
        eprintln!("SKIPPED: PANEL_MODEL is not set (make cosim-panel)");
        return;
    };
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("panel-pl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = |n: &str| dir.join(n);
    let lamps = lamps(layout.lamps as u32);
    assert!(lamps.iter().all(|&(p, _)| p % layout.sweep as u32 != 0));
    let text: String = lamps.iter().map(|(p, n)| format!("{p} {n}\n")).collect();
    std::fs::write(file("lamps.txt"), text).unwrap();
    let run = Command::new(model)
        .args(["lamps.txt", "bright.txt", "picture.ppm"].map(file))
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );

    // The brightness is the share of time that the filter gives. The logic rounds.
    let text = std::fs::read_to_string(file("bright.txt")).unwrap();
    let bright: Vec<u8> = text.lines().map(|l| l.parse().unwrap()).collect();
    assert_eq!(bright.len(), layout.lamps);
    for (n, (&b, (period, on))) in bright.iter().zip(lamps).enumerate() {
        let (least, most) = brightness(period, on, layout.sweep);
        assert!(
            (least - 1.5..=most + 1.5).contains(&f64::from(b)),
            "lamp {n}: {b}, not {least} to {most}"
        );
        assert!(on != 0 || b == 0, "lamp {n} is off");
        assert!(on != period || b == 255, "lamp {n} is on");
    }

    let mut shares = [0; MAX_LAMPS];
    shares[..layout.lamps].copy_from_slice(&bright);
    let mut host = Picture::new(layout);
    host.show(&shares);
    let (host, pl) = (host.ppm(), std::fs::read(file("picture.ppm")).unwrap());
    assert_eq!(host.len(), pl.len());
    if let Some(k) = (0..host.len()).find(|&k| host[k] != pl[k]) {
        let k = (k - 16) / 3;
        panic!(
            "the first difference is at x {}, y {}",
            k % WIDTH,
            k / WIDTH
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
