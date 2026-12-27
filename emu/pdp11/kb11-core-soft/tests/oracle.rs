//! The random differential run against the PDP-11/70 of SIMH (docs/pdp11/architecture.md).
//!
//! KB11_ORACLE names the program `pdp11` with the trace hook of oracle/
//! (`make oracle-pdp11` builds it). Without it, the test prints SKIPPED, and
//! passes: that is not a pass of the comparison.
//!
//! Each case is a short program at 1000 and a number of steps. It sets the
//! registers and the PS first, then random instructions follow. Each case
//! starts with the same memory and the same registers. Before each
//! instruction, the test compares the PC, the PS, the registers, the CPU error
//! register, and a hash of all writes to the memory.
//!
//! KB11_SEED and KB11_CASES change the seed and the number of the cases.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kb11_core_soft::instructions::{Format, Info, OPS, Op, decode};
use kb11_core_soft::{Bus, Cpu, IO_PAGE, State};

/// 128 KiB: without memory management, a program reaches 56 KiB of it.
const MEMORY: usize = 0o400000;
const CODE: u16 = 0o1000;
/// The data that the random addresses point to.
const DATA: u16 = 0o2000;
const DATA_WORDS: u16 = 0o400;
const HANDLER: u16 = 0o600;
const STEPS: usize = 40;
const SIMH_SYSTEM_ID: u16 = 0o11064;
/// The word at 0 that turns the trace of SIMH on.
const MAGIC: u16 = 0o123456;

/// splitmix64: a seed gives the same cases on each host.
struct Rng(u64);

/// A PS with modes that exist: mode 2 becomes mode 3.
fn real_modes(ps: u16) -> u16 {
    ps | (ps >> 1 & 0o50000)
}

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u16) -> u16 {
        (self.next() % u64::from(n)) as u16
    }
    fn one_in(&mut self, n: u16) -> bool {
        self.below(n) == 0
    }
    /// A number, often at a boundary.
    fn number(&mut self) -> u16 {
        const EDGES: [u16; 12] = [
            0, 1, 2, 0o177, 0o200, 0o377, 0o400, 0o77777, 0o100000, 0o100001, 0o177600, 0o177777,
        ];
        if self.one_in(2) {
            EDGES[usize::from(self.below(12))]
        } else {
            self.next() as u16
        }
    }
    /// An address: mostly in the data, sometimes a register of the processor,
    /// a missing device or an odd address.
    fn address(&mut self) -> u16 {
        match self.below(24) {
            0 => 0o177776,
            1 => [0o177772, 0o177774, 0o177766, 0o177775, 0o177777, 0o177773]
                [usize::from(self.below(6))],
            2 => 0o164000 + 2 * self.below(0o100),
            3 => (DATA + self.below(2 * DATA_WORDS)) | 1,
            4 => 0o340 + (self.below(0o100) & !1),
            _ => DATA + 2 * self.below(DATA_WORDS),
        }
    }
    fn stack(&mut self) -> u16 {
        match self.below(12) {
            0 => 0o300 + 2 * self.below(0o60),
            1 => self.below(0o20),
            2 => DATA | 1,
            _ => DATA + 0o200 + 2 * self.below(0o200),
        }
    }
}

/// The memory of the test, with the hash of the trace hook.
struct Memory {
    words: Vec<u16>,
    hash: u64,
    /// The program used an address of the I/O page that SIMH can have. From
    /// 164000 to 164177, nothing answers in both.
    other_device: bool,
}

impl Memory {
    fn find(&mut self, address: u32) -> Option<&mut u16> {
        self.other_device |= address >= IO_PAGE && !(0o17_764_000..0o17_764_200).contains(&address);
        self.words.get_mut(address as usize / 2)
    }

    fn note(&mut self, address: u32, byte: u64, data: u16) {
        let item = u64::from(address) << 17 | byte << 16 | u64::from(data);
        self.hash = (self.hash ^ item).wrapping_mul(0x100_0000_01b3);
    }
}

