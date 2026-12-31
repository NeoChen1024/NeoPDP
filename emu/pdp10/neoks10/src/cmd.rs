//! The commands of the operator console: those that only the KS10 has, and the table of all
//! (`engine::command`; docs/pdp10/emulator.md, "Operator console").

use engine::Kind;
use engine::command::{self, Args, Spec, Table, Tok::*, Unit, octal};

pub type Command = engine::Command<Cmd>;

const CHECKPOINT_FILES: &[&str] = &["ckpt"];
const MICROCODE_FILES: &[&str] = &["ram", "mcr", "uld"];

/// An address space of `mem` and `cpu start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Space {
    Phys,
    Exec,
    User,
}

/// The space with the number `n` in `TABLE.spaces`.
fn space(n: usize) -> Space {
    [Space::Phys, Space::Exec, Space::User][n]
}

/// The commands that only the KS10 has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Start(Space, u32),
    StopAt(u64),
    BreakSet(Space, u32),
    BreakClear,
    WatchSet {
        space: Space,
        addr: u32,
        read: bool,
        write: bool,
    },
    WatchClear,
    Boot {
        kind: Kind,
        unit: usize,
        diag: bool,
        keep_microcode: bool,
    },
    MicrocodeLoad(String),
    MicrocodeVerify(String),
    MicrocodeShow,
    Examine(Space, u32, u32),
    Deposit(Space, u32, Vec<u64>),
    /// Data bits and check bits to complement.
    Inject {
        space: Space,
        addr: u32,
        data: u64,
        check: u8,
    },
    CheckpointSave(String),
    ChaosShow,
    ImpShow,
}

fn own(c: Cmd) -> Result<Command, String> {
    Ok(Command::Machine(c))
}

fn boot(kind: Kind, a: &Args) -> Result<Command, String> {
    own(Cmd::Boot {
        kind,
        unit: a.unit(),
        diag: a.flag("--diag"),
        keep_microcode: a.flag("--keep-microcode"),
    })
}

fn watch(a: &Args) -> Result<Command, String> {
    let (r, w) = (a.flag("--read"), a.flag("--write"));
    own(Cmd::WatchSet {
        space: space(a.addr().0),
        addr: a.addr().1,
        read: r || !w,
        write: w || !r,
    })
}

fn examine(a: &Args) -> Result<Command, String> {
    let (s, first, last) = a.range()?;
    own(Cmd::Examine(space(s), first, last))
}

fn inject(a: &Args) -> Result<Command, String> {
    let mut w = a.words();
    let (data, check) = (w.next().unwrap_or(0), w.next().unwrap_or(0));
    if check > 0o177 {
        return Err(format!("check bits {check:o}: 0 to 177 expected"));
    }
    own(Cmd::Inject {
        space: space(a.addr().0),
        addr: a.addr().1,
        data,
        check: check as u8,
    })
}

/// A 36-bit word: octal, or `LH,,RH`.
fn word(s: &str) -> Option<u64> {
    match s.split_once(",,") {
        Some((l, r)) => Some((octal(l, 0o777777)? << 18) | octal(r, 0o777777)?),
        None => octal(s, 0o777777_777777),
    }
}

