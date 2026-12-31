//! The commands of the debugger (`engine::command`). All other lines go to the emulator.

use engine::command::{self, Spec, Table, Tok::*, octal};
use kb11_core_soft::view::Mode;

pub type Command = engine::Command<Cmd>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// The names of a file, for the program in this mode.
    SymLoad(String, Mode),
    SymShow,
    SymFind(String),
    SymClear,
    /// A directory with files of the source.
    Source(String),
    /// The source around a place, or the next lines.
    List(Option<String>),
    Show,
    /// The calls of the program, or of a process of 2.11BSD.
    Calls(Option<u64>),
    /// `print` takes its line as it is.
    Print,
    /// The function for the names of `print`.
    Frame(Option<u64>),
    Processes,
    Buffers,
    /// An address, or none for the next instructions, and a number.
    Disassemble(Option<String>, Option<u64>),
    Peek(Option<String>, Option<u64>),
    Pages(Option<Mode>),
    /// A place, and a condition.
    Break {
        at: String,
        condition: Option<String>,
        once: bool,
    },
    Watch {
        at: String,
        flags: &'static str,
        condition: Option<String>,
    },
    Trace(Option<u64>),
    Halt,
    Continue,
    /// Lines of the source. Calls run to their end, or not.
    Line {
        over: bool,
        count: u64,
    },
    /// Instructions.
    Step(u64),
    Next,
    Finish,
    /// The emulator does this one, with its own numbers of the stops.
    Emulator,
}

fn own(c: Cmd) -> Result<Command, String> {
    Ok(engine::Command::Machine(c))
}

const MODES: &[&str] = &["kernel", "super", "user"];

macro_rules! row {
    ($toks:expr, $help:expr, $make:expr) => {
        Spec {
            toks: $toks,
            help: $help,
            halted: false,
            input: false,
            make: $make,
        }
    };
}

