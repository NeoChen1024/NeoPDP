//! The memory management. "HB" is the PDP-11/70 Processor Handbook of 1977-78, "TM"
//! the KB11-C manual, and EKBE the DEC diagnostic of the memory management.

mod common;

use common::{Memory, pc, sp, word};
use kb11_core_soft::{Cpu, State};

const MMR0: u32 = 0o17_777_572;
const MMR1: u32 = 0o17_777_574;
const MMR2: u32 = 0o17_777_576;
const MMR3: u32 = 0o17_772_516;

const KERNEL: u32 = 0o17_772_300;
const SUPERVISOR: u32 = 0o17_772_200;
const USER: u32 = 0o17_777_600;
const MODES: [u32; 3] = [KERNEL, SUPERVISOR, USER];
/// The offsets of the page address and of the D space in a set of registers.
const PAR: u32 = 0o40;
const D: u32 = 0o20;

const NON_RESIDENT: u16 = 0o100000;
const LENGTH: u16 = 0o40000;
const READ_ONLY: u16 = 0o20000;
const TRAP: u16 = 0o10000;
const TRAP_ENABLE: u16 = 0o1000;
/// A page of 4 Ki words, which a program can read and write.
const FULL: u16 = 0o77406;

const CODE: u16 = 0o1000;
/// The handlers of the vectors 4, 30 (EMT) and 250.
const VECTOR_4: u16 = 0o600;
const VECTOR_30: u16 = 0o610;
const VECTOR_250: u16 = 0o620;
const SUPERVISOR_PS: u16 = 0o40000;
const USER_PS: u16 = 0o140000;

struct Test {
    cpu: Cpu,
    memory: Memory,
}

impl Test {
    /// Each page of each mode is at its own address, the page 7 is the I/O page, and
    /// the relocation is on, with 18 bits. The SP of each mode is 2000.
    fn new(code: &[u16]) -> Self {
        let mut memory = Memory(vec![0; 0o70000]);
        for (vector, handler) in [(0o4, VECTOR_4), (0o30, VECTOR_30), (0o250, VECTOR_250)] {
            memory.0[vector / 2..][..2].copy_from_slice(&[handler, 0o340]);
            memory.0[usize::from(handler) / 2] = 0o240;
        }
        memory.0[usize::from(CODE) / 2..][..code.len()].copy_from_slice(code);
        let mut cpu = Cpu::new(0o160000);
        for ps in [USER_PS, SUPERVISOR_PS, 0] {
            cpu.start(CODE, ps);
            cpu.set_register(6, 0o2000);
        }
        let mut test = Self { cpu, memory };
        for mode in MODES {
            for page in 0..16 {
                let base = if page & 7 == 7 {
                    0o7600
                } else {
                    (page & 7) << 7
                };
                test.set(mode + PAR + 2 * page, base as u16);
                test.set(mode + 2 * page, FULL);
            }
        }
        test.set(MMR0, 1);
        test
    }

    fn set(&mut self, address: u32, word: u16) {
        self.cpu.access(&mut self.memory, address, Some(word));
    }

    fn get(&mut self, address: u32) -> u16 {
        self.cpu.access(&mut self.memory, address, None).unwrap()
    }

    /// The processor in `ps` at 1000, with the relocation as it is.
    fn enter(&mut self, ps: u16) {
        let (status, map) = (self.get(MMR0), self.get(MMR3));
        self.cpu.start(CODE, ps);
        self.set(MMR3, map);
        self.set(MMR0, status);
    }

    /// One instruction, and the traps after it.
    fn step(&mut self) -> &mut Self {
        self.cpu.step(&mut self.memory);
        self.cpu.service(&mut self.memory);
        self
    }

    fn put(&mut self, address: usize, word: u16) {
        self.memory.0[address / 2] = word;
    }
}

