//! The DEC diagnostics of the 11/70 and of its devices, from an XXDP+ disk
//! (docs/pdp11/architecture.md).
//!
//! KB11_XXDP names the image of an XXDP+ RL01 or RK05. Without it, the test prints
//! SKIPPED, and passes: that is not a pass of the diagnostic.
//!
//! KB11_DIAG=NAME runs one program, for example EKBBF0, and prints its messages.
//! KB11_SWITCHES has its switches, in octal, and KB11_ANSWERS the lines that it gets.

use std::fs::File;
use std::path::Path;

use kb11_machine::{DiskType, DriveType, Fpp, MEMORY, Machine, State};

/// The start address of the diagnostics.
const START: u16 = 0o200;

fn block(disk: &[u8], number: u16) -> Vec<u16> {
    let start = usize::from(number) * 512;
    disk[start..start + 512]
        .as_chunks()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect()
}

/// Three characters in RADIX-50.
fn radix50(text: &str) -> u16 {
    const SET: &str = " ABCDEFGHIJKLMNOPQRSTUVWXYZ$.%0123456789";
    text.chars().fold(0, |value, c| {
        value * 40 + SET.find(c).expect("not a RADIX-50 character") as u16
    })
}

/// The bytes of a file (XXDP+ File Structure Document, AC-S866A). On an RK05, the
/// directory starts at block 3. On an RL01, block 1 has the number of its first
/// block in word 1. Each block starts with the number of the next one.
fn file(disk: &[u8], name: &str) -> Vec<u8> {
    let name = [radix50(&name[..3]), radix50(&name[3..])];
    let types = [radix50("BIC"), radix50("BIN")];
    let mut next = match block(disk, 1)[..2] {
        [0, directory] => directory,
        _ => 3,
    };
    let first = loop {
        assert_ne!(next, 0, "the file is not on the disk");
        let words = block(disk, next);
        if let Some(entry) = words[1..]
            .as_chunks::<9>()
            .0
            .iter()
            .find(|e| e[..2] == name && types.contains(&e[2]))
        {
            break entry[5];
        }
        next = words[0];
    };
    let mut bytes = Vec::new();
    let mut next = first;
    while next != 0 {
        let words = block(disk, next);
        bytes.extend(words[1..].iter().flat_map(|w| w.to_le_bytes()));
        next = words[0];
    }
    bytes
}

/// Loads a program in the format of the absolute loader.
fn load(words: &mut [u16], file: &[u8]) {
    let mut rest = file;
    loop {
        while rest[0] == 0 {
            rest = &rest[1..];
        }
        assert_eq!(rest[..2], [1, 0], "not the start of a block");
        let count = usize::from(u16::from_le_bytes([rest[2], rest[3]]));
        let address = usize::from(u16::from_le_bytes([rest[4], rest[5]]));
        let sum = rest[..=count].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        assert_eq!(sum, 0, "checksum");
        if count == 6 {
            return;
        }
        for (n, byte) in rest[6..count].iter().enumerate() {
            let (word, high) = ((address + n) / 2, (address + n) % 2 != 0);
            let old = words[word];
            words[word] = if high {
                old & 0o377 | u16::from(*byte) << 8
            } else {
                old & !0o377 | u16::from(*byte)
            };
        }
        rest = &rest[count + 1..];
    }
}

/// The trap of the maintenance mode, which this processor does not have. With FMM on,
/// the FP11-C stops an instruction when its microprogram gets to the address in the
/// micro-break register (FP11-C Maintenance Manual, page 3-29). The floating point
/// diagnostics use it to test data paths. Without the trap, they wait for it in a
/// loop, or they lose their stack. Here the first instruction after an LDFPS that
/// turns FMM on gets to the address.
///
/// `before` is the state before the instruction at `pc`.
fn micro_break(m: &mut Machine, armed: &mut bool, before: Fpp, pc: u16) {
    const FMM: u16 = 0o20;
    const SETI: u16 = 0o170002;
    const LDFPS: u16 = 0o170100;
    let word = m.bus.memory.words()[usize::from(pc) / 2];
    if word & !0o77 == LDFPS {
        *armed = m.cpu.fpp.status & FMM != 0;
    } else if *armed && (word >= 0o170400 || word == SETI) {
        *armed = false;
        m.cpu.fpp = before;
        m.cpu.fpp.status |= 0o100000;
        (m.cpu.fpp.code, m.cpu.fpp.address, m.cpu.fpp.trap) = (0o16, pc, true);
    }
}

/// No program that passes prints as much.
const OUTPUT: usize = 20_000;
/// The time without output after which a program waits for an answer.
const QUIET: u64 = 300_000;

/// The terminal has 7 bits for a character.
fn text_of(output: &[u8]) -> String {
    output.iter().map(|c| char::from(c & 0o177)).collect()
}