impl Bus for Memory {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.find(address).copied()
    }
    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        *self.find(address)? = word;
        self.note(address, 0, word);
        Some(())
    }
    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        let word = self.find(address)?;
        *word = if address & 1 != 0 {
            *word & 0o377 | u16::from(byte) << 8
        } else {
            *word & !0o377 | u16::from(byte)
        };
        self.note(address, 1, u16::from(byte));
        Some(())
    }
    fn request(&self) -> u8 {
        0
    }
    fn acknowledge(&mut self, _level: u8) -> u16 {
        unreachable!("no device")
    }
    fn reset(&mut self) {}
}

/// A random operand: the 6 bits, and the word after the instruction.
fn operand(rng: &mut Rng, extra: &mut Vec<u16>) -> u16 {
    let mode = rng.below(8);
    let register = if rng.one_in(6) { 7 } else { rng.below(7) };
    match (mode, register) {
        // The PC as a register, or its contents as an address: rare.
        (0 | 1 | 4 | 5, 7) if !rng.one_in(20) => return operand(rng, extra),
        (2, 7) => extra.push(rng.number()),
        (3, 7) => extra.push(rng.address()),
        (6 | 7, 7) => extra.push(rng.address().wrapping_sub(CODE + 0o40)),
        (6 | 7, _) => {
            let small = 2 * rng.below(0o20);
            extra.push(if rng.one_in(2) {
                small
            } else {
                small.wrapping_neg()
            });
        }
        _ => {}
    }
    mode << 3 | register
}

fn instruction(rng: &mut Rng, code: &mut Vec<u16>) {
    let Info {
        op,
        code: base,
        bits,
        format,
        ..
    } = OPS[usize::from(rng.below(OPS.len() as u16))];
    if matches!(op, Op::Halt | Op::Wait) {
        return;
    }
    let mut extra = Vec::new();
    let fields = match format {
        Format::None => 0,
        Format::R | Format::N | Format::Cc => rng.below(1 << bits),
        Format::Nn => rng.below(4),
        Format::Dd => operand(rng, &mut extra),
        Format::Branch => rng.below(3),
        Format::Code => rng.below(0o400),
        Format::Rss | Format::Rdd => rng.below(7) << 6 | operand(rng, &mut extra),
        Format::Rnn => rng.below(7) << 6 | rng.below(3),
        Format::Ssdd => {
            let source = operand(rng, &mut extra);
            source << 6 | operand(rng, &mut extra)
        }
    };
    code.push(base | fields);
    code.append(&mut extra);
}

/// The program of one case.
fn case(rng: &mut Rng) -> Vec<u16> {
    let mut code = Vec::new();
    for n in 0..6 {
        let value = if rng.one_in(3) {
            rng.number()
        } else {
            rng.address()
        };
        code.extend([0o012700 | n, value]);
    }
    code.extend([0o012706, rng.stack()]);
    // MOV #ps,@#177776. The T bit does not change; RTI and RTT can set it.
    let ps = if rng.one_in(3) {
        real_modes(rng.next() as u16)
    } else {
        rng.below(0o400)
    };
    code.extend([0o012737, ps, 0o177776]);
    while code.len() < 0o70 {
        if rng.one_in(12) {
            // A word that is not an instruction, but not the floating point group.
            code.push(rng.next() as u16 & 0o107777);
        } else {
            instruction(rng, &mut code);
        }
    }
    code.truncate(0o70);
    // Random data must not stop the processor.
    for word in &mut code {
        if matches!(decode(*word), Op::Halt | Op::Wait) {
            *word = 0o240;
        }
    }
    code
}

/// The first contents of the memory: the vectors, their handler and the data.
fn first_memory(rng: &mut Rng) -> Vec<(u16, u16)> {
    let mut words = Vec::new();
    for vector in (0o4..0o400).step_by(4) {
        // Most handlers run in kernel mode, some with the other registers. The
        // priority is 7: with a lower one, a program interrupt has no end.
        let ps = if rng.one_in(8) {
            real_modes(rng.next() as u16) & 0o174000
        } else {
            0
        } | 0o340;
        words.extend([(vector, HANDLER + 2 * rng.below(4)), (vector + 2, ps)]);
    }
    for n in 0..8 {
        words.push((
            HANDLER + 2 * n,
            if n % 2 == 0 {
                0o240
            } else {
                0o2 + 4 * (n >> 1 & 1)
            },
        ));
    }
    for n in 0..DATA_WORDS {
        words.push((DATA + 2 * n, rng.number() | 0o400));
    }
    words
}