pub static TABLE: Table<Cmd> = Table {
    commands: &[
        Spec::HELP,
        Spec::QUIT,
        row!(
            &[Lit("sym"), Lit("load"), File(&[]), OptName("MODE", MODES)],
            "Read the names of the program in a mode (default kernel) from an executable file of 2.11BSD or Unix, and its lines from FILE.kdbg",
            |a| own(Cmd::SymLoad(a.path(), Mode::ALL[a.name()]))
        ),
        row!(
            &[Lit("sym"), Lit("show")],
            "Show the files with names",
            |_| { own(Cmd::SymShow) }
        ),
        row!(
            &[Lit("sym"), Lit("find"), Arg("NAME")],
            "Show the names with this text in them, and their addresses",
            |a| own(Cmd::SymFind(a.text()))
        ),
        row!(&[Lit("sym"), Lit("clear")], "Forget all names", |_| own(
            Cmd::SymClear
        )),
        row!(
            &[Lit("source"), File(&[])],
            "Look for the files of the source also in this directory",
            |a| own(Cmd::Source(a.path()))
        ),
        row!(
            &[Lit("list"), OptArg("WHERE")],
            "Show the source around WHERE, or around the PC and then the next lines",
            |a| own(Cmd::List(a.opt_text(0)))
        ),
        row!(
            &[Lit("cpu"), Lit("show")],
            "Show the processor state, and where the program is",
            |_| own(Cmd::Show)
        ),
        row!(
            &[Lit("bt"), OptArg("PID")],
            "Show the calls that wait, with their arguments; with PID, those of a sleeping process of 2.11BSD in the kernel",
            |a| match a.opt_text(0).map(|t| t.parse()) {
                None => own(Cmd::Calls(None)),
                Some(Ok(pid)) => own(Cmd::Calls(Some(pid))),
                Some(Err(_)) => Err("bt: the number of a process expected".into()),
            }
        ),
        row!(
            &[Lit("print"), OptArg("EXPR")],
            "Show the value of an expression of C, or without it the arguments and the variables of the function; `p/o`, `p/d`, `p/x` and `p/c` select the form",
            |_| own(Cmd::Print)
        ),
        row!(
            &[Lit("frame"), OptCount],
            "Take the names for `print` from call N of `bt`",
            |a| own(Cmd::Frame(a.count()))
        ),
        row!(&[Lit("ps")], "Show the processes of 2.11BSD", |_| own(
            Cmd::Processes
        )),
        row!(
            &[Lit("buf")],
            "Show the buffers of the disks in 2.11BSD",
            |_| own(Cmd::Buffers)
        ),
        row!(
            &[Lit("disasm"), OptArg("WHERE"), OptCount],
            "Show N instructions (default 10) from WHERE, or from the PC and then the next ones",
            |a| own(Cmd::Disassemble(a.opt_text(0), a.count()))
        ),
        row!(
            &[Lit("mem"), Lit("peek"), OptArg("WHERE"), OptCount],
            "Show N words (default 32) without an effect on the guest; without WHERE, the next ones",
            |a| own(Cmd::Peek(a.opt_text(0), a.count()))
        ),
        row!(
            &[Lit("mmu"), Lit("show"), OptName("MODE", MODES)],
            "Show the pages of a mode, or of the current one, and its overlay",
            |a| own(Cmd::Pages(a.opt_name().map(|n| Mode::ALL[n])))
        ),
        row!(
            &[Lit("trace"), Lit("show"), OptCount],
            "Show the last N instructions (default 20)",
            |a| own(Cmd::Trace(a.count()))
        ),
        row!(
            &[Lit("break"), Lit("set"), Arg("WHERE"), OptArg("COND")],
            "Stop before the instruction at WHERE, if COND is true",
            |a| own(Cmd::Break {
                at: a.text(),
                condition: a.opt_text(1),
                once: false,
            })
        ),
        row!(
            &[Lit("break"), Lit("once"), Arg("WHERE"), OptArg("COND")],
            "As `break set`, but the breakpoint goes away when it stops the machine",
            |a| own(Cmd::Break {
                at: a.text(),
                condition: a.opt_text(1),
                once: true,
            })
        ),
        row!(
            &[Lit("break"), Lit("show")],
            "Show the breakpoints, and how often the program came to each one",
            |_| own(Cmd::Emulator)
        ),
        row!(
            &[Lit("break"), Lit("off"), OptCount],
            "Do not stop at breakpoint N, or at any; it keeps its number and its condition",
            |_| own(Cmd::Emulator)
        ),
        row!(
            &[Lit("break"), Lit("on"), OptCount],
            "Stop at breakpoint N again, or at all",
            |_| own(Cmd::Emulator)
        ),
        row!(
            &[Lit("break"), Lit("clear"), OptCount],
            "Remove breakpoint N, or all",
            |_| own(Cmd::Emulator)
        ),
        row!(
            &[
                Lit("watch"),
                Lit("set"),
                Arg("WHERE"),
                OptArg("COND"),
                Flag("--read"),
                Flag("--write"),
            ],
            "Stop after an instruction or a device that writes the word at WHERE, or that reads it with --read",
            |a| own(Cmd::Watch {
                at: a.text(),
                flags: match (a.flag("--read"), a.flag("--write")) {
                    (true, true) => " --read --write",
                    (true, false) => " --read",
                    _ => "",
                },
                condition: a.opt_text(1),
            })
        ),
        row!(&[Lit("watch"), Lit("show")], "Show the watchpoints", |_| {
            own(Cmd::Emulator)
        }),
        row!(
            &[Lit("watch"), Lit("off"), OptCount],
            "Do not stop at watchpoint N, or at any; it keeps its number and its condition",
            |_| own(Cmd::Emulator)
        ),
        row!(
            &[Lit("watch"), Lit("on"), OptCount],
            "Stop at watchpoint N again, or at all",
            |_| own(Cmd::Emulator)
        ),
        row!(
            &[Lit("watch"), Lit("clear"), OptCount],
            "Remove watchpoint N, or all",
            |_| own(Cmd::Emulator)
        ),
        row!(&[Lit("cpu"), Lit("halt")], "Stop the machine", |_| own(
            Cmd::Halt
        )),
        row!(
            &[Lit("cpu"), Lit("continue")],
            "Run to the next stop. Ctrl-C stops the machine, and Enter gives the prompt while it runs",
            |_| own(Cmd::Continue)
        ),
        row!(
            &[Lit("step"), OptCount],
            "Run to another line of the source, N times, also into a function with lines; without lines, do an instruction",
            |a| own(Cmd::Line {
                over: false,
                count: a.count().unwrap_or(1),
            })
        ),
        row!(
            &[Lit("next"), OptCount],
            "As `step`, but each call runs to its end",
            |a| own(Cmd::Line {
                over: true,
                count: a.count().unwrap_or(1),
            })
        ),
        row!(
            &[Lit("cpu"), Lit("step"), OptCount],
            "Do N instructions",
            |a| own(Cmd::Step(a.count().unwrap_or(1)))
        ),
        row!(
            &[Lit("cpu"), Lit("next")],
            "Do an instruction, but a call or a trap instruction runs to its end",
            |_| own(Cmd::Next)
        ),
        row!(
            &[Lit("cpu"), Lit("finish")],
            "Run to the end of the current function, and show R0",
            |_| own(Cmd::Finish)
        ),
    ],
    nouns: &[
        ("break", "The breakpoints: set, once, show, off, on, clear"),
        ("bt", "The calls that wait"),
        ("buf", "The buffers of 2.11BSD"),
        (
            "cpu",
            "The processor: show, halt, continue, step, next, finish",
        ),
        ("disasm", "The instructions in the memory"),
        ("frame", "A call of bt"),
        ("help", "List the commands"),
        ("list", "The source"),
        ("mem", "The memory: peek"),
        ("mmu", "The memory management: its pages"),
        ("next", "Run to the next line of the function"),
        ("print", "The value of an expression"),
        ("ps", "The processes of 2.11BSD"),
        ("quit", "End the debugger; the machine goes on"),
        ("source", "A directory with the source"),
        ("step", "Run to the next line"),
        ("sym", "The names of the programs: load, show, find, clear"),
        ("trace", "The last instructions: show"),
        ("watch", "The watchpoints: set, show, off, on, clear"),
    ],
    short: &[
        command::SHOW,
        command::CONTINUE,
        ("s", "step"),
        ("n", "next"),
        ("si", "cpu step"),
        ("ni", "cpu next"),
        ("f", "cpu finish"),
        ("b", "break set"),
        ("tb", "break once"),
        ("w", "watch set"),
        ("l", "list"),
        ("p", "print"),
        ("d", "disasm"),
        ("x", "mem peek"),
        ("t", "trace show"),
    ],
    spaces: &[],
    word: |s| octal(s, 0o177_777),
    word_text: "an octal word up to 177777",
    markdown: (
        "Commands of `kdb`",
        "Generated by `kdb help --markdown` from `emu/pdp11/kdb/src/cmd.rs`. Do not edit. [`debugger.md`](debugger.md) has the \
         design and examples.",
        "`kdb` gives a line with another command to the emulator ([`console.md`](console.md)), for example `cty send`. `emu LINE` \
         does this with each line, for example `emu quit`. The emulator then looks for files in its own directory.\n\n\
         WHERE is `[SPACE:]ADDRESS`. The address is octal, a name, a name with an offset as `namei+12`, or a line of the source \
         as `ufs_namei.c:200`. `.` is the PC, and `r0` to `r5` and `sp` are the addresses in these registers, also with a space \
         before them as `ud:r0`. SPACE is `phys`, `kernel`, `super` or `user`, or only the first letter. `i` or `d` behind it \
         selects the instructions or the data, for example `ud:0`. Without a space, it is that of the current mode, or of the \
         program that has the name.\n\n\
         COND is one or more comparisons without spaces and with `,` between them, for example `r0=5` or \
         `sp<140400,*nproc>=12`. All of them must be true. The left side is `r0` to `r5`, `sp`, `ps`, `*WHERE` for a word of the \
         memory, `&WHERE` for the physical address of a place, or `count`, which is how often the program came to the stop with the \
         other comparisons true. The \
         right side is octal, or decimal with a point at the end, as `count=10.`.",
    ),
};
