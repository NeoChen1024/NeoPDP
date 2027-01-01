//! `kdb` with the machine, over the control socket.

use std::path::Path;

use engine::control::{self, Client};
use kdb::Kdb;

use super::*;

/// An executable file with two functions and a word of data.
/// JSR R5,csv
const CSV_CALL: u16 = 0o4567;

fn program_file() -> Vec<u8> {
    let names = [
        ("_main", 0o42u16, 0o1000u16),
        ("_add", 0o42, 0o1040),
        ("_sum", 0o43, 0o2000),
    ];
    let mut words = vec![0o407, 0o1100, 0, 0, 24, 0, 0, 1];
    // The function `add` calls csv.
    words.extend((0..0o440).map(|n| if 2 * n == 0o1040 { CSV_CALL } else { 0 }));
    let mut strings = vec![0; 4];
    for (name, kind, value) in names {
        words.extend([0, strings.len() as u16, kind, value]);
        strings.extend(name.bytes().chain([0]));
    }
    let words = words.iter().flat_map(|w: &u16| w.to_le_bytes());
    words.chain(strings).collect()
}

/// Runs `f` with the debugger of a machine that has these inputs.
fn debug(name: &str, choice: Choice, lines: &[&str], f: impl FnOnce(&mut Kdb, &Path)) {
    let dir = test_dir(&format!("{name}-{:?}", choice.kind));
    std::fs::write(dir.join("program"), program_file()).unwrap();
    let socket = dir.join("sock");
    let (tx, rx) = engine::requests();
    control::listen::<Kb11>(&socket, tx).unwrap();
    let machine = std::thread::spawn(move || engine_on(choice, None, None).serve(&rx));
    let mut kdb = Kdb::connect(&socket, None).unwrap();
    for line in lines {
        text(&mut kdb, line);
    }
    f(&mut kdb, &dir);
    text(&mut kdb, "emu quit");
    machine.join().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The answer of a command that must work.
fn text(kdb: &mut Kdb, line: &str) -> String {
    let text = kdb.command(line);
    text.unwrap_or_else(|e| panic!("{line}: {e}"))
}

/// Starts the program from `main`, and gives why it stopped.
fn start(kdb: &mut Kdb) -> String {
    text(kdb, "cpu start 1000");
    let state = text(kdb, "cpu wait");
    let (_, why) = state.split_once("stopped (").expect("it stopped");
    why.split_once(')').expect("the end of the reason").0.into()
}

fn first_line(kdb: &mut Kdb, line: &str) -> String {
    let text = text(kdb, line);
    text.lines().next().unwrap_or_default().into()
}

/// main: MOV #1500,SP; JSR PC,@#1040; HALT
const MAIN: &str = "mem deposit 1000 12706 1500 4737 1040 0";
/// add: JSR R5,csv; INC @#2000; MOV R5,SP; MOV (SP)+,R5; RTS PC
const ADD: &str = "mem deposit 1040 4567 14 5237 2000 10506 12605 207";
/// csv: MOV R5,R1; MOV SP,R5; CLR -(SP); MOV R4,-(SP); MOV R3,-(SP); MOV R2,-(SP); JSR PC,(R1)
const CSV: &str = "mem deposit 1060 10501 10605 5046 10446 10346 10246 4711";

#[test]
fn names() {
    let lines = [
        // main: MOV #1500,SP; MOV SP,R5; MOV @#2000,(SP); JSR PC,@#1040; MOV R0,@#2000; HALT
        "mem deposit 1000 12706 1500 10605 13716 2000 4737 1040 10037 2000 0",
        // add: MOV R5,-(SP); MOV SP,R5; MOV 4(R5),R0; INC R0; MOV (SP)+,R5; RTS PC
        "mem deposit 1040 10546 10605 16500 4 5200 12605 207",
        "mem deposit 2000 123",
    ];
    debug("names", Choice::default(), &lines, |kdb, dir| {
        assert_eq!(
            kdb.command("disasm add 1").unwrap_err(),
            "\"add\": no names are here: `sym load`"
        );
        let load = format!("sym load {}", dir.join("program").display());
        assert_eq!(text(kdb, &load), "3 names for the kernel mode");
        assert_eq!(text(kdb, "sym show"), "kernel  program, 3 names\n");
        assert_eq!(start(kdb), "HALT before 001024");
        let sum = text(kdb, "x sum 1");
        let sum: Vec<_> = sum.split_whitespace().collect();
        assert_eq!(sum, ["kernel-d:002000:", "000124", "T.", "_sum"]);
        assert_eq!(
            text(kdb, "d add+4 2"),
            "kernel-i:\n 001044  _add+4                   MOV 4(R5),R0\n 001050  _add+10                  INC R0\n"
        );
        // The emulator gets numbers, and it has the names only for its messages.
        assert_eq!(
            text(kdb, "b add+0 *sum>1,r5!=0"),
            "breakpoint 1: before _add if *sum>1,r5!=0"
        );
        assert_eq!(
            text(kdb, "break show"),
            "1: before _add if *sum>1,r5!=0, 0 times\n"
        );
        assert_eq!(start(kdb), "breakpoint 1: _add if *sum>1,r5!=0");
        let calls = text(kdb, "bt");
        assert!(
            calls.starts_with("#0  001040  _add(124)\n#1  001016  _main+16()"),
            "{calls}"
        );
        // The breakpoint has its name also for another debugger.
        let mut other = Kdb::connect(&dir.join("sock"), None).unwrap();
        assert!(text(&mut other, "break show").contains("before _add if"));
        text(kdb, "break clear");
        text(kdb, "w sum");
        assert_eq!(
            text(kdb, "c"),
            "watchpoint 1: _sum written at _main+16\n_main+22\n001022  HALT"
        );
        for line in [
            "disasm nobody",
            "x k:177560",
            "b add r5",
            "b add *nobody=1",
            "cpu stop",
            "nothing",
        ] {
            assert!(kdb.command(line).is_err(), "{line}");
        }
        assert_eq!(text(kdb, "mem examine 2000"), "00002000: 000125");
        assert_eq!(kdb.typed("cpu f").unwrap(), "cpu finish");
        assert_eq!(kdb.typed("disk 0 detach").unwrap(), "disk 0 detach");
        assert_eq!(kdb.typed("emu cpu s").unwrap(), "emu cpu s");
    });
}

// The machine waits for a client that holds it, and goes on at the end of its connection. Another client can wait for a stop.
#[test]
fn a_client_holds_the_machine() {
    // INC R0; BR .-2
    let lines = ["mem deposit 1000 5200 776", "cpu start 1000"];
    debug("hold", Choice::default(), &lines, |_, dir| {
        let connect = || Client::connect(&dir.join("sock")).unwrap();
        let state = |c: &mut Client| {
            let r = c.send("cpu show").unwrap()["result"].clone();
            assert_eq!(r["running"], true);
            (r["instructions"].as_u64().unwrap(), r["registers"].clone())
        };
        let (mut a, mut b) = (connect(), connect());
        let goes_on = |c: &mut Client| {
            let before = state(c).0;
            let end = Instant::now() + Duration::from_secs(20);
            while state(c).0 == before {
                assert!(Instant::now() < end, "the machine does not go on");
            }
        };
        goes_on(&mut a);
        for release in [true, false] {
            // Twice is as once.
            for _ in 0..2 {
                assert_eq!(a.send("cpu hold").unwrap()["ok"], true);
            }
            let held = state(&mut a);
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(state(&mut a), held);
            assert_eq!(state(&mut b), held, "for all clients");
            // It would wait for itself.
            assert_eq!(a.send("cpu wait").unwrap()["ok"], false);
            if release {
                a.send("cpu release").unwrap();
            } else {
                a = connect();
            }
            goes_on(&mut b);
        }
        let mut c = connect();
        let wait = std::thread::spawn(move || c.send("cpu wait").unwrap());
        std::thread::sleep(Duration::from_millis(100));
        assert!(!wait.is_finished());
        b.send("cpu halt").unwrap();
        let reply = wait.join().unwrap();
        assert_eq!(reply["result"]["stopped"], "halted by the operator");
        // The machine is at a stop already.
        assert_eq!(b.send("cpu wait").unwrap()["result"]["running"], false);
    });
}

// A breakpoint on a function of C is behind its call of csv, which returns with more on the stack.
#[test]
fn a_function_of_c() {
    a_function_of_c_on(Choice::default());
}

#[test]
fn a_function_of_c_in_the_pl() {
    if let Some(choice) = model() {
        a_function_of_c_on(choice);
    }
}

fn a_function_of_c_on(choice: Choice) {
    let lines = [MAIN, ADD, CSV];
    debug("function", choice, &lines, |kdb, dir| {
        let load = format!("sym load {}", dir.join("program").display());
        text(kdb, &load);
        // The file has the code of the function: the program can be out of the memory now.
        assert_eq!(text(kdb, "b add"), "breakpoint 1: before _add+4");
        assert_eq!(text(kdb, "b add+0"), "breakpoint 2: before _add");
        assert_eq!(start(kdb), "breakpoint 2: _add");
        text(kdb, "break clear 1");
        // The call of csv.
        assert_eq!(first_line(kdb, "ni"), "_add+4");
        assert_eq!(
            text(kdb, "bt"),
            // `main` gives SP a new value, so the depth of its stack is not known.
            "#0  001044  _add+4()\n#1  001010  _main+10()\n    the calls before this one are not known\n"
        );
        assert_eq!(text(kdb, "f"), "_main+10\n001010  HALT\nR0 000000");
        // The emulator alone does the same, without a name.
        assert_eq!(start(kdb), "breakpoint 2: _add");
        text(kdb, "emu cpu next");
        assert!(text(kdb, "cpu wait").contains("the call returned"));
        assert_eq!(first_line(kdb, "si"), "_add+10");
        // The ends of the steps are not there any more.
        assert_eq!(text(kdb, "break show"), "2: before _add, 2 times\n");
        // add: MOV R2,-(SP); MOV R3,-(SP); CMP (SP)+,(SP)+; RTS PC, without a frame
        for line in [
            "mem deposit 1040 10246 10346 22626 207",
            "break clear",
            "b 1044",
        ] {
            text(kdb, line);
        }
        assert_eq!(start(kdb), "breakpoint 1: _add+4");
        assert_eq!(first_line(kdb, "f"), "_main+10");
        // The address of the return of `main` is not known.
        assert!(kdb.command("f").is_err());
        // Another stop comes before the end of the call.
        text(kdb, "tb main+4");
        assert_eq!(start(kdb), "breakpoint 2: _main+4");
        assert_eq!(first_line(kdb, "ni"), "breakpoint 1: _add+4");
        assert_eq!(text(kdb, "break show"), "1: before _add+4, 2 times\n");
    });
}

// The lines of the source from the file of `kb11cc -g`: in the calls, in the instructions, as the place of a breakpoint, and in
// the steps.
#[test]
fn lines_of_the_source() {
    lines_of_the_source_on(Choice::default());
}

#[test]
fn lines_of_the_source_in_the_pl() {
    if let Some(choice) = model() {
        lines_of_the_source_on(choice);
    }
}

fn lines_of_the_source_on(choice: Choice) {
    // The sizes and the sum of the text. Then `main` in the lines 3, 4 and 5 of a.c, and `add` from the line 10 on.
    let mut table = b"kdbg".to_vec();
    let lines = b"\0\0\0\x02\x16\x28\x28\x02\x0a\0\x03a.c\0\x01\x20\0\x0a\0\x02\x30\0\0";
    let words = [1, 0o1100, 0, 0, 0, CSV_CALL];
    table.extend(words.iter().flat_map(|w: &u16| w.to_le_bytes()));
    table.extend(b"klin\0\0");
    table.extend((lines.len() as u16).to_le_bytes());
    table.extend(lines);
    let inputs = [MAIN, ADD, CSV];
    debug("lines", choice, &inputs, |kdb, dir| {
        let source = dir.join("src");
        std::fs::create_dir(&source).unwrap();
        let program = "1\n2\nmain()\n\tadd();\n}\n6\n7\n8\n9\nadd() {}\n";
        std::fs::write(source.join("a.c"), program).unwrap();
        std::fs::write(dir.join("program.kdbg"), &table).unwrap();
        let load = format!("sym load {}", dir.join("program").display());
        assert_eq!(text(kdb, &load), "3 names for the kernel mode, 4 lines");
        assert!(kdb.command("list add").is_err());
        text(kdb, &format!("source {}", source.display()));
        assert_eq!(
            text(kdb, "list add"),
            "a.c\n5\t}\n6\t6\n7\t7\n8\t8\n9\t9\n10\tadd() {}\n"
        );
        // The first line with code from 6 on, behind the call of csv.
        text(kdb, "b a.c:6");
        assert_eq!(start(kdb), "breakpoint 1: _add+4");
        let calls = text(kdb, "bt");
        let calls: Vec<_> = calls.lines().take(2).collect();
        assert_eq!(
            calls,
            [
                "#0  001044  _add+4()  a.c:10",
                "#1  001010  _main+10()  a.c:4"
            ]
        );
        let code = text(kdb, "disasm main 3");
        let heads: Vec<_> = code.lines().filter(|l| l.ends_with(':')).collect();
        assert_eq!(heads, ["kernel-i:", "a.c:3:", "a.c:4:", "a.c:5:"], "{code}");
        for line in ["break set a.c:11", "break set b.c:3"] {
            assert!(kdb.command(line).is_err(), "{line}");
        }
        assert_eq!(text(kdb, "f"), "_main+10  a.c:5\n5\t}\nR0 000000");
        // From the line 3 on: into `add`, and over it.
        text(kdb, "break clear");
        for into in [true, false] {
            text(kdb, "tb main");
            assert!(start(kdb).ends_with(": _main"));
            assert_eq!(text(kdb, "s"), "_main+4  a.c:4\n4\t\tadd();");
            if into {
                assert_eq!(text(kdb, "s"), "_add+4  a.c:10\n10\tadd() {}");
            }
            assert_eq!(text(kdb, "n"), "_main+10  a.c:5\n5\t}");
        }
        assert!(first_line(kdb, "n").starts_with("HALT"));
        // The file of another program: the names stay without lines.
        let mut other = table.clone();
        other[14] ^= 1;
        std::fs::write(dir.join("program.kdbg"), &other).unwrap();
        let reply = text(kdb, &load);
        assert!(reply.contains("belongs to another program"), "{reply}");
        assert!(kdb.command("break set a.c:3").is_err());
    });
}

// The types from the file of `kb11cc -g`: the names of the arguments, the variables, and expressions of C.
#[test]
fn types_of_c() {
    types_of_c_on(Choice::default());
}

#[test]
fn types_of_c_in_the_pl() {
    if let Some(choice) = model() {
        types_of_c_on(choice);
    }
}

const TYPES: &str = "\
fmain i
fadd i
a0 n i
a2 at *Snode
l-16 local l
l-18 text *c
e
vsum Snode
s14 1:1 node
m0 next *Snode
m2 key i
m4:3:4 bits I
m6 un <
m0 all l
m0 half {
m0 High c
m1 Low C
m2 name [2;c
}
}
m10 weight f
";

fn types_of_c_on(choice: Choice) {
    let mut table = b"kdbg".to_vec();
    let words = [1, 0o1100, 0, 0, 0, CSV_CALL];
    table.extend(words.iter().flat_map(|w: &u16| w.to_le_bytes()));
    // An object without lines
    table.extend(b"klin\0\0\x04\0\0\0\0\0");
    let lines = 16..table.len();
    table.extend(b"klty\0\0");
    table.extend((TYPES.len() as u16).to_le_bytes());
    table.extend(TYPES.bytes());
    let inputs = [
        // main: MOV #1500,SP; MOV #2000,-(SP); MOV #7,-(SP); JSR PC,@#1040; HALT
        "mem deposit 1000 12706 1500 12746 2000 12746 7 4737 1040 0",
        ADD,
        CSV,
        // next, key, the word with the field, "\376\1ok", and 1.5
        "mem deposit 2000 2000 177773 70 776 65557 40300 0",
        // Two variables of `add`, below the registers that csv saves: R5 is 1470.
        "mem deposit 1446 2020 1 2",
        "mem deposit 2020 64550 0",
    ];
    debug("types", choice, &inputs, |kdb, dir| {
        std::fs::write(dir.join("program.kdbg"), &table).unwrap();
        text(kdb, &format!("sym load {}", dir.join("program").display()));
        text(kdb, "b add");
        assert_eq!(start(kdb), "breakpoint 1: _add+4");
        assert_eq!(
            first_line(kdb, "bt"),
            "#0  001044  _add+4(n=7, at=02000 <_sum>)"
        );
        for (line, value) in [
            ("p n", "7"),
            ("p/o n", "07"),
            ("p/x n + 9", "0x10"),
            ("p at", "02000 <_sum>"),
            ("print at->key", "-5"),
            ("p at.next->next->key * 2", "-10"),
            ("p/x sum.key", "0xfffb"),
            ("p sum.bits", "07"),
            // Members of a structure without a name, as with the macros of the kernel
            ("p sum.High", "-2 '\\376'"),
            ("p sum.Low", "01"),
            ("p sum.name", "\"ok\""),
            ("p sum.name[1] == 'k'", "1"),
            ("p sum.weight", "1.5"),
            ("p &sum.weight", "02012 <_sum+12>"),
            ("p &sum + 1 - &sum", "1"),
            ("p &sum + 1", "02016 <_sum+16>"),
            ("p (int)&sum + 1", "1025"),
            ("p *(int *)02002", "-5"),
            // R1 is 1044, where the instruction INC @#2000 is.
            ("p ((struct node *)r1)->key", "1024"),
            ("p sum.all >> 16 | 1 << 2", "510"),
            ("p -7 / 2 + ~0 - !5", "-4"),
            ("p n - -n", "14"),
        ] {
            assert_eq!(text(kdb, line), value, "{line}");
        }
        assert_eq!(
            text(kdb, "p *at"),
            "{\n  next = 02000 <_sum>\n  key = -5\n  bits = 07\n  un = {\n    all = 33450863\n    half = {\n      High = -2 '\\376'\n      \
             Low = 01\n      name = \"ok\"\n    }\n  }\n  weight = 1.5\n}"
        );
        assert_eq!(
            text(kdb, "p"),
            "n = 7\nat = 02000 <_sum>\nlocal = 65538\ntext = 02020 \"hi\"\n"
        );
        for line in [
            "p nobody",
            "p n && at",
            "p n||n",
            "p --n",
            "p n--n",
            "p n = 1",
            "p at->nobody",
            "p n->key",
            "p sum + 1",
            "p (",
            "p 1 2",
            "p 1 / 0",
            "p 09",
            "p/z 1",
            "p &7",
            "ps",
            "buf",
            "bt 1",
            "frame 9",
        ] {
            assert!(kdb.command(line).is_err(), "{line}");
        }
        // The names are those of another call.
        assert_eq!(text(kdb, "frame 1"), "#1  _main+20");
        assert!(kdb.command("p n").is_err());
        assert_eq!(text(kdb, "p sum.key"), "-5");
        text(kdb, "frame 0");
        assert_eq!(text(kdb, "p n"), "7");
        // After an instruction, `print` is about the function with the PC again.
        text(kdb, "frame 1");
        text(kdb, "si");
        assert_eq!(text(kdb, "p n"), "7");
        // `kb11cc -lto` puts the first argument of `add` into R0: the lines of `main`, its file, and the number for `add`.
        let codes =
            b"\0\0\0\0\x01\0\x02\x01\0\x02\x20\x02\x03a.c\0\x05\x01\x20\x02\x03\0\x02\x40\x02\0\0";
        let mut part = b"klin\0\0".to_vec();
        part.extend((codes.len() as u16).to_le_bytes());
        part.extend(codes);
        table.splice(lines, part);
        std::fs::write(dir.join("program.kdbg"), &table).unwrap();
        text(kdb, &format!("sym load {}", dir.join("program").display()));
        assert_eq!(
            first_line(kdb, "bt"),
            "#0  001050  _add+10(n=?, at=07)  a.c:3"
        );
        let refused = kdb.command("p n").unwrap_err();
        assert!(refused.contains("came in a register"), "{refused}");
        // Only the first instruction of the function still has it there. main: MOV #1500,SP; MOV #5,R0; JSR PC,@#1040; HALT
        text(kdb, "mem deposit 1000 12706 1500 12700 5 4737 1040 0");
        text(kdb, "break clear");
        text(kdb, "b 1040");
        assert_eq!(start(kdb), "breakpoint 1: _add");
        assert_eq!(text(kdb, "p n"), "5");
    });
}

// An interrupt in a step runs to its end, so the step stays in the program.
#[test]
fn an_interrupt_in_a_step() {
    an_interrupt_in_a_step_on(Choice::default());
}

#[test]
fn an_interrupt_in_a_step_in_the_pl() {
    if let Some(choice) = model() {
        an_interrupt_in_a_step_on(choice);
    }
}

fn an_interrupt_in_a_step_on(choice: Choice) {
    let lines = [
        // main: MOV #1500,SP; MOV #100,@#LKS; INC R0; ADD R0,R1; BR .-4
        "mem deposit 1000 12706 1500 12737 100 177546 5200 60001 775",
        // The handler of the clock is `add`: INC R4; RTI
        "mem deposit 1040 5204 2",
        "mem deposit 100 1040 340",
    ];
    debug("interrupt", choice, &lines, |kdb, dir| {
        text(kdb, &format!("sym load {}", dir.join("program").display()));
        text(kdb, "b add+0");
        assert_eq!(start(kdb), "breakpoint 1: _add");
        let state = |kdb: &mut Kdb| {
            let state = text(kdb, "r");
            let number = |before: &str, base| {
                let rest = state.split_once(before).unwrap().1;
                let digits = rest.split(' ').next().unwrap();
                u64::from_str_radix(digits, base).unwrap()
            };
            (number(") at ", 10), number("R4 ", 8))
        };
        let first = state(kdb).0;
        text(kdb, "c");
        let second = state(kdb).0;
        text(kdb, "break clear");
        text(kdb, &format!("cpu stop-at {}", 2 * second - first - 5));
        text(kdb, "c");
        let ticks = state(kdb).1;
        for _ in 0..12 {
            let place = first_line(kdb, "ni");
            assert!(place.starts_with("_main+"), "{place}");
        }
        assert_eq!(state(kdb).1, ticks + 1);
        assert_eq!(text(kdb, "break show"), "no breakpoints");
    });
}