/// An empty RP06 on unit 0, for the diagnostic of the RH70.
fn attach_scratch(m: &mut Machine, name: &str) {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.dsk"));
    let mut options = File::options();
    let options = options.read(true).write(true).create(true).truncate(true);
    let file = options.open(path).unwrap();
    let kind = DiskType::Massbus(DriveType::Rp06);
    m.attach_disk(0, file, false, Some(kind)).unwrap();
}

/// Runs a diagnostic until it printed `text` `count` times, or it stopped, or
/// for the time `time`. It gets the switches, and an answer when it waits.
/// Returns its messages and the reason.
fn run_with(
    disk: &[u8],
    name: &str,
    (switches, answers): (u16, &[&str]),
    (text, count): (&str, usize),
    time: u64,
) -> (String, String) {
    let mut m = Machine::new(MEMORY);
    load(m.bus.memory.words_mut(), &file(disk, name));
    if name.starts_with("ERHA") {
        attach_scratch(&mut m, name);
    }
    m.cpu.switches = switches;
    m.cpu.start(START, 0o340);
    let mut answers = answers.iter();
    let mut armed = false;
    let (mut seen, mut count) = (0, count);
    while m.time() < time {
        let (fpp, pc) = (m.cpu.fpp.clone(), m.cpu.registers()[7]);
        let state = m.step(time);
        micro_break(&mut m, &mut armed, fpp, pc);
        let output = &m.bus.console.output;
        if state == State::Halt {
            let pc = m.cpu.registers()[7];
            return (
                text_of(output),
                format!("HALT before {pc:06o} at {}", m.time()),
            );
        }
        if output.len() > seen {
            seen = output.len();
            let end = &output[seen.saturating_sub(text.len())..];
            count -= usize::from(text_of(end) == text);
            if count == 0 {
                return (text_of(output), String::new());
            }
            if seen > OUTPUT {
                return (text_of(output), "too many messages".into());
            }
        } else if m.time() > m.bus.console.output_at + QUIET && m.bus.console.input_done() {
            let output = text_of(output);
            let output = output.trim_end_matches(|c: char| c.is_ascii_control());
            m.bus.console.output_at = m.time();
            if output.ends_with("CHANGE SWITCH 7 TO CONTINUE") {
                m.cpu.switches ^= 0o200;
            } else if output.ends_with("TYPE A CHARACTER TO CONTINUE") {
                m.bus.type_text(b" ");
            } else if let Some(line) = answers.next() {
                m.bus.type_text(line.as_bytes());
                m.bus.type_text(b"\r");
            }
        }
    }
    let pc = m.cpu.registers()[7];
    (
        text_of(&m.bus.console.output),
        format!("no end at {time}, PC {pc:06o}"),
    )
}

/// The programs that ring the bell at the end of each pass, and stop at a HALT
/// if they find an error: SXT, SOB, XOR, MARK, and RTI with RTT.
const BELL: [&str; 5] = ["CKBAB0", "CKBBB0", "CKBCC0", "CKBDC0", "CKBEC0"];

/// The errors of EKBB that this processor has on purpose, both in test 14: the
/// condition codes of 100000 000000 / 1, and the registers after an overflow
/// with a negative dividend (`Cpu::div`).
const EKBB_ERRORS: [&str; 2] = [
    "012110  000016  000002  000014",
    "012202  000001  177776  000001  177777  000014",
];

/// The disk, or a message that the test is skipped.
fn disk() -> Option<Vec<u8>> {
    let path = std::env::var_os("KB11_XXDP");
    if path.is_none() {
        println!("SKIPPED: KB11_XXDP does not name an XXDP+ disk");
    }
    // One program only.
    if std::env::var_os("KB11_DIAG").is_some() {
        return None;
    }
    path.map(|p| std::fs::read(p).expect("the XXDP+ disk"))
}

/// Runs a program and removes the characters that only fill time. The rest of
/// the messages, without `known`, must be empty.
fn passes(disk: &[u8], name: &str, end: (&str, usize), known: &[&str]) {
    let (output, reason) = run_with(disk, name, (0, &[]), end, 400_000_000);
    let output = output.replace(['\r', '\0', '\x7f'], "");
    assert_eq!(reason, "", "{name}:\n{output}");
    let mut rest = output.clone();
    for text in known {
        assert!(rest.contains(text), "{name}: no {text:?} in\n{output}");
        rest = rest.replace(text, "");
    }
    rest.retain(|c| !c.is_ascii_control() && c != ' ');
    assert_eq!(rest, "", "{name}:\n{output}");
    println!("{}: {} passes", &name[..4], end.1);
}

