//! The commands of the operator console: those that only the PDP-11/70 has, and the table
//! of all (`engine::command`).

use engine::Kind;
use engine::command::{self, Args, Space, Spec, Table, Tok::*, Unit, attach, octal};

use kb11_debug::Mode;

use crate::config::DISK_TYPES;

pub type Command = engine::Command<Cmd>;

/// The positions of the rotary switches, in the order of their lamps
/// (`spec/pdp11/panel.toml`).
pub const ADDRESS: &[&str] = &[
    "user-d", "super-d", "kernel-d", "cons-phy", "user-i", "super-i", "kernel-i", "prog-phy",
];
pub const DATA: &[&str] = &["paths", "bus", "micro", "display"];

/// The commands that only the PDP-11/70 has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Boot(Kind, usize),
    Start(u32),
    Examine(u32, u32),
    Deposit(u32, Vec<u16>),
    /// The position of ADDRESS SELECT, of DATA SELECT, the switches.
    AddressSelect(usize),
    DataSelect(usize),
    Switches(u16),
    SlipShow,
    DeunaShow,
    /// The names of a file, for the program in this mode.
    SymLoad(String, Mode),
    SymShow,
    SymFind(String),
    SymClear,
    /// An address, or none for the next instructions, and a number.
    Disassemble(Option<String>, Option<u64>),
    Peek(Option<String>, Option<u64>),
    Calls,
    /// The pages of a mode, or of the current one.
    Pages(Option<Mode>),
    /// A place, and a condition.
    Break {
        at: String,
        condition: Option<String>,
        once: bool,
    },
    /// Stops go on or off.
    Turn {
        watch: bool,
        number: Option<u64>,
        on: bool,
    },
    Watch {
        at: String,
        read: bool,
        write: bool,
        condition: Option<String>,
    },
    /// The breakpoints, or the watchpoints.
    Stops {
        watch: bool,
    },
    /// One of them, or all.
    Clear {
        watch: bool,
        number: Option<u64>,
    },
    StopAt(u64),
    /// On or off.
    Trace(bool),
    TraceShow(Option<u64>),
    Next,
    Finish,
}

/// The modes, in the order of [`Mode::ALL`].
const MODES: &[&str] = &["kernel", "super", "user"];

fn own(c: Cmd) -> Result<Command, String> {
    Ok(Command::Machine(c))
}

fn examine(a: &Args) -> Result<Command, String> {
    let (_, first, last) = a.range()?;
    own(Cmd::Examine(first, last))
}

/// The words of a command: `Table::word` lets no larger one through.
fn words(a: &Args) -> impl Iterator<Item = u16> {
    a.words().map(|w| w as u16)
}

