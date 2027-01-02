//! Pages that change while the translator has blocks of them, the condition codes at a trap of the floating point, and the
//! instructions that must not go to `kb11-core-soft`.

use kb11_core_soft::{Bus, Cpu, State};
use kb11_soft_jit::{Jit, RamBus};

const MMR0: u32 = 0o17_777_572;
/// The descriptors of the instruction pages of the kernel. The addresses are 40 later.
const PAGES: u32 = 0o17_772_300;
/// The handler of all vectors: HALT.
const HANDLER: u16 = 0o400;
const STACK: u16 = 0o40_700;
/// The first instruction after a change of a page opens it again, and is for `kb11-core-soft`. So each program starts with
/// this one.
const NOP: u16 = 0o240;

#[derive(Clone, PartialEq)]
struct Memory(Vec<u16>);

impl Memory {
    fn new() -> Self {
        let mut words = vec![0; 0o100_000];
        for vector in 0..64 {
            words[2 * vector] = HANDLER;
            words[2 * vector + 1] = 0o340;
        }
        Self(words)
    }

    fn put(&mut self, address: u32, words: &[u16]) {
        self.0[address as usize / 2..][..words.len()].copy_from_slice(words);
    }
}

impl Bus for Memory {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.0.get(address as usize / 2).copied()
    }
    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        *self.0.get_mut(address as usize / 2)? = word;
        Some(())
    }
    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        let word = self.0.get_mut(address as usize / 2)?;
        let mut bytes = word.to_le_bytes();
        bytes[address as usize & 1] = byte;
        *word = u16::from_le_bytes(bytes);
        Some(())
    }
    fn request(&self) -> u8 {
        0
    }
    fn acknowledge(&mut self, _level: u8) -> u16 {
        0
    }
    fn reset(&mut self) {}
}

impl RamBus for Memory {
    fn words_mut(&mut self) -> &mut [u16] {
        &mut self.0
    }
}

/// The same work on the translator and on `kb11-core-soft`.
struct Both {
    jit: Jit,
    sides: [(Cpu, Memory); 2],
}

impl Both {
    /// In kernel mode. Page 0 has the vectors, and page 2 the stack.
    fn new(memory: Memory) -> Self {
        let cpu = Cpu::new(0o200_000);
        let mut both = Self {
            jit: Jit::new().unwrap(),
            sides: [(cpu.clone(), memory.clone()), (cpu, memory)],
        };
        for page in 0..3 {
            both.page(page, 0o200 * page as u16, 0o77406);
        }
        both.register(MMR0, 1);
        both
    }

    fn register(&mut self, address: u32, word: u16) {
        for (cpu, memory) in &mut self.sides {
            cpu.access(memory, address, Some(word));
        }
    }

    fn page(&mut self, page: u32, base: u16, descriptor: u16) {
        self.register(PAGES + 0o40 + 2 * page, base);
        self.register(PAGES + 2 * page, descriptor);
    }

    /// Runs from `pc` to the HALT, and gives the processor after it.
    fn run(&mut self, pc: u16, name: &str) -> &Cpu {
        for (cpu, _) in &mut self.sides {
            cpu.start(pc, 0);
            cpu.set_register(6, STACK);
        }
        let [(cpu, memory), (soft, soft_memory)] = &mut self.sides;
        let count = self.jit.run(cpu, memory, 1000);
        let mut soft_count = 0;
        while soft_count < 1000 && soft.state() == State::Run {
            soft.step(soft_memory);
            soft_count += 1;
        }
        assert_eq!(cpu.registers(), soft.registers(), "{name}");
        assert_eq!(cpu.ps(), soft.ps(), "{name}");
        assert_eq!(cpu.page_abort(), soft.page_abort(), "{name}");
        assert_eq!(count, soft_count, "{name}");
        assert!(memory == soft_memory, "{name}");
        soft
    }
}

/// The address of the page changes by 100, so the same words are at other addresses of the same page.
#[test]
fn the_same_words_at_another_offset_of_the_page() {
    let mut memory = Memory::new();
    // JSR PC,+4; HALT; MOV (SP),R0; HALT: R0 has an address that depends on the PC.
    memory.put(0o21_100, &[NOP, 0o004767, 2, 0, 0o011600, 0]);
    let mut both = Both::new(memory);
    both.run(0o21_100, "the first address");
    assert_eq!(both.run(0o21_100, "again").registers()[0], 0o21_106);
    both.page(1, 0o201, 0o77406);
    assert_eq!(
        both.run(0o21_000, "the page is 100 later").registers()[0],
        0o21_006
    );
}

