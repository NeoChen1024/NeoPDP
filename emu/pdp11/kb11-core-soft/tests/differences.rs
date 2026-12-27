//! The behaviour of the KB11 in which SIMH differs (tests/oracle.rs, `explain`
//! and `known_difference`), and the cases that a random program reaches rarely.
//! Each expected value comes from the document that the test names.

use kb11_core_soft::{Bus, Cpu, State};

const VECTOR_4: u16 = 0o2000;
const VECTOR_10: u16 = 0o2010;
const VECTOR_14: u16 = 0o2020;
const VECTOR_240: u16 = 0o2030;

struct Memory(Vec<u16>);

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
        let shift = 8 * (address & 1);
        *word = *word & !(0o377 << shift) | u16::from(byte) << shift;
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

/// A processor with `code` at 1000, and vectors to handlers with priority 7.
fn machine(code: &[u16], sp: u16, ps: u16) -> (Cpu, Memory) {
    let mut memory = Memory(vec![0; 0o70000]);
    for (vector, handler) in [
        (0o4, VECTOR_4),
        (0o10, VECTOR_10),
        (0o14, VECTOR_14),
        (0o240, VECTOR_240),
    ] {
        memory.0[vector / 2] = handler;
        memory.0[vector / 2 + 1] = 0o340;
        memory.0[usize::from(handler) / 2] = 0o240;
    }
    memory.0[0o1000 / 2..][..code.len()].copy_from_slice(code);
    let mut cpu = Cpu::new(0o160000);
    cpu.start(0o1000, 0);
    cpu.set_register(6, 0o1000);
    cpu.start(0o1000, ps);
    cpu.set_register(6, sp);
    (cpu, memory)
}

fn pc(cpu: &Cpu) -> u16 {
    cpu.registers()[7]
}

fn sp(cpu: &Cpu) -> u16 {
    cpu.registers()[6]
}

fn word(memory: &Memory, address: u16) -> u16 {
    memory.0[usize::from(address) / 2]
}

/// Architecture Handbook, table B, item 28.
#[test]
fn a_fetch_without_an_answer_changes_the_pc() {
    let (mut cpu, mut memory) = machine(&[], 0o1000, 0);
    cpu.start(0o164000, 0);
    cpu.step(&mut memory);
    assert_eq!((pc(&cpu), cpu.error()), (VECTOR_4, 0o20));
    assert_eq!(word(&memory, 0o774), 0o164002);
}

/// 11/70 Handbook, chapter 4: an illegal instruction traps to 4, a reserved one
/// to 10. Table B, item 5.
#[test]
fn jmp_and_jsr_to_a_register_trap_to_4() {
    for (code, vector) in [
        (0o000100, VECTOR_4),
        (0o004501, VECTOR_4),
        (0o007000, VECTOR_10),
        (0o170000, VECTOR_10),
    ] {
        let (mut cpu, mut memory) = machine(&[code], 0o1000, 0);
        cpu.step(&mut memory);
        assert_eq!(pc(&cpu), vector, "{code:06o}");
        // The CPU error register does not show it.
        assert_eq!(cpu.error(), 0);
    }
}

/// KB11-C manual, page II-6-8: a write that R6 addresses is a push. The yellow
/// zone is 340 to 376. EKBB, test 36.
#[test]
fn a_write_through_the_sp_checks_the_yellow_zone() {
    // MOV R0,(SP) and MOV R0,(SP)+ and MOV R0,-(SP)
    for (code, first) in [(0o010016, 0o376), (0o010026, 0o340), (0o010046, 0o400)] {
        let (mut cpu, mut memory) = machine(&[code], first, 0);
        cpu.set_register(0, 0o1234);
        cpu.step(&mut memory);
        let address = if code == 0o010046 { first - 2 } else { first };
        assert_eq!((pc(&cpu), cpu.error()), (0o1002, 0o10), "{code:06o}");
        assert_eq!(word(&memory, address), 0o1234);
        if code == 0o010026 {
            continue;
        }
        // The trap pushes in the yellow zone, and causes no second trap.
        assert!(cpu.service(&mut memory));
        assert_eq!(pc(&cpu), VECTOR_4);
        cpu.step(&mut memory);
        assert_eq!(pc(&cpu), VECTOR_4 + 2);
    }
}