/// HB, pages 6-5 and 6-17: the page address times 64 is added to the 13 low bits.
#[test]
fn the_three_sizes_of_the_addresses() {
    // MOV @#40100,R0
    let code = [0o013700, 0o40100];
    for (mmr0, mmr3, page, address) in [
        (0, 0, 0o1200, 0o040100),
        (1, 0, 0o1200, 0o120100),
        // 18 bits: the carry above them is lost.
        (1, 0, 0o11200, 0o120100),
        (1, 0o20, 0o1200, 0o120100),
    ] {
        let mut test = Test::new(&code);
        test.set(KERNEL + PAR + 4, page);
        test.set(MMR3, mmr3);
        test.set(MMR0, mmr0);
        test.put(address, 0o1234);
        test.step();
        assert_eq!(test.cpu.registers()[0], 0o1234, "{mmr0:o} {mmr3:o}");
    }
    // 22 bits: there is no memory at 1120100.
    let mut test = Test::new(&code);
    test.set(KERNEL + PAR + 4, 0o11200);
    test.set(MMR3, 0o20);
    test.step();
    assert_eq!((pc(&test.cpu), test.cpu.error()), (VECTOR_4, 0o40));
}

/// HB, page 6-5: with 18 bits, the I/O page is from 760000. The error is a missing
/// device (bit 4), and below that a missing memory (bit 5).
#[test]
fn the_io_page_of_18_bits() {
    for (page, error) in [(0o7577, 0o40), (0o7600, 0o20)] {
        let mut test = Test::new(&[0o005737, 0o40000]);
        test.set(KERNEL + PAR + 4, page);
        test.step();
        assert_eq!((pc(&test.cpu), test.cpu.error()), (VECTOR_4, error));
    }
}

/// HB, table 6-2: the access control field, for a read (TST) and a write (CLR), and
/// for a read of a word that the instruction writes back (INC; TM, page IV-8-3).
#[test]
fn the_access_control_field() {
    const NONE: u16 = 0;
    // The page 2 of the kernel, I space.
    const PAGE: u16 = 0o5;
    for (field, read, write) in [
        (0, NON_RESIDENT, NON_RESIDENT),
        (1, TRAP, READ_ONLY),
        (2, NONE, READ_ONLY),
        (3, NON_RESIDENT, NON_RESIDENT),
        (4, TRAP, TRAP),
        (5, NONE, TRAP),
        (6, NONE, NONE),
        (7, NON_RESIDENT, NON_RESIDENT),
    ] {
        for (code, expected) in [(0o005737, read), (0o005037, write), (0o005237, write)] {
            let mut test = Test::new(&[code, 0o40100]);
            test.set(KERNEL + 4, 0o77400 | field);
            test.set(MMR0, 1 | TRAP_ENABLE);
            test.put(0o40100, 0o1234);
            test.step();
            let handler = if expected == NONE {
                CODE + 4
            } else {
                VECTOR_250
            };
            assert_eq!(pc(&test.cpu), handler, "field {field}, {code:06o}");
            // After a trap, the last reference is its push: page 0.
            let page = if expected == TRAP { 1 } else { PAGE };
            let status = test.get(MMR0) & !0o200;
            assert_eq!(status, expected | TRAP_ENABLE | page, "field {field}");
            if expected != NONE {
                assert_eq!(word(&test.memory, 0o1774), CODE + 4);
            }
            let changed = expected & !TRAP == 0 && code != 0o005737;
            let used = if expected == TRAP { 0o200 } else { 0 } | if changed { 0o100 } else { 0 };
            assert_eq!(test.get(KERNEL + 4), 0o77400 | field | used);
        }
    }
}

/// HB, page 6-9: the length is the number of the last block, or of the first block
/// if the page goes down.
#[test]
fn the_page_length() {
    for (length, down, block, good) in [
        (0o51, 0, 0o51, true),
        (0o51, 0, 0o52, false),
        (0o126, 0o10, 0o126, true),
        (0o126, 0o10, 0o125, false),
    ] {
        // TST @#
        let mut test = Test::new(&[0o005737, 0o40000 + 0o100 * block]);
        test.set(KERNEL + 4, length << 8 | down | 6);
        test.step();
        let expected = if good { CODE + 4 } else { VECTOR_250 };
        assert_eq!(pc(&test.cpu), expected, "{length:o} {down:o} {block:o}");
        assert_eq!(test.get(MMR0) & LENGTH != 0, !good);
    }
}