/// A page that gets shorter ends in the middle of a block.
#[test]
fn a_shorter_page_ends_a_block() {
    let mut memory = Memory::new();
    // INC R0 up to 21120. The page then ends at 21100.
    memory.put(0o21_056, &[NOP]);
    memory.put(0o21_060, &[0o005200; 0o20]);
    let mut both = Both::new(memory);
    both.run(0o21_056, "the complete page");
    both.run(0o21_056, "again");
    both.page(1, 0o200, 0o10 << 8 | 6);
    both.run(0o21_056, "the short page");
    assert!(both.sides[1].0.page_abort().is_some());
}

/// A page that grows down gets shorter at its start, and the code jumps to this part.
#[test]
fn a_shorter_page_starts_later() {
    let mut memory = Memory::new();
    // At 21102: BR 21060. There: INC R0; HALT.
    memory.put(0o21_100, &[NOP, 0o000766]);
    memory.put(0o21_060, &[0o005200, 0]);
    let mut both = Both::new(memory);
    both.run(0o21_100, "the complete page");
    both.run(0o21_100, "again");
    both.page(1, 0o200, 0o11 << 8 | 0o16);
    both.run(0o21_100, "the short page");
    assert!(both.sides[1].0.page_abort().is_some());
}

/// The jump from one block to another, which the translator ties together, leaves the shorter page.
#[test]
fn a_shorter_page_ends_before_the_next_block() {
    let mut memory = Memory::new();
    // At 21002: BR 21200. There: INC R0; HALT.
    memory.put(0o21_000, &[NOP, 0o000476]);
    memory.put(0o21_200, &[0o005200, 0]);
    let mut both = Both::new(memory);
    both.run(0o21_000, "the complete page");
    both.run(0o21_000, "again");
    both.page(1, 0o200, 0o10 << 8 | 6);
    both.run(0o21_000, "the short page");
    assert!(both.sides[1].0.page_abort().is_some());
}

/// The number 100000 as an immediate operand is an undefined variable: its trap pushes the condition codes of the instruction
/// before it, also if the next one replaces them.
#[test]
fn the_trap_of_an_immediate_operand_has_the_condition_codes() {
    for (name, word) in [
        ("LDF", 0o172427),
        ("CMPF", 0o173427),
        ("TSTF", 0o170527),
        ("ADDF", 0o172027),
        ("LDCDF", 0o177427),
    ] {
        let mut memory = Memory::new();
        // CLR R0; the instruction; TST R1; HALT.
        memory.put(0o21_000, &[NOP, 0o005000, word, 0o100_000, 0o005701, 0]);
        let mut both = Both::new(memory);
        for (cpu, _) in &mut both.sides {
            cpu.fpp.status = 0o4000;
            cpu.set_register(1, 1);
        }
        both.run(0o21_000, name);
        let ps = both.sides[1].1.0[usize::from(STACK) / 2 - 1];
        assert_eq!(ps, 4, "{name}: the trap is there");
    }
}

/// Two processes have the same virtual addresses, and their memory is 32 KiB apart. The jump from one page to the other must
/// not find the code of the other process.
#[test]
fn two_processes_at_a_distance_of_32_kib() {
    let mut memory = Memory::new();
    for process in [0, 1] {
        let at = 0o100_000 * u32::from(process);
        // At 21000: JMP @#61000. There: MOV #N,R0; HALT.
        memory.put(at + 0o21_000, &[NOP, 0o000137, 0o61_000]);
        memory.put(at + 0o61_000, &[0o012700, process + 1, 0]);
    }
    let mut both = Both::new(memory);
    for turn in 0..6 {
        let process = turn % 2;
        for page in [1, 3] {
            both.page(page, 0o1000 * process + 0o200 * page as u16, 0o77406);
        }
        // The first time opens the pages.
        for name in ["the first time", "again"] {
            let cpu = both.run(0o21_000, name);
            assert_eq!(cpu.registers()[0], process + 1, "turn {turn}, {name}");
        }
    }
    assert_eq!(both.jit.stats.flushes, 0);
}

