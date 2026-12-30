//! The text of all instruction words against the PDP-11/70 of SIMH, which writes them in the same form.
//!
//! KB11_ORACLE names the program `pdp11` of `make oracle-pdp11`. Without it, the test prints SKIPPED, and passes: that is
//! not a pass of the comparison.

use std::fmt::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use kb11_core_soft::disasm::disassemble;

const PC: u16 = 0o1000;
/// The words behind the instruction word.
const NEXT: [u16; 2] = [0o124, 0o1356];

/// The codes with `!` between them, in the order of the letters. SIMH has a space there, and another order.
fn sorted(codes: &str, between: char) -> Vec<&str> {
    let mut codes: Vec<&str> = codes.split(between).collect();
    codes.sort_unstable();
    codes
}

/// The two texts have the same meaning.
fn same(word: u16, own: &str, simh: &str) -> bool {
    // F0 is the accumulator AC0. SIMH writes ?6 and ?7 for two that do not exist.
    let simh = (0..8).fold(simh.to_string(), |text, n| {
        let text = text.replace(&format!("F{n}"), &format!("AC{n}"));
        text.replace(&format!("?{n}"), &format!("AC{n}"))
    });
    match word {
        // N, Z and V. SIMH writes C in place of V, but bit 1 is V (Handbook, chapter 4, "condition code operators").
        0o000256 => own == "CLV!CLZ!CLN" && simh == "CLN CLZ CLC",
        0o000276 => own == "SEV!SEZ!SEN" && simh == "SEN SEZ SEC",
        0o000240..=0o000277 => sorted(own, '!') == sorted(&simh, ' '),
        // The maintenance instructions of the FP11, which SIMH writes as numbers.
        0o170003..=0o170007 => simh == format!("{word:06o}"),
        // The other one of the two names of LDCDF, that for the double mode.
        0o177400..=0o177777 => own.replace("LDCDF", "LDCFD") == simh,
        // SIMH also writes the instructions of the other models, and the number of a word without a name.
        _ if own.starts_with(".WORD") => own == format!(".WORD {word:06o}"),
        _ => own == simh,
    }
}

#[test]
fn all_words_agree_with_simh() {
    let Some(program) = std::env::var_os("KB11_ORACLE") else {
        println!("SKIPPED: KB11_ORACLE does not name the PDP-11 of SIMH (make oracle-pdp11)");
        return;
    };
    let script = Path::new(env!("CARGO_TARGET_TMPDIR")).join("disasm.ini");
    let mut text = format!(
        "set cpu 11/70\ndep 1002 {:o}\ndep 1004 {:o}\n",
        NEXT[0], NEXT[1]
    );
    for word in 0..=u16::MAX {
        writeln!(text, "dep {PC:o} {word:o}\nex -m {PC:o}").unwrap();
    }
    std::fs::write(&script, text + "exit\n").unwrap();
    let output = Command::new(program)
        .arg(&script)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let output = String::from_utf8_lossy(&output.stdout);
    let texts: Vec<&str> = output
        .lines()
        .filter_map(|l| l.strip_prefix("1000:\t"))
        .collect();
    assert_eq!(texts.len(), 1 << 16, "the lines of SIMH");
    for (word, simh) in (0..=u16::MAX).zip(texts) {
        let (own, _) = disassemble([word, NEXT[0], NEXT[1]], PC, &|a| format!("{a:o}"));
        assert!(
            same(word, &own, simh.trim()),
            "{word:06o}: {own}, and SIMH has {simh}"
        );
    }
}