pub static TABLE: Table<Cmd> = Table {
    commands: &[
        Spec::HELP,
        Spec::CTY,
        Spec {
            help: "Send the lamps of the front panel from now on (control socket, for neoks10-panel)",
            ..Spec::PANEL
        },
        Spec::QUIT,
        Spec::CPU_SHOW,
        Spec {
            help: "Stop the processor (8080 HA)",
            ..Spec::CPU_HALT
        },
        Spec {
            help: "Continue the processor (8080 CO)",
            ..Spec::CPU_CONTINUE
        },
        Spec {
            help: "Do N instructions (8080 SI)",
            ..Spec::CPU_STEP
        },
        Spec {
            toks: &[Lit("cpu"), Lit("start"), Addr],
            help: "Start at an address (8080 ST)",
            halted: true,
            input: true,
            make: |a| own(Cmd::Start(space(a.addr().0), a.addr().1)),
        },
        Spec {
            toks: &[Lit("cpu"), Lit("stop-at"), Count],
            help: "Stop before the instruction with count N (the instructions done)",
            halted: false,
            input: false,
            make: |a| own(Cmd::StopAt(a.count().unwrap_or(0))),
        },
        Spec {
            toks: &[Lit("break"), Lit("set"), Addr],
            help: "Stop before an instruction: phys: (the default) at its fetch, exec: or user: at its PC",
            halted: false,
            input: false,
            make: |a| own(Cmd::BreakSet(space(a.addr().0), a.addr().1)),
        },
        Spec {
            toks: &[Lit("break"), Lit("clear")],
            help: "Remove the breakpoint",
            halted: false,
            input: false,
            make: |_| own(Cmd::BreakClear),
        },
        Spec {
            toks: &[
                Lit("watch"),
                Lit("set"),
                Addr,
                Flag("--read"),
                Flag("--write"),
            ],
            help: "Stop after an instruction that reads or writes a physical address, or a device write that changes it (both kinds without a flag)",
            halted: false,
            input: false,
            make: watch,
        },
        Spec {
            toks: &[Lit("watch"), Lit("clear")],
            help: "Remove the watch address",
            halted: false,
            input: false,
            make: |_| own(Cmd::WatchClear),
        },
        Spec {
            toks: &[
                Lit("boot"),
                Lit("disk"),
                OptUnit(Unit::Disk),
                Flag("--diag"),
                Flag("--keep-microcode"),
            ],
            help: "Boot from a disk unit: the microcode, then the monitor pre-boot (8080 BT); --diag the diagnostic pre-boot (BT 1); --keep-microcode keeps the control RAM (LB)",
            halted: false,
            input: true,
            make: |a| boot(Kind::Disk, a),
        },
        Spec {
            toks: &[
                Lit("boot"),
                Lit("tape"),
                OptUnit(Unit::Tape),
                Flag("--keep-microcode"),
            ],
            help: "Boot from a tape transport: the microcode of the first file, then the pre-boot of the second (8080 MT); --keep-microcode keeps the control RAM (MB)",
            halted: false,
            input: true,
            make: |a| boot(Kind::Tape, a),
        },
        Spec {
            toks: &[Lit("microcode"), Lit("load"), File(MICROCODE_FILES)],
            help: "Load the control RAM from a RAM file, a MICRO listing or a MICRO load file (.ULD), then start the microcode (8080 LC, DC, SM); --cpu uop only",
            halted: true,
            input: true,
            make: |a| own(Cmd::MicrocodeLoad(a.path())),
        },
        Spec {
            toks: &[Lit("microcode"), Lit("verify"), File(MICROCODE_FILES)],
            help: "Compare the control RAM with a RAM file, a MICRO listing or a MICRO load file",
            halted: false,
            input: false,
            make: |a| own(Cmd::MicrocodeVerify(a.path())),
        },
        Spec {
            toks: &[Lit("microcode"), Lit("show")],
            help: "Show where the control RAM came from, and its SHA-256",
            halted: false,
            input: false,
            make: |_| own(Cmd::MicrocodeShow),
        },
        Spec::DISK_ATTACH,
        Spec::DISK_DETACH,
        Spec::TAPE_MOUNT,
        Spec::TAPE_UNMOUNT,
        Spec {
            toks: &[Lit("mem"), Lit("examine"), Range],
            help: "Show memory words (8080 EM)",
            halted: false,
            input: false,
            make: examine,
        },
        Spec {
            toks: &[Lit("mem"), Lit("deposit"), Addr, Words],
            help: "Write memory words (8080 DM)",
            halted: true,
            input: true,
            make: |a| {
                own(Cmd::Deposit(
                    space(a.addr().0),
                    a.addr().1,
                    a.words().collect(),
                ))
            },
        },
        Spec {
            toks: &[Lit("mem"), Lit("inject"), Addr, Word, Word],
            help: "Complement bits of a stored word: data bits, check bits (0 to 177: CP C40 C20 C10 C4 C2 C1)",
            halted: true,
            input: true,
            make: inject,
        },
        Spec::CTY_SEND,
        Spec::SEND,
        Spec::CTY_READ,
        Spec::EXPECT,
        Spec::SHOW_DEVICES,
        Spec::RECORD_MARK,
        Spec {
            toks: &[Lit("checkpoint"), Lit("save"), File(CHECKPOINT_FILES)],
            help: "Write the state of the machine and copies of its images (FILE.disk0, ...); the guest goes on",
            halted: false,
            input: false,
            make: |a| own(Cmd::CheckpointSave(a.path())),
        },
        Spec::SCRIPT_RUN,
        Spec::SCRIPT_STOP,
        Spec::SCRIPT_SHOW,
        Spec {
            toks: &[Lit("chaos"), Lit("show")],
            help: "Show the Chaosnet interface: address, hosts, messages",
            halted: false,
            input: false,
            make: |_| own(Cmd::ChaosShow),
        },
        Spec {
            toks: &[Lit("imp"), Lit("show")],
            help: "Show the IMP: the address of ITS, forwards, datagrams",
            halted: false,
            input: false,
            make: |_| own(Cmd::ImpShow),
        },
        Spec::DZ_SHOW,
        Spec::DZ_LISTEN,
        Spec::DZ_CLOSE,
        Spec::DZ_DISCONNECT,
    ],
    nouns: &[
        ("boot", "Boot from a disk or a tape"),
        ("break", "The breakpoint: set, clear"),
        ("chaos", "The Chaosnet interface CH11"),
        ("checkpoint", "Save the state of the machine"),
        (
            "cpu",
            "The processor: show, halt, continue, step, start, stop-at",
        ),
        ("cty", "The console terminal"),
        ("panel", "The front panel"),
        ("disk", "The RP06 disk units"),
        ("dz", "The DZ11 lines: Telnet listeners and connections"),
        ("expect", "Wait for text in the CTY output"),
        ("help", "List the commands"),
        ("imp", "The IMP interface: TCP/IP of ITS"),
        ("mem", "The memory: examine, deposit, inject an error"),
        ("microcode", "The control RAM: load, verify, show"),
        ("quit", "End the program"),
        ("record", "The record file"),
        ("script", "Run a script file while the machine runs"),
        ("send", "Type text on the CTY"),
        ("show", "Show the devices"),
        ("tape", "The TU45 tape transports"),
        ("watch", "The watch address: set, clear"),
    ],

    short: &[
        command::SHOW,
        command::STEP,
        command::CONTINUE,
        ("b", "break set"),
        ("w", "watch set"),
        ("x", "mem examine"),
    ],
    spaces: &[
        command::Space {
            name: "phys",
            help: "Physical memory (the default)",
            last: 0o3777777,
        },
        command::Space {
            name: "exec",
            help: "Executive virtual address",
            last: 0o777777,
        },
        command::Space {
            name: "user",
            help: "User virtual address",
            last: 0o777777,
        },
    ],
    word,
    word_text: "an octal word or LH,,RH",
    markdown: (
        "Operator console commands",
        "Generated by `neoks10 help --markdown` from `emu/pdp10/neoks10/src/cmd.rs`. \
         Do not edit. The design is in `docs/pdp10/emulator.md`, \"Operator console\".",
        "ADDR is octal, with an optional space: `phys:` (the default), \
         `exec:` or `user:`. WORD is octal or `LH,,RH`. UNIT is 0 to 7. \
         TEXT is one word, or text in double quotes.",
    ),
};

