//! A WAIT and a loop that only waits, against single steps (`Machine::step_idle`).

use kb11_machine::{Machine, State};

const RCSR: u16 = 0o177560;
const XBUF: u16 = 0o177566;
const LKS: u16 = 0o177546;
/// The steps of a run: 12 ticks of the line clock.
const END: u64 = 200_000;

fn machine(code: &[u16]) -> Machine {
    let mut m = Machine::new(0o200000);
    m.bus.memory.words_mut()[0o1000 / 2..][..code.len()].copy_from_slice(code);
    // The line clock counts in R4, the terminal reads a character into R3.
    m.bus.memory.words_mut()[0o100 / 2..][..2].copy_from_slice(&[0o700, 0o340]);
    m.bus.memory.words_mut()[0o700 / 2..][..2].copy_from_slice(&[0o005204, 0o000002]);
    m.bus.memory.words_mut()[0o60 / 2..][..2].copy_from_slice(&[0o710, 0o340]);
    m.bus.memory.words_mut()[0o710 / 2..][..3].copy_from_slice(&[0o013703, 0o177562, 0o000002]);
    m.start(0o1000);
    m.cpu.set_register(6, 0o1000);
    m
}

/// All that a program can see.
fn state(m: &Machine) -> (u64, String, Vec<u16>, Vec<u8>) {
    let cpu = format!("{:?}", m.cpu);
    let memory = m.bus.memory.words().to_vec();
    (m.time(), cpu, memory, m.bus.console.output.clone())
}

/// Runs a program with the passes at once and with single steps, with a character at two
/// times, and compares them at many times. Returns the idle time.
fn compare(code: &[u16]) -> u64 {
    let (mut a, mut b) = (machine(code), machine(code));
    let mut idle = 0;
    for end in (0..=END).step_by(1777) {
        while a.time() < end {
            idle += a.step_idle(end).1;
        }
        while b.time() < end {
            b.step(b.time() + 1);
        }
        assert_eq!(state(&a), state(&b), "at {end}");
        if end / 1777 == 20 || end / 1777 == 21 {
            for m in [&mut a, &mut b] {
                m.bus.type_text(b"xy");
                m.wake();
            }
        }
    }
    assert!(b.cpu.registers()[4] > 10 || code[0] != 0o012737, "ticks");
    idle
}

/// MOV #100,@#LKS; MOV #100,@#RCSR: the interrupts of the clock and of the keyboard.
const INTERRUPTS: [u16; 6] = [0o012737, 0o100, LKS, 0o012737, 0o100, RCSR];

fn program(rest: &[u16]) -> Vec<u16> {
    [&INTERRUPTS, rest].concat()
}

#[test]
fn a_loop_that_only_waits() {
    for (name, code) in [
        ("BR .", vec![0o000777]),
        // JSR PC,1; BR .-4; 1: TSTB @#RCSR; RTS PC: it writes the stack again and again.
        (
            "a subroutine",
            vec![0o004767, 2, 0o000775, 0o105737, RCSR, 0o000207],
        ),
        // MOV #300,R0; 1: SOB R0,1; BR 0: 303 instructions in a pass.
        ("a long pass", vec![0o012700, 0o300, 0o077001, 0o000774]),
        ("WAIT", vec![0o000001, 0o000776]),
        // INC @#2000; DEC @#2000; BR .-8
        (
            "a word that comes back",
            vec![0o005237, 0o2000, 0o005337, 0o2000, 0o000773],
        ),
        // 1: BCS 2; SEC; BR 1; 2: CLC; BR 1: only the carry shows which pass comes next.
        (
            "two passes",
            vec![0o103402, 0o000261, 0o000775, 0o000241, 0o000773],
        ),
        // CLR @#LKS; 1: TSTB @#LKS; BPL 1; INC R4; CLR @#LKS; BR 1
        (
            "a look at the clock",
            vec![
                0o005037, LKS, 0o105737, LKS, 0o100375, 0o005204, 0o005037, LKS, 0o000770,
            ],
        ),
    ] {
        let idle = compare(&program(&code));
        assert!(idle > END / 2, "{name}: {idle}");
    }
}

#[test]
fn a_loop_that_works() {
    for (name, code) in [
        // INC @#2000; BR .-4
        ("a counter in the memory", vec![0o005237, 0o2000, 0o000775]),
        ("a counter in a register", vec![0o005202, 0o000776]),
        // INC @#2000; DEC @#2000; ADD #1,@#2002; BR: one word comes back, one does not
        (
            "two words",
            vec![
                0o005237, 0o2000, 0o005337, 0o2000, 0o062737, 1, 0o2002, 0o000770,
            ],
        ),
        // MOVB #101,@#XBUF; BR .-6
        ("output", vec![0o112737, 0o101, XBUF, 0o000774]),
        // TST @#177412 (RKDA); BR .-4: a register that this look does not know
        ("another device", vec![0o005737, 0o177412, 0o000775]),
    ] {
        assert_eq!(compare(&program(&code)), 0, "{name}");
    }
}

// An interrupt waits at the priority 7. SPL 0 delays it by one instruction, so it comes
// after the WAIT, and not at the next event.
#[test]
fn an_interrupt_before_a_wait() {
    // SPL 7; MOV #60000,R0; SOB R0,.; SPL 0; WAIT; HALT
    let code = program(&[0o000237, 0o012700, 0o60000, 0o077001, 0o000230, 1, 0]);
    let mut m = machine(&code);
    while m.step(u64::MAX) != State::Wait {}
    let wait = m.time();
    assert_eq!(m.step(u64::MAX), State::Run);
    assert_eq!((m.time(), m.cpu.registers()[4]), (wait + 1, 1));
}

// With a clock from outside, nothing ends a WAIT before a tick or an input. A tick that
// the program did not serve stays, and the next one waits for it.
#[test]
fn a_clock_from_outside() {
    for code in [vec![0o000001, 0o000776], vec![0o000777]] {
        let mut m = machine(&program(&code));
        m.set_outside_clock();
        let run = |m: &mut Machine| {
            let end = m.time() + 5000;
            while m.time() < end {
                m.step_idle(end);
            }
        };
        run(&mut m);
        assert!(m.idle());
        assert_eq!(m.cpu.registers()[4], 0, "no tick");
        assert!(m.line_tick());
        assert!(!m.line_tick(), "the first one waits");
        assert!(!m.idle());
        run(&mut m);
        assert!(m.line_tick());
        run(&mut m);
        assert_eq!(m.cpu.registers()[4], 2);
        assert!(m.idle());
        m.bus.type_text(b"z");
        m.wake();
        let end = m.time() + 700;
        while m.time() < end {
            m.step_idle(end);
        }
        assert!(!m.idle(), "the character is on the line");
        run(&mut m);
        assert_eq!(m.cpu.registers()[3], 0o172);
    }
}

// A look costs time, so a program that works gets fewer of them. A tick does not change this. A program that
// waits in a loop leaves it for the tick, and the next look comes soon.
#[test]
fn a_tick_while_the_program_works() {
    // INC R0; BR to it.
    for (code, works) in [(vec![0o005200, 0o000776], true), (vec![0o000777], false)] {
        let mut m = machine(&program(&code));
        m.set_outside_clock();
        let end = m.time() + 100_000;
        while m.time() < end {
            m.step_idle(end);
        }
        assert!(m.line_tick());
        let end = m.time() + 5000;
        assert_eq!(m.look_is_due(end), !works);
        while m.time() < end {
            m.step_idle(end);
        }
        assert_eq!(m.cpu.registers()[4], 1, "the program has the tick");
        assert_eq!(m.idle(), !works);
    }
}