/// The same page: a read is not a push, and only the kernel stack has a limit.
#[test]
fn a_read_or_another_mode_does_not_check_the_stack() {
    // TST -(SP) in kernel mode, MOV R0,-(SP) in user mode
    for (code, ps) in [(0o005746, 0), (0o010046, 0o170000)] {
        let (mut cpu, mut memory) = machine(&[code, 0o240], 0o100, ps);
        cpu.step(&mut memory);
        cpu.step(&mut memory);
        assert_eq!((pc(&cpu), cpu.error()), (0o1004, 0), "{code:06o}");
    }
}

/// 11/70 Handbook, pages 5-4 and 5-5: a push into the red zone does not write.
/// The PC and the PS go to 0 and 2. EKBB, test 40.
#[test]
fn a_push_into_the_red_zone_is_a_fatal_stack_error() {
    // CLR (SP) at 336, and at 177776 (KB11-C manual, page II-6-9).
    for first in [0o336, 0o177776] {
        let (mut cpu, mut memory) = machine(&[0o005016], first, 0o3);
        memory.0[0o336 / 2] = 0o7777;
        cpu.step(&mut memory);
        assert_eq!((pc(&cpu), sp(&cpu), cpu.error()), (VECTOR_4, 0, 0o4));
        assert_eq!((word(&memory, 0), word(&memory, 0o336)), (0o1002, 0o7777));
        assert_eq!(word(&memory, 2) & !0o17, 0);
    }
}

/// The limit register moves the zones. EKBB, test 40.
#[test]
fn the_stack_limit_register_moves_the_zones() {
    // MOV #1000,@#177774; CLR @R0
    let code = [0o012737, 0o1000, 0o177774, 0o005016];
    for (first, error) in [(0o1400, 0), (0o1376, 0o10), (0o1340, 0o10), (0o1336, 0o4)] {
        let (mut cpu, mut memory) = machine(&code, first, 0);
        cpu.step(&mut memory);
        cpu.step(&mut memory);
        assert_eq!(cpu.error(), error, "SP {first:o}");
    }
}

/// KB11-C manual, page II-6-7: an odd kernel stack is a stack error, but not a
/// red zone error.
#[test]
fn an_odd_kernel_stack_does_not_set_the_red_zone_bit() {
    let (mut cpu, mut memory) = machine(&[0o000003], 0o1001, 0);
    cpu.step(&mut memory);
    assert_eq!((pc(&cpu), sp(&cpu), cpu.error()), (VECTOR_4, 0, 0o100));
    assert_eq!(word(&memory, 0), 0o1002);
}

/// Table B, item 36: CLR and SXT read the word first. Then an address error
/// comes before a change of the condition codes.
#[test]
fn clr_and_sxt_read_first() {
    for code in [0o005037, 0o006737] {
        let (mut cpu, mut memory) = machine(&[code, 0o164000], 0o1000, 0o13);
        cpu.step(&mut memory);
        assert_eq!(pc(&cpu), VECTOR_4);
        assert_eq!(word(&memory, 0o776), 0o13, "{code:06o}");
    }
}

/// 11/70 Handbook, page 5-5: the service routine clears the request.
#[test]
fn a_program_interrupt_request_stays_on() {
    // MOV #100000,@#177772 at priority 0; the handler is RTI.
    let (mut cpu, mut memory) = machine(&[0o012737, 0o100000, 0o177772], 0o1000, 0);
    memory.0[usize::from(VECTOR_240) / 2] = 0o000002;
    cpu.step(&mut memory);
    assert_eq!(cpu.program_requests(), 0o100356);
    for _ in 0..3 {
        assert!(cpu.service(&mut memory));
        assert_eq!((pc(&cpu), word(&memory, 0o774)), (VECTOR_240, 0o1006));
        cpu.execute(&mut memory);
    }
}

/// EKBB, test 32: the instruction after SPL comes before an interrupt.
#[test]
fn the_instruction_after_spl_comes_first() {
    // MOV #100000,@#177772; SPL 6; INC R0
    let (mut cpu, mut memory) = machine(
        &[0o012737, 0o100000, 0o177772, 0o000236, 0o005200],
        0o1000,
        0o340,
    );
    for _ in 0..3 {
        cpu.step(&mut memory);
    }
    assert_eq!((pc(&cpu), cpu.registers()[0]), (0o1012, 1));
    assert!(cpu.service(&mut memory));
    assert_eq!(pc(&cpu), VECTOR_240);
}

