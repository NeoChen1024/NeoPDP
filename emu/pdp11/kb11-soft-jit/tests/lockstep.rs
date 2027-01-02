//! Lockstep verification of `kb11-soft-jit` against `kb11-core-soft`.

use kb11_core_soft::{Bus, Cpu, State};
use kb11_soft_jit::{Jit, RamBus};

#[derive(Clone)]
struct TestBus {
    words: Vec<u16>,
}

impl TestBus {
    fn new(bytes: usize) -> Self {
        Self {
            words: vec![0; bytes / 2],
        }
    }

    fn load_words(&mut self, base_addr: usize, data: &[u16]) {
        for (i, &w) in data.iter().enumerate() {
            self.words[base_addr / 2 + i] = w;
        }
    }

    fn setup_halt_vectors(&mut self) {
        // Put HALT at 0o400 and point all standard trap vectors to 0o400.
        self.words[0o400 / 2] = 0; // HALT
        for vec in (0..0o400usize).step_by(4) {
            self.words[vec / 2] = 0o400;
            self.words[vec / 2 + 1] = 0o340;
        }
    }
}

impl Bus for TestBus {
    fn read(&mut self, address: u32) -> Option<u16> {
        self.words.get((address as usize) / 2).copied()
    }

    fn write(&mut self, address: u32, word: u16) -> Option<()> {
        *self.words.get_mut((address as usize) / 2)? = word;
        Some(())
    }