/// HB, page 6-6: the space of each reference. In the D space, the page 0 is at
/// 40000.
#[test]
fn the_space_of_each_operand() {
    const I: u16 = 0o11;
    const DATA: u16 = 0o22;
    // MOV source,R0, with R1 = 1100 and the words 1100 and 1200 in each space.
    for (source, word, expected) in [
        (0o27, 0o1100, 0o1100), // #1100
        (0o37, 0o1100, DATA),   // @#1100
        (0o67, 0o1100 - 0o1004, DATA),
        (0o77, 0o1200 - 0o1004, DATA),
        (0o11, 0, DATA),
        (0o21, 0, DATA),
        (0o61, 0, DATA),
        (0o71, 0o100, DATA),
        // Register 7 in the mode 1: the word after the instruction.
        (0o17, 0o1234, 0o1234),
    ] {
        let mut test = Test::new(&[0o010000 | source << 6, word]);
        test.set(KERNEL + PAR + D, 0o400);
        test.set(MMR3, 4);
        test.put(0o1100, I);
        test.put(0o41100, DATA);
        test.put(0o1200, 0o1110);
        test.put(0o41200, 0o1100);
        test.cpu.set_register(1, 0o1100);
        test.step();
        assert_eq!(test.cpu.registers()[0], expected, "source {source:o}");
    }
    // The stack and the vectors are data. TRAP 0 has no vector in the D space.
    let mut test = Test::new(&[0o010146, 0o104000]);
    test.set(KERNEL + PAR + D, 0o400);
    test.set(MMR3, 4);
    test.cpu.set_register(1, 0o1234);
    test.put(0o40030, 0o1500);
    test.step().step();
    assert_eq!(word(&test.memory, 0o41776), 0o1234);
    assert_eq!(pc(&test.cpu), 0o1500);
}

/// HB, page 4-60, and TM, page IV-3-5: the previous mode, and the user that must
/// not read a page of its I space.
#[test]
fn the_moves_from_and_to_the_previous_space() {
    // The I space of the user is at 40000, its D space at 60000.
    let user = |code: &[u16], ps| {
        let mut test = Test::new(code);
        test.set(USER + PAR, 0o400);
        test.set(USER + PAR + D, 0o600);
        test.set(MMR3, 5);
        test.put(0o41100, 0o11);
        test.put(0o61100, 0o22);
        // The same program for the user, and its stack.
        for (n, word) in code.iter().enumerate() {
            test.put(0o41000 + 2 * n, *word);
        }
        test.enter(ps);
        test
    };
    for (code, ps, stack, expected) in [
        (0o006537, 0o030000, 0o1776, 0o11),
        (0o106537, 0o030000, 0o1776, 0o22),
        (0o006537, 0o170000, 0o61776, 0o22),
    ] {
        let mut test = user(&[code, 0o1100], ps);
        test.step();
        assert_eq!(word(&test.memory, stack), expected, "{code:06o} {ps:06o}");
    }
    // MOV #1234,-(SP) and MTPI or MTPD @#1100
    for (code, address) in [(0o006637, 0o41100), (0o106637, 0o61100)] {
        let mut test = user(&[0o012746, 0o1234, code, 0o1100], 0o030000);
        test.step().step();
        assert_eq!(word(&test.memory, address), 0o1234);
        assert_eq!(sp(&test.cpu), 0o2000);
    }
}