pub static TABLE: Table<Cmd> = Table {
    commands: &[
        Spec::HELP,
        Spec::CTY,
        Spec {
            help: "Send the lamps of the front panel from now on (control socket, for neokb11-panel)",
            ..Spec::PANEL
        },
        Spec {
            toks: &[Lit("panel"), Lit("address"), Name("POSITION", ADDRESS)],
            help: "Turn the switch ADDRESS SELECT: user-d, super-d, kernel-d, cons-phy, user-i, super-i, kernel-i or prog-phy",
            halted: false,
            input: false,
            make: |a| own(Cmd::AddressSelect(a.name())),
        },
        Spec {
            toks: &[Lit("panel"), Lit("data"), Name("POSITION", DATA)],
            help: "Turn the switch DATA SELECT: paths, bus, micro or display",
            halted: false,
            input: false,
            make: |a| own(Cmd::DataSelect(a.name())),
        },
        Spec {
            toks: &[Lit("panel"), Lit("switches"), Word],
            help: "Set the switch register",
            halted: false,
            input: true,
            make: |a| own(Cmd::Switches(words(a).next().unwrap_or(0))),
        },
        Spec::QUIT,
        Spec::CPU_SHOW,
        Spec {
            help: "Stop the processor (the switch HALT)",
            ..Spec::CPU_HALT
        },
        Spec {
            help: "Continue the processor (the switch CONT)",
            ..Spec::CPU_CONTINUE
        },
        Spec::CPU_STEP,
        Spec {
            toks: &[Lit("cpu"), Lit("start"), Addr],
            help: "INIT, then start at an address (the switch START)",
            halted: false,
            input: true,
            make: |a| own(Cmd::Start(a.addr().1)),
        },
        Spec {
            toks: &[Lit("boot"), Lit("disk"), OptUnit(Unit::Disk)],
            help: "Start the system on a disk unit",
            halted: false,
            input: true,
            make: |a| own(Cmd::Boot(Kind::Disk, a.unit())),
        },
        Spec {
            toks: &[Lit("boot"), Lit("tape"), OptUnit(Unit::Tape)],
            help: "Start the system on a tape unit: its second record",
            halted: false,
            input: true,
            make: |a| own(Cmd::Boot(Kind::Tape, a.unit())),
        },
        Spec {
            toks: &[
                Lit("disk"),
                Unit(Unit::Disk),
                Lit("attach"),
                File(&["dsk"]),
                Flag("--ro"),
                Flag("--create"),
                Choice("--type", &DISK_TYPES),
            ],
            help: "Attach a disk image to a unit; without --type, its size decides; --create makes a new image, of an RK05 without --type",
            halted: false,
            input: true,
            make: |a| Ok(attach(Kind::Disk, a)),
        },
        Spec::DISK_DETACH,
        Spec::TAPE_MOUNT,
        Spec::TAPE_UNMOUNT,
        Spec {
            toks: &[Lit("mem"), Lit("examine"), Range],
            help: "Show words at physical addresses (the switch EXAM); a read of a device register has its effects",
            halted: false,
            input: true,
            make: examine,
        },
        Spec {
            toks: &[Lit("mem"), Lit("deposit"), Addr, Words],
            help: "Write words at physical addresses (the switch DEP)",
            halted: false,
            input: true,
            make: |a| own(Cmd::Deposit(a.addr().1, words(a).collect())),
        },
        Spec {
            toks: &[Lit("mem"), Lit("peek"), OptArg("WHERE"), OptCount],
            help: "Show N words (default 32) without an effect on the guest; without WHERE, the next ones",
            halted: false,
            input: false,
            make: |a| own(Cmd::Peek(a.opt_text(0), a.count())),
        },
        Spec {
            toks: &[Lit("disasm"), OptArg("WHERE"), OptCount],
            help: "Show N instructions (default 10) from WHERE, or from the PC and then the next ones",
            halted: false,
            input: false,
            make: |a| own(Cmd::Disassemble(a.opt_text(0), a.count())),
        },
        Spec {
            toks: &[Lit("bt")],
            help: "Show the calls that wait: the functions with their arguments",
            halted: false,
            input: false,
            make: |_| own(Cmd::Calls),
        },
        Spec {
            toks: &[Lit("break"), Lit("set"), Arg("WHERE"), OptArg("COND")],
            help: "Stop before the instruction at WHERE, if COND is true",
            halted: false,
            input: false,
            make: |a| {
                own(Cmd::Break {
                    at: a.text(),
                    condition: a.opt_text(1),
                    once: false,
                })
            },
        },
        Spec {
            toks: &[Lit("break"), Lit("once"), Arg("WHERE"), OptArg("COND")],
            help: "As `break set`, but the breakpoint goes away when it stops the machine",
            halted: false,
            input: false,
            make: |a| {
                own(Cmd::Break {
                    at: a.text(),
                    condition: a.opt_text(1),
                    once: true,
                })
            },
        },
        Spec {
            toks: &[Lit("break"), Lit("show")],
            help: "Show the breakpoints, and how often the program came to each one",
            halted: false,
            input: false,
            make: |_| own(Cmd::Stops { watch: false }),
        },
        Spec {
            toks: &[Lit("break"), Lit("off"), OptCount],
            help: "Do not stop at breakpoint N, or at any; it keeps its number and its condition",
            halted: false,
            input: false,
            make: |a| {
                own(Cmd::Turn {
                    watch: false,
                    number: a.count(),
                    on: false,
                })
            },
        },
        Spec {
            toks: &[Lit("break"), Lit("on"), OptCount],
            help: "Stop at breakpoint N again, or at all",
            halted: false,
            input: false,
            make: |a| {
                own(Cmd::Turn {
                    watch: false,
                    number: a.count(),
                    on: true,
                })
            },
        },
        Spec {
            toks: &[Lit("break"), Lit("clear"), OptCount],
            help: "Remove breakpoint N, or all",
            halted: false,
            input: false,
            make: |a| {
                own(Cmd::Clear {
                    watch: false,
                    number: a.count(),
                })
            },
        },
        Spec {
            toks: &[
                Lit("watch"),
                Lit("set"),
                Arg("WHERE"),
                OptArg("COND"),
                Flag("--read"),
                Flag("--write"),
            ],
            help: "Stop after an instruction or a device that writes the word at WHERE, or that reads it with --read",
            halted: false,
            input: false,
            make: |a| {
                let (read, write) = (a.flag("--read"), a.flag("--write"));
                own(Cmd::Watch {
                    at: a.text(),
                    read,
                    write: write || !read,
                    condition: a.opt_text(1),
                })
            },
        },
        Spec {
            toks: &[Lit("watch"), Lit("show")],
            help: "Show the watchpoints",
            halted: false,
            input: false,
            make: |_| own(Cmd::Stops { watch: true }),
        },
        Spec {
            toks: &[Lit("watch"), Lit("off"), OptCount],
            help: "Do not stop at watchpoint N, or at any; it keeps its number and its condition",
            halted: false,
            input: false,
            make: |a| {
                own(Cmd::Turn {
                    watch: true,
                    number: a.count(),
                    on: false,
                })
            },
        },
        Spec {
            toks: &[Lit("watch"), Lit("on"), OptCount],
            help: "Stop at watchpoint N again, or at all",
            halted: false,
            input: false,
            make: |a| {
                own(Cmd::Turn {
                    watch: true,
                    number: a.count(),
                    on: true,
                })
            },
        },
        Spec {
            toks: &[Lit("watch"), Lit("clear"), OptCount],
            help: "Remove watchpoint N, or all",
            halted: false,
            input: false,
            make: |a| {
                own(Cmd::Clear {
                    watch: true,
                    number: a.count(),
                })
            },
        },
        Spec {
            toks: &[Lit("cpu"), Lit("next")],
            help: "As `cpu step`, but a call or a trap instruction runs to its end",
            halted: true,
            input: false,
            make: |_| own(Cmd::Next),
        },
        Spec {
            toks: &[Lit("cpu"), Lit("finish")],
            help: "Run to the end of the current function of C",
            halted: true,
            input: false,
            make: |_| own(Cmd::Finish),
        },
        Spec {
            toks: &[Lit("cpu"), Lit("stop-at"), Count],
            help: "Stop before the instruction with count N (the instructions done)",
            halted: false,
            input: false,
            make: |a| own(Cmd::StopAt(a.count().unwrap_or(0))),
        },
        Spec {
            toks: &[Lit("trace"), Lit("show"), OptCount],
            help: "Show the last N instructions (default 20)",
            halted: false,
            input: false,
            make: |a| own(Cmd::TraceShow(a.count())),
        },
        Spec {
            toks: &[Lit("trace"), Lit("on")],
            help: "Keep the last 4096 instructions; the core in the PL always keeps its last ones",
            halted: false,
            input: false,
            make: |_| own(Cmd::Trace(true)),
        },
        Spec {
            toks: &[Lit("trace"), Lit("off")],
            help: "Keep no instructions: the software processor is then faster",
            halted: false,
            input: false,
            make: |_| own(Cmd::Trace(false)),
        },
        Spec {
            toks: &[Lit("mmu"), Lit("show"), OptName("MODE", MODES)],
            help: "Show the pages of a mode, or of the current one: the addresses, the access, and if a program wrote them",
            halted: false,
            input: false,
            make: |a| own(Cmd::Pages(a.opt_name().map(|n| Mode::ALL[n]))),
        },
        Spec {
            toks: &[Lit("sym"), Lit("load"), File(&[]), OptName("MODE", MODES)],
            help: "Read the names of the program in a mode (default kernel) from an executable file of 2.11BSD or Unix",
            halted: false,
            input: false,
            make: |a| own(Cmd::SymLoad(a.path(), Mode::ALL[a.name()])),
        },
        Spec {
            toks: &[Lit("sym"), Lit("show")],
            help: "Show the files with names",
            halted: false,
            input: false,
            make: |_| own(Cmd::SymShow),
        },
        Spec {
            toks: &[Lit("sym"), Lit("find"), Arg("NAME")],
            help: "Show the names with this text in them, and their addresses",
            halted: false,
            input: false,
            make: |a| own(Cmd::SymFind(a.text())),
        },
        Spec {
            toks: &[Lit("sym"), Lit("clear")],
            help: "Forget all names",
            halted: false,
            input: false,
            make: |_| own(Cmd::SymClear),
        },
        Spec::CTY_SEND,
        Spec::SEND,
        Spec::CTY_READ,
        Spec::EXPECT,
        Spec::SHOW_DEVICES,
        Spec::RECORD_MARK,
        Spec::SCRIPT_RUN,
        Spec::SCRIPT_STOP,
        Spec::SCRIPT_SHOW,
        Spec {
            toks: &[Lit("slip"), Lit("show")],
            help: "Show the network on the second DL11: the address of the guest, forwards, datagrams",
            halted: false,
            input: false,
            make: |_| own(Cmd::SlipShow),
        },
        Spec {
            toks: &[Lit("deuna"), Lit("show")],
            help: "Show the network of the DEUNA: the address of the guest, forwards, datagrams",
            halted: false,
            input: false,
            make: |_| own(Cmd::DeunaShow),
        },
        Spec::DZ_SHOW,
        Spec::DZ_LISTEN,
        Spec::DZ_CLOSE,
        Spec::DZ_DISCONNECT,
    ],
    nouns: &[
        ("boot", "Start the system on a disk or a tape"),
        ("break", "The breakpoints: set, once, show, off, on, clear"),
        ("bt", "The calls that wait"),
        (
            "cpu",
            "The processor: show, halt, continue, step, next, finish, stop-at, start",
        ),
        ("cty", "The console terminal"),
        ("deuna", "The Ethernet interface"),
        ("disasm", "The instructions in the memory"),
        ("disk", "The disk units: RK05, RP06 and RP07"),
        ("dz", "The DZ11 lines: Telnet listeners and connections"),
        ("expect", "Wait for text in the CTY output"),
        ("help", "List the commands"),
        ("mem", "The memory and the device registers"),
        ("mmu", "The memory management: its pages"),
        ("panel", "The front panel: its switches"),
        ("quit", "End the program"),
        ("record", "The record file"),
        ("script", "Run a script file while the machine runs"),
        ("send", "Type text on the CTY"),
        ("show", "Show the devices"),
        ("slip", "The network on the second DL11"),
        ("sym", "The names of the programs: load, show, find, clear"),
        ("tape", "The TU10 tape transports"),
        ("trace", "The last instructions: show, on, off"),
        ("watch", "The watchpoints: set, show, off, on, clear"),
    ],
    short: &[
        command::SHOW,
        command::STEP,
        command::CONTINUE,
        ("n", "cpu next"),
        ("b", "break set"),
        ("tb", "break once"),
        ("w", "watch set"),
        ("t", "trace show"),
        ("d", "disasm"),
        ("x", "mem peek"),
    ],
    spaces: &[Space {
        name: "phys",
        help: "Physical address",
        last: 0o17_777_777,
    }],
    word: |s| octal(s, 0o177777),
    word_text: "an octal word up to 177777",
    markdown: (
        "Generated by `neokb11 help --markdown` from `emu/pdp11/neokb11/src/cmd.rs`. \
         Do not edit. The design is in `docs/common/engine.md`.",
        "ADDR is the octal physical address of a byte; bit 0 has no effect. \
         WORD is octal. UNIT is 0 to 7. \
         TEXT is one word, or text in double quotes.\n\n\
         WHERE is `[SPACE:]ADDRESS`. The address is octal, a name, or a name with an offset, for example `namei+12`; `.` is \
         the PC, and `r0` to `r5` and `sp` are the addresses in these registers, also with a space before them as `ud:r0`. SPACE is `phys`, `kernel`, `super` or `user`, or only the first letter. `i` or `d` behind it selects the \
         instructions or the data, for example `ud:0`. Without a space, it is that of the current mode, or of the program \
         that has the name.\n\n\
         COND is a comparison without spaces, for example `r0=5`, `sp<140400` or `*_nproc>=12`. The left side is `r0` to `r5`, \
         `sp`, `ps`, `*WHERE` for a word of the memory, or `count`, which is how often the program came to the stop. The right side \
         is octal, or decimal with a point at the end, as `count=10.`.",
    ),
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        let parse = |line: &str| TABLE.parse(line).map(|c| c.unwrap());
        for (line, command) in [
            ("boot disk 2", Cmd::Boot(Kind::Disk, 2)),
            ("boot tape", Cmd::Boot(Kind::Tape, 0)),
            ("cpu start 1000", Cmd::Start(0o1000)),
            ("mem examine 100..110", Cmd::Examine(0o100, 0o110)),
            (
                "mem deposit 17777570 1 2",
                Cmd::Deposit(0o17777570, vec![1, 2]),
            ),
            ("panel address prog-phy", Cmd::AddressSelect(7)),
            ("panel data bus", Cmd::DataSelect(1)),
            ("panel switches 177777", Cmd::Switches(0o177777)),
        ] {
            assert_eq!(parse(line).unwrap().command, Command::Machine(command));
        }
        let typed = |line: &str| TABLE.expand(line);
        assert_eq!(typed("pan ad user-i").unwrap(), "panel address user-i");
        assert_eq!(
            typed("pan ad k").unwrap_err(),
            "\"k\": one of kernel-d, kernel-i?"
        );
        assert_eq!(
            typed("cpu s").unwrap_err(),
            "\"s\": one of show, step, start, stop-at?"
        );
        assert_eq!(typed("c").unwrap(), "cpu continue");
        let line = "disk 1 attach x --ro --type rp07";
        let attach = Command::Attach {
            kind: Kind::Disk,
            unit: 1,
            path: "x".into(),
            read_only: true,
            create: false,
            model: Some("rp07"),
        };
        assert_eq!(parse(line).unwrap().command, attach);
        let found = |line: &str| {
            let found = TABLE.complete(line, line.len(), &Default::default()).1;
            found.into_iter().map(|c| c.value).collect::<Vec<_>>()
        };
        assert_eq!(found("disk 1 attach x --t"), ["--type"]);
        assert_eq!(found("disk 1 attach x --type rp"), ["rp06", "rp07"]);
        assert_eq!(
            found("disk 1 attach x --type rp06 --"),
            ["--ro", "--create"]
        );
        // `panel` alone is the stream of the lamps.
        assert_eq!(parse("panel").unwrap().command, Command::Panel);
        assert!(parse("mem examine phys:0").is_err(), "one address space");
        // A read of a device register changes the guest: a record has it.
        assert!(parse("mem examine 0").unwrap().input);
        for (line, error) in [
            (
                "mem deposit 0 200000",
                "\"200000\": an octal word up to 177777 expected",
            ),
            (
                "mem examine 20000000",
                "\"20000000\": an octal address up to 17777777 expected",
            ),
            (
                "disk 1 attach x --type",
                "--type: one of rk05, rp06, rp07 expected",
            ),
            (
                "panel data x",
                "\"x\": one of paths, bus, micro, display expected",
            ),
        ] {
            assert_eq!(parse(line).unwrap_err(), error);
        }
    }
}
