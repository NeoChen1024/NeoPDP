//! The tests of the engine with a PDP-11/70.

mod debugger;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use kb11_machine::State;

use engine::script::Script;
use engine::{Machine, Options, Pace, Reply, Request, sha256_file};

use crate::cmd::TABLE;
use crate::kb11::{Datagram, Engine, Input, Kb11, Own};
use crate::processor::{Choice, Kind};

fn engine(record: Option<PathBuf>, replay: Option<PathBuf>) -> Engine {
    engine_on(Choice::default(), record, replay)
}

/// The core in the PL, if KB11_PL_MODEL is its Verilator model with the registers.
fn model() -> Option<Choice> {
    let model = std::env::var_os("KB11_PL_MODEL");
    if model.is_none() {
        eprintln!("SKIPPED: KB11_PL_MODEL is not set");
    }
    model.map(|m| Choice {
        kind: Kind::Pl,
        model: Some(m.into()),
    })
}

fn engine_on(choice: Choice, record: Option<PathBuf>, replay: Option<PathBuf>) -> Engine {
    let options = Options {
        pace: Pace::Fast,
        idle: true,
        record,
        replay,
    };
    Engine::new(Kb11::new(choice).unwrap(), options).unwrap()
}

// `--mips`: the line clock has 60 ticks for each second of its instructions. By hand, for 1060000 instructions: one tick for
// each 16667 of them at 1 MIPS, and for each 500000 at 30 MIPS.
#[test]
fn the_rate_of_the_clock() {
    the_rate_on(Choice::default());
}

#[test]
fn the_rate_of_the_clock_in_the_pl() {
    if let Some(choice) = model() {
        the_rate_on(choice);
    }
}

fn the_rate_on(choice: Choice) {
    for (rate, ticks, ms) in [
        (None, 63, 1060),
        (Some(1_000), 63, 1060),
        (Some(30_000), 2, 35),
    ] {
        // WAIT and BR .-2, or BR .
        for wait in ["1 776", "777"] {
            let mut e = engine_on(choice.clone(), None, None);
            if let Some(per_ms) = rate {
                e.own_input(Own::Rate { per_ms }).unwrap();
            }
            // The rate stays if the size of the memory changes.
            e.own_input(Own::Memory { kib: 256 }).unwrap();
            for line in [
                // MOV #1000,SP; MOV #100,@#LKS
                &format!("mem deposit 1000 12706 1000 12737 100 177546 {wait}"),
                // INC R4; RTI
                "mem deposit 700 5204 2",
                "mem deposit 100 700 340",
                "cpu start 1000",
            ] {
                assert!(cmd(&mut e, line).ok);
            }
            let script = "expect x --steps 1060000\n";
            e.set_script(Script::parse(&TABLE, "t", script).unwrap(), true);
            serve(&mut e);
            let name = format!("{rate:?}, {wait}");
            assert_eq!(e.m.machine.cpu.registers()[4], ticks, "{name}");
            assert_eq!(e.m.virtual_ns() / 1_000_000, ms, "{name}");
            let late = e.own_input(Own::Rate { per_ms: 2_000 });
            assert!(late.is_err(), "{name}");
        }
    }
    let mut e = engine_on(choice, None, None);
    for per_ms in [0, 1_000_001] {
        assert!(e.own_input(Own::Rate { per_ms }).is_err(), "{per_ms}");
    }
}

// A replay has the rate of its record.
#[test]
fn the_rate_is_in_the_record() {
    let dir = test_dir("rate");
    let path = dir.join("run.rec");
    let mut e = engine(Some(path.clone()), None);
    e.own_input(Own::Rate { per_ms: 30_000 }).unwrap();
    // MOV #1000,SP; MOV #100,@#LKS; BR .; the handler INC R4; RTI
    load(
        &mut e,
        &[
            "mem deposit 1000 12706 1000 12737 100 177546 777",
            "mem deposit 700 5204 2",
            "mem deposit 100 700 340",
            "cpu start 1000",
        ],
    );
    let script = "expect x --steps 1060000\n";
    e.set_script(Script::parse(&TABLE, "t", script).unwrap(), true);
    serve(&mut e);
    assert!(cmd(&mut e, "quit").ok);
    let mut e = engine(None, Some(path));
    serve(&mut e);
    assert_eq!(e.m.machine.rate(), 30_000);
    assert_eq!(e.m.machine.cpu.registers()[4], 2);
    std::fs::remove_dir_all(dir).unwrap();
}

// With `--pace normal`, the program gets 60 ticks for each second of the host. The ticks of
// a stop of the host come at once, and then the host sleeps while the program waits.
#[test]
fn the_clock_of_the_host() {
    for wait in ["1 776", "777"] {
        let options = Options {
            pace: Pace::Normal,
            idle: true,
            record: None,
            replay: None,
        };
        let mut e = Engine::new(Kb11::new(Default::default()).unwrap(), options).unwrap();
        // The memory stays without a clock of its own if its size changes.
        e.own_input(Own::Memory { kib: 256 }).unwrap();
        // The clock starts with the processor.
        let start = Instant::now();
        for line in [
            // MOV #1000,SP; MOV #100,@#LKS; WAIT and BR .-2, or BR .
            &format!("mem deposit 1000 12706 1000 12737 100 177546 {wait}"),
            // INC R4; RTI
            "mem deposit 700 5204 2",
            "mem deposit 100 700 340",
            "cpu start 1000",
        ] {
            assert!(cmd(&mut e, line).ok);
        }
        e.m.host_stops(Duration::from_secs(1));
        let script = "expect x --steps 100000\n";
        e.set_script(Script::parse(&TABLE, "t", script).unwrap(), true);
        serve(&mut e);
        // 60 ticks of 1000 instructions without a wait, then 1000 instructions each ms.
        let time = start.elapsed();
        assert!(time > Duration::from_millis(30), "{wait}: {time:?}");
        let most = 62 + (time.as_millis() * 60 / 1000) as u16;
        let ticks = e.m.machine.cpu.registers()[4];
        assert!((60..most).contains(&ticks), "{wait}: {ticks} ticks");
        // While a tick is due, the host does not sleep.
        e.m.host_stops(Duration::from_secs(1));
        assert!(!engine::Machine::idle(&e.m));
        // The time of a halt gives no ticks.
        assert!(cmd(&mut e, "cpu halt").ok);
        e.m.host_stops(Duration::from_secs(1));
        assert!(cmd(&mut e, "cpu continue").ok);
        e.quit = false;
        e.set_script(Script::parse(&TABLE, "t", script).unwrap(), true);
        serve(&mut e);
        let more = e.m.machine.cpu.registers()[4] - ticks;
        assert!(more < 60, "{wait}: {more} ticks");
    }
}

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("neokb11-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cmd(e: &mut Engine, line: &str) -> Reply {
    let (tx, rx) = channel();
    e.command(TABLE.parse(line).unwrap().unwrap(), 0, tx);
    rx.try_recv().unwrap().0
}

