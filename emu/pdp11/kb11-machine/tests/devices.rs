//! The DL11 and the KW11-L against the PDP-11 Peripherals Handbook of 1976, pages
//! 4-136 to 4-141 and 4-332, and the place of the DZ11 on the bus against its User's
//! Guide, 3.1 and 3.2. The addresses and the bits are here in octal a second time, from
//! these documents.

use kb11_core_soft::Bus;
use kb11_machine::Machine;

const LKS: u32 = 0o17_777_546;
const RCSR: u32 = 0o17_777_560;
const RBUF: u32 = 0o17_777_562;
const XCSR: u32 = 0o17_777_564;
const XBUF: u32 = 0o17_777_566;

/// A machine in a loop at priority 7: the time goes on, and no interrupt comes.
fn machine() -> Machine {
    let mut m = Machine::new(0o100000);
    m.bus.memory.words_mut()[0] = 0o000777;
    m.start(0);
    m.cpu.start(0, 0o340);
    m
}

fn wait(m: &mut Machine, time: u64) {
    let until = m.time() + time;
    m.run(until);
}

#[test]
fn the_receiver() {
    let mut m = machine();
    m.bus.write(RCSR, 0o100).unwrap();
    m.bus.type_text(b"ab");
    // A character takes 10 bits at 9600 bits per second.
    wait(&mut m, 1000);
    assert_eq!((m.bus.read(RCSR), m.bus.request()), (Some(0o4100), 0));
    wait(&mut m, 100);
    assert_eq!((m.bus.read(RCSR), m.bus.request()), (Some(0o300), 4));
    assert_eq!((m.bus.acknowledge(4), m.bus.request()), (0o60, 0));
    // The next character waits until the program has this one.
    wait(&mut m, 5000);
    assert_eq!(m.bus.read(RBUF), Some(0o141));
    assert_eq!(m.bus.read(RCSR), Some(0o4100));
    wait(&mut m, 1);
    assert_eq!(m.bus.read(RCSR), Some(0o300));
    // A write to RBUF also clears DONE.
    m.bus.write(RBUF, 0).unwrap();
    assert_eq!(m.bus.read(RCSR), Some(0o100));
    assert!(m.bus.console.input_done());
}

// The interrupt routine of 2.11BSD reads RBUF and then sets the reader enable, which
// clears DONE a second time. No character is lost, also if the next one was late.
#[test]
fn the_reader_enable() {
    let mut m = machine();
    m.bus.type_text(b"abc");
    let mut text = Vec::new();
    for _ in 0..3 {
        wait(&mut m, 5000);
        assert_eq!(m.bus.read(RCSR).unwrap() & 0o200, 0o200);
        text.push(m.bus.read(RBUF).unwrap() as u8);
        wait(&mut m, 2);
        m.bus.write(RCSR, 1).unwrap();
        assert_eq!(m.bus.read(RCSR).unwrap() & 0o200, 0, "DONE");
    }
    assert_eq!(text, b"abc");
    wait(&mut m, 5000);
    assert_eq!(m.bus.read(RCSR).unwrap() & 0o200, 0, "no more");
    // The same for a program that never read the character.
    m.bus.type_text(b"d");
    wait(&mut m, 5000);
    m.bus.write(RCSR, 1).unwrap();
    wait(&mut m, 5000);
    assert_eq!(m.bus.read(RBUF).unwrap(), b'd'.into());
    // In the maintenance mode, the characters of the transmitter come, and those of the
    // terminal wait.
    m.bus.write(XCSR, 4).unwrap();
    m.bus.type_text(b"e");
    m.bus.write(XBUF, b'x'.into()).unwrap();
    wait(&mut m, 5000);
    assert_eq!(m.bus.read(RBUF).unwrap(), b'x'.into());
    m.bus.write(XCSR, 0).unwrap();
    wait(&mut m, 5000);
    assert_eq!(m.bus.read(RBUF).unwrap(), b'e'.into());
}

// The unit 1 has the vectors 310 and 314, and its own characters.
#[test]
fn the_second_line() {
    let mut m = machine();
    let line = RCSR - 0o1060;
    assert_eq!(line, 0o17_776_500);
    assert_eq!((m.bus.read(line), m.bus.write(line, 0)), (None, None));
    m.bus.serial_input(&[0o301]);
    m.bus.add_serial();
    m.bus.serial_input(&[0o300]);
    m.bus.write(line, 0o100).unwrap();
    m.bus.write(line + 4, 0o100).unwrap();
    assert_eq!((m.bus.request(), m.bus.acknowledge(4)), (4, 0o314));
    m.bus.write(line + 6, 0o333).unwrap();
    wait(&mut m, 1100);
    assert_eq!((m.bus.request(), m.bus.acknowledge(4)), (4, 0o310));
    assert_eq!((m.bus.request(), m.bus.acknowledge(4)), (4, 0o314));
    assert_eq!(m.bus.request(), 0);
    assert_eq!(m.bus.read(line + 2), Some(0o300));
    assert_eq!(m.bus.serial.as_ref().unwrap().output, [0o333]);
    assert!(m.bus.console.output.is_empty());
    assert_eq!(m.bus.read(RCSR).unwrap() & 0o200, 0);
    // The console is nearer to the processor.
    m.bus.write(line + 4, 0).unwrap();
    m.bus.write(line + 4, 0o100).unwrap();
    m.bus.write(RCSR + 4, 0o100).unwrap();
    assert_eq!((m.bus.acknowledge(4), m.bus.acknowledge(4)), (0o64, 0o314));
    m.bus.write(line + 4, 0).unwrap();
    m.bus.write(line + 4, 0o100).unwrap();
    m.bus.reset();
    assert_eq!((m.bus.request(), m.bus.read(line)), (0, Some(0)));
    assert_eq!(m.bus.read(line + 8), None, "no unit 2");
}