/// HB, pages 6-11 to 6-14: an abort keeps the page, the changes of the registers and
/// the address of the instruction, until the program clears the bits.
#[test]
fn the_registers_after_an_abort() {
    // MOVB (R1)+,-(R2): the write is not permitted.
    let mut test = Test::new(&[0o112142]);
    test.enter(SUPERVISOR_PS);
    test.set(SUPERVISOR + 4, 0o77402);
    test.cpu.set_register(1, 0o1100);
    test.cpu.set_register(2, 0o40101);
    test.step();
    assert_eq!(pc(&test.cpu), VECTOR_250);
    // The supervisor, the I space, page 2.
    assert_eq!(test.get(MMR0), READ_ONLY | 0o45);
    // R1 changed by 1, then R2 by -1.
    assert_eq!(test.get(MMR1), 0o372 << 8 | 0o11);
    assert_eq!(test.get(MMR2), CODE);
    // The old PS and PC are on the kernel stack.
    assert_eq!(word(&test.memory, 0o1774), CODE + 2);
    assert_eq!(word(&test.memory, 0o1776) & !0o17, SUPERVISOR_PS);
    // The handler does not change them, also with another abort: TST @#60000.
    test.set(KERNEL + 6, 0);
    test.put(VECTOR_250.into(), 0o005737);
    test.put(usize::from(VECTOR_250) + 2, 0o60000);
    test.step();
    assert_eq!(word(&test.memory, 0o1770), VECTOR_250 + 4);
    assert_eq!(test.get(MMR0), READ_ONLY | 0o45);
    assert_eq!(test.get(MMR2), CODE);
    // After the bit is clear, they go on.
    test.set(MMR0, 1);
    test.put(VECTOR_250.into(), 0o240);
    test.step();
    assert_eq!((test.get(MMR1), test.get(MMR2)), (0, VECTOR_250));
}

/// EKBE, test 12: MMR1 also has the changes of the PC by an operand.
#[test]
fn mmr1_has_the_changes_of_the_pc() {
    // MOV #1234,@#40100
    let mut test = Test::new(&[0o012737, 0o1234, 0o40100]);
    test.set(KERNEL + 4, 0);
    test.step();
    assert_eq!(test.get(MMR1), 0o027 << 8 | 0o027);
}

/// HB, page 6-13, and TM, page IV-9-7: MMR2 has the vector of a trap or an
/// interrupt, but for EMT it keeps the address of the instruction. EKBE, at 56710:
/// MMR1 has the pushes.
#[test]
fn mmr2_of_a_trap() {
    // TST @#1001: an odd address. EMT 0.
    for (code, complete, address) in [([0o005737, 0o1001], 0o200, 4), ([0o104000, 0], 0, CODE)] {
        let mut test = Test::new(&code);
        test.step();
        assert_eq!(test.get(MMR2), address);
        assert_eq!(test.get(MMR1), 0o173366);
        assert_eq!(test.get(MMR0) & 0o200, complete);
        // The next fetch clears both.
        test.step();
        assert_eq!((test.get(MMR0) & 0o200, test.get(MMR1)), (0, 0));
    }
}

/// HB, page 6-13: also the SP of MTPI is in MMR1.
#[test]
fn mmr1_has_the_pop_of_a_move_to_the_previous_space() {
    // MTPI @(R1)+
    let mut test = Test::new(&[0o006631]);
    test.cpu.set_register(1, 0o1100);
    test.put(0o1100, 0o40100);
    test.set(KERNEL + 4, 0);
    test.step();
    assert_eq!(test.get(MMR1), 0o021 << 8 | 0o026);
}

/// HB, page 6-10: the trap comes once, until the program clears bit 12 of MMR0.
/// Without bit 9, there is no trap, but bit 12 shows the condition.
#[test]
fn the_memory_management_trap() {
    // TST @#40100, two times
    let code = [0o005737, 0o40100, 0o005737, 0o40100];
    let mut test = Test::new(&code);
    test.set(KERNEL + 4, 0o77404);
    test.step();
    assert_eq!(pc(&test.cpu), CODE + 4);
    assert_eq!(test.get(MMR0) & TRAP, TRAP);

    test.set(MMR0, 1 | TRAP_ENABLE | TRAP);
    test.step();
    assert_eq!(pc(&test.cpu), CODE + 8);

    let mut test = Test::new(&code);
    test.set(KERNEL + 4, 0o77404);
    test.set(MMR0, 1 | TRAP_ENABLE);
    test.step();
    assert_eq!(pc(&test.cpu), VECTOR_250);
}

