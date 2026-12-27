//! The DL11 and the KW11-L against the PDP-11 Peripherals Handbook of 1976, pages
//! 4-136 to 4-141 and 4-332. The addresses and the bits are here in octal a second
//! time, from the handbook.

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