#[test]
fn one_program() {
    let var = |name| std::env::var(name).unwrap_or_default();
    let (Some(path), name) = (std::env::var_os("KB11_XXDP"), var("KB11_DIAG")) else {
        return;
    };
    if name.is_empty() {
        return;
    }
    let disk = std::fs::read(path).expect("the XXDP+ disk");
    let switches = u16::from_str_radix(&var("KB11_SWITCHES"), 8).unwrap_or(0);
    let answers = var("KB11_ANSWERS");
    let answers: Vec<&str> = answers.split_terminator('/').collect();
    let end = ("END PASS", 2);
    let (output, reason) = run_with(&disk, &name, (switches, &answers), end, 400_000_000);
    println!("{}\n{reason}", output.replace('\r', ""));
}

#[test]
fn ekba() {
    let Some(disk) = disk() else { return };
    let title = ["AA", "CEKBAD0 11/70 CPU #1", "END PASS"];
    passes(&disk, "EKBAD0", ("END PASS", 2), &title);
}

/// EKBB passes apart from the errors that this processor has on purpose.
#[test]
fn ekbb() {
    let Some(disk) = disk() else { return };
    // The summary of a pass has the number of the errors.
    let end = "TOTAL ERRORS SINCE LAST REPORT      2";
    let (output, reason) = run_with(&disk, "EKBBF0", (0, &[]), (end, 1), 200_000_000);
    assert_eq!(reason, "", "EKBB:\n{output}");
    for error in EKBB_ERRORS {
        assert!(output.contains(error), "EKBB:\n{output}");
    }
    // It finds the clock, and devices at the levels 5 and 6.
    assert!(!output.contains("NO "), "EKBB:\n{output}");
    println!("EKBB: 1 pass, with the 2 known errors");
}

#[test]
fn ekbe() {
    let Some(disk) = disk() else { return };
    let title = [
        "CEKBEE0 11/70 MEM MGMT",
        "CPU UNDER TEST FOUND TO BE A KB11-B/C",
        "END PASS #     1  TOTAL ERRORS SINCE LAST REPORT      0",
        "END PASS",
    ];
    passes(&disk, "EKBEE1", ("END PASS", 2), &title);
}

/// The tests of EKBF that need the parity of the cache: 16 reads the error address
/// registers, and the others make a parity error with the maintenance register.
/// There is no model of the cache.
const EKBF_CACHE: [&str; 10] = [
    "000016  013024",
    "000016  013062",
    "000032  017264",
    "000033  017536",
    "000034  020024",
    "000035  020312",
    "000041  022222",
    "000042  022474",
    "000043  022762",
    "000044  023250",
];

/// EKBF passes apart from the tests of the cache.
#[test]
fn ekbf() {
    let Some(disk) = disk() else { return };
    let end = "TOTAL ERRORS SINCE LAST REPORT     10";
    let (output, reason) = run_with(&disk, "EKBFD1", (0, &[]), (end, 1), 400_000_000);
    assert_eq!(reason, "", "EKBF:\n{output}");
    for error in EKBF_CACHE {
        assert!(output.contains(error), "EKBF:\n{output}");
    }
    println!("EKBF: 1 pass, without the 10 errors of the cache tests");
}

/// The errors of EFPA. All but the first are in tests that use the micro-break trap,
/// or the maintenance instructions that show the data path (170003 to 170007). In the
/// first one, the KB11 takes an interrupt before a floating point instruction that it
/// already fetched.
const EFPA_ERRORS: [&str; 24] = [
    "005674", "012522", "013512", "014646", "015044", "016270", "016652", "021006", "021232",
    "023370", "023560", "024604", "025072", "025330", "025422", "025642", "027352", "031122",
    "031232", "031662", "033752", "034176", "035634", "036174",
];

/// The errors of EFPB: the same tests, and in the test 44 (21512) an exception that
/// comes after the next instruction, because the two processors work at the same
/// time.
const EFPB_ERRORS: [&str; 14] = [
    "005164", "005666", "006266", "006332", "006426", "006516", "007304", "010630", "011420",
    "013052", "014116", "014474", "015064", "021512",
];

/// The addresses of the errors in the messages of a floating point diagnostic: the
/// first number after each title.
fn error_addresses(output: &str) -> Vec<String> {
    let output = output.replace(['\r', '\0', '\x7f'], "");
    output
        .split("ERRPC")
        .skip(1)
        .filter_map(|text| {
            text.lines()
                .filter_map(|line| line.get(..6))
                .find(|word| word.parse::<u32>().is_ok())
        })
        .map(String::from)
        .collect()
}

#[test]
fn efpa() {
    let Some(disk) = disk() else { return };
    let (output, reason) = run_with(&disk, "EFPAA0", (0, &[]), ("END PASS", 1), 60_000_000);
    assert_eq!(reason, "", "EFPA:\n{output}");
    assert_eq!(error_addresses(&output), EFPA_ERRORS, "EFPA:\n{output}");
    println!("EFPA: 1 pass, with the 24 known errors");
}