/// Table B, items 10 and 11, and KB11-C manual, table 6-2: the T bit of the new
/// PS decides. The trap comes after RTI, and one instruction after RTT.
#[test]
fn the_trace_trap_after_rti_and_rtt() {
    for (code, before_trap) in [(0o000002, 0), (0o000006, 1)] {
        let (mut cpu, mut memory) = machine(&[code], 0o1000, 0);
        // The PC and the PS on the stack at 1000 are the code: use another place.
        cpu.set_register(6, 0o3000);
        memory.0[0o3000 / 2..][..2].copy_from_slice(&[0o1100, 0o20]);
        memory.0[0o1100 / 2..][..2].copy_from_slice(&[0o240, 0o240]);
        cpu.step(&mut memory);
        for _ in 0..before_trap {
            assert!(cpu.service(&mut memory));
            assert_eq!(pc(&cpu), 0o1100);
            cpu.execute(&mut memory);
        }
        assert!(cpu.service(&mut memory));
        assert_eq!(pc(&cpu), VECTOR_14, "{code:06o}");
        assert_eq!(word(&memory, 0o3000), 0o1100 + 2 * before_trap);
        assert_eq!(word(&memory, 0o3002), 0o20);
        // An RTI that turns the T bit off has no trap.
        memory.0[0o3002 / 2] = 0;
        memory.0[usize::from(VECTOR_14) / 2] = 0o000002;
        cpu.execute(&mut memory);
        assert!(cpu.service(&mut memory));
        assert_eq!(pc(&cpu), 0o1100 + 2 * before_trap);
    }
}

/// Table B, item 13: the T bit does not end a WAIT.
#[test]
fn the_t_bit_does_not_end_a_wait() {
    // RTT to a WAIT, with the T bit on.
    let (mut cpu, mut memory) = machine(&[0o000006], 0o3000, 0);
    memory.0[0o3000 / 2..][..2].copy_from_slice(&[0o1100, 0o20]);
    memory.0[0o1100 / 2] = 0o000001;
    for state in [State::Run, State::Wait, State::Wait, State::Wait] {
        assert_eq!(cpu.step(&mut memory), state);
    }
    assert_eq!(pc(&cpu), 0o1102);
}

/// Table B, item 14: a write to the PS does not change the T bit.
#[test]
fn a_write_to_the_ps_does_not_change_the_t_bit() {
    let (mut cpu, mut memory) = machine(&[0o012737, 0o177777, 0o177776], 0o1000, 0);
    cpu.step(&mut memory);
    assert_eq!(cpu.ps(), 0o174357);
}

/// Table B, item 43.
#[test]
fn halt_in_user_mode_traps_to_4() {
    let (mut cpu, mut memory) = machine(&[0], 0o1000, 0o170000);
    assert_eq!(cpu.step(&mut memory), State::Run);
    assert_eq!((pc(&cpu), cpu.error()), (VECTOR_4, 0o200));
    // The previous mode is the user mode.
    assert_eq!(cpu.ps(), 0o30340);
    let (mut cpu, mut memory) = machine(&[0], 0o1000, 0);
    assert_eq!(cpu.step(&mut memory), State::Halt);
}

/// EKBB, test 14: an overflow of DIV sets V only. A 0 as the divisor sets Z, V
/// and C (KB11-C manual, page II-1-27).
#[test]
fn div_overflow() {
    // DIV R2,R0 with 100:200 / 177601 and 2:0 / 1 and 2:0 / 0
    for (r, cc) in [
        ([0o100, 0o200, 0o177601], 0o2),
        ([2, 0, 1], 0o2),
        ([2, 0, 0], 0o7),
    ] {
        let (mut cpu, mut memory) = machine(&[0o071002], 0o1000, 0o17);
        for (n, value) in r.iter().enumerate() {
            cpu.set_register(n, *value);
        }
        cpu.step(&mut memory);
        assert_eq!(
            (cpu.registers()[0], cpu.registers()[1], cpu.ps()),
            (r[0], r[1], cc)
        );
    }
}

/// A guest program cannot keep the processor in one step.
#[test]
fn traps_without_an_end_give_the_control_back() {
    // The vector of the program interrupt has priority 0.
    let (mut cpu, mut memory) = machine(&[0o012737, 0o100000, 0o177772], 0o3000, 0);
    memory.0[0o242 / 2] = 0;
    cpu.step(&mut memory);
    assert!(!cpu.service(&mut memory));
    for _ in 0..1000 {
        cpu.step(&mut memory);
    }
}