/// The registers of the second set, and the stacks of the modes, at the start.
const SECOND_SET: u16 = 0o3000;
const STACKS: [(u16, &str, u16); 3] = [
    (0, "KSP", 0o3400),
    (0o40000, "SSP", 0o3300),
    (0o140000, "USP", 0o3200),
];

struct Run {
    first: Vec<(u16, u16)>,
    cases: Vec<Vec<u16>>,
}

/// The 56 KiB that a program reaches, at the start of a case. The word at 0
/// turns the trace on.
fn image(first: &[(u16, u16)]) -> Vec<u16> {
    let mut words = vec![0; 0o70000];
    words[0] = MAGIC;
    for &(address, word) in first {
        words[usize::from(address) / 2] = word;
    }
    words
}

/// The words from address 0 as an absolute loader tape, which SIMH loads.
fn absolute_loader(words: &[u16]) -> Vec<u8> {
    let mut tape = Vec::new();
    let mut block = |address: u16, data: &[u8]| {
        let mut bytes = vec![1, 0];
        bytes.extend((data.len() as u16 + 6).to_le_bytes());
        bytes.extend(address.to_le_bytes());
        bytes.extend(data);
        let sum = bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b));
        bytes.push(sum.wrapping_neg());
        tape.extend(bytes);
    };
    let data: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    block(0, &data);
    // The last block has no data. An odd address: no start.
    block(1, &[]);
    tape
}

/// Runs the cases in SIMH and returns the lines of each one.
fn simh(program: &Path, directory: &Path, run: &Run) -> Vec<Vec<String>> {
    let script = directory.join("run.ini");
    let trace = directory.join("trace");
    let _ = std::fs::remove_file(&trace);
    let mut text = String::from("set cpu 11/70\nset cpu nofpp\nset cpu 128K\n");
    text += "dep STOP_SPA 0\ndep STOP_VECA 0\ndep STOP_TRAPS 0\n";
    std::fs::write(
        directory.join("first.lda"),
        absolute_loader(&image(&run.first)),
    )
    .unwrap();
    for code in &run.cases {
        text += "reset all\nload first.lda\ndep CPUERR 0\ndep SYSTEM MBRK 0\n";
        for n in 0..6 {
            writeln!(text, "dep R0{n} 0\ndep R1{n} {:o}", SECOND_SET + 2 * n).unwrap();
        }
        for (_, name, value) in STACKS {
            writeln!(text, "dep {name} {value:o}").unwrap();
        }
        for (n, word) in code.iter().enumerate() {
            writeln!(text, "dep {:o} {word:o}", usize::from(CODE) + 2 * n).unwrap();
        }
        writeln!(text, "dep psw 0\ndep pc {CODE:o}\nstep {STEPS}").unwrap();
    }
    text += "exit\n";
    std::fs::write(&script, text).unwrap();
    let mut child = Command::new(program)
        .arg(&script)
        .current_dir(directory)
        .env("KB11_TRACE", &trace)
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(directory.join("simh.out")).unwrap())
        .stderr(Stdio::null())
        .spawn()
        .expect("SIMH does not start");
    let end = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > end {
            child.kill().unwrap();
            panic!("SIMH does not end");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(status.success(), "SIMH ended with {status}");
    let text = std::fs::read_to_string(&trace).expect("no trace");
    text.split("start\n")
        .skip(1)
        .map(|c| c.lines().map(String::from).collect())
        .collect()
}

fn line(cpu: &Cpu, bus: &Memory) -> String {
    let r = cpu.registers();
    let mut text = format!("{:06o} {:06o}", r[7], cpu.ps());
    for value in &r[..7] {
        write!(text, " {value:06o}").unwrap();
    }
    write!(text, " {:06o} {:016x}", cpu.error(), bus.hash).unwrap();
    text
}