#[cfg(test)]
mod tests {
    use engine::command::Units;

    use super::*;

    fn parse(line: &str) -> Result<Option<Command>, String> {
        Ok(TABLE.parse(line)?.map(|c| c.command))
    }

    fn own(c: Cmd) -> Option<Command> {
        Some(Command::Machine(c))
    }

    #[test]
    fn parse_commands() {
        assert_eq!(parse("  ").unwrap(), None);
        assert_eq!(
            parse("tape 2 mount \"my tapes/minsys.tape\" --ro").unwrap(),
            Some(Command::Attach {
                kind: Kind::Tape,
                unit: 2,
                path: "my tapes/minsys.tape".into(),
                read_only: true,
                create: false,
                model: None,
            })
        );
        assert_eq!(
            parse("disk 0 attach rp0.dsk --create").unwrap(),
            Some(Command::Attach {
                kind: Kind::Disk,
                unit: 0,
                path: "rp0.dsk".into(),
                read_only: false,
                create: true,
                model: None,
            })
        );
        assert_eq!(
            parse("boot disk").unwrap(),
            own(Cmd::Boot {
                kind: Kind::Disk,
                unit: 0,
                diag: false,
                keep_microcode: false
            })
        );
        assert_eq!(
            parse("boot disk 1 --keep-microcode --diag").unwrap(),
            own(Cmd::Boot {
                kind: Kind::Disk,
                unit: 1,
                diag: true,
                keep_microcode: true
            })
        );
        assert_eq!(
            parse("boot tape 1").unwrap(),
            own(Cmd::Boot {
                kind: Kind::Tape,
                unit: 1,
                diag: false,
                keep_microcode: false
            })
        );
        assert_eq!(
            parse("boot tape --keep-microcode").unwrap(),
            own(Cmd::Boot {
                kind: Kind::Tape,
                unit: 0,
                diag: false,
                keep_microcode: true
            })
        );
        assert!(parse("boot tape 0 --diag").is_err());
        assert_eq!(
            parse("microcode load ks10.ram").unwrap(),
            own(Cmd::MicrocodeLoad("ks10.ram".into()))
        );
        let halted = |line| TABLE.parse(line).unwrap().unwrap().halted;
        assert!(halted("microcode load x"));
        assert!(!halted("microcode verify x"));
        assert_eq!(parse("microcode show").unwrap(), own(Cmd::MicrocodeShow));
        assert_eq!(
            parse("mem examine exec:1000..1003").unwrap(),
            own(Cmd::Examine(Space::Exec, 0o1000, 0o1003))
        );
        assert_eq!(
            parse("mem deposit 1000 254000,,1000").unwrap(),
            own(Cmd::Deposit(Space::Phys, 0o1000, vec![0o254000_001000]))
        );
        assert_eq!(
            parse("mem inject 1000 3,,0 177").unwrap(),
            own(Cmd::Inject {
                space: Space::Phys,
                addr: 0o1000,
                data: 0o3_000000,
                check: 0o177
            })
        );
        assert!(parse("mem inject 1000 3 200").is_err());
        assert_eq!(parse("cpu step").unwrap(), Some(Command::CpuStep(1)));
        assert_eq!(parse("cpu step 25").unwrap(), Some(Command::CpuStep(25)));
        assert_eq!(
            parse(r#"cty send "its\r""#).unwrap(),
            Some(Command::CtySend(b"its\r".to_vec()))
        );
        assert_eq!(
            parse(r#"send "\x22a b\\" --when-quiet"#).unwrap(),
            Some(Command::CtyAnswer(b"\"a b\\".to_vec(), None))
        );
        assert_eq!(
            parse("cty send x --quiet 100000").unwrap(),
            Some(Command::CtyAnswer(b"x".to_vec(), Some(100_000)))
        );
        assert_eq!(
            parse(r#"expect "DSKDMP" --steps 1000"#).unwrap(),
            Some(Command::Expect {
                text: b"DSKDMP".to_vec(),
                steps: Some(1000)
            })
        );
        assert_eq!(
            parse("cty read --from 12").unwrap(),
            Some(Command::CtyRead(Some(12)))
        );
        assert_eq!(
            parse("script run boot.script").unwrap(),
            Some(Command::ScriptRun("boot.script".into()))
        );
    }

    #[test]
    fn errors() {
        assert_eq!(
            parse("tpe 0 mount x").unwrap_err(),
            "unknown noun \"tpe\"; did you mean \"tape\"?"
        );
        assert!(
            parse("tape 0 mout x")
                .unwrap_err()
                .ends_with("did you mean \"mount\"?")
        );
        assert!(parse("tape 9 mount x").unwrap_err().contains("unit 0 to 7"));
        assert!(parse("mem examine 1009").unwrap_err().contains("octal"));
        assert!(
            parse("mem examine 2000..1000")
                .unwrap_err()
                .contains("ends before")
        );
        assert!(parse("mem examine 0..7777").is_ok());
        assert!(
            parse("mem examine 0..10000")
                .unwrap_err()
                .contains("at most")
        );
        assert!(parse("cty send \"abc").unwrap_err().contains("quote"));
        assert!(
            parse("tape 0 mount x --rw")
                .unwrap_err()
                .contains("unexpected")
        );
    }

    fn values(line: &str, units: &Units) -> Vec<String> {
        TABLE
            .complete(line, line.len(), units)
            .1
            .into_iter()
            .map(|c| c.value)
            .collect()
    }

    #[test]
    fn completion() {
        let units = Units {
            disk: vec![(0, "rp0.dsk".into())],
            tape: vec![(0, "minsys.tape".into()), (2, "-".into())],
            line: vec![(5, "127.0.0.1:10009".into())],
        };
        assert_eq!(values("ta", &units), ["tape"]);
        assert_eq!(values("dz line ", &units), ["5"]);
        assert_eq!(
            values("dz line 5 ", &units),
            ["listen", "close", "disconnect"]
        );
        assert_eq!(
            parse("dz line 5 listen 127.0.0.1:10009").unwrap(),
            Some(Command::DzListen(5, "127.0.0.1:10009".into()))
        );
        assert_eq!(values("tape ", &units), ["0", "2"]);
        assert_eq!(values("tape 2 ", &units), ["mount", "unmount"]);
        assert_eq!(values("tape 2 m", &units), ["mount"]);
        assert_eq!(
            values("cpu s", &units),
            ["show", "step", "start", "stop-at"]
        );
        assert_eq!(values("break ", &units), ["set", "clear"]);
        assert_eq!(values("watch set 2000 ", &units), ["--read", "--write"]);
        assert_eq!(values("boot ", &units), ["disk", "tape"]);
        assert_eq!(values("script ", &units), ["run", "stop", "show"]);
        assert_eq!(values("boot tape ", &units), ["0", "2", "--keep-microcode"]);
        assert_eq!(
            values("boot disk 0 ", &units),
            ["--diag", "--keep-microcode"]
        );
        assert_eq!(values("microcode ", &units), ["load", "verify", "show"]);
        assert_eq!(values("mem examine ", &units), ["phys:", "exec:", "user:"]);
        assert_eq!(values("expect x ", &units), ["--steps"]);
        assert_eq!(values("expect x --steps ", &units), Vec::<String>::new());
        // The span starts at the word under the cursor.
        assert_eq!(TABLE.complete("tape 2 mo", 9, &units).0, 7);
    }

    #[test]
    fn file_completion() {
        let dir = std::env::temp_dir().join(format!("neoks10-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.tape"), b"").unwrap();
        std::fs::write(dir.join("b.dsk"), b"").unwrap();
        let units = Units {
            tape: vec![(0, String::new())],
            ..Default::default()
        };
        let d = dir.to_string_lossy();
        let line = format!("tape 0 mount {d}/");
        let v = values(&line, &units);
        assert_eq!(v, [format!("{d}/a.tape"), format!("{d}/sub/")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn help_lists_all() {
        let h = TABLE.help();
        // The short forms come behind an empty line.
        let (h, _) = h.split_once("\n\n").unwrap();
        assert_eq!(h.lines().count(), TABLE.commands.len());
        assert!(h.contains("tape UNIT mount FILE [--ro] [--create]"));
        assert!(TABLE.markdown().contains("| `mem deposit ADDR WORD...` |"));
    }
}