/// Run to the end of a replay, or until the processor stops.
fn serve(e: &mut Engine) {
    let (tx, rx) = engine::requests::<Kb11>();
    drop(tx);
    e.serve(&rx);
    // The state can still be in the core in the PL. Each command also does this.
    engine::Machine::wake(&mut e.m);
}

fn report(e: &mut Engine) -> Vec<String> {
    engine::Machine::report(&mut e.m)
}

#[test]
fn the_operator() {
    let mut e = engine(None, None);
    assert_eq!(cmd(&mut e, "mem deposit 1001 12700 1234 0 1").text, "");
    assert_eq!(
        cmd(&mut e, "mem examine 1000..1006").text,
        "00001000: 012700 001234 000000 000001"
    );
    // Bit 0 of an address has no effect.
    assert_eq!(cmd(&mut e, "mem examine 1003").text, "00001002: 001234");
    assert!(e.m.console.access.is_some());
    let e10 = "17760000: nothing answers";
    assert_eq!(cmd(&mut e, "mem examine 17760000").text, e10);
    assert_eq!(
        cmd(&mut e, "cpu start 1000").text,
        "running from PC 001000  MOV #1234,R0"
    );
    assert!(e.m.console.access.is_none(), "the lights show the program");
    // MOV #1234,R0; HALT; WAIT
    serve(&mut e);
    assert_eq!(e.stopped.as_deref(), Some("HALT before 001006"));
    let show = cmd(&mut e, "cpu show");
    assert!(show.text.starts_with("R0 001234  R1 000000"));
    assert!(show.text.contains("stopped (HALT before 001006)"));
    // A step leaves the HALT, as CONT with the switch HALT does.
    assert_eq!(
        cmd(&mut e, "cpu step").text,
        "PC 001010  HALT after 3 instructions"
    );
    assert!(!cmd(&mut e, "cpu start 200000").ok, "not a 16-bit address");
    for (kib, good) in [(7, false), (3840, true), (3841, false)] {
        let mut e = engine(None, None);
        assert_eq!(e.own_input(Own::Memory { kib }).is_ok(), good, "{kib}");
    }
    assert!(e.own_input(Own::Memory { kib: 256 }).is_err());
}

// A new image has the size of an RK05, and an image that exists stays.
#[test]
fn a_new_disk() {
    let dir = test_dir("new");
    let path = dir.join("rk.dsk");
    let line = format!("disk 1 attach {} --create", path.display());
    let mut e = engine(None, None);
    assert!(cmd(&mut e, &line).ok);
    // 203 cylinders, 2 heads, 12 sectors, 256 words (PDP-11 Peripherals Handbook, RK05)
    let bytes = std::fs::metadata(&path).unwrap().len();
    assert_eq!(bytes, 203 * 2 * 12 * 512);
    assert!(cmd(&mut e, &line).text.contains("exists"));
    let late = e.own_input(Own::Memory { kib: 256 });
    assert!(late.is_err(), "the new memory would lose the disk");
    assert!(cmd(&mut e, "show devices").text.starts_with("disk 1: "));
    // With a type: RP06 and RP07 (their sizes are in unibus-devices).
    for (unit, kind, bytes) in [(2, "rp06", 174_423_040), (3, "rp07", 516_096_000)] {
        let path = dir.join(kind);
        let line = format!("disk {unit} attach {} --type {kind}", path.display());
        assert!(!cmd(&mut e, &line).ok, "no such file");
        assert!(cmd(&mut e, &format!("{line} --create")).ok);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), bytes);
        assert!(e.m.machine.bus.massbus.drives[unit].is_some());
        assert!(cmd(&mut e, &format!("disk {unit} detach")).ok);
        assert!(e.m.machine.bus.massbus.drives[unit].is_none());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

// The disk in memory is there without a file, and another image takes its place.
#[test]
fn a_disk_in_memory() {
    let mut e = engine(None, None);
    e.own_input(Own::Scratch { unit: 3 }).unwrap();
    assert!(e.m.machine.bus.mscp.has(3));
    let text = cmd(&mut e, "show devices").text;
    assert_eq!(text, "disk 3: an empty rd53 in memory\n");
    assert_eq!(e.m.machine.bus.mscp.boot_block(3), Ok([0; 512]));
    assert!(cmd(&mut e, "disk 3 detach").ok);
    assert!(!e.m.machine.bus.mscp.has(3));
    assert!(e.own_input(Own::Scratch { unit: 4 }).is_err());
}

// Characters that the program did not read: the output is not quiet, however late.
#[test]
fn input_that_waits_is_not_quiet() {
    let mut e = engine(None, None);
    assert!(cmd(&mut e, "mem deposit 1000 777").ok); // BR .
    assert!(cmd(&mut e, "cpu start 1000").ok);
    let quiet = |e: &Engine| engine::Machine::quiet_at(&e.m, 100);
    assert_eq!(quiet(&e), Some(100));
    e.input(Input::Cty(b"x".to_vec())).unwrap();
    for _ in 0..5000 {
        kb11_machine::Machine::step(&mut e.m.machine, 5000);
    }
    assert_eq!(quiet(&e), None);
    // The program reads the character: TST @#177562
    assert!(cmd(&mut e, "mem examine 17777562").ok);
    assert_eq!(quiet(&e), Some(100));
}

// A character for a line of the DZ11 ends a WAIT: the machine looks at its devices after
// an input.
#[test]
fn an_input_ends_a_wait() {
    let mut e = engine(None, None);
    for line in [
        // MOV #1000,SP; MOV #140,@#160100: MSE and RIE; MOV #17032,@#160102: line 2;
        // WAIT; HALT
        "mem deposit 1000 12706 1000 12737 140 160100 12737 17032 160102 1 0",
        "mem deposit 300 1022 340",
        "cpu start 1000",
    ] {
        assert!(cmd(&mut e, line).ok);
    }
    let run = |e: &mut Engine| {
        let end = e.m.machine.time() + 5000;
        e.m.machine.run(end)
    };
    assert_eq!(run(&mut e), State::Wait);
    let data = b"a".to_vec();
    e.input(Input::DzData { line: 2, data }).unwrap();
    assert_eq!(run(&mut e), State::Halt);
}