/// Only some words of a floating point number go into the code. The routine starts at each word of the 16 bytes, and also at
/// the start of 512 bytes, for which the translator has a byte in each of its tables.
#[test]
fn a_part_of_a_number_goes_into_the_code() {
    const CODE: [u16; 2] = [0o005200, 0o000207];
    for (routine, before) in (0..10).flat_map(|n| (0..4).map(move |k| (0o21_760 + 2 * n, k))) {
        let name = format!("the routine at {routine:o}, {before} words before it");
        let mut memory = Memory::new();
        #[rustfmt::skip]
        memory.put(0o21_000, &[
            NOP,
            0o004737, routine,              // JSR PC,@#routine
            0o174037, routine - 2 * before, // STD AC0,@#the words before the routine
            0o004737, routine,
            0,
        ]);
        let mut both = Both::new(memory);
        for turn in 0..2 {
            for (cpu, memory) in &mut both.sides {
                // INC R0; RTS PC. The number has DEC R0 in its place, and RTS PC if it reaches there.
                memory.put(u32::from(routine), &CODE);
                cpu.set_register(0, 0);
                cpu.fpp.status = 0o200;
                let code = 0o005300 << 48 | 0o000207 << 32;
                cpu.fpp.ac[0] = code >> (16 * before);
            }
            both.jit.invalidate_phys(routine.into(), 4);
            let hits = both.jit.stats.smc_hits;
            assert_eq!(both.run(0o21_000, &name).registers()[0], 0, "{name}");
            // The first store in the page is for `kb11-core-soft`.
            assert_eq!(both.jit.stats.smc_hits, hits + 1, "{name}, turn {turn}");
        }
    }
}

/// The result of an instruction does not tell if the generated code did it. So this program has what a common program does:
/// calls to another page, loops, a stack that grows down, numbers in a page without writes, and data directly behind the code.
#[test]
fn the_generated_code_does_a_common_program() {
    const USER: u16 = 0o170_000;
    let mut memory = Memory::new();
    #[rustfmt::skip]
    memory.put(0o20_000, &[
        0o012700, 1000,             //  0: MOV #1000.,R0
        0o012702, 0o20_000,         //  4: MOV #20000,R2   the numbers
        0o010046,                   // 10: MOV R0,-(SP)
        0o004737, 0o20_100,         // 12: JSR PC,@#20100  in page 1
        0o012600,                   // 16: MOV (SP)+,R0
        0o105237, 0o34,             // 20: INCB @#34       the byte behind this program, in the data space
        0o172412,                   // 24: LDF (R2),AC0
        0o170000,                   // 26: CFCC
        0o077011,                   // 30: SOB R0,10
        0o104400,                   // 32: TRAP
    ]);
    #[rustfmt::skip]
    memory.put(0o40_100, &[
        0o016203, 2,                // 20100: MOV 2(R2),R3
        0o060304,                   // 20104: ADD R3,R4
        0o000207,                   // 20106: RTS PC
    ]);
    memory.put(0o60_000, &[0o040_400, 0o000_003]);
    let mut both = Both::new(memory);
    let pages = [
        // The instructions, in two pages that are not for writes.
        (0, 0o200, 0o77402),
        (1, 0o400, 0o77402),
        // The data: the bytes behind the code, the numbers, and the stack.
        (8, 0o200, 0o77406),
        (9, 0o600, 0o77402),
        (15, 0o1000, 0o176 << 8 | 0o16),
    ];
    for (page, base, descriptor) in pages {
        both.register(0o17_777_640 + 2 * page, base);
        both.register(0o17_777_600 + 2 * page, descriptor);
    }
    both.register(0o17_772_516, 1);
    for (cpu, _) in &mut both.sides {
        cpu.start(0, USER);
        cpu.set_register(6, 0);
    }
    let [(cpu, memory), (soft, soft_memory)] = &mut both.sides;
    let count = both.jit.run(cpu, memory, 100_000);
    let mut soft_count = 0;
    while soft.state() == State::Run {
        soft.step(soft_memory);
        soft_count += 1;
    }
    assert_eq!(count, soft_count);
    assert_eq!(cpu.registers(), soft.registers());
    assert_eq!(soft.registers()[4], 3000);
    assert!(memory == soft_memory);
    let stats = both.jit.stats;
    println!("{stats:?}");
    // The first use of each page, the trap and the HALT.
    assert!(stats.soft_instructions < 20, "{stats:?}");
    // The first use of each block.
    assert!(stats.lookups < 20, "{stats:?}");
    assert_eq!(stats.flushes, 0, "{stats:?}");
}