/// TM, page IV-6-2: an access to a register of the memory management changes neither
/// A nor W, and causes no trap. EKBE, test 61.
#[test]
fn the_registers_of_the_memory_management_cause_no_trap() {
    // CLR @#172240, then TST @#177570 (the switches)
    let mut test = Test::new(&[0o005037, 0o172240, 0o005737, 0o177570]);
    test.set(KERNEL + 0o16, 0o77404);
    test.set(MMR0, 1 | TRAP_ENABLE);
    test.step();
    assert_eq!(pc(&test.cpu), CODE + 4);
    assert_eq!(test.get(SUPERVISOR + PAR), 0);
    assert_eq!(test.get(KERNEL + 0o16), 0o77404);
    test.step();
    assert_eq!(pc(&test.cpu), VECTOR_250);
    assert_eq!(test.get(KERNEL + 0o16), 0o77604);
}

/// TM, page IV-6-2: an abort sets neither A nor W.
#[test]
fn an_abort_is_not_a_trap_condition() {
    // CLR @#40100, above the length of a page with traps
    let mut test = Test::new(&[0o005037, 0o40100]);
    test.set(KERNEL + 4, 4);
    test.step();
    assert_eq!(test.get(MMR0) & 0o170000, LENGTH);
    assert_eq!(test.get(KERNEL + 4), 4);
}

/// TM, page II-6-6: an abort clears the other requests. A trap condition before it
/// causes no second trap.
#[test]
fn an_abort_clears_the_trap() {
    // MOV @#40100,@#60100
    let mut test = Test::new(&[0o013737, 0o40100, 0o60100]);
    test.set(KERNEL + 4, 0o77404);
    test.set(KERNEL + 6, 0);
    test.set(MMR0, 1 | TRAP_ENABLE);
    test.step();
    assert_eq!((pc(&test.cpu), sp(&test.cpu)), (VECTOR_250, 0o1774));
    assert_eq!(word(&test.memory, 0o1774), CODE + 6);
}

/// HB, pages 6-7 and 6-15: the bits of the registers. A write to the page address or
/// to the descriptor clears A and W, also a write of a byte.
#[test]
fn the_bits_of_the_registers() {
    let mut test = Test::new(&[0o005037, 0o40100]);
    test.step();
    assert_eq!(test.get(KERNEL + 4), FULL | 0o100);
    test.set(KERNEL + PAR + 4, 0o177777);
    assert_eq!(test.get(KERNEL + PAR + 4), 0o177777);
    assert_eq!(test.get(KERNEL + 4), FULL);
    test.set(KERNEL + 4, 0o177777);
    assert_eq!(test.get(KERNEL + 4), 0o77417);
    test.set(MMR3, 0o177777);
    assert_eq!(test.get(MMR3), 0o67);
    test.set(MMR0, 0o177776);
    assert_eq!(test.get(MMR0) & !0o376, 0o171400);
    for register in [MMR1, MMR2] {
        let old = test.get(register);
        test.set(register, !old);
        assert_eq!(test.get(register), old);
    }
}

/// Table B of the Architecture Handbook, item 28: the PC is after the instruction,
/// also if the memory management does not permit the fetch.
#[test]
fn an_abort_of_the_fetch() {
    let mut test = Test::new(&[]);
    test.set(USER, 0o77400);
    test.enter(USER_PS);
    test.step();
    assert_eq!(pc(&test.cpu), VECTOR_250);
    assert_eq!(word(&test.memory, 0o1774), CODE + 2);
    assert_eq!(
        (test.get(MMR0), test.get(MMR2)),
        (NON_RESIDENT | 0o141, CODE)
    );
}

