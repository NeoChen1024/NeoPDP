//! A system on the core in the PL and on `kb11-core-soft` at the same time, for the search of an
//! error: `make unix-boot-pl` and the like compare only the end of a session.
//!
//! KB11_PL_DISK is the image, which does not change. KB11_PL_TYPE has the texts of the
//! dialogue, with `|` between them: one that the system prints, then one that the operator
//! types, and so on. KB11_PL_GRAIN is the number of instructions between two comparisons, and
//! from the time KB11_PL_FROM on it is KB11_PL_FINE, or 1. KB11_PL_MEMORY is the number of these comparisons for
//! each one of the memory.

mod pair;

use std::fs::File;

use kb11_machine::MEMORY;
use pair::Pair;

/// A copy of the image without a name.
fn copy(image: &str) -> File {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("kb11-boot-{}-{n}", std::process::id()));
    std::fs::write(&path, std::fs::read(image).unwrap()).unwrap();
    let file = File::options().read(true).write(true).open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    file
}

#[test]
fn boot() {
    let (Some(model), Ok(image)) = (pair::model(), std::env::var("KB11_PL_DISK")) else {
        return;
    };
    let dialogue = std::env::var("KB11_PL_TYPE").unwrap_or_default();
    let number = |name: &str, default: u64| {
        let value = std::env::var(name).ok();
        value.map_or(default, |v| v.parse().unwrap())
    };
    let (grain, fine) = (
        number("KB11_PL_GRAIN", 1000),
        number("KB11_PL_FROM", u64::MAX),
    );
    let small = number("KB11_PL_FINE", 1);
    let memory = number("KB11_PL_MEMORY", 256);
    let mut p = Pair::new(&model, || {
        let mut m = kb11_machine::Machine::new(MEMORY);
        m.attach_disk(0, copy(&image), false, None).unwrap();
        m.boot_disk(0).unwrap();
        m
    });
    let mut texts = dialogue.split('|');
    let mut from = 0;
    let mut n = 0;
    while let Some(text) = texts.next() {
        loop {
            let output = &p.soft.bus.console.output;
            let new: String = output[from..]
                .iter()
                .map(|c| char::from(c & 0o177))
                .collect();
            if let Some(at) = new.find(text) {
                from += at + text.len();
                break;
            }
            let is_fine = p.pl.time() >= fine;
            let result = p.run(if is_fine { small } else { grain });
            n += 1;
            let result = match is_fine || n % memory == 0 {
                true => result.and_then(|_| p.compare_memory()),
                false => result.map(|_| ()),
            };
            if let Err(e) = result {
                panic!("after {new:?} at {}: {e}", p.pl.time());
            }
        }
        if let Some(line) = texts.next() {
            p.both(|m| {
                m.bus.type_text(line.as_bytes());
                m.bus.type_text(b"\r");
            });
        }
    }
    p.compare_memory().unwrap();
    println!("{} instructions, {:?}", p.pl.time(), p.pl.counts);
}