    fn write_byte(&mut self, address: u32, byte: u8) -> Option<()> {
        let w = self.words.get_mut((address as usize) / 2)?;
        let mut b = w.to_le_bytes();
        b[(address as usize) & 1] = byte;
        *w = u16::from_le_bytes(b);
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

impl RamBus for TestBus {
    fn words_mut(&mut self) -> &mut [u16] {
        &mut self.words
    }
}

fn assert_arch_eq(jit_cpu: &Cpu, soft_cpu: &Cpu, jit_bus: &TestBus, soft_bus: &TestBus, ctx: &str) {
    assert_eq!(
        jit_cpu.all_registers(),
        soft_cpu.all_registers(),
        "{ctx}: registers"
    );
    assert_eq!(jit_cpu.registers()[7], soft_cpu.registers()[7], "{ctx}: PC");
    assert_eq!(
        jit_cpu.ps(),
        soft_cpu.ps(),
        "{ctx}: PS {:06o} vs {:06o}",
        jit_cpu.ps(),
        soft_cpu.ps()
    );
    assert_eq!(jit_cpu.error(), soft_cpu.error(), "{ctx}: CPU error");
    assert_eq!(
        jit_cpu.stack_limit(),
        soft_cpu.stack_limit(),
        "{ctx}: stack_limit"
    );
    assert_eq!(jit_cpu.state(), soft_cpu.state(), "{ctx}: state");
    assert_eq!(jit_cpu.pages(), soft_cpu.pages(), "{ctx}: MMU pages");
    assert_eq!(
        jit_cpu.page_abort(),
        soft_cpu.page_abort(),
        "{ctx}: MMU abort"
    );
    assert_eq!(jit_cpu.fpp, soft_cpu.fpp, "{ctx}: FPP");
    assert_eq!(jit_bus.words, soft_bus.words, "{ctx}: RAM");
}

fn run_both(
    jit: &mut Jit,
    bus: TestBus,
    start_pc: u16,
    start_ps: u16,
    init_regs: [u16; 7],
    limit: u64,
    label: &str,
) -> (Cpu, u64) {
    let mem = (bus.words.len() * 2) as u32;
    let mut soft_cpu = Cpu::new(mem);
    let mut soft_bus = bus.clone();
    soft_cpu.start(start_pc, start_ps);
    for (i, &v) in init_regs.iter().enumerate() {
        soft_cpu.set_register(i, v);
    }

    let mut jit_cpu = soft_cpu.clone();
    let mut jit_bus = bus;

    let mut soft_done = 0u64;
    while soft_done < limit && soft_cpu.state() == State::Run {
        soft_cpu.step(&mut soft_bus);
        soft_done += 1;
    }
    let jit_done = jit.run(&mut jit_cpu, &mut jit_bus, limit);

    assert_eq!(jit_done, soft_done, "{label}: instruction count mismatch");
    assert_arch_eq(&jit_cpu, &soft_cpu, &jit_bus, &soft_bus, label);
    (jit_cpu, jit_done)
}

#[test]
fn arithmetic_byte_shift_and_subroutine_loop() {
    let mut bus = TestBus::new(64 * 1024);
    bus.setup_halt_vectors();
    // Sum 1..=100 via JSR/RTS + SOB + MUL + DIV + ASH + ASHC + SWAB + SXT + MOVB/INCB quirks.
    #[rustfmt::skip]
    let prog: &[u16] = &[
        0o012700, 100,        // 01000: MOV #100, R0
        0o005001,             // 01004: CLR R1
        0o004737, 0o001100,   // 01006: JSR PC, @#01100
        0o070127, 0o000007,   // 01012: MUL #7, R1 (odd reg -> R1 = low 16)
        0o012702, 0o000000,   // 01016: MOV #0, R2
        0o010103,             // 01022: MOV R1, R3
        0o071227, 0o000013,   // 01024: DIV #11, R2
        0o072227, 0o000003,   // 01030: ASH #3, R2
        0o073227, 0o177776,   // 01034: ASHC #-2, R2
        0o000302,             // 01040: SWAB R2
        0o112704, 0o000200,   // 01042: MOVB #0200, R4 (sign-extends to 0177600!)
        0o105204,             // 01046: INCB R4 (low byte -> 0201, high byte stays 0377!)
        0o006705,             // 01050: SXT R5
        0o074205,             // 01052: XOR R2, R5
        0o000000,             // 01054: HALT
    ];
    #[rustfmt::skip]
    let sub: &[u16] = &[
        0o060001,             // 01100: ADD R0, R1
        0o077002,             // 01102: SOB R0, 01100
        0o000207,             // 01104: RTS PC
    ];
    bus.load_words(0o1000, prog);
    bus.load_words(0o1100, sub);

    let mut jit = Jit::new().unwrap();
    let (cpu, done) = run_both(
        &mut jit,
        bus,
        0o1000,
        0,
        [0, 0, 0, 0, 0, 0, 0o2000],
        10_000,
        "loop",
    );
    assert_eq!(cpu.state(), State::Halt);
    assert!(done > 200);
    assert!(jit.stats.jit_instructions >= 200);
    assert!(jit.stats.chain_patches >= 1);
}

#[test]
fn same_register_src_dst_quirks() {
    let mut bus = TestBus::new(64 * 1024);
    bus.setup_halt_vectors();
    bus.load_words(0o3000, &[0o11111, 0o22222, 0o33333, 0o44444, 0o55555]);
    #[rustfmt::skip]
    let prog: &[u16] = &[
        0o012700, 0o003000,   // MOV #03000, R0
        0o010020,             // MOV R0, (R0)+       (writes old R0 to [03000], R0=03002)
        0o012000,             // MOV (R0)+, R0       (R0 becomes [03002]=022222, overwrites inc)
        0o012701, 0o003004,   // MOV #03004, R1
        0o062121,             // ADD (R1)+, (R1)+    (adds [03004] to [03006], R1=03010)
        0o022121,             // CMP (R1)+, (R1)+
        0o012702, 0o003000,   // MOV #03000, R2
        0o074222,             // XOR R2, (R2)+       (uses old R2 as source!)
        0o070222,             // MUL (R2)+, R2       (uses incremented R2!)
        0o000000,             // HALT
    ];
    bus.load_words(0o1000, prog);

    let mut jit = Jit::new().unwrap();
    run_both(
        &mut jit,
        bus,
        0o1000,
        0,
        [0, 0, 0, 0, 0, 0, 0o2000],
        1000,
        "same_reg",
    );
}

#[test]
fn self_modifying_code_exact_64b_and_512b() {
    let mut bus = TestBus::new(64 * 1024);
    bus.setup_halt_vectors();
    // Write to an instruction in the SAME 64-byte line (changes ADD #1, R0 -> ADD #5, R0),
    // and also write to data in a DIFFERENT 64-byte line within the same 512-byte chunk.
    #[rustfmt::skip]
    let prog: &[u16] = &[
        0o012700, 0o000000,   // 01000: MOV #0, R0
        0o012701, 0o000004,   // 01004: MOV #4, R1
        0o062700, 0o000001,   // 01010: loop: ADD #1, R0   (word at 01012 gets patched!)
        0o012737, 0o000005, 0o001012, // 01014: MOV #5, @#01012 (SMC hit!)
        0o012737, 0o000123, 0o001200, // 01022: MOV #0123, @#01200 (same 512 B, diff 64 B line)
        0o077111,             // 01030: SOB R1, 01010 (offset = 9 words = 011)
        0o000000,             // 01032: HALT
    ];
    bus.load_words(0o1000, prog);

    let mut jit = Jit::new().unwrap();
    let (cpu, _) = run_both(
        &mut jit,
        bus,
        0o1000,
        0,
        [0, 0, 0, 0, 0, 0, 0o2000],
        1000,
        "smc",
    );
    assert_eq!(cpu.registers()[0], 1 + 5 + 5 + 5);
    assert!(jit.stats.smc_hits >= 1);
}

#[test]
fn exact_limit_and_tight_loop() {
    let mut bus = TestBus::new(64 * 1024);
    bus.setup_halt_vectors();
    // 01000: INC R0; BR 01000
    bus.load_words(0o1000, &[0o005200, 0o000776]);

    let mut jit = Jit::new().unwrap();
    for limit in [1, 2, 3, 5, 7, 13, 64, 65, 100, 1001] {
        run_both(
            &mut jit,
            bus.clone(),
            0o1000,
            0,
            [0, 0, 0, 0, 0, 0, 0o2000],
            limit,
            &format!("limit_{limit}"),
        );
    }
}

#[test]
fn kernel_stack_limit_yellow_and_red() {
    let mut bus = TestBus::new(64 * 1024);
    bus.setup_halt_vectors();
    // SP starts at 0o402 -> push to 0o400 (OK), 0o376 (yellow zone -> trap 4!).
    #[rustfmt::skip]
    let prog: &[u16] = &[
        0o012746, 0o000001,   // MOV #1, -(SP)  (SP=0400, ok)
        0o012746, 0o000002,   // MOV #2, -(SP)  (SP=0376, yellow trap!)
        0o000000,             // HALT
    ];
    bus.load_words(0o1000, prog);

    let mut jit = Jit::new().unwrap();
    run_both(
        &mut jit,
        bus,
        0o1000,
        0,
        [0, 0, 0, 0, 0, 0, 0o402],
        50,
        "stack_yellow",
    );
}

#[test]
fn mmu_22bit_separate_id_and_overlay_switch() {
    let mut bus = TestBus::new(128 * 1024);
    bus.setup_halt_vectors();
    // Kernel page 0 -> phys 0o000000 (vectors + kernel code).
    // User I page 0 -> phys 0o020000 (main), User I page 1 -> phys 0o040000 (overlay 1)
    //   and later switched to phys 0o060000 (overlay 2).
    // User D page 0 -> phys 0o100000 (stack & data).
    // Overlay 1 at 0o020000 (vpc): ADD #10, R0; RTS PC
    bus.load_words(0o040000, &[0o062700, 10, 0o000207]);
    // Overlay 2 at 0o020000 (vpc): ADD #77, R0; RTS PC
    bus.load_words(0o060000, &[0o062700, 77, 0o000207]);
    // User main at vpc 0o000000 (phys 0o020000):
    //   JSR PC, @#020000; EMT 0 (trap switches overlay!); JSR PC, @#020000; TRAP 0
    #[rustfmt::skip]
    bus.load_words(0o020000, &[
        0o004737, 0o020000,   // JSR PC, @#020000 -> calls overlay 1 (+10)
        0o104000,             // EMT 0 -> vector 0o30 -> kernel switches U_IPAR1 to overlay 2!
        0o004737, 0o020000,   // JSR PC, @#020000 -> calls overlay 2 (+77)
        0o104400,             // TRAP 0 -> vector 0o34 -> HALT
    ]);
    // Kernel EMT handler at 0o1000: MOV #0600, @#0177642 (UIPAR1 = 0o060000 / 64 = 0o600); RTI
    bus.load_words(0o1000, &[0o012737, 0o000600, 0o177642, 0o000002]);
    bus.words[0o30 / 2] = 0o1000;
    bus.words[0o30 / 2 + 1] = 0o340;

    let setup_mmu = |cpu: &mut Cpu, b: &mut TestBus| {
        // K_IPAR0/PDR0, K_DPAR0/PDR0 -> phys 0, full RW.
        cpu.access(b, 0o17_772_340, Some(0));
        cpu.access(b, 0o17_772_300, Some(0o77406));
        cpu.access(b, 0o17_772_360, Some(0));
        cpu.access(b, 0o17_772_320, Some(0o77406));
        // K_DPAR7/PDR7 -> I/O page 0o17_760_000 / 64 = 0o177600, RW.
        cpu.access(b, 0o17_772_376, Some(0o177600));
        cpu.access(b, 0o17_772_336, Some(0o77406));
        // U_IPAR0 -> 0o020000 / 64 = 0o200, RO; U_IPAR1 -> 0o040000 / 64 = 0o400, RO.
        cpu.access(b, 0o17_777_640, Some(0o200));
        cpu.access(b, 0o17_777_600, Some(0o77402));
        cpu.access(b, 0o17_777_642, Some(0o400));
        cpu.access(b, 0o17_777_602, Some(0o77402));
        // U_DPAR0 -> 0o100000 / 64 = 0o1000, RW.
        cpu.access(b, 0o17_777_660, Some(0o1000));
        cpu.access(b, 0o17_777_620, Some(0o77406));
        // MMR3 = 22-bit + kernel/user D-space (0o25), MMR0 = enable (1).
        cpu.access(b, 0o17_772_516, Some(0o25));
        cpu.access(b, 0o17_777_572, Some(1));
        // Start in user mode (PS = 0o170000), kernel SP = 0o2000, user SP = 0o4000.
        cpu.set_register(6, 0o2000);
        cpu.start(0o000000, 0o170000);
        cpu.set_register(6, 0o4000);
    };

    let mut soft_cpu = Cpu::new((bus.words.len() * 2) as u32);
    let mut soft_bus = bus.clone();
    setup_mmu(&mut soft_cpu, &mut soft_bus);

    let mut jit_cpu = Cpu::new((bus.words.len() * 2) as u32);
    let mut jit_bus = bus;
    setup_mmu(&mut jit_cpu, &mut jit_bus);

    let mut jit = Jit::new().unwrap();
    let mut soft_done = 0u64;
    while soft_done < 500 && soft_cpu.state() == State::Run {
        soft_cpu.step(&mut soft_bus);
        soft_done += 1;
    }
    let jit_done = jit.run(&mut jit_cpu, &mut jit_bus, 500);

    assert_eq!(jit_done, soft_done);
    assert_eq!(jit_cpu.registers()[0], 87);
    assert_eq!(jit.stats.flushes, 0, "overlay switch should not flush JIT");
    assert_arch_eq(&jit_cpu, &soft_cpu, &jit_bus, &soft_bus, "mmu_overlay");
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn u16(&mut self) -> u16 {
        (self.next() >> 16) as u16
    }

    fn range(&mut self, n: usize) -> usize {
        (self.next() >> 20) as usize % n
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.range(items.len())]
    }
}

fn gen_operand(rng: &mut Rng, words: &mut Vec<u16>, allow_imm: bool) -> u16 {
    let reg = rng.range(6) as u16;
    match rng.range(10) {
        0..=3 => reg, // mode 0: Rn
        4 if allow_imm => {
            words.push(rng.u16());
            0o27 // #imm
        }
        5 => {
            // @#data_addr (even or odd in 0o4000..0o4400)
            let a = 0o4000 + (rng.range(0o200) as u16) * 2;
            words.push(a);
            0o37
        }
        6 => 0o10 | reg, // (Rn)
        7 => 0o20 | reg, // (Rn)+
        8 => 0o40 | reg, // -(Rn)
        _ => {
            // disp(Rn)
            let d = (rng.range(16) as u16).wrapping_sub(8).wrapping_mul(2);
            words.push(d);
            0o60 | reg
        }
    }
}

#[test]
fn random_programs_lockstep() {
    let mut jit = Jit::new().unwrap();
    let double_ops: &[u16] = &[
        0o010000, 0o110000, 0o020000, 0o120000, 0o030000, 0o130000, 0o040000, 0o140000, 0o050000,
        0o150000, 0o060000, 0o160000,
    ];
    let single_ops: &[u16] = &[
        0o000300, 0o005000, 0o005100, 0o005200, 0o005300, 0o005400, 0o005500, 0o005600, 0o005700,
        0o006000, 0o006100, 0o006200, 0o006300, 0o006700, 0o105000, 0o105100, 0o105200, 0o105300,
        0o105400, 0o105500, 0o105600, 0o105700, 0o106000, 0o106100, 0o106200, 0o106300,
    ];
    let branches: &[u16] = &[
        0o000400, 0o001000, 0o001400, 0o002000, 0o002400, 0o003000, 0o003400, 0o100000, 0o100400,
        0o101000, 0o101400, 0o102000, 0o102400, 0o103000, 0o103400,
    ];
    let reg_ops: &[u16] = &[0o070000, 0o071000, 0o072000, 0o073000, 0o074000];

    for seed in 1u64..=200 {
        jit.flush();
        let mut rng = Rng((seed.wrapping_mul(0x9e37_79b9_7f4a_7c15)) | 1);
        let mut bus = TestBus::new(64 * 1024);
        bus.setup_halt_vectors();

        // Populate data area 0o4000..0o4600 with random data.
        for a in (0o4000..0o4600).step_by(2) {
            bus.words[a / 2] = rng.u16();
        }

        // Generate ~40 random instructions at 0o1000 followed by HALT.
        let mut code = Vec::new();
        for _ in 0..40 {
            let mut ext = Vec::new();
            match rng.range(10) {
                0..=3 => {
                    let op = rng.pick(double_ops);
                    let src = gen_operand(&mut rng, &mut ext, true);
                    let read_only = matches!(op, 0o020000 | 0o120000 | 0o030000 | 0o130000);
                    let dst = gen_operand(&mut rng, &mut ext, read_only);
                    code.push(op | (src << 6) | dst);
                    code.extend(ext);
                }
                4..=6 => {
                    let op = rng.pick(single_ops);
                    let read_only = matches!(op, 0o005700 | 0o105700);
                    let dst = gen_operand(&mut rng, &mut ext, read_only);
                    code.push(op | dst);
                    code.extend(ext);
                }
                7 => {
                    let op = rng.pick(reg_ops);
                    let r = (rng.range(6) as u16) << 6;
                    let dst = gen_operand(&mut rng, &mut ext, op != 0o074000);
                    code.push(op | r | dst);
                    code.extend(ext);
                }
                8 => {
                    // Forward branch by 0..=4 words (avoiding backward loops that jump into data).
                    let op = rng.pick(branches);
                    let off = (rng.range(5) as u16) & 0xff;
                    code.push(op | off);
                }
                _ => {
                    // CCC/SCC
                    code.push(0o000240 | (rng.u16() & 0o37));
                }
            }
        }
        code.push(0); // HALT
        bus.load_words(0o1000, &code);

        // Initialize registers pointing safely into data area 0o4100..0o4400 or random values.
        let mut regs = [0u16; 7];
        for r in &mut regs[..6] {
            *r = if rng.range(2) == 0 {
                0o4100 + (rng.range(0o100) as u16) * 2
            } else {
                rng.u16()
            };
        }
        regs[6] = 0o6000; // SP
        let start_ps = rng.u16() & 0o17;

        // Run in random chunk sizes to stress exact `limit` and re-entry.
        let mem = (bus.words.len() * 2) as u32;
        let mut soft_cpu = Cpu::new(mem);
        let mut soft_bus = bus.clone();
        soft_cpu.start(0o1000, start_ps);
        for (i, &v) in regs.iter().enumerate() {
            soft_cpu.set_register(i, v);
        }
        let mut jit_cpu = soft_cpu.clone();
        let mut jit_bus = bus;

        let mut total = 0u64;
        while total < 300 && soft_cpu.state() == State::Run {
            let chunk = (rng.range(25) + 1) as u64;
            let mut sd = 0;
            while sd < chunk && soft_cpu.state() == State::Run {
                soft_cpu.step(&mut soft_bus);
                sd += 1;
            }
            let jd = jit.run(&mut jit_cpu, &mut jit_bus, chunk);
            assert_eq!(jd, sd, "seed {seed} at step {total}: done mismatch");
            assert_arch_eq(
                &jit_cpu,
                &soft_cpu,
                &jit_bus,
                &soft_bus,
                &format!("seed {seed} step {total}"),
            );
            total += sd;
        }
    }
    assert!(jit.stats.jit_instructions > 1000);
}

#[test]
fn deferred_modes_pc_sp_and_midblock_fault_atomicity() {
    let mut bus = TestBus::new(64 * 1024);
    bus.setup_halt_vectors();

    // Pointer table at 0o3000 -> points to words at 0o3200..0o3220.
    bus.load_words(0o3000, &[0o3200, 0o3202, 0o3204, 0o3206]);
    bus.load_words(0o3200, &[0o12345, 0o54321, 0o11111, 0o77777]);

    // Test: @(R0)+, @-(R0), @2(R1), rel(PC), @rel(PC), MOVB (SP)+ (step 2!),
    // XOR PC, dst, JSR R5 / RTS R5, ADD #imm, PC, and mid-block odd-address fault.
    #[rustfmt::skip]
    let prog: &[u16] = &[
        0o012700, 0o003000,   // 01000: MOV #03000, R0
        0o013001,             // 01004: MOV @(R0)+, R1    -> R1=[03200]=012345, R0=03002
        0o063001,             // 01006: ADD @(R0)+, R1    -> R1+=[03202]=054321, R0=03004
        0o165001,             // 01010: SUB @-(R0), R1    -> R0=03002, R1-=[03202]
        0o012702, 0o003000,   // 01012: MOV #03000, R2
        0o017203, 0o000004,   // 01016: MOV @4(R2), R3    -> R3=[[03004]]=[03204]=011111
        0o016704, 0o002154,   // 01022: MOV 03200(PC-rel), R4 (next_pc=01026, 01026+02152=03200)
        0o017705, 0o001746,   // 01026: MOV @03000(PC-rel), R5 (next_pc=01032, 01032+01746=03000)
        0o112600,             // 01032: MOVB (SP)+, R0    -> SP MUST step by 2, NOT 1!
        0o074737, 0o003206,   // 01034: XOR PC, @#03206   -> PC is 01036 (before dst ext word!)
        0o004537, 0o001200,   // 01040: JSR R5, @#01200
        0o000042,             // 01044: inline arg read by sub via (R5)+
        // Mid-block odd-address fault after auto-inc on R0: R0 must increment ONCE!
        0o012700, 0o003200,   // 01046: MOV #03200, R0
        0o012701, 0o003201,   // 01052: MOV #03201, R1    (ODD address!)
        0o012021,             // 01056: MOV (R0)+, (R1)+  -> bus error on odd dst!
        0o000000,             // 01060: HALT
    ];
    // Fix exact PC-relative displacements:
    // At 01022, after fetching 01024 disp, PC = 01026; 03200 - 01026 = 02152.
    // At 01026, after fetching 01030 disp, PC = 01032; 03000 - 01032 = 01746.
    let mut prog_vec = prog.to_vec();
    prog_vec[10] = 0o03200u16.wrapping_sub(0o01026);
    prog_vec[12] = 0o03000u16.wrapping_sub(0o01032);
    bus.load_words(0o1000, &prog_vec);

    // Sub at 01200: ADD (R5)+, R4; RTS R5
    bus.load_words(0o1200, &[0o062504, 0o000205]);
    // Push a byte with bit 7 set at SP = 0o2000 so MOVB (SP)+ tests sign-ext & +2 step.
    bus.words[0o2000 / 2] = 0o000377;

    let mut jit = Jit::new().unwrap();
    let (cpu, _) = run_both(
        &mut jit,
        bus,
        0o1000,
        0,
        [0, 0, 0, 0, 0, 0, 0o2000],
        500,
        "deferred_and_fault_atomicity",
    );
    // Ended via trap vector 4 -> HALT at 0o400; R0 was incremented once (0o3202).
    assert_eq!(cpu.state(), State::Halt);
    assert_eq!(cpu.registers()[0], 0o3202);
}

#[test]
fn random_deferred_and_pc_stress() {
    let mut jit = Jit::new().unwrap();
    let double_ops: &[u16] = &[
        0o010000, 0o110000, 0o020000, 0o120000, 0o030000, 0o130000, 0o040000, 0o140000, 0o050000,
        0o150000, 0o060000, 0o160000,
    ];
    let single_ops: &[u16] = &[
        0o000300, 0o005000, 0o005100, 0o005200, 0o005300, 0o005400, 0o005500, 0o005600, 0o005700,
        0o006000, 0o006100, 0o006200, 0o006300, 0o006700, 0o105000, 0o105100, 0o105200, 0o105300,
        0o105400, 0o105500, 0o105600, 0o105700, 0o106000, 0o106100, 0o106200, 0o106300,
    ];

    for seed in 1001u64..=1400 {
        jit.flush();
        let mut rng = Rng((seed.wrapping_mul(0x517c_c1b7_2722_0a95)) | 1);
        let mut bus = TestBus::new(64 * 1024);
        bus.setup_halt_vectors();

        // Fill pointer table at 0o4000..0o4400 with pointers into 0o4400..0o4776 (some odd!).
        for a in (0o4000..0o4400).step_by(2) {
            let target = 0o4400 + (rng.range(0o370) as u16);
            bus.words[a / 2] = if rng.range(10) == 0 {
                target | 1
            } else {
                target & !1
            };
        }
        for a in (0o4400..0o5000).step_by(2) {
            bus.words[a / 2] = rng.u16();
        }

        let gen_hard = |rng: &mut Rng, ext: &mut Vec<u16>, cur_pc: u16, allow_imm: bool| -> u16 {
            let reg = rng.range(6) as u16;
            match rng.range(12) {
                0..=1 => reg,
                2 if allow_imm => {
                    ext.push(rng.u16());
                    0o27
                }
                3 => 0o30 | reg, // @(Rn)+
                4 => 0o50 | reg, // @-(Rn)
                5 => {
                    ext.push((rng.range(8) as u16).wrapping_sub(4).wrapping_mul(2));
                    0o70 | reg // @disp(Rn)
                }
                6 => {
                    // PC-relative `rel` pointing into 0o4400..0o4600.
                    let target = 0o4400 + (rng.range(0o100) as u16) * 2;
                    let after = cur_pc.wrapping_add(2);
                    ext.push(target.wrapping_sub(after));
                    0o67
                }
                7 => {
                    // PC-relative deferred `@rel` pointing into pointer table 0o4000..0o4200.
                    let ptr = 0o4000 + (rng.range(0o100) as u16) * 2;
                    let after = cur_pc.wrapping_add(2);
                    ext.push(ptr.wrapping_sub(after));
                    0o77
                }
                8 if allow_imm => 0o07, // R7 (PC) as source!
                9 => 0o26,              // (SP)+
                10 => 0o46,             // -(SP)
                _ => 0o20 | reg,        // (Rn)+
            }
        };

        let mut code = Vec::new();
        for _ in 0..30 {
            let mut ext = Vec::new();
            let base_pc = 0o1000u16.wrapping_add((code.len() * 2) as u16);
            match rng.range(3) {
                0 => {
                    let op = rng.pick(double_ops);
                    let src = gen_hard(&mut rng, &mut ext, base_pc.wrapping_add(2), true);
                    let after_src = base_pc.wrapping_add(2 + (ext.len() * 2) as u16);
                    let ro = matches!(op, 0o020000 | 0o120000 | 0o030000 | 0o130000);
                    let dst = gen_hard(&mut rng, &mut ext, after_src, ro);
                    code.push(op | (src << 6) | dst);
                    code.extend(ext);
                }
                1 => {
                    let op = rng.pick(single_ops);
                    let ro = matches!(op, 0o005700 | 0o105700);
                    let dst = gen_hard(&mut rng, &mut ext, base_pc.wrapping_add(2), ro);
                    code.push(op | dst);
                    code.extend(ext);
                }
                _ => {
                    // XOR with possible R7 source
                    let r = (rng.range(8) as u16) << 6;
                    let dst = gen_hard(&mut rng, &mut ext, base_pc.wrapping_add(2), false);
                    code.push(0o074000 | r | dst);
                    code.extend(ext);
                }
            }
        }
        code.push(0); // HALT
        bus.load_words(0o1000, &code);

        let mut regs = [0u16; 7];
        for r in &mut regs[..6] {
            *r = 0o4100 + (rng.range(0o100) as u16) * 2;
        }
        regs[6] = 0o6000;
        let ps = rng.u16() & 0o17;
        run_both(
            &mut jit,
            bus,
            0o1000,
            ps,
            regs,
            200,
            &format!("hard_{seed}"),
        );
    }
}

#[test]
fn fp11c_double_single_conversions_and_trap244() {
    let mut bus = TestBus::new(64 * 1024);
    bus.setup_halt_vectors();

    bus.load_words(0o3000, &[0o040300, 0, 0, 0]); // 1.5
    bus.load_words(0o3010, &[0o040420, 0, 0, 0]); // 2.25
    bus.load_words(0o3020, &[0o100000, 0, 0, 0]); // -0.0
    bus.load_words(0o3030, &[0o000001, 0o000005]); // 65541 (i32)

    #[rustfmt::skip]
    let prog: &[u16] = &[
        0o170011,                   // SETD
        0o170012,                   // SETL
        0o012700, 0o003000,         // MOV #03000, R0
        0o172420,                   // LDD (R0)+, AC0  (1.5, R0 += 8)
        0o172520,                   // LDD (R0)+, AC1  (2.25, R0 += 8)
        0o172001,                   // ADDD AC1, AC0   (3.75)
        0o171001,                   // MULD AC1, AC0   (8.4375)
        0o171427, 0o040200,         // MODD #1.0, AC0
        0o173401,                   // CMPD AC1, AC0
        0o170000,                   // CFCC
        0o174037, 0o003100,         // STD AC0, @#03100
        0o174137, 0o003110,         // STD AC1, @#03110
        0o170737, 0o003100,         // NEGD @#03100
        0o170637, 0o003100,         // ABSD @#03100
        0o170537, 0o003100,         // TSTD @#03100
        0o177037, 0o003030,         // LDCID @#03030, AC0
        0o175437, 0o003120,         // STCDI AC0, @#03120
        0o176037, 0o003124,         // STCFD AC0, @#03124
        0o177437, 0o003124,         // LDCFD @#03124, AC2
        0o176427, 0o000005,         // LDEXP #5, AC2
        0o175001,                   // STEXP AC2, R1
        0o170001,                   // SETF
        0o170002,                   // SETI
        0o172437, 0o003124,         // LDF @#03124, AC0
        0o170437, 0o003130,         // CLRF @#03130
        0o174437, 0o003130,         // DIVF @#03130, AC0 -> divide-by-zero trap 244!
        0o000000,                   // HALT
    ];
    bus.load_words(0o1000, prog);

    let mut jit = Jit::new().unwrap();
    let (cpu, done) = run_both(
        &mut jit,
        bus,
        0o1000,
        0,
        [0, 0, 0, 0, 0, 0, 0o2000],
        500,
        "fp11c_full",
    );
    assert_eq!(cpu.state(), State::Halt);
    assert!(done >= 20);
    assert!(jit.stats.jit_instructions >= 20);
}