/// TM, page II-6-5, "PS restore": a trap goes to the supervisor, whose stack is not
/// permitted. The trap to 250 saves the PS and the PC of the instruction.
#[test]
fn an_abort_of_a_push_on_another_stack() {
    let mut test = Test::new(&[0o104000]);
    test.put(0o32, SUPERVISOR_PS);
    test.set(SUPERVISOR, 2 | 0o77400);
    test.enter(USER_PS);
    test.step();
    assert_eq!(pc(&test.cpu), VECTOR_250);
    assert_eq!(word(&test.memory, 0o1774), CODE + 2);
    assert_eq!(word(&test.memory, 0o1776), USER_PS);
}

/// No document gives the case of a kernel stack that is not permitted. It is a fatal
/// stack error here, as in SIMH: the stack is at 4.
#[test]
fn an_abort_of_a_push_on_the_kernel_stack() {
    let mut test = Test::new(&[0o104000]);
    test.set(KERNEL + 4, 0);
    test.cpu.set_register(6, 0o40100);
    test.step();
    assert_eq!((pc(&test.cpu), sp(&test.cpu)), (VECTOR_4, 0));
    assert_eq!(word(&test.memory, 0), CODE + 2);
    assert_eq!(test.cpu.state(), State::Run);
}

/// HB, page 6-10: a trap that causes itself has no end. The emulator stops.
#[test]
fn a_trap_without_an_end_stops() {
    for (vector, page, stack) in [(0o252, 0, 0o2000), (6, FULL, 0o2001)] {
        let mut test = Test::new(&[0o104000]);
        test.put(0o32, SUPERVISOR_PS);
        test.put(vector, SUPERVISOR_PS);
        test.set(SUPERVISOR, page);
        test.enter(SUPERVISOR_PS);
        test.cpu.set_register(6, stack);
        test.enter(USER_PS);
        test.step();
        assert_eq!(test.cpu.state(), State::Halt);
    }
}

/// An RTI whose stack is not permitted does not change the SP: the program can
/// repeat it.
#[test]
fn an_abort_of_rti_keeps_the_sp() {
    let mut test = Test::new(&[0o000002]);
    // The page 1 has one block: the PS is outside.
    test.set(USER + 2, 6);
    test.enter(USER_PS);
    test.cpu.set_register(6, 0o20076);
    test.step();
    assert_eq!(pc(&test.cpu), VECTOR_250);
    test.cpu.start(CODE, USER_PS);
    assert_eq!(sp(&test.cpu), 0o20076);
}

/// HB, page 6-11: with the maintenance bit, only the final reference of the
/// destination is relocated.
#[test]
fn the_maintenance_mode() {
    // MOV @#40100,@#40100
    let mut test = Test::new(&[0o013737, 0o40100, 0o40100]);
    test.set(KERNEL + PAR + 4, 0o600);
    test.set(MMR0, 0o400);
    test.put(0o40100, 0o1234);
    test.step();
    assert_eq!(pc(&test.cpu), CODE + 6);
    assert_eq!(word(&test.memory, 0o60100), 0o1234);
}

/// HB, page 4-75: RESET turns the relocation off. The page registers do not change.
#[test]
fn reset_keeps_the_pages() {
    let mut test = Test::new(&[0o000005]);
    test.set(MMR3, 0o67);
    test.step();
    assert_eq!((test.get(MMR0), test.get(MMR3)), (0, 0));
    assert_eq!(test.get(USER + 0o16), FULL);
    assert_eq!(test.get(USER + PAR + 0o16), 0o7600);
}

/// TM, table 6-2: the trap of the memory management comes before that of the yellow
/// zone, which still waits. Then the last trap is the first to run.
#[test]
fn a_yellow_zone_waits_for_the_memory_management() {
    // MOV @#40100,-(SP)
    let mut test = Test::new(&[0o013746, 0o40100]);
    test.set(KERNEL + 4, 0o77404);
    test.set(MMR0, 1 | TRAP_ENABLE);
    test.cpu.set_register(6, 0o400);
    test.step();
    assert_eq!((pc(&test.cpu), sp(&test.cpu)), (VECTOR_4, 0o366));
    assert_eq!(word(&test.memory, 0o366), VECTOR_250);
    assert_eq!(word(&test.memory, 0o372), CODE + 4);
}
