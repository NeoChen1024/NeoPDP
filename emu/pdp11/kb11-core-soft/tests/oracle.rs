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
//! register, a hash of all writes to the memory, the registers of the memory
//! management, and a hash of its page registers.
//!
//! The cases use one of eight first states of the memory. Two of them have the
//! memory management off, and each of the others has its own random pages. In every
//! second state, half of the instructions are those of the floating point processor.
//! The accumulators then start with random numbers, and the comparison has the
//! registers of that processor also.
//!
//! KB11_SEED and KB11_CASES change the seed and the number of the cases.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kb11_core_soft::instructions::{Format, Info, OPS, Op, decode};
use kb11_core_soft::{Bus, Cpu, State};

/// 56 KiB, which the loader tape of a case fills.
const MEMORY: usize = 0o160000;
const CODE: u16 = 0o1000;
/// The data that the random addresses point to.
const DATA: u16 = 0o2000;
const DATA_WORDS: u16 = 0o400;
const HANDLER: u16 = 0o600;
/// The first state of the memory management: address and descriptor of each of
/// the 64 pages (the mode, the space and the number are the index), then MMR0
/// and MMR3. The trace hook of SIMH reads it here.
const PAGES: u16 = 0o4000;
/// After them: a word that is 1 for a state with floating point instructions, then
/// the accumulators.
const FLOATING: u16 = PAGES + 2 * 130;
const STATES: usize = 8;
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
    /// The first word of a floating point number. Most exponents are near 200, so
    /// that a sum needs both numbers.
    fn floating(&mut self) -> u16 {
        let exponent = match self.below(16) {
            0 => 0,
            1 => 0o377,
            2 | 3 => self.below(0o400),
            _ => 0o170 + self.below(0o30),
        };
        let fraction = match self.below(3) {
            0 => 0,
            1 => 0o177,
            _ => self.below(0o200),
        };
        self.below(2) << 15 | exponent << 7 | fraction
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
        match self.below(28) {
            0 => 0o177776,
            1 => [0o177772, 0o177774, 0o177766, 0o177775, 0o177777, 0o177773]
                [usize::from(self.below(6))],
            2 => 0o164000 + 2 * self.below(0o100),
            3 => (DATA + self.below(2 * DATA_WORDS)) | 1,
            4 => 0o340 + (self.below(0o100) & !1),
            5 => [0o177572, 0o177573, 0o177574, 0o177576, 0o172516][usize::from(self.below(5))],
            // Another page, which can be the same memory.
            7 | 8 => DATA + 2 * self.below(DATA_WORDS) + 0o20000 * self.below(7),
            6 => [0o172200, 0o172300, 0o177600][usize::from(self.below(3))] + 2 * self.below(0o40),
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
    /// The program used an address of the Unibus that SIMH can have. From
    /// 17764000 to 17764177, nothing answers in both.
    other_device: bool,
    /// The first read of the instruction: its address, or None without an answer.
    first: Option<Option<u32>>,
    /// The vectors that the instruction and the traps after it read, and how many of
    /// them are for an error of an access.
    vectors: u32,
    aborts: u32,
    /// The number of the words that the instruction wrote, and the first address.
    written: Option<(u32, u32)>,
}

impl Memory {
    fn find(&mut self, address: u32) -> Option<&mut u16> {
        self.other_device |=
            address >= 0o17_000_000 && !(0o17_764_000..0o17_764_200).contains(&address);
        self.words.get_mut(address as usize / 2)
    }

    /// ABS and NEG write only the first word of a number that is not zero (FP11-C
    /// Maintenance Manual, page 3-18). SIMH writes all words, also those that do not
    /// change: they are in its hash.
    fn restored(&mut self, cpu: &Cpu) {
        let Some((1, address)) = self.written else {
            return;
        };
        let words = if cpu.fpp.status & 0o200 != 0 { 4 } else { 2 };
        for k in 1..words {
            let address = address + 2 * k;
            if let Some(word) = self.words.get(address as usize / 2).copied() {
                self.note(address, 0, word);
            }
        }
    }

    fn note(&mut self, address: u32, byte: u64, data: u16) {
        let item = u64::from(address) << 17 | byte << 16 | u64::from(data);
        self.hash = (self.hash ^ item).wrapping_mul(0x100_0000_01b3);
    }
}

impl Bus for Memory {
    fn read(&mut self, address: u32) -> Option<u16> {
        let word = self.find(address).copied();
        self.first.get_or_insert(word.map(|_| address));
        self.vectors += u32::from(address < 0o400 && address % 4 == 0);
        self.aborts += u32::from(address == 0o4 || address == 0o250);
        word
    }
    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        *self.find(address)? = word;
        let (count, first) = self.written.unwrap_or((0, address));
        self.written = Some((count + 1, first));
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

/// An instruction that a program must not have: it stops the processor, or it is a
/// maintenance instruction, which SIMH does not have.
fn not_permitted(op: Op) -> bool {
    matches!(
        op,
        Op::Halt | Op::Wait | Op::Ldub | Op::Msn | Op::Stao | Op::Stqo
    )
}

fn instruction(rng: &mut Rng, code: &mut Vec<u16>, floating: bool) {
    let first = OPS.iter().position(|i| i.op == Op::Cfcc).unwrap();
    let range = if floating && rng.one_in(2) {
        first..OPS.len()
    } else {
        0..first
    };
    let Info {
        op,
        code: base,
        bits,
        format,
        ..
    } = OPS[range.start + usize::from(rng.below(range.len() as u16))];
    if not_permitted(op) {
        return;
    }
    let mut extra = Vec::new();
    let fields = match format {
        Format::None => 0,
        Format::R | Format::N | Format::Cc => rng.below(1 << bits),
        Format::Nn => rng.below(4),
        Format::Dd if op == Op::Ldfps && rng.one_in(2) => {
            // A new mode.
            extra.push(rng.next() as u16 & !0o20);
            0o27
        }
        Format::Dd => operand(rng, &mut extra),
        Format::Fop => operand(rng, &mut extra),
        Format::Acdd | Format::Acfop => rng.below(4) << 6 | operand(rng, &mut extra),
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
fn case(rng: &mut Rng, floating: bool) -> Vec<u16> {
    let mut code = Vec::new();
    for n in 0..6 {
        let value = if rng.one_in(if floating { 12 } else { 3 }) {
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
    if floating {
        code.extend([0o170127, rng.next() as u16 & !0o20]);
    }
    while code.len() < 0o70 {
        if rng.one_in(12) {
            code.push(rng.next() as u16);
        } else {
            instruction(rng, &mut code, floating);
        }
    }
    code.truncate(0o70);
    // Random data must not stop the processor.
    for word in &mut code {
        if not_permitted(decode(*word)) {
            *word = 0o240;
        }
    }
    code
}

/// The pages of a state, and MMR0 and MMR3. Most pages have the addresses that they
/// have without relocation, so that a program can run.
fn pages(rng: &mut Rng) -> Vec<u16> {
    let mut words = Vec::new();
    let mmr3 = rng.below(8) | (rng.below(2) << 4);
    for page in 0..64 {
        let number = page & 7;
        let io_page = if mmr3 & 0o20 != 0 { 0o177600 } else { 0o7600 };
        let base = match (number, rng.below(6)) {
            (0, _) if page < 0o20 => 0,
            (7, 0..5) => io_page,
            (_, 0) => rng.below(0o1600),
            _ => number << 7,
        };
        // Page 0 has the program, the vectors and the handlers.
        let limited = if number == 0 { 24 } else { 3 };
        let access = if rng.one_in(limited) { rng.below(8) } else { 6 };
        let length = if rng.one_in(limited) {
            (rng.below(0o200) << 8) | (rng.below(2) << 3)
        } else {
            0o77400
        };
        words.extend([base, length | access]);
    }
    words.extend([1 | (rng.below(2) << 9), mmr3]);
    words
}

/// The first contents of the memory: the vectors, their handler, the data and the
/// state of the memory management.
fn first_memory(rng: &mut Rng, relocated: bool, floating: bool) -> Vec<(u16, u16)> {
    let mut words = Vec::new();
    if relocated {
        for (n, word) in pages(rng).into_iter().enumerate() {
            words.push((PAGES + 2 * n as u16, word));
        }
    }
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
        let word = if floating && n % 4 == 0 {
            rng.floating()
        } else {
            rng.number() | 0o400
        };
        words.push((DATA + 2 * n, word));
    }
    if floating {
        words.push((FLOATING, 1));
        for n in 0..24 {
            let word = if n % 4 == 0 {
                rng.floating()
            } else {
                rng.number()
            };
            words.push((FLOATING + 2 + 2 * n, word));
        }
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
    /// The first states of the memory. Case n has the state n modulo STATES.
    first: Vec<Vec<u16>>,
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
    let mut text = String::from("set cpu 11/70\nset cpu fpp\nset cpu 56K\n");
    text += "dep STOP_SPA 0\ndep STOP_VECA 0\ndep STOP_TRAPS 0\n";
    for (n, first) in run.first.iter().enumerate() {
        std::fs::write(
            directory.join(format!("first{n}.lda")),
            absolute_loader(first),
        )
        .unwrap();
    }
    for (n, code) in run.cases.iter().enumerate() {
        writeln!(text, "reset all\nload first{}.lda", n % STATES).unwrap();
        text += "dep CPUERR 0\ndep SYSTEM MBRK 0\n";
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
    // 5000 programs take 10 s on a computer without other work.
    let end = Instant::now() + Duration::from_secs(120);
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

/// The addresses of the page registers, in the order of the index: the address, then
/// the descriptor.
fn page_registers() -> impl Iterator<Item = (u32, u32)> {
    [0o17_772_300, 0o17_772_200, 0, 0o17_777_600]
        .into_iter()
        .flat_map(|mode| (0..16).map(move |n| (mode, n)))
        .filter(|(mode, _)| *mode != 0)
        .map(|(mode, n)| (mode + 0o40 + 2 * n, mode + 2 * n))
}

const MMR0: u32 = 0o17_777_572;
const MMR1: u32 = 0o17_777_574;
const MMR2: u32 = 0o17_777_576;
const MMR3: u32 = 0o17_772_516;

/// MMR0 without the bits that SIMH does not have: bit 7, and the page of the last
/// reference if no abort kept it.
fn mmr0(value: u16) -> u16 {
    value
        & if value & 0o160000 != 0 {
            !0o200
        } else {
            !0o376
        }
}

/// MMR1 without the changes of the PC. The KB11 has them (Handbook, page 6-13), and
/// SIMH only sometimes. tests/differences.rs has a test of it.
///
/// A program can see MMR1 only if an abort keeps it: the next fetch clears it.
fn mmr1(value: u16, mmr0: u16) -> u16 {
    let [low, high] = value.to_le_bytes();
    // The two pushes of a trap are only in the KB11 (EKBE, at 56710).
    if mmr0 & 0o160000 == 0 || value == 0o173366 {
        return 0;
    }
    match (low & 7, high & 7) {
        (7, 7) => 0,
        (7, _) => high.into(),
        (_, 7) => low.into(),
        _ => value,
    }
}

/// The state of SIMH with the same rule for MMR1.
fn reference_line(text: &str) -> String {
    let mut fields: Vec<String> = text.split(' ').map(String::from).collect();
    let octal = |text: &str| u16::from_str_radix(text, 8).unwrap();
    fields[12] = format!("{:06o}", mmr1(octal(&fields[12]), octal(&fields[11])));
    fields.join(" ")
}

/// The physical address of the PC.
fn instruction_address(cpu: &mut Cpu, bus: &mut Memory) -> u32 {
    let pc = u32::from(cpu.registers()[7]);
    if cpu.access(bus, MMR0, None).unwrap() & 1 == 0 {
        return pc;
    }
    let mode = match cpu.ps() >> 14 {
        0 => 0o17_772_340,
        1 => 0o17_772_240,
        _ => 0o17_777_640,
    };
    let base = cpu.access(bus, mode + (pc >> 13) * 2, None).unwrap();
    ((u32::from(base) << 6) + (pc & 0o17777)) & 0o777_777
}

fn line(cpu: &mut Cpu, bus: &mut Memory, floating: bool) -> String {
    let other_device = bus.other_device;
    let mut read = |address| cpu.access(bus, address, None).unwrap();
    let hash = page_registers().fold(0u64, |hash, (base, descriptor)| {
        let (base, descriptor) = (read(base), read(descriptor));
        // An access to a register of the memory management does not change A and W
        // (KB11-C manual, page IV-6-2). In SIMH it does.
        let used = if base & 0o7400 == 0o7400 { 0o300 } else { 0 };
        let item = u64::from(base) << 16 | u64::from(descriptor & !used);
        (hash ^ item).wrapping_mul(0x100_0000_01b3)
    });
    let status = [mmr0(read(MMR0)), mmr1(read(MMR1), read(MMR0)), read(MMR2)];
    bus.other_device = other_device;
    let r = cpu.registers();
    let mut text = format!("{:06o} {:06o}", r[7], cpu.ps());
    for value in &r[..7] {
        write!(text, " {value:06o}").unwrap();
    }
    write!(text, " {:06o} {:016x}", cpu.error(), bus.hash).unwrap();
    for value in status {
        write!(text, " {value:06o}").unwrap();
    }
    if floating {
        let fpp = &cpu.fpp;
        write!(
            text,
            " {:06o} {:06o} {:06o}",
            // SIMH does not have the maintenance bit.
            fpp.status & !0o20,
            fpp.code,
            fpp.address
        )
        .unwrap();
        for ac in fpp.ac {
            write!(text, " {ac:016x}").unwrap();
        }
    }
    write!(text, " {hash:016x}").unwrap();
    text
}

/// A reason to end the comparison of a case before the next instruction.
fn known_difference(cpu: &Cpu) -> Option<&'static str> {
    let (sp, pc) = (cpu.registers()[6], cpu.registers()[7]);
    if pc & 1 != 0 || pc >= 0o160000 {
        // Table B of the Architecture Handbook, item 28.
        Some("a fetch with an error: SIMH does not change the PC")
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

/// The accumulators of two states differ only in their low 16 bits.
fn near(a: &str, b: &str) -> bool {
    let high = |text: &str| -> Vec<String> {
        let fields = text.split(' ').skip(17).take(6);
        fields.map(|f| f[..12].to_string()).collect()
    };
    high(a) == high(b)
}

/// `explain` for an instruction of the floating point processor. "MM" is the FP11-C
/// Maintenance Manual.
fn floating_difference(
    op: Op,
    words: [u16; 3],
    before: [u16; 8],
    cpu: &Cpu,
    now: &str,
    reference: &str,
) -> Option<&'static str> {
    // The numbers of the fields.
    const FPS: usize = 14;
    const AC0: usize = 17;
    const AC5: usize = 22;
    const CHOP: u16 = 0o40;
    const DOUBLE: u16 = 0o200;
    let word = words[0];
    let status = cpu.fpp.status;
    let exception = |codes: &[u16]| status & 0o100000 != 0 && codes.contains(&cpu.fpp.code);
    let different: Vec<usize> = (now.split(' ').zip(reference.split(' ')).enumerate())
        .filter(|(_, (a, b))| a != b)
        .map(|(n, _)| n)
        .collect();
    let accumulators = different.iter().all(|n| (AC0..=AC5).contains(n));
    // The register of the operand, or an absolute address.
    let operand = if word & 7 == 7 {
        words[1]
    } else {
        before[usize::from(word & 7)]
    };
    let last = now.split(' ').count() - 1;
    let one_word = matches!(op, Op::Tstf | Op::Absf | Op::Negf);
    if word < 0o170000 {
        None
    } else if matches!(op, Op::Ldub | Op::Msn | Op::Stao | Op::Stqo) {
        Some("a maintenance instruction: an illegal code in SIMH")
    } else if word & 0o70 != 0 && !(0o20..0o177760).contains(&operand) {
        Some("the PS as a floating point operand: SIMH has another order")
    } else if op == Op::Stfps && cpu.fpp.status & 0o20 != 0 {
        Some("the maintenance bit of the FPS, which SIMH does not have")
    } else if one_word
        && word & 0o70 != 0
        && (operand >= 0o160000 || different.iter().any(|n| [9, 10, 11, last].contains(n)))
    {
        // MM, page 3-18.
        Some("TST, ABS or NEG: SIMH reads and writes all words, not only the first one")
    } else if op == Op::Modf
        && status & DOUBLE != 0
        && different.iter().all(|n| (FPS..=AC5).contains(n))
    {
        // Handbook, page 8-25.
        Some("the last bits of MODD: SIMH has another number of bits in the product")
    } else if matches!(word & 0o77, 0o17 | 0o47) {
        // EFPB, test 50.
        Some("(PC) or -(PC) as a floating point operand: SIMH reads more than one word")
    } else if op == Op::Ldexp && exception(&[0o10, 0o12]) {
        // Handbook, page 8-31.
        Some("LDEXP with an overflow or an underflow: SIMH keeps 8 bits of the exponent")
    } else if matches!(op, Op::Tstf | Op::Absf | Op::Negf) && exception(&[0o14]) {
        // Handbook, pages 8-19, 8-35 and 8-36.
        Some("TST, ABS or NEG of an undefined variable: SIMH does not execute it")
    } else if op == Op::Stcfd && word & 0o70 == 0 && status & DOUBLE != 0 && accumulators {
        // EFPA, test 7.
        Some("STCDF to an accumulator: SIMH does not clear the low half")
    } else if matches!(op, Op::Addf | Op::Subf)
        && status & CHOP != 0
        && accumulators
        && (status & DOUBLE == 0 || near(now, reference))
    {
        // MM, page 5-5.
        Some("a chopped sum: SIMH has more bits of the smaller number")
    } else {
        None
    }
}

/// Two states differ only in the last field, the page registers.
fn only_pages(a: &str, b: &str) -> bool {
    let rest = |text: &str| text.rsplit_once(' ').map(|(rest, _)| rest.to_string());
    rest(a) == rest(b)
}

/// The address of a descriptor of page 7, the page that has the descriptors.
fn own_descriptor(address: u16) -> bool {
    matches!(address & !0o21, 0o172216 | 0o172316 | 0o177616)
}

/// The instruction can use MMR0 or MMR1: one of its addresses is there, or a word
/// that it can use as an address.
fn reads_status(bus: &Memory, words: [u16; 3], before: [u16; 8]) -> bool {
    let status = |address: u16| (0o177570..=0o177577).contains(&address);
    // A register can change by 8 before the access.
    let near = |address: u16| {
        [0, 2, 4, 8]
            .iter()
            .any(|k| status(address.wrapping_sub(*k)))
    };
    let pointer = |address: u16| {
        let word = bus.words.get(usize::from(address) / 2);
        status(address) || word.is_some_and(|w| status(*w))
    };
    before
        .iter()
        .any(|r| near(*r) || pointer(*r) || pointer(r.wrapping_sub(2)))
        || words[1..].iter().any(|w| {
            pointer(*w)
                || before.iter().any(|r| {
                    [0, 2, 4, 6]
                        .iter()
                        .any(|k| pointer(r.wrapping_add(*w).wrapping_add(*k)))
                })
        })
}

/// The reason, if a state that is not equal comes from a known difference:
/// SIMH differs from the documents of the KB11, or has a register that this
/// processor does not have. `words` is the last instruction, and `before` has the
/// registers before it, and its PS. `status` is
/// MMR0 now, and `now` the state.
///
/// Such a reason also hides an error of this processor. Thus
/// tests/differences.rs has a test of this side for each one.
fn explain(
    cpu: &Cpu,
    bus: &Memory,
    words: [u16; 3],
    (before, before_ps): ([u16; 8], u16),
    status: u16,
    now: &str,
    reference: &str,
) -> Option<&'static str> {
    let word = words[0];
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
    if matches!(bus.first, Some(None | Some(0o250))) {
        // Table B, item 28. After an error of the memory management, the first read
        // is that of the vector.
        Some("a fetch with an error: SIMH does not change the PC")
    } else if (field(11)? ^ status) & 0o10000 != 0
        || status & 0o160000 != 0 && bus.vectors != 0 && only_pages(now, reference)
    {
        // KB11-C manual, page IV-6-2.
        Some("a trap condition with an abort, or at a register of the memory management")
    } else if status & 0o401 == 0o400 {
        Some("the maintenance mode, which SIMH does not have")
    } else if let Some(reason) = floating_difference(op, words, before, cpu, now, reference) {
        Some(reason)
    } else if word >= 0o170000 && before_ps & TRACE != 0 && bus.vectors != 0 {
        // KB11-C manual, table 6-2: the exception comes first, and its PS has no T bit.
        Some("a floating point exception with the T bit on: SIMH does both traps")
    } else if op == Op::Reset {
        // Handbook, page 8-6: RESET clears FER.
        Some("RESET: SIMH does not change the FPS")
    } else if before.iter().any(|r| {
        let pointer = bus.words.get(usize::from(*r) / 2).copied().unwrap_or(0);
        // A number of the floating point processor has 8 bytes.
        [0, 2].iter().any(|k| own_descriptor(r.wrapping_sub(*k)))
            || [0, 2, 4, 6]
                .iter()
                .any(|k| own_descriptor(pointer.wrapping_add(*k)))
    }) {
        // KB11-C manual, page IV-6-2.
        Some("the descriptor of the page in which it is: SIMH sets A and W before it reads it")
    } else if bus.vectors > 1 {
        // KB11-C manual, page IV-9-5, and EKBE: MMR1 has both changes of the SP.
        Some("a trap whose push has an error: SIMH does not change the SP")
    } else if reads_status(bus, words, before) {
        // Handbook, pages 6-12 and 6-13; EKBE, test 11.
        Some("MMR0 or MMR1 as an operand: SIMH has other bits in it")
    } else if bus.other_device {
        Some("a register that SIMH has and this processor does not have")
    } else if mode_2(cpu.ps()) || mode_2(ps) || mode_2(before_ps) {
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
    } else if (cpu.error() | error) & RED != 0 {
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
        && (cpu.error() & ODD_OR_MISSING != 0 || word & 0o10 != 0 || bus.vectors != 0)
    {
        // Table B, item 36.
        Some("CLR or SXT: SIMH changes the condition codes before the address, and does not read")
    } else if op == Op::Spl && (cpu.ps() | ps) & TRACE != 0 {
        // KB11-C manual, page II-3-8: no trap comes between SPL and the next
        // instruction.
        Some("SPL with the T bit on: SIMH does the trap before the next instruction")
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
    let run = Run {
        first: (0..STATES)
            .map(|n| image(&first_memory(&mut rng, n >= 2, n % 2 != 0)))
            .collect(),
        cases: (0..count).map(|n| case(&mut rng, n % 2 != 0)).collect(),
    };
    let reference = simh(program, directory, &run);
    assert_eq!(
        reference.len(),
        count,
        "SIMH has another number of cases (seed {seed})"
    );

    let mut instructions = 0;
    let mut known: BTreeMap<&str, usize> = BTreeMap::new();
    for (n, (code, lines)) in run.cases.iter().zip(&reference).enumerate() {
        let mut bus = Memory {
            words: vec![0; MEMORY / 2],
            hash: 0,
            other_device: false,
            first: None,
            vectors: 0,
            aborts: 0,
            written: None,
        };
        let first = &run.first[n % STATES];
        bus.words[..first.len()].copy_from_slice(first);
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
        let state = &first[usize::from(PAGES) / 2..];
        for ((base, descriptor), words) in page_registers().zip(
            // Mode 2 has no registers.
            (state.as_chunks::<2>().0[..64].iter().enumerate())
                .filter(|(n, _)| n >> 4 != 2)
                .map(|(_, w)| w),
        ) {
            cpu.access(&mut bus, base, Some(words[0]));
            cpu.access(&mut bus, descriptor, Some(words[1]));
        }
        if state[130] != 0 {
            for (ac, words) in cpu.fpp.ac.iter_mut().zip(state[131..].as_chunks::<4>().0) {
                *ac = words
                    .iter()
                    .fold(0, |bits, word| bits << 16 | u64::from(*word));
            }
        }
        cpu.access(&mut bus, MMR3, Some(state[129]));
        cpu.access(&mut bus, MMR0, Some(state[128]));
        let mut last = [0; 3];
        let (mut before, mut before_ps) = (cpu.registers(), cpu.ps());
        let mut history: Vec<String> = Vec::new();
        for (k, expected) in lines.iter().map(|l| reference_line(l)).enumerate() {
            if !cpu.service(&mut bus) {
                // The traps have no end.
                break;
            }
            let got = line(&mut cpu, &mut bus, n % 2 != 0);
            let status = cpu.access(&mut bus, MMR0, None).unwrap();
            let pc = instruction_address(&mut cpu, &mut bus) as usize;
            let words = [0, 1, 2].map(|i| bus.words.get(pc / 2 + i).copied().unwrap_or(0));
            let [first, second, third] = words;
            history.push(format!(
                "{got}  {:?} {first:06o} {second:06o} {third:06o}",
                decode(first)
            ));
            if last[0] >= 0o170000 && bus.aborts != 0 {
                // Table B, item 30, and Handbook, page 6-12. The register can be in the
                // other set.
                *known
                    .entry("a floating point instruction with an error of an access: SIMH does not change the register")
                    .or_default() += 1;
                break;
            }
            if got != expected
                && let Some(reason) = explain(
                    &cpu,
                    &bus,
                    last,
                    (before, before_ps),
                    status,
                    &got,
                    &expected,
                )
            {
                *known.entry(reason).or_default() += 1;
                break;
            }
            if got != expected {
                let from = history.len().saturating_sub(4);
                panic!(
                    "seed {seed}, case {n}, step {k}: the state before the instruction differs\n  \
                     PC     PS     R0     R1     R2     R3     R4     R5     SP     error  hash             MMR0   MMR1   MMR2   (FPS    FEC    FEA    AC0 to AC5)   pages\n  {}\nSIMH:\n  {expected}",
                    history[from..].join("\n  ")
                );
            }
            if bus.vectors > 1 {
                // The SP of another mode is different.
                *known
                    .entry("a trap whose push has an error: SIMH does not change the SP")
                    .or_default() += 1;
                break;
            }
            if let Some(reason) = known_difference(&cpu) {
                *known.entry(reason).or_default() += 1;
                break;
            }
            last = words;
            (before, before_ps) = (cpu.registers(), cpu.ps());
            bus.written = None;
            (bus.first, bus.vectors, bus.aborts) = (None, 0, 0);
            cpu.execute(&mut bus);
            let immediate = matches!(first & 0o77, 0o17 | 0o27 | 0o47);
            if matches!(decode(first), Op::Absf | Op::Negf) && !immediate {
                bus.restored(&cpu);
            }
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