/// Send the characters of line 2 of the DZ11 back.
const ECHO: &str = "mem deposit 1000 \
    12737 40 160100 \
    12737 17032 160102 \
    12737 4 160104 \
    105737 160100 \
    100375 \
    13700 160102 \
    5737 160100 \
    100375 \
    110037 160106 \
    765";

fn read_until(c: &mut TcpStream, text: &[u8]) -> Vec<u8> {
    let (mut got, mut byte) = (Vec::new(), [0]);
    while !got.ends_with(text) {
        c.read_exact(&mut byte).unwrap();
        got.push(byte[0]);
    }
    got
}

// A client on line 2 gets its characters back from the program of the guest. The replay
// has no client, and it ends in the same state.
#[test]
fn an_echo_on_a_terminal_line() {
    let dir = test_dir("dz");
    let record = dir.join("run.rec");
    let mut e = engine(Some(record.clone()), None);
    let (tx, rx) = engine::requests::<Kb11>();
    e.requests = Some(tx.clone());
    e.dz_listen(2, "127.0.0.1:0").unwrap();
    let address = e.lines.address(2).unwrap();
    assert!(cmd(&mut e, ECHO).ok);
    assert!(cmd(&mut e, "cpu start 1000").ok);
    let machine = std::thread::spawn(move || {
        e.serve(&rx);
        report(&mut e)
    });
    let mut c = TcpStream::connect(address).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    read_until(&mut c, b"line 2\r\n");
    c.write_all(b"The quick brown fox").unwrap();
    assert_eq!(read_until(&mut c, b"fox"), b"The quick brown fox");
    drop(c);
    quit(&tx);
    let state = machine.join().unwrap();
    let mut b = engine(None, Some(record));
    serve(&mut b);
    assert_eq!(report(&mut b), state);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn quit(tx: &engine::Requests<Kb11>) {
    let (reply, _) = channel();
    tx.send(Request::Command {
        call: TABLE.parse("quit").unwrap().unwrap(),
        from: 0,
        reply,
    })
    .unwrap();
}

// The memory size, the switches and an examine of a device register are inputs, and the
// record has the hash of a disk.
#[test]
fn the_record() {
    let dir = test_dir("rec");
    let (record, disk) = (dir.join("run.rec"), dir.join("rk.dsk"));
    std::fs::write(&disk, [0; 512]).unwrap();
    let mut e = engine(Some(record.clone()), None);
    e.own_input(Own::Memory { kib: 256 }).unwrap();
    e.input(Input::Attach {
        kind: engine::Kind::Disk,
        unit: 0,
        path: disk.clone(),
        read_only: true,
        create: false,
        model: None,
        sha256: None,
    })
    .unwrap();
    assert!(cmd(&mut e, "panel switches 123").ok);
    assert!(
        cmd(&mut e, "mem examine 17777570")
            .text
            .ends_with(" 000123")
    );
    assert!(cmd(&mut e, "panel data display").ok);
    assert!(cmd(&mut e, "quit").ok);
    let text = std::fs::read_to_string(&record).unwrap();
    let inputs: Vec<&str> = text
        .lines()
        .map(|l| &l[l.find("input").unwrap()..])
        .collect();
    let attach = format!(
        r#"input":{{"attach":{{"kind":"disk","unit":0,"path":"rk.dsk","read_only":true,"sha256":"{}"}}}}}}"#,
        sha256_file(&disk).unwrap()
    );
    assert_eq!(
        inputs,
        [
            r#"input":{"memory":{"kib":256}}}"#,
            &attach,
            r#"input":{"switches":83}}"#,
            r#"input":{"examine":{"first":4194168,"last":4194168}}}"#,
            r#"input":"quit"}"#,
        ]
    );
    let mut b = engine(None, Some(record));
    serve(&mut b);
    assert_eq!(b.m.machine.bus.memory.words().len(), 128 * 1024);
    assert_eq!((b.m.machine.cpu.switches, b.exit), (0o123, 0));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn slip_request(datagram: Vec<u8>) -> Request<Kb11> {
    Request::Machine(Datagram::Slip(datagram))
}

/// The Internet checksum (RFC 1071) of `data`, at the byte `at` of it.
fn checksum(mut data: Vec<u8>, at: usize) -> Vec<u8> {
    let words = data
        .chunks(2)
        .map(|w| u32::from(w[0]) << 8 | u32::from(w[1]));
    let sum: u32 = words.sum();
    let sum = !((sum & 0xffff) + (sum >> 16)) as u16;
    data[at..at + 2].copy_from_slice(&sum.to_be_bytes());
    data
}

/// An ICMP echo (RFC 792) between 10.0.2.`from` and 10.0.2.`to`.
fn echo(kind: u8, from: u8, to: u8) -> Vec<u8> {
    let ip = [
        69, 0, 0, 30, 0, 0, 0, 0, 64, 1, 0, 0, 10, 0, 2, from, 10, 0, 2, to,
    ];
    let icmp = [kind, 0, 0, 0, 1, 2, 3, 4, 0o300, 0o333];
    [checksum(ip.into(), 10), checksum(icmp.into(), 2)].concat()
}

// The characters of the second DL11 are datagrams for the NAT, and its answer is a request.
#[test]
fn the_network() {
    let mut e = engine(None, None);
    assert_eq!(cmd(&mut e, "slip show").text, "slip: not connected\n");
    let (tx, rx) = engine::requests();
    let interface = engine::config::Interface {
        address: None,
        forward: [("127.0.0.1:0".into(), 23)].into(),
    };
    let text = e.m.slip_open(&interface, tx).unwrap();
    assert!(text.starts_with("slip: the guest is 10.0.2.15, 127.0.0.1:"));
    // Without the second DL11, a datagram has no place to go.
    e.request(slip_request(vec![1, 2, 3]));
    e.own_input(Own::SerialLine).unwrap();
    let line = |e: &mut Engine| e.m.machine.bus.serial.take().unwrap();
    let mut dl11 = line(&mut e);
    assert_eq!(dl11.waiting(), 0);
    dl11.output.extend(crate::slip::encode(&echo(8, 15, 2)));
    e.m.machine.bus.serial = Some(dl11);
    e.distribute();
    let waiting = |e: &Engine| {
        let line = e.m.machine.bus.serial.as_ref().unwrap();
        assert!(line.output.is_empty());
        line.waiting()
    };
    let answer = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let Request::Machine(Datagram::Slip(datagram)) = &answer else {
        panic!()
    };
    assert_eq!(datagram[12..], echo(0, 2, 15)[12..]);
    e.request(answer);
    // 30 bytes, two of them with an ESC, between two END.
    assert_eq!(waiting(&e), 34);
    let show = cmd(&mut e, "slip show").text;
    assert!(show.contains("1 from the guest, 0 refused, 1 to the guest"));
    // The line does not keep all that comes.
    for _ in 0..100 {
        e.request(slip_request(vec![0; 1000]));
    }
    assert_eq!(waiting(&e), 34 + 33 * 1002);
}

// The frames of the DEUNA go to the gateway. Its answer to ARP is an input, and so is a
// datagram from the NAT.
#[test]
fn the_ethernet() {
    let dir = test_dir("deuna");
    let record = dir.join("run.rec");
    let mut e = engine(Some(record.clone()), None);
    assert_eq!(cmd(&mut e, "deuna show").text, "deuna: not connected\n");
    let (tx, rx) = engine::requests();
    let interface = engine::config::Interface {
        address: None,
        forward: Default::default(),
    };
    let network = Kb11::ethernet_network(&interface).unwrap();
    let station = network.guest_station();
    e.own_input(Own::Deuna(station)).unwrap();
    // A ring of two buffers at 2000, and the block with it at 3000. The program is a
    // loop at 0.
    for line in [
        "mem deposit 0 777",
        "mem deposit 2000 144 2100 100000 0 144 2300 100000 0",
        "mem deposit 3000 11 3010 0 0",
        "mem deposit 3010 2000 2000 2 2000 2000 2",
        "cpu start 0",
    ] {
        assert!(cmd(&mut e, line).ok, "{line}");
    }
    let step = |e: &mut Engine| {
        for _ in 0..300 {
            engine::Machine::step(&mut e.m).unwrap();
        }
    };
    step(&mut e);
    // PCSR2 and PCSR3, then GET PCBB, GET CMD and START.
    assert!(cmd(&mut e, "mem deposit 17774514 3000 0").ok);
    for command in [1, 2, 4] {
        assert!(cmd(&mut e, &format!("mem deposit 17774510 {command}")).ok);
        step(&mut e);
    }
    assert!(
        e.m.ethernet_open(&interface, tx)
            .unwrap()
            .contains("10.0.2.15")
    );
    let gateway = [2, 0, 10, 0, 2, 2];
    let mut arp = vec![0, 1, 8, 0, 6, 4, 0, 1];
    arp.extend([&station[..], &[10, 0, 2, 15], &[0; 6], &[10, 0, 2, 2]].concat());
    let output = |e: &mut Engine, to: &[u8], kind: [u8; 2], data: &[u8]| {
        let frame = [to, &station, &kind, data].concat();
        e.m.machine
            .bus
            .ethernet
            .as_mut()
            .unwrap()
            .output
            .push(frame);
        e.m.machine.bus.send_frames();
        // The answer comes from the gateway, or from the NAT.
        e.request(rx.recv_timeout(Duration::from_secs(5)).unwrap());
        step(e);
    };
    let bytes = |e: &Engine, address: usize, count: usize| -> Vec<u8> {
        let words = e.m.machine.bus.memory.words()[address / 2..].iter();
        words.flat_map(|w| w.to_le_bytes()).take(count).collect()
    };
    output(&mut e, &[0xff; 6], [8, 6], &arp);
    let answer = bytes(&e, 0o2100, 42);
    assert_eq!(answer[..14], [&station[..], &gateway, &[8, 6]].concat());
    assert_eq!(
        answer[20..32],
        [&[0, 2], &gateway[..], &[10, 0, 2, 2]].concat()
    );
    output(&mut e, &gateway, [8, 0], &echo(8, 15, 2));
    let frame = bytes(&e, 0o2300, 44);
    assert_eq!(frame[..14], [&station[..], &gateway, &[8, 0]].concat());
    assert_eq!(frame[14 + 12..], echo(0, 2, 15)[12..]);
    let show = cmd(&mut e, "deuna show").text;
    assert!(show.contains("1 from the guest, 0 refused, 1 to the guest"));
    // The same from the record.
    assert!(cmd(&mut e, "quit").ok);
    let state = report(&mut e);
    let mut b = engine(None, Some(record));
    serve(&mut b);
    assert_eq!(report(&mut b), state);
    b.request(Request::Machine(Datagram::Ethernet(vec![0; 60])));
    assert_eq!(report(&mut b), state);
    std::fs::remove_dir_all(&dir).unwrap();
}

// A datagram for the guest is an input: a replay has it, and opens no socket.
#[test]
fn a_datagram_replays() {
    let dir = test_dir("slip");
    let record = dir.join("run.rec");
    let mut e = engine(Some(record.clone()), None);
    e.own_input(Own::SerialLine).unwrap();
    for line in [
        // MOV #2000,R1; TSTB @#176500; BPL .-4; MOVB @#176502,(R1)+; BR .-12
        "mem deposit 1000 12701 2000 105737 176500 100375 113721 176502 771",
        "cpu start 1000",
    ] {
        assert!(cmd(&mut e, line).ok);
    }
    e.request(slip_request(vec![0x45, 0o300, 2]));
    for _ in 0..10_000 {
        engine::Machine::step(&mut e.m).unwrap();
    }
    let words = e.m.machine.bus.memory.words()[0o1000..][..4].to_vec();
    assert_eq!(
        words,
        [0x45 << 8 | 0o300, 0o334 << 8 | 0o333, 0o300 << 8 | 2, 0]
    );
    assert!(cmd(&mut e, "quit").ok);
    let state = report(&mut e);
    let text = std::fs::read_to_string(&record).unwrap();
    assert!(text.contains(r#""input":{"slip":[69,192,2]}"#), "{text}");
    let mut b = engine(None, Some(record));
    b.m.machine.bus.add_serial();
    b.request(slip_request(vec![1, 2, 3]));
    assert_eq!(b.m.machine.bus.serial.as_ref().unwrap().waiting(), 0);
    serve(&mut b);
    assert_eq!(report(&mut b), state);
    std::fs::remove_dir_all(&dir).unwrap();
}

// The lamps of the devices, and the number after the first second of the loop.
#[test]
fn the_lamps_of_the_devices_and_the_number() {
    use kb11_panel::table::{ETHERNET, LINES, MIPS, MSCP, RH70, RK11, SLIP};
    let mut e = engine(None, None);
    let dir = test_dir("lamps");
    for (unit, kind) in [(1, "rp06"), (2, "rk05")] {
        let path = dir.join(kind);
        let line = format!(
            "disk {unit} attach {} --type {kind} --create",
            path.display()
        );
        assert!(cmd(&mut e, &line).ok);
    }
    let (tx, _rx) = std::sync::mpsc::sync_channel(4);
    e.feed.connect(tx);
    e.own_input(Own::Deuna([2, 0, 0, 0, 0, 1])).unwrap();
    assert!(cmd(&mut e, "mem deposit 0 240 776").ok);
    assert!(cmd(&mut e, "cpu start 0").ok);
    let lamps = |e: &mut Engine| {
        e.panel_tick(true);
        [LINES, SLIP, ETHERNET].map(|s| e.feed.last().get(s))
    };
    assert_eq!(lamps(&mut e), [0; 3]);
    assert_eq!(e.feed.last().get(MIPS), 0);
    // The console is the left one of the lines, and RCV of the network.
    e.input(Input::Cty(b"x".to_vec())).unwrap();
    e.own_input(Own::Frame(vec![0; 64])).unwrap();
    assert_eq!(lamps(&mut e), [0o400, 0, 0b10]);
    std::thread::sleep(Duration::from_millis(1010));
    for _ in 0..1000 {
        engine::Machine::step(&mut e.m).unwrap();
    }
    assert_eq!(lamps(&mut e), [0; 3]);
    // 1000 instructions in a second are 0.0 MIPS.
    assert_eq!(e.feed.last().get(MIPS), front_panel::number(0));
    // A write of IP is the start of the initialization: ACT. Then a NOP of the RP06, and a read of a word of the RK05.
    let disks = |e: &mut Engine| [MSCP, RH70, RK11].map(|s| e.feed.last().get(s));
    assert_eq!(disks(&mut e), [0; 3]);
    assert!(cmd(&mut e, "mem deposit 17776710 1").ok);
    assert!(cmd(&mut e, "mem deposit 17777406 177777 4000 40000").ok);
    for (k, line, on) in [
        (0, "mem deposit 17772150 0", 0b1000_0000),
        (1, "mem deposit 17776700 1", 1),
        (2, "mem deposit 17777404 5", 1),
    ] {
        lamps(&mut e);
        assert_eq!(disks(&mut e)[k..], [0, 0, 0][k..], "before {line}");
        assert!(cmd(&mut e, line).ok);
        for _ in 0..10_000 {
            engine::Machine::step(&mut e.m).unwrap();
        }
        lamps(&mut e);
        assert_eq!(disks(&mut e)[k], on, "{line}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

// The commands of the debugger read the memory with the relocation of the program. The guest does not see them: neither
// the bits of a page descriptor nor the time change.
#[test]
fn the_debugger_only_reads() {
    let run = |debug: bool| {
        let mut e = engine(None, None);
        let ok = |e: &mut Engine, line: &str| {
            let r = cmd(e, line);
            assert!(r.ok, "{line}: {}", r.text);
            r
        };
        for line in [
            // main: MOV #1500,SP; MOV SP,R5; MOV @#20000,(SP); JSR PC,@#1040; MOV R0,@#2000; HALT
            "mem deposit 1000 12706 1500 10605 13716 20000 4737 1040 10037 2000 0",
            // add: MOV R5,-(SP); MOV SP,R5; MOV 4(R5),R0; INC R0; MOV (SP)+,R5; RTS PC
            "mem deposit 1040 10546 10605 16500 4 5200 12605 207",
            // The switch START clears the registers of the memory management.
            "cpu start 1000",
            "cpu halt",
            // Kernel I space: page 0 at 0. D space: page 0 at 0, page 1 at 100000, only for reads.
            "mem deposit 17772300 77406",
            "mem deposit 17772320 77406 77402",
            "mem deposit 17772360 0 1000",
            "mem deposit 100000 123 456",
            "mem deposit 17772516 24",
            "mem deposit 17777572 1",
        ] {
            ok(&mut e, line);
        }
        let mut texts = Vec::new();
        for _ in 0..20 {
            if debug {
                for line in [
                    "disasm . 3",
                    "disasm",
                    "mmu show",
                    "mem peek kd:20000 2",
                    "mem peek sp+2 1",
                    "disasm r1 1",
                    "cpu show",
                ] {
                    texts.push(ok(&mut e, line).text);
                }
                for line in [
                    "mem peek k:177560",
                    "mem peek kd:40000",
                    "disasm 200000",
                    "mem peek p:17760000",
                ] {
                    assert!(!cmd(&mut e, line).ok, "{line}");
                }
            }
            if !cmd(&mut e, "cpu step").ok {
                break;
            }
        }
        let cpu = &e.m.machine.cpu;
        let state = (*cpu.pages(), cpu.page_status(), cpu.registers());
        (report(&mut e), state, texts)
    };
    let (plain, looked) = (run(false), run(true));
    assert_eq!((&plain.0, plain.1), (&looked.0, looked.1));
    // The page of the stack has the bit W only after the program wrote it.
    let all = looked.2.join("\n");
    for text in [
        ">001006  MOV @#20000,(SP)",
        "kernel-d:020000: 000123 000456",
        "S...",
        "kernel-d 0  000000-017777  00000000  write\n",
        "kernel-d 0  000000-017777  00000000  write  written\n",
        "MOV 4(R5),R0",
    ] {
        assert!(all.contains(text), "{text:?} is not in {all}");
    }
}

/// Gives commands that must work.
fn load(e: &mut Engine, lines: &[&str]) {
    for line in lines {
        let r = cmd(e, line);
        assert!(r.ok, "{line}: {}", r.text);
    }
}

/// Runs until the processor stops, and gives the reason.
fn run_to_stop(e: &mut Engine, line: &str) -> String {
    load(e, &[line]);
    serve(e);
    e.stopped.clone().unwrap_or_default()
}

/// A loop with a call of 1100 and a clock with the handler 700.
const LOOP: &[&str] = &[
    // MOV #600,SP; MOV #100,@#LKS; CLR R0; JSR PC,@#1100; INC R0; CMP R0,#5; BNE .-12; MOV R0,@#2000; WAIT; HALT
    "mem deposit 1000 12706 600 12737 100 177546",
    "mem deposit 1012 5000 4737 1100 5200 20027 5 1372 10037 2000 1 0",
    // INC @#2002; RTS PC
    "mem deposit 1100 5237 2002 207",
    // INC R4; RTI
    "mem deposit 700 5204 2",
    "mem deposit 100 700 340",
    "cpu start 1000",
    "cpu halt",
];

#[test]
fn stops() {
    stops_on(Choice::default());
}

#[test]
fn stops_in_the_pl() {
    if let Some(choice) = model() {
        stops_on(choice);
    }
}

fn stops_on(choice: Choice) {
    let mut e = engine_on(choice.clone(), None, None);
    load(&mut e, LOOP);
    let text = |e: &mut Engine, line: &str| cmd(e, line).text;
    let r = |e: &Engine, n: usize| e.m.machine.cpu.registers()[n];
    assert_eq!(
        text(&mut e, "break set 1100 count=3"),
        "breakpoint 1: before kernel-i:1100 if count=3"
    );
    assert_eq!(
        run_to_stop(&mut e, "cpu continue"),
        "breakpoint 1: kernel-i:1100"
    );
    assert_eq!((r(&e, 0), r(&e, 7)), (2, 0o1100));
    // It goes on from there, and does not stop at the same place again.
    let step = text(&mut e, "cpu step");
    assert!(step.starts_with("PC 001104"), "{step}");
    // The end of the function, and a call as one step.
    assert_eq!(
        run_to_stop(&mut e, "break set 1022 r0>=5"),
        "breakpoint 1: kernel-i:1100"
    );
    assert_eq!(
        run_to_stop(&mut e, "cpu continue"),
        "breakpoint 2: kernel-i:1022"
    );
    assert_eq!((r(&e, 0), r(&e, 7)), (5, 0o1022));
    load(&mut e, &["break clear", "cpu step 2"]);
    assert_eq!(r(&e, 7), 0o1030, "{:?}", e.stopped);
    // A write, with the place of the instruction. The value is there already.
    load(&mut e, &["watch set 2000"]);
    assert_eq!(
        run_to_stop(&mut e, "cpu continue"),
        "watchpoint 1: kernel-d:2000 written at kernel-i:1030"
    );
    assert_eq!(e.m.machine.bus.memory.peek(0o2000), Some(5));
    // The first instruction of a handler, after a WAIT.
    load(&mut e, &["watch clear 1", "break set 700"]);
    assert_eq!(
        run_to_stop(&mut e, "cpu continue"),
        "breakpoint 1: kernel-i:700"
    );
    assert_eq!((r(&e, 4), r(&e, 7), r(&e, 6)), (0, 0o700, 0o574));
    let show = text(&mut e, "break show");
    assert_eq!(show, "1: before kernel-i:700, 1 times\n");
    load(&mut e, &["break clear"]);
    assert_eq!(run_to_stop(&mut e, "cpu continue"), "HALT before 001040");
    assert_eq!((r(&e, 4), r(&e, 0)), (1, 5));
    for line in [
        "break set 1101",
        "break set 1100 r9=0",
        "break set 1100 r0=9",
        "break set 1100 r0",
        "break clear 7",
        "cpu stop-at 1",
        "break set 1100 r0=5,",
        "break set 1100 *r0=5",
        "break set 1100 &1100",
    ] {
        assert!(!cmd(&mut e, line).ok, "{line}");
    }
}

#[test]
fn calls_in_one_step() {
    calls_in_one_step_on(Choice::default());
}

#[test]
fn calls_in_one_step_in_the_pl() {
    if let Some(choice) = model() {
        calls_in_one_step_on(choice);
    }
}

fn calls_in_one_step_on(choice: Choice) {
    let mut e = engine_on(choice.clone(), None, None);
    load(&mut e, LOOP);
    load(&mut e, &["cpu step 3"]);
    let mut places = Vec::new();
    for _ in 0..4 {
        // CLR R0 is the step before.
        load(&mut e, &["cpu next"]);
        serve(&mut e);
        places.push(e.m.machine.cpu.registers()[7]);
    }
    assert_eq!(places, [0o1020, 0o1022, 0o1026, 0o1014]);
    let count = e.m.machine.time();
    assert_eq!(
        run_to_stop(&mut e, &format!("cpu stop-at {}", count + 7)),
        "the call returned"
    );
    assert_eq!(
        run_to_stop(&mut e, "cpu continue"),
        format!("{} instructions", count + 7)
    );
    assert_eq!(e.m.machine.time(), count + 7);
}

// All comparisons of a condition must be true, and the count has only the times at which the others are.
#[test]
fn conditions() {
    conditions_on(Choice::default());
}

#[test]
fn conditions_in_the_pl() {
    if let Some(choice) = model() {
        conditions_on(choice);
    }
}

fn conditions_on(choice: Choice) {
    for (condition, r0) in [
        ("r0>=1,count=2", 2),
        ("count=2,r0>=1", 2),
        ("r0>=1,r0!=1", 2),
        ("&ki:1100=1100,*kd:1102=2002,count=4", 3),
        ("*kd:2002>1", 2),
    ] {
        let mut e = engine_on(choice.clone(), None, None);
        load(&mut e, LOOP);
        load(
            &mut e,
            &[
                "break set 1100 &ki:1100=3100 --label never",
                &format!("break set 1100 {condition} --label \"the loop\""),
            ],
        );
        assert_eq!(
            run_to_stop(&mut e, "cpu continue"),
            "breakpoint 2: the loop"
        );
        assert_eq!(e.m.machine.cpu.registers()[0], r0, "{condition}");
        // The place of the first one is in another part of the memory.
        let stops = cmd(&mut e, "break show").result;
        assert_eq!(stops["stops"][0]["count"], 0);
    }
}

// The guest does the same with stops as without them: the time, the registers and the memory. Also if the machine stops
// between an interrupt and the first instruction of its handler, or the record has inputs at a stop.
#[test]
fn the_guest_does_not_see_a_stop() {
    the_guest_does_not_see_a_stop_on(Choice::default());
}

#[test]
fn the_guest_does_not_see_a_stop_in_the_pl() {
    if let Some(choice) = model() {
        the_guest_does_not_see_a_stop_on(choice);
    }
}

fn the_guest_does_not_see_a_stop_on(choice: Choice) {
    let dir = test_dir(&format!("stops-{:?}", choice.kind));
    let (record, plain) = (dir.join("a.jsonl"), dir.join("b.jsonl"));
    let end = |e: &mut Engine| {
        let cpu = &e.m.machine.cpu;
        let state = (cpu.registers(), cpu.ps(), e.m.machine.time());
        (state, e.m.machine.bus.memory.copy(), report(e))
    };
    let run = |record: &PathBuf, stops: bool| {
        let mut e = engine_on(choice.clone(), Some(record.clone()), None);
        load(&mut e, LOOP);
        if stops {
            load(
                &mut e,
                &[
                    "break set 700",
                    "break set 1100 count>2",
                    "watch set 2002",
                    "cpu continue",
                ],
            );
            let mut divided = 0;
            for _ in 0..100 {
                serve(&mut e);
                if e.stopped.as_deref().is_some_and(|s| s.starts_with("HALT")) {
                    break;
                }
                if e.m.debugger.stops.split {
                    // An input has no place in the record there.
                    assert!(!cmd(&mut e, "cty send x").ok);
                    load(&mut e, &["cpu step"]);
                    divided += 1;
                }
                load(&mut e, &["cpu continue"]);
            }
            assert_eq!(divided, 1);
        } else {
            load(&mut e, &["cpu continue"]);
            serve(&mut e);
        }
        end(&mut e)
    };
    let (stopped, straight) = (run(&record, true), run(&plain, false));
    assert_eq!(stopped.0, straight.0);
    // The time, and the hash of the state. The rest is how the core in the PL did it.
    assert_eq!(stopped.2[0], straight.2[0]);
    assert!(stopped.1 == straight.1, "the memory");
    let text = |p: &PathBuf| std::fs::read_to_string(p).unwrap();
    for (a, b) in text(&record).lines().zip(text(&plain).lines()) {
        assert_eq!(a, b);
    }
    assert_eq!(text(&record), text(&plain));
    // A replay can stop too.
    let mut e = engine_on(choice.clone(), None, Some(record));
    load(&mut e, &["break set 1100"]);
    serve(&mut e);
    for _ in 0..5 {
        assert_eq!(e.stopped.as_deref(), Some("breakpoint 1: kernel-i:1100"));
        load(&mut e, &["cpu continue"]);
        serve(&mut e);
    }
    assert!(end(&mut e).1 == straight.1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn stops_on_and_off() {
    stops_on_and_off_on(Choice::default());
}

#[test]
fn stops_on_and_off_in_the_pl() {
    if let Some(choice) = model() {
        stops_on_and_off_on(choice);
    }
}

fn stops_on_and_off_on(choice: Choice) {
    let mut e = engine_on(choice, None, None);
    let pl = matches!(e.m.machine, crate::processor::Processor::Pl(_));
    load(&mut e, LOOP);
    let r0 = |e: &Engine| e.m.machine.cpu.registers()[0];
    load(&mut e, &["break set 1100", "break once 1022 r0=2"]);
    assert_eq!(
        run_to_stop(&mut e, "cpu continue"),
        "breakpoint 1: kernel-i:1100"
    );
    // The first one is off, and comes back. The second one is there for one stop.
    load(&mut e, &["break off 1"]);
    assert_eq!(
        cmd(&mut e, "break show").text,
        "1: before kernel-i:1100, 1 times, off\n2: before kernel-i:1022 if r0=2, once, 0 times\n"
    );
    assert_eq!(
        run_to_stop(&mut e, "cpu continue"),
        "breakpoint 2: kernel-i:1022"
    );
    assert_eq!(r0(&e), 2);
    assert_eq!(
        cmd(&mut e, "break show").text,
        "1: before kernel-i:1100, 1 times, off\n"
    );
    load(&mut e, &["break on"]);
    assert_eq!(
        run_to_stop(&mut e, "cpu continue"),
        "breakpoint 1: kernel-i:1100"
    );
    assert_eq!(r0(&e), 2);
    // A watchpoint that is off does not stop, and other numbers are errors.
    load(&mut e, &["break clear", "watch set 2002", "watch off 1"]);
    for line in ["watch on 9", "break off 1"] {
        assert!(!cmd(&mut e, line).ok, "{line}");
    }
    assert_eq!(run_to_stop(&mut e, "cpu continue"), "HALT before 001040");
    // One that is off needs no place in the logic, and it stays off if there is none for it.
    load(&mut e, &["break set 1000", "break off", "break set 1002"]);
    load(
        &mut e,
        &["break set 1004", "break set 1006", "break set 1010"],
    );
    assert_eq!(cmd(&mut e, "break on").ok, !pl);
    let off = cmd(&mut e, "break show").text.matches(", off").count();
    assert_eq!(off, usize::from(pl));
}

// The registers as addresses of another mode, and an abort of the user mode.
#[test]
fn an_abort() {
    let mut e = engine(None, None);
    load(
        &mut e,
        &[
            // In the user mode: MOV #1000,R1; MOV (R1)+,-(R2) into page 1, which is only for reads.
            "mem deposit 100000 12701 1000 12142",
            "mem deposit 101000 4142",
            "mem deposit 250 700 340",
            "mem deposit 700 0",
            // RTI into the user mode, with the previous mode user
            "mem deposit 1000 12706 600 12746 170000 12746 0 12702 20010 2",
            "cpu start 1000",
            "cpu halt",
            "mem deposit 17772300 77406",
            "mem deposit 17772316 77406",
            "mem deposit 17772356 177600",
            "mem deposit 17777600 77406 77402",
            "mem deposit 17777640 1000 1000",
            "mem deposit 17772516 20",
            "mem deposit 17777572 1",
        ],
    );
    load(&mut e, &["watch set p:250 --read"]);
    assert_eq!(
        run_to_stop(&mut e, "cpu continue"),
        "watchpoint 1: phys:250 read at user-i:4"
    );
    let show = cmd(&mut e, "cpu show").text;
    let ps = "PS 030340  kernel, previous user, priority 7, set 0  CPU error 000000\nstopped (watchpoint 1";
    assert!(show.contains(ps), "{show}");
    let pages = cmd(&mut e, "mmu show");
    let abort = "abort: a write to a page only for reads, user-i 1, by the instruction at user-i:4, R1 +2, R2 -2\n";
    assert!(pages.text.contains(abort), "{}", pages.text);
    assert_eq!(pages.result["abort"]["instruction"], "000004");
    // The registers are those of the user: R1 is 1002 and R2 is 20006.
    for (line, start) in [
        ("mem peek u:r1 1", "user-d:001002: 000000"),
        ("mem peek ud:r2+2 1", "user-d:020010: "),
        ("mem peek r1 1", "kernel-d:001002: "),
        // The PC in the stack is behind the word of the instruction.
        ("mem peek p:sp 1", "phys:000574: 000006"),
        ("disasm ui:r1 1", "user-i:\n 001002  "),
    ] {
        let text = cmd(&mut e, line).text;
        assert!(text.starts_with(start), "{line}: {text}");
    }
    // The handler clears it.
    load(&mut e, &["mem deposit 17777572 1"]);
    assert!(!cmd(&mut e, "mmu show").text.contains("abort"));
}

#[test]
fn the_trace() {
    let mut e = engine(None, None);
    load(&mut e, LOOP);
    assert!(!cmd(&mut e, "trace show").ok);
    load(&mut e, &["trace on"]);
    assert_eq!(run_to_stop(&mut e, "cpu continue"), "HALT before 001040");
    // The bit Z is from the CMP. The interrupt comes in the WAIT.
    let text = "000004  kernel-i:1030     MOV R0,@#2000\n\
                000000  kernel-i:1034     WAIT\n\
                000340  kernel-i:700      INC R4\n\
                000340  kernel-i:702      RTI\n\
                000000  kernel-i:1036     HALT\n";
    assert_eq!(cmd(&mut e, "trace show 5").text, text);
    load(&mut e, &["trace off"]);
    assert!(!cmd(&mut e, "trace show").ok);
}

// The logic keeps the address of the next instruction, for one or two instructions, and has none that the PS did.
#[test]
fn the_trace_in_the_pl() {
    let Some(choice) = model() else {
        return;
    };
    let mut e = engine_on(choice, None, None);
    load(&mut e, LOOP);
    run_to_stop(&mut e, "cpu continue");
    let show = cmd(&mut e, "trace show 30").result;
    let last = show["instructions"].as_array().unwrap().iter();
    let last: Vec<&str> = last.map(|i| i["address"].as_str().unwrap()).collect();
    // The PS does the WAIT and what comes after it.
    assert_eq!(last.last(), Some(&"001034"), "{last:?}");
    // In the subroutine. The RTS at 1104 can end together with the instruction after it.
    assert!(last.contains(&"001100"), "{last:?}");
}

/// The stop at a word that a disk writes, and the processor there.
fn a_word_from_a_disk_on(choice: Choice, name: &str) -> (String, u64, [u16; 8]) {
    let dir = test_dir(name);
    let path = dir.join("rk.dsk");
    std::fs::write(&path, [0o247, 0o123].repeat(256)).unwrap();
    let mut e = engine_on(choice, None, None);
    let attach = format!("disk 0 attach {}", path.display());
    load(
        &mut e,
        &[
            &attach,
            // MOV #-1,@#RKWC; MOV #4000,@#RKBA; CLR @#RKDA; MOV #5,@#RKCS; INC R0; BR .-2
            "mem deposit 1000 12737 177777 177406 12737 4000 177410 5037 177412",
            "mem deposit 1020 12737 5 177404 5200 776",
            "cpu start 1000",
            "cpu halt",
            "watch set 4000",
        ],
    );
    let stop = run_to_stop(&mut e, "cpu continue");
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(e.m.machine.bus.memory.peek(0o4000), Some(0o051647));
    (stop, e.m.machine.time(), e.m.machine.cpu.registers())
}

/// The stop at the response of the UDA50, which comes before the instruction after the read of IP. As for each event of a
/// device, the stop is after that instruction.
fn a_response_on(choice: Choice) -> (String, u64, [u16; 8]) {
    let mut e = engine_on(choice, None, None);
    let mut lines: Vec<String> = [
        // Rings with one entry each at 2010, the response at 2104, the command ONLINE at 2204.
        "mem deposit 2010 2104 140000 2204 140000",
        "mem deposit 2200 74 0 0 0 0 0 11",
        "mem deposit 1000 5037 172150",
    ]
    .map(String::from)
    .into();
    // BIT #step,@#SA; BEQ .-6; MOV #word,@#SA
    for (n, word) in ["100000", "2010", "0", "1"].into_iter().enumerate() {
        let at = 0o1004 + 14 * n;
        lines.push(format!(
            "mem deposit {at:o} 32737 {:o} 172152 1774 12737 {word} 172152",
            0o4000 << n
        ));
    }
    // The port cleared the rings: MOV #word,@#address. Then TST @#IP; INC R0; BR .-2
    for line in [
        "mem deposit 1074 12737 2104 2010 12737 2204 2014 12737 140000 2012 12737 140000 2016",
        "mem deposit 1124 5737 172150 5200 776",
        "cpu start 1000",
        "cpu halt",
        // The opcode and the status of the response.
        "watch set 2114",
    ] {
        lines.push(line.into());
    }
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    load(&mut e, &lines);
    let stop = run_to_stop(&mut e, "cpu continue");
    assert_eq!(e.m.machine.bus.memory.peek(0o2114), Some(0o211));
    (stop, e.m.machine.time(), e.m.machine.cpu.registers())
}

#[test]
fn a_word_from_a_disk() {
    let soft = a_response_on(Choice::default());
    assert_eq!(soft.0, "watchpoint 1: kernel-d:2114 written by a device");
    assert_eq!(soft.2[7], 0o1132, "one instruction after the read of IP");
    if let Some(choice) = model() {
        assert_eq!(a_response_on(choice), soft);
    }
    let soft = a_word_from_a_disk_on(Choice::default(), "word-soft");
    assert_eq!(soft.0, "watchpoint 1: kernel-d:4000 written by a device");
    if let Some(choice) = model() {
        assert_eq!(a_word_from_a_disk_on(choice, "word-pl"), soft);
    }
}

// `cpu step` shows the PC after the last instruction, which is in the core at first.
#[test]
fn steps_in_the_pl() {
    let Some(choice) = model() else {
        return;
    };
    let (mut pl, mut soft) = (engine_on(choice, None, None), engine(None, None));
    for e in [&mut pl, &mut soft] {
        load(e, LOOP);
    }
    for _ in 0..12 {
        let text = cmd(&mut soft, "cpu step").text;
        assert_eq!(cmd(&mut pl, "cpu step").text, text);
    }
}