/// A reason to end the comparison of a case before the next instruction.
fn known_difference(cpu: &Cpu) -> Option<&'static str> {
    let (sp, pc) = (cpu.registers()[6], cpu.registers()[7]);
    if pc & 1 != 0 || pc >= 0o160000 {
        // Table B of the Architecture Handbook, item 28.
        Some("a fetch from an odd address or the I/O page: SIMH does not change the PC")
    } else if cpu.ps() >> 14 != 0 && (sp <= 4 || sp >= 0o177700) {
        Some("a stack at the PS: SIMH changes the SP and the PS in another order")
    } else {
        None
    }
}

/// True if R6 addresses an operand of the instruction in the mode 1, 2, 4 or 5.
fn stack_operand(word: u16) -> bool {
    let format = OPS.iter().find(|i| i.op == decode(word)).map(|i| i.format);
    let stack = |spec: u16| matches!(spec & 0o77, 0o16 | 0o26 | 0o46 | 0o56);
    match format {
        Some(Format::Ssdd) => stack(word) || stack(word >> 6),
        Some(Format::Dd | Format::Rdd | Format::Rss) => stack(word),
        _ => false,
    }
}

/// The reason, if a state that is not equal comes from a known difference:
/// SIMH differs from the documents of the KB11, or has a register that this
/// processor does not have. `word` is the last instruction.
///
/// Such a reason also hides an error of this processor. Thus
/// tests/differences.rs has a test of this side for each one.
fn explain(cpu: &Cpu, bus: &Memory, word: u16, reference: &str) -> Option<&'static str> {
    const ODD_OR_MISSING: u16 = 0o160;
    const YELLOW: u16 = 0o10;
    const RED: u16 = 0o4;
    const TRACE: u16 = 0o20;
    const NEGATIVE: u16 = 0o10;
    const OVERFLOW: u16 = 0o2;
    let op = decode(word);
    let sp = cpu.registers()[6];
    let field = |n| {
        reference
            .split(' ')
            .nth(n)
            .and_then(|e| u16::from_str_radix(e, 8).ok())
    };
    let (ps, reference_sp, error) = (field(1)?, field(8)?, field(9)?);
    let mode_2 = |ps: u16| ps >> 14 == 2 || ps >> 12 & 3 == 2;
    if bus.other_device {
        Some("a register that SIMH has and this processor does not have")
    } else if mode_2(cpu.ps()) || mode_2(ps) {
        // The test cannot set the first value of its stack pointer in SIMH.
        Some("mode 2, which does not exist")
    } else if sp.max(reference_sp) >= 0o177700 {
        Some("a stack at the PS: SIMH changes the SP and the PS in another order")
    } else if op == Op::Div && cpu.ps() & OVERFLOW != 0 && cpu.ps() ^ ps == NEGATIVE {
        // EKBB, test 14.
        Some("DIV with an overflow: SIMH sets N from the signs")
    } else if matches!(op, Op::Jmp | Op::Jsr) && word & 0o70 == 0 {
        // Handbook, chapter 4 ("Reserved and illegal instruction traps"), and
        // Table B, item 5.
        Some("JMP or JSR to a register: SIMH traps to 10, not to 4")
    } else if sp == 0 && cpu.error() & (RED | ODD_OR_MISSING) != 0 {
        // Handbook, page 5-4: a push into the red zone does not write. KB11-C
        // manual, page II-6-7: an odd stack does not set the red zone bit.
        Some("a fatal stack error: SIMH writes first, and sets the red zone bit")
    } else if (cpu.error() ^ error) & (YELLOW | RED) != 0
        || (cpu.error() | error) & (YELLOW | RED) != 0 && stack_operand(word)
    {
        // KB11-C manual, page II-6-8: each write that R6 addresses is a push.
        Some("SIMH checks the stack limit at each -(SP), and not at a write through (SP)")
    } else if cpu.program_requests() != 0 {
        // Handbook, page 5-5: the service routine clears the request.
        Some("SIMH clears a program interrupt request when it takes it")
    } else if matches!(op, Op::Clr | Op::Clrb | Op::Sxt)
        && (cpu.error() & ODD_OR_MISSING != 0 || word & 0o10 != 0)
    {
        // Table B, item 36.
        Some("CLR or SXT: SIMH changes the condition codes before the address, and does not read")
    } else if op == Op::Rtt || op == Op::Rti && cpu.ps() & TRACE == 0 {
        // KB11-C manual, table 6-2: the T bit of the new PS decides, and RTT has
        // no trap.
        Some("RTI or RTT with the T bit on: SIMH does the trap of the old T bit")
    } else {
        None
    }
}