#[test]
fn efpb() {
    let Some(disk) = disk() else { return };
    let (output, reason) = run_with(&disk, "EFPBA1", (0, &[]), ("END PASS", 1), 60_000_000);
    assert_eq!(reason, "", "EFPB:\n{output}");
    assert_eq!(error_addresses(&output), EFPB_ERRORS, "EFPB:\n{output}");
    println!("EFPB: 1 pass, with the 14 known errors");
}

#[test]
fn the_instructions_of_the_11_45() {
    let Some(disk) = disk() else { return };
    let disk = &disk;
    // ASH also prints its title and a star in each pass.
    let title = ["DCKBI-B ASH INSTRUCTION TEST", "*"];
    std::thread::scope(|s| {
        for name in BELL {
            s.spawn(move || passes(disk, name, ("\x07", 3), &[]));
        }
        s.spawn(move || passes(disk, "CKBIB0", ("\x07", 3), &title));
    });
}

#[test]
fn the_line_clock() {
    let Some(disk) = disk() else { return };
    let title = [
        "CZKWA-G LINE FREQUENCY CLOCK TEST",
        "END PASS #     1",
        "END PASS",
        "@",
    ];
    passes(&disk, "ZKWAG0", ("END PASS", 2), &title);
}

/// The test of the DL11-W, which has the registers of a DL11 and of a KW11-L.
#[test]
fn the_serial_line() {
    let Some(disk) = disk() else { return };
    let title = [
        "CZDLDH0 DL11-W 11/44 MFM SLU",
        "01 DEVICES UNDER TEST",
        "END PASS",
    ];
    passes(&disk, "ZDLDH0", ("END PASS", 2), &title);
}

/// CZDZA in the maintenance mode, on all lines of the DZ11. The other modes need a
/// test connector.
#[test]
fn the_multiplexer() {
    let Some(disk) = disk() else { return };
    // The address, the vector, the level, the module with modem control, the mode, one
    // DZ11, all lines, and 9600 bits per second. Switch 0: the program asks for them.
    let answers = ["160100", "300", "5", "A", "I", "1", "377", "16"];
    let (output, reason) = run_with(&disk, "ZDZAG1", (1, &answers), ("END PASS", 2), 400_000_000);
    assert_eq!(reason, "", "CZDZA:\n{output}");
    assert!(output.contains("RUNNING"), "CZDZA:\n{output}");
    assert!(output.contains("ERRORS: 000000"), "CZDZA:\n{output}");
    assert!(!output.contains("TEST NO: "), "CZDZA:\n{output}");
    println!("CZDZA: 2 passes");
}

/// The errors of CERHA: the address and the number of the test. The RH70 is the model of
/// `unibus_devices::rh11`, which says why.
///
/// - 21 and 30 to 33 make parity errors with PAT and IPCK.
/// - 26 looks into the data buffer during a transfer.
/// - 34 to 37 and 54 to 61 make a write check with an error, and look how many words the
///   RH70 already has from the memory.
const ERHA_ERRORS: [&str; 30] = [
    "022562  000021",
    "024176  000026",
    "024602  000030",
    "024672  000030",
    "025204  000031",
    "025274  000031",
    "025704  000032",
    "025740  000032",
    "025774  000032",
    "026432  000033",
    "026466  000033",
    "026522  000033",
    "027146  000034",
    "027544  000035",
    "030142  000036",
    "030540  000037",
    "034602  000054",
    "034630  000054",
    "035030  000055",
    "035056  000055",
    "035166  000056",
    "035256  000056",
    "035304  000056",
    "035414  000057",
    "035504  000057",
    "035532  000057",
    "035732  000060",
    "035760  000060",
    "036166  000061",
    "036214  000061",
];

/// The controller diagnostic of the RH70, with an empty RP06.
#[test]
fn the_massbus() {
    let Some(disk) = disk() else { return };
    let end = "TOTAL NO OF ERRORS ON THIS PASS    30";
    let (output, reason) = run_with(&disk, "ERHAE1", (0, &[]), (end, 1), 400_000_000);
    assert_eq!(reason, "", "CERHA:\n{output}");
    assert!(
        output.contains("FOUND RP06 SINGLE PORT"),
        "CERHA:\n{output}"
    );
    let output = output.replace(['\r', '\0', '\x7f'], "");
    let errors = output.lines().filter_map(|line| line.get(..14));
    let is_error = |e: &&str| {
        e.split("  ")
            .all(|n| n.len() == 6 && n.parse::<u32>().is_ok())
    };
    let errors: Vec<&str> = errors.filter(is_error).collect();
    assert_eq!(errors, ERHA_ERRORS, "CERHA:\n{output}");
    println!("CERHA: 1 pass, with the 30 known errors");
}