#[test]
fn the_transmitter() {
    let mut m = machine();
    assert_eq!(m.bus.read(XCSR), Some(0o200));
    // The enable bit gives an interrupt if the transmitter is ready.
    m.bus.write(XCSR, 0o100).unwrap();
    assert_eq!((m.bus.request(), m.bus.acknowledge(4)), (4, 0o64));
    m.bus.write_byte(XBUF, b'x').unwrap();
    m.bus.write_byte(XBUF + 1, b'y').unwrap();
    assert_eq!((m.bus.read(XCSR), m.bus.request()), (Some(0o100), 0));
    wait(&mut m, 1100);
    assert_eq!((m.bus.read(XCSR), m.bus.request()), (Some(0o300), 4));
    // INIT sets READY and clears the enable bit.
    m.bus.write(XBUF, 0o172).unwrap();
    m.bus.reset();
    assert_eq!((m.bus.read(XCSR), m.bus.request()), (Some(0o200), 0));
    assert_eq!(m.bus.console.output, b"xz");
}

#[test]
fn the_clock_ticks_60_times_a_second() {
    let mut m = machine();
    // INIT sets the monitor bit.
    assert_eq!(m.bus.read(LKS), Some(0o200));
    m.bus.write(LKS, 0o100).unwrap();
    let mut ticks = 0;
    for _ in 0..10_000 {
        wait(&mut m, 100);
        if m.bus.read(LKS) == Some(0o300) {
            assert_eq!((m.bus.request(), m.bus.acknowledge(6)), (6, 0o100));
            m.bus.write(LKS, 0o100).unwrap();
            ticks += 1;
        }
    }
    assert_eq!(ticks, 60);
    // A program cannot set the monitor bit.
    m.bus.write(LKS, 0o200).unwrap();
    assert_eq!(m.bus.read(LKS), Some(0));
}

const CSR: u32 = 0o17_760_100;
const LPR: u32 = CSR + 2;
const TCR: u32 = CSR + 4;
const MSR: u32 = CSR + 6;

// A program can read a character of the DZ11 without its interrupt: the read of RBUF takes
// the request back (UG, Table 3-1, RDONE).
#[test]
fn a_read_of_a_character_ends_its_request() {
    let mut m = machine();
    // The interrupt of the receiver, the scanner and the maintenance mode.
    m.bus.write(CSR, 0o150).unwrap();
    m.bus.write(LPR, 0o17033).unwrap();
    m.bus.write(TCR, 1 << 3).unwrap();
    m.bus.write_byte(MSR, b'x').unwrap();
    wait(&mut m, 1042);
    assert_eq!(m.bus.request(), 5);
    assert_eq!(m.bus.read(LPR), Some(0o101570));
    assert_eq!(m.bus.request(), 0);
}

// The receiver has the first vector (UG, 3.3.5). A disk on the same level is first.
#[test]
fn the_multiplexer() {
    let mut m = machine();
    // The interrupts of both sides, the scanner and the maintenance mode.
    m.bus.write(CSR, 0o40150).unwrap();
    // Line 3: 9600 bits per second, 8 data bits, the receiver is on.
    m.bus.write(LPR, 0o17033).unwrap();
    m.bus.write(TCR, 1 << 3).unwrap();
    assert_eq!((m.bus.request(), m.bus.acknowledge(5)), (5, 0o304));
    assert_eq!(m.bus.request(), 0);
    m.bus.write_byte(MSR, b'x').unwrap();
    assert_eq!(m.bus.acknowledge(5), 0o304);
    wait(&mut m, 1040);
    assert_eq!((m.bus.read(CSR), m.bus.request()), (Some(0o141550), 0));
    wait(&mut m, 2);
    assert_eq!((m.bus.read(CSR), m.bus.request()), (Some(0o141750), 5));
    // A disk function without a drive interrupts at once.
    m.bus.write(0o17_777_404, 0o105).unwrap();
    wait(&mut m, 1000);
    assert_eq!(m.bus.acknowledge(5), 0o220);
    assert_eq!(m.bus.acknowledge(5), 0o300);
    assert_eq!(m.bus.read(LPR), Some(0o101570));
    m.bus.write(TCR, 0o400).unwrap();
    m.bus.reset();
    assert_eq!((m.bus.read(CSR), m.bus.read(TCR)), (Some(0), Some(0)));
    // The device has four registers.
    assert_eq!((m.bus.read(CSR - 2), m.bus.read(MSR + 2)), (None, None));
}