fn compare(program: &Path, directory: &Path, seed: u64, count: usize) {
    let mut rng = Rng(seed);
    let first = first_memory(&mut rng);
    let run = Run {
        first,
        cases: (0..count).map(|_| case(&mut rng)).collect(),
    };
    let reference = simh(program, directory, &run);
    assert_eq!(
        reference.len(),
        count,
        "SIMH has another number of cases (seed {seed})"
    );

    let first = image(&run.first);
    let mut instructions = 0;
    let mut known: BTreeMap<&str, usize> = BTreeMap::new();
    for (n, (code, lines)) in run.cases.iter().zip(&reference).enumerate() {
        let mut bus = Memory {
            words: vec![0; MEMORY / 2],
            hash: 0,
            other_device: false,
        };
        bus.words[..first.len()].copy_from_slice(&first);
        bus.words[usize::from(CODE) / 2..][..code.len()].copy_from_slice(code);
        let mut cpu = Cpu::new(MEMORY as u32);
        cpu.start(0, 0o4000);
        for k in 0..6 {
            cpu.set_register(k, SECOND_SET + 2 * k as u16);
        }
        for (ps, _, value) in STACKS {
            cpu.start(0, ps);
            cpu.set_register(6, value);
        }
        cpu.start(CODE, 0);
        cpu.system_id = SIMH_SYSTEM_ID;
        let mut last = 0;
        let mut history: Vec<String> = Vec::new();
        for (k, expected) in lines.iter().enumerate() {
            if !cpu.service(&mut bus) {
                // The traps have no end.
                break;
            }
            let got = line(&cpu, &bus);
            let pc = usize::from(cpu.registers()[7]);
            let words: Vec<_> = (0..3)
                .filter_map(|i| bus.words.get(pc / 2 + i))
                .map(|w| format!("{w:06o}"))
                .collect();
            let word = bus.words.get(pc / 2).copied().unwrap_or(0);
            history.push(format!("{got}  {:?} {}", decode(word), words.join(" ")));
            if got != *expected
                && let Some(reason) = explain(&cpu, &bus, last, expected)
            {
                *known.entry(reason).or_default() += 1;
                break;
            }
            if got != *expected {
                let from = history.len().saturating_sub(4);
                panic!(
                    "seed {seed}, case {n}, step {k}: the state before the instruction differs\n  \
                     PC     PS     R0     R1     R2     R3     R4     R5     SP     error  hash\n  {}\nSIMH:\n  {expected}",
                    history[from..].join("\n  ")
                );
            }
            if let Some(reason) = known_difference(&cpu) {
                *known.entry(reason).or_default() += 1;
                break;
            }
            last = word;
            cpu.execute(&mut bus);
            instructions += 1;
            if cpu.state() != State::Run {
                break;
            }
        }
    }
    println!("seed {seed}: {count} cases, {instructions} instructions are equal");
    // A large part of the cases must not end at a known difference.
    assert!(instructions > 15 * count, "the cases are too short");
    for (reason, n) in known {
        println!("  {n} cases end at a known difference: {reason}");
    }
}

#[test]
fn random_programs_agree_with_simh() {
    let Some(program) = std::env::var_os("KB11_ORACLE").map(PathBuf::from) else {
        println!("SKIPPED: KB11_ORACLE does not name the PDP-11 of SIMH (make oracle-pdp11)");
        return;
    };
    let number =
        |name: &str, default: u64| std::env::var(name).map_or(default, |v| v.parse().expect(name));
    let seed = number("KB11_SEED", 1);
    let count = number("KB11_CASES", 1000) as usize;
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("kb11-oracle-{seed}"));
    std::fs::create_dir_all(&directory).unwrap();
    compare(&program, &directory, seed, count);
}
