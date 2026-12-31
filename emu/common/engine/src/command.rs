//! The commands of the operator console: a table for each machine
//! (docs/common/engine.md, "The modules"). The parser, the completion, `help` and the
//! `console.md` of the machine come from this table.
//!
//! Syntax: a noun, a unit if the noun has units, a verb, then arguments.
//! Optional arguments come last. Guest addresses and words are octal.

use std::path::Path;

/// One element of a command pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    /// A fixed word.
    Lit(&'static str),
    /// A unit number of a kind.
    Unit(Unit),
    /// An optional unit number at the end (default 0).
    OptUnit(Unit),
    /// A file path; the completion offers files with these extensions.
    File(&'static [&'static str]),
    /// An address, or a range `A..B`, with an optional space prefix.
    Range,
    /// An address with an optional space prefix.
    Addr,
    /// A word of the machine ([`Table::word`]).
    Word,
    /// One or more words at the end.
    Words,
    /// One of these names.
    Name(&'static str, &'static [&'static str]),
    /// One word of text; quotes keep spaces.
    Text,
    /// A word of text with this name in the help, for a value that the machine reads itself.
    Arg(&'static str),
    /// The same, optional.
    OptArg(&'static str),
    /// One of these names, optional.
    OptName(&'static str, &'static [&'static str]),
    /// An optional decimal number at the end (default 1).
    OptCount,
    /// A decimal number.
    Count,
    /// An optional flag.
    Flag(&'static str),
    /// An optional flag with a decimal number.
    Num(&'static str),
    /// An optional flag with a word of text, with its name in the help.
    Value(&'static str, &'static str),
    /// An optional flag with one of these names.
    Choice(&'static str, &'static [&'static str]),
}

use Tok::*;

/// The kinds of units. Each kind has the numbers 0 to 7.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Disk,
    Tape,
    /// A line of the terminal multiplexer.
    Line,
}

/// The number of units of each kind.
pub const UNITS: usize = 8;

impl Unit {
    pub fn name(self) -> &'static str {
        match self {
            Unit::Disk => "disk",
            Unit::Tape => "tape",
            Unit::Line => "dz line",
        }
    }
}

/// A kind of medium that the operator attaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Disk,
    Tape,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Disk, Kind::Tape];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Disk => "disk",
            Kind::Tape => "tape",
        }
    }
}

/// A command. `C` has the commands that only one machine has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command<C> {
    Help,
    /// Return to the console terminal.
    Cty,
    /// The frames of the front panel, on the control socket.
    Panel,
    Quit,
    CpuShow,
    CpuHalt,
    CpuContinue,
    CpuStep(u64),
    /// The reply comes when the processor stops.
    CpuWait,
    /// The machine waits, or goes on, for this connection of the control socket.
    CpuHold(bool),
    Attach {
        kind: Kind,
        unit: usize,
        path: String,
        read_only: bool,
        create: bool,
        /// The type of the unit, of `--type`.
        model: Option<&'static str>,
    },
    Detach(Kind, usize),
    CtySend(Vec<u8>),
    /// `cty send --when-quiet` or `--quiet N`: the text waits until the output was
    /// quiet for N instructions (without N, for `Machine::QUIET`) and the guest took
    /// the text before it.
    CtyAnswer(Vec<u8>, Option<u64>),
    CtyRead(Option<u64>),
    Expect {
        text: Vec<u8>,
        steps: Option<u64>,
    },
    ShowDevices,
    RecordMark(String),
    ScriptRun(String),
    ScriptStop,
    ScriptShow,
    DzShow,
    DzListen(usize, String),
    DzClose(usize),
    DzDisconnect(usize),
    Machine(C),
}

/// A command as the parser gives it, with the properties of its row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call<C> {
    pub command: Command<C>,
    /// The command needs a stopped processor.
    pub halted: bool,
    /// The command changes the guest. A replay does not take it.
    pub input: bool,
}

/// The program itself ends the run.
impl<C> Call<C> {
    pub const QUIT: Self = Call {
        command: Command::Quit,
        halted: false,
        input: false,
    };
}

/// A row of the table.
pub struct Spec<C: 'static> {
    pub toks: &'static [Tok],
    pub help: &'static str,
    /// The command needs a stopped processor.
    pub halted: bool,
    /// The command changes the guest.
    pub input: bool,
    /// The command with its arguments.
    pub make: fn(&Args) -> Result<Command<C>, String>,
}

const SCRIPT_FILES: &[&str] = &["script"];

/// The rows of the common commands. The table of a machine takes those that it has, and
/// can give them another help text.
impl<C> Spec<C> {
    const fn new(
        toks: &'static [Tok],
        help: &'static str,
        make: fn(&Args) -> Result<Command<C>, String>,
    ) -> Self {
        Spec {
            toks,
            help,
            halted: false,
            input: false,
            make,
        }
    }

    const fn input(mut self) -> Self {
        self.input = true;
        self
    }

    pub const HELP: Self = Spec::new(&[Lit("help")], "List the commands", |_| Ok(Command::Help));
    pub const CTY: Self = Spec::new(
        &[Lit("cty")],
        "Return to the CTY (an empty line does the same)",
        |_| Ok(Command::Cty),
    );
    pub const PANEL: Self = Spec::new(
        &[Lit("panel")],
        "Send the lamps of the front panel from now on (control socket)",
        |_| Ok(Command::Panel),
    );
    pub const QUIT: Self = Spec::new(&[Lit("quit")], "End the program", |_| Ok(Command::Quit));
    pub const CPU_SHOW: Self = Spec::new(
        &[Lit("cpu"), Lit("show")],
        "Show the processor state",
        |_| Ok(Command::CpuShow),
    );
    pub const CPU_HALT: Self = Spec::new(&[Lit("cpu"), Lit("halt")], "Stop the processor", |_| {
        Ok(Command::CpuHalt)
    })
    .input();
    pub const CPU_CONTINUE: Self = Spec::new(
        &[Lit("cpu"), Lit("continue")],
        "Continue the processor",
        |_| Ok(Command::CpuContinue),
    )
    .input();
    pub const CPU_STEP: Self = Spec {
        halted: true,
        ..Spec::new(
            &[Lit("cpu"), Lit("step"), OptCount],
            "Do N instructions",
            |a| Ok(Command::CpuStep(a.count().unwrap_or(1))),
        )
        .input()
    };
    pub const CPU_WAIT: Self = Spec::new(
        &[Lit("cpu"), Lit("wait")],
        "Wait until the processor stops, and show its state",
        |_| Ok(Command::CpuWait),
    );
    pub const CPU_HOLD: Self = Spec::new(
        &[Lit("cpu"), Lit("hold")],
        "Do no instructions until `cpu release` or the end of this connection, without a stop for the guest or the record (control socket)",
        |_| Ok(Command::CpuHold(true)),
    );
    pub const CPU_RELEASE: Self =
        Spec::new(&[Lit("cpu"), Lit("release")], "End `cpu hold`", |_| {
            Ok(Command::CpuHold(false))
        });
    pub const DISK_ATTACH: Self = Spec::new(
        &[
            Lit("disk"),
            Unit(Unit::Disk),
            Lit("attach"),
            File(&["dsk"]),
            Flag("--ro"),
            Flag("--create"),
        ],
        "Attach a disk image to a unit; --create makes a new image",
        |a| Ok(attach(Kind::Disk, a)),
    )
    .input();
    pub const DISK_DETACH: Self = Spec::new(
        &[Lit("disk"), Unit(Unit::Disk), Lit("detach")],
        "Detach the image of a disk unit",
        |a| Ok(Command::Detach(Kind::Disk, a.unit())),
    )
    .input();
    pub const TAPE_MOUNT: Self = Spec::new(
        &[
            Lit("tape"),
            Unit(Unit::Tape),
            Lit("mount"),
            File(&["tape", "tap"]),
            Flag("--ro"),
            Flag("--create"),
        ],
        "Mount a tape image at the load point; --create makes a new image",
        |a| Ok(attach(Kind::Tape, a)),
    )
    .input();
    pub const TAPE_UNMOUNT: Self = Spec::new(
        &[Lit("tape"), Unit(Unit::Tape), Lit("unmount")],
        "Remove the tape of a transport",
        |a| Ok(Command::Detach(Kind::Tape, a.unit())),
    )
    .input();
    pub const CTY_SEND: Self = Spec::new(
        &[
            Lit("cty"),
            Lit("send"),
            Text,
            Flag("--when-quiet"),
            Num("--quiet"),
        ],
        "Type text on the CTY (\\r, \\n, \\e, \\xHH); --when-quiet waits for quiet output, --quiet N for N instructions of it",
        send,
    )
    .input();
    pub const SEND: Self = Spec::new(
        &[Lit("send"), Text, Flag("--when-quiet"), Num("--quiet")],
        "Type text on the CTY (as cty send)",
        send,
    )
    .input();
    pub const CTY_READ: Self = Spec::new(
        &[Lit("cty"), Lit("read"), Num("--from")],
        "The CTY output from byte N",
        |a| Ok(Command::CtyRead(a.num("--from"))),
    );
    pub const EXPECT: Self = Spec::new(
        &[Lit("expect"), Text, Num("--steps")],
        "Wait for text in the CTY output, at most N instructions",
        |a| {
            Ok(Command::Expect {
                text: unescape(&a.text())?,
                steps: a.num("--steps"),
            })
        },
    );
    pub const SHOW_DEVICES: Self = Spec::new(
        &[Lit("show"), Lit("devices")],
        "Show the units and their images",
        |_| Ok(Command::ShowDevices),
    );
    pub const RECORD_MARK: Self = Spec::new(
        &[Lit("record"), Lit("mark"), Text],
        "Write a mark into the record file",
        |a| Ok(Command::RecordMark(a.text())),
    )
    .input();
    pub const SCRIPT_RUN: Self = Spec::new(
        &[Lit("script"), Lit("run"), File(SCRIPT_FILES)],
        "Run a script file; the guest goes on",
        |a| Ok(Command::ScriptRun(a.path())),
    )
    .input();
    pub const SCRIPT_STOP: Self = Spec::new(
        &[Lit("script"), Lit("stop")],
        "Stop the running script",
        |_| Ok(Command::ScriptStop),
    )
    .input();
    pub const SCRIPT_SHOW: Self = Spec::new(
        &[Lit("script"), Lit("show")],
        "Show the step of the running script",
        |_| Ok(Command::ScriptShow),
    );
    pub const DZ_SHOW: Self = Spec::new(
        &[Lit("dz"), Lit("show")],
        "Show the DZ11 lines: listeners and connections",
        |_| Ok(Command::DzShow),
    );
    pub const DZ_LISTEN: Self = Spec::new(
        &[
            Lit("dz"),
            Lit("line"),
            Unit(Unit::Line),
            Lit("listen"),
            Text,
        ],
        "Listen for Telnet on HOST:PORT for the line",
        |a| Ok(Command::DzListen(a.unit(), a.text())),
    );
    pub const DZ_CLOSE: Self = Spec::new(
        &[Lit("dz"), Lit("line"), Unit(Unit::Line), Lit("close")],
        "Stop the listener of the line; a connection stays",
        |a| Ok(Command::DzClose(a.unit())),
    );
    pub const DZ_DISCONNECT: Self = Spec::new(
        &[Lit("dz"), Lit("line"), Unit(Unit::Line), Lit("disconnect")],
        "End the connection of the line",
        |a| Ok(Command::DzDisconnect(a.unit())),
    )
    .input();
}

/// The command of a row with a unit and a file, and the flags `--ro`, `--create` and
/// `--type`.
pub fn attach<C>(kind: Kind, a: &Args) -> Command<C> {
    Command::Attach {
        kind,
        unit: a.unit(),
        path: a.path(),
        read_only: a.flag("--ro"),
        create: a.flag("--create"),
        model: a.choice("--type"),
    }
}

fn send<C>(a: &Args) -> Result<Command<C>, String> {
    let text = unescape(&a.text())?;
    let quiet = a.num("--quiet");
    Ok(if quiet.is_some() || a.flag("--when-quiet") {
        Command::CtyAnswer(text, quiet)
    } else {
        Command::CtySend(text)
    })
}

/// An address space of the commands with an address.
pub struct Space {
    /// The word before the colon.
    pub name: &'static str,
    pub help: &'static str,
    /// The last address.
    pub last: u32,
}

/// The commands of a machine, and what its words are.
pub struct Table<C: 'static> {
    pub commands: &'static [Spec<C>],
    /// The nouns, with their help text for the completion menu.
    pub nouns: &'static [(&'static str, &'static str)],
    /// The short forms: a first word, and the words that it stands for.
    pub short: &'static [(&'static str, &'static str)],
    /// The first one is the default. A machine with one space has no prefix.
    pub spaces: &'static [Space],
    /// The value of a word.
    pub word: fn(&str) -> Option<u64>,
    /// What `word` takes, for a message: "an octal word or LH,,RH".
    pub word_text: &'static str,
    /// The title of the document of the commands, and its text before the table and after it.
    pub markdown: (&'static str, &'static str, &'static str),
}

/// A value of an argument.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Val {
    Unit(usize),
    Path(String),
    /// The number of the space, the first and the last address.
    Range(usize, u32, u32),
    Addr(usize, u32),
    Word(u64),
    Text(String),
    /// The number of a name in its list.
    Name(usize),
    Count(u64),
    Flag(&'static str),
    Num(&'static str, u64),
    Choice(&'static str, &'static str),
    Value(&'static str, String),
}

/// The short forms of the common commands.
pub const SHOW: (&str, &str) = ("r", "cpu show");
pub const STEP: (&str, &str) = ("s", "cpu step");
pub const CONTINUE: (&str, &str) = ("c", "cpu continue");

/// This command ends the run, so one wrong key must not be sufficient for it.
const COMPLETE: &str = "quit";

/// The arguments of a command.
#[derive(Default)]
pub struct Args(Vec<Val>);

impl Args {
    fn find<T>(&self, f: impl FnMut(&Val) -> Option<T>) -> Option<T> {
        self.0.iter().find_map(f)
    }

    pub fn unit(&self) -> usize {
        self.find(|v| if let Val::Unit(u) = v { Some(*u) } else { None })
            .unwrap_or(0)
    }

    pub fn path(&self) -> String {
        self.find(|v| {
            if let Val::Path(p) = v {
                Some(p.clone())
            } else {
                None
            }
        })
        .unwrap_or_default()
    }

    pub fn text(&self) -> String {
        self.find(|v| {
            if let Val::Text(t) = v {
                Some(t.clone())
            } else {
                None
            }
        })
        .unwrap_or_default()
    }

    /// Text number `n` of the arguments, from 0.
    pub fn opt_text(&self, n: usize) -> Option<String> {
        let mut texts = self.0.iter().filter_map(|v| match v {
            Val::Text(t) => Some(t.clone()),
            _ => None,
        });
        texts.nth(n)
    }

    pub fn flag(&self, name: &str) -> bool {
        self.0
            .iter()
            .any(|v| matches!(v, Val::Flag(f) if *f == name))
    }

    pub fn num(&self, name: &str) -> Option<u64> {
        self.find(|v| match v {
            Val::Num(f, n) if *f == name => Some(*n),
            _ => None,
        })
    }

    pub fn choice(&self, name: &str) -> Option<&'static str> {
        self.find(|v| match v {
            Val::Choice(f, n) if *f == name => Some(*n),
            _ => None,
        })
    }

    pub fn value(&self, name: &str) -> Option<String> {
        self.find(|v| match v {
            Val::Value(f, text) if *f == name => Some(text.clone()),
            _ => None,
        })
    }

    pub fn count(&self) -> Option<u64> {
        self.find(|v| {
            if let Val::Count(n) = v {
                Some(*n)
            } else {
                None
            }
        })
    }

    pub fn name(&self) -> usize {
        self.opt_name().unwrap_or(0)
    }

    pub fn opt_name(&self) -> Option<usize> {
        self.find(|v| if let Val::Name(n) = v { Some(*n) } else { None })
    }

    /// The number of the space, and the address.
    pub fn addr(&self) -> (usize, u32) {
        self.find(|v| {
            if let Val::Addr(s, a) = v {
                Some((*s, *a))
            } else {
                None
            }
        })
        .unwrap_or((0, 0))
    }

    /// The number of the space, the first and the last address, at most 10000 (octal)
    /// addresses.
    pub fn range(&self) -> Result<(usize, u32, u32), String> {
        let (space, a, b) = self
            .find(|v| match v {
                Val::Range(s, a, b) => Some((*s, *a, *b)),
                _ => None,
            })
            .unwrap_or((0, 0, 0));
        if b - a >= 0o10000 {
            return Err("at most 10000 addresses at a time".into());
        }
        Ok((space, a, b))
    }

    pub fn words(&self) -> impl Iterator<Item = u64> {
        self.0
            .iter()
            .filter_map(|v| if let Val::Word(w) = v { Some(*w) } else { None })
    }
}

/// Split a line into words. Double quotes keep spaces; inside quotes, \"
/// and \\ are a quote and a backslash. Other escapes stay for `unescape`.
pub fn words(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quoted = false;
    let mut it = line.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            '\\' if quoted => match it.next() {
                Some('"') => cur.push('"'),
                Some(o) => {
                    cur.push('\\');
                    cur.push(o);
                }
                None => cur.push('\\'),
            },
            c if c.is_whitespace() && !quoted => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if quoted {
        return Err("a quote is not closed".into());
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

/// One word of a command line, quoted if it has spaces or quotes.
pub fn quote(a: &str) -> String {
    if !a.is_empty() && !a.chars().any(|c| c.is_whitespace() || c == '"') {
        return a.to_string();
    }
    format!("\"{}\"", a.replace('"', "\\\""))
}

/// Text with \r, \n, \t, \e, \\ and \xHH escapes, as bytes.
pub fn unescape(x: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut it = x.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            let mut b = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            continue;
        }
        match it.next() {
            Some('r') => out.push(b'\r'),
            Some('n') => out.push(b'\n'),
            Some('t') => out.push(b'\t'),
            Some('e') => out.push(0o33),
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let h: String = it.by_ref().take(2).collect();
                let v = u8::from_str_radix(&h, 16)
                    .map_err(|_| format!("\\x{h}: two hex digits expected"))?;
                out.push(v);
            }
            Some(o) => return Err(format!("\\{o}: unknown escape")),
            None => return Err("a backslash at the end".into()),
        }
    }
    Ok(out)
}

pub fn octal(s: &str, max: u64) -> Option<u64> {
    let v = u64::from_str_radix(s, 8).ok()?;
    (v <= max).then_some(v)
}

fn unit(s: &str) -> Option<usize> {
    s.parse::<usize>().ok().filter(|&n| n < UNITS)
}

/// What an argument is called in help and errors.
fn tok_name(t: Tok) -> String {
    match t {
        Lit(w) => w.to_string(),
        Unit(_) => "UNIT".into(),
        OptUnit(_) => "[UNIT]".into(),
        File(_) => "FILE".into(),
        Range => "ADDR[..ADDR]".into(),
        Addr => "ADDR".into(),
        Word => "WORD".into(),
        Words => "WORD...".into(),
        Name(n, _) | Arg(n) => n.into(),
        OptArg(n) | OptName(n, _) => format!("[{n}]"),
        Text => "TEXT".into(),
        OptCount => "[N]".into(),
        Count => "N".into(),
        Flag(f) => format!("[{f}]"),
        Num(f) => format!("[{f} N]"),
        Value(f, n) => format!("[{f} {n}]"),
        Choice(f, names) => format!("[{f} {}]", names.join("|")),
    }
}

fn optional(t: Tok) -> bool {
    matches!(
        t,
        OptUnit(_) | OptArg(_) | OptName(..) | OptCount | Flag(_) | Num(_) | Value(..) | Choice(..)
    )
}

fn opt_matches(t: Tok, x: &str) -> bool {
    match t {
        OptUnit(_) => unit(x).is_some(),
        OptArg(_) => !x.starts_with("--"),
        OptName(_, names) => names.contains(&x),
        OptCount => x.parse::<u64>().is_ok(),
        Flag(f) | Num(f) | Value(f, _) | Choice(f, _) => x == f,
        _ => false,
    }
}

impl<C> Spec<C> {
    /// The usage line of a command.
    pub fn usage(&self) -> String {
        let names: Vec<String> = self.toks.iter().map(|&t| tok_name(t)).collect();
        names.join(" ")
    }

    fn fixed(&self) -> Vec<Tok> {
        self.toks
            .iter()
            .copied()
            .filter(|&t| !optional(t))
            .collect()
    }

    fn optional(&self) -> Vec<Tok> {
        self.toks.iter().copied().filter(|&t| optional(t)).collect()
    }

    /// The number of the word that has a file, for a command with one.
    fn file(&self) -> Option<usize> {
        self.toks.iter().position(|t| matches!(t, File(_)))
    }
}

/// Edit distance, for "did you mean".
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

fn nearest<'a>(x: &str, options: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    options
        .map(|o| (distance(x, o), o))
        .filter(|&(d, o)| d <= 2.max(o.len() / 3))
        .min()
        .map(|(_, o)| o)
}

impl<C> Table<C> {
    fn addr(&self, s: &str) -> Option<(usize, u32)> {
        let (space, rest) = match s.split_once(':') {
            Some((name, rest)) if self.spaces.len() > 1 => {
                (self.spaces.iter().position(|s| s.name == name)?, rest)
            }
            _ => (0, s),
        };
        let last = self.spaces[space].last;
        Some((space, octal(rest, last.into())? as u32))
    }

    /// The value of one fixed argument.
    fn value(&self, t: Tok, x: &str) -> Result<Option<Val>, String> {
        let addr = |x: &str| {
            self.addr(x)
                .ok_or_else(|| format!("an octal address{} expected", self.limit()))
        };
        Ok(Some(match t {
            Lit(l) if x == l => return Ok(None),
            Lit(l) => return Err(format!("\"{l}\" expected")),
            Unit(_) => Val::Unit(unit(x).ok_or("a unit 0 to 7 expected")?),
            File(_) => Val::Path(x.into()),
            Range => {
                let (a, b) = x.split_once("..").unwrap_or((x, x));
                let ((space, a), (_, b)) = (addr(a)?, addr(b)?);
                if b < a {
                    return Err("the range ends before it starts".into());
                }
                Val::Range(space, a, b)
            }
            Addr => {
                let (space, a) = addr(x)?;
                Val::Addr(space, a)
            }
            Word | Words => {
                Val::Word((self.word)(x).ok_or_else(|| format!("{} expected", self.word_text))?)
            }
            Name(_, names) => Val::Name(
                names
                    .iter()
                    .position(|n| *n == x)
                    .ok_or_else(|| format!("one of {} expected", names.join(", ")))?,
            ),
            Text | Arg(_) => Val::Text(x.into()),
            Count => Val::Count(x.parse().map_err(|_| "a decimal number expected")?),
            _ => return Ok(None),
        }))
    }

    /// The last address, for a message, if all spaces have the same.
    fn limit(&self) -> String {
        match self.spaces {
            [one] => format!(" up to {:o}", one.last),
            _ => String::new(),
        }
    }

    /// Match the words against one pattern. On failure: the number of
    /// words that matched, and the error.
    fn matches(&self, s: &Spec<C>, w: &[String]) -> Result<Args, (usize, String)> {
        let mut vals = Vec::new();
        let mut i = 0;
        for t in s.fixed() {
            let Some(x) = w.get(i) else {
                return Err((
                    i,
                    format!("{} expected after \"{}\"", tok_name(t), w.join(" ")),
                ));
            };
            let at = |x: &str, e: String| format!("\"{x}\": {e}");
            vals.extend(self.value(t, x).map_err(|e| (i, at(x, e)))?);
            i += 1;
            while t == Words
                && let Some(x) = w.get(i)
            {
                vals.extend(self.value(t, x).map_err(|e| (i, at(x, e)))?);
                i += 1;
            }
        }
        let opts = s.optional();
        let mut used = Vec::new();
        while let Some(x) = w.get(i) {
            let hit = opts
                .iter()
                .copied()
                .find(|&t| !used.contains(&t) && opt_matches(t, x));
            let Some(t) = hit else {
                return Err((i, format!("\"{x}\": unexpected; usage: {}", s.usage())));
            };
            used.push(t);
            match t {
                OptUnit(_) => vals.push(Val::Unit(unit(x).unwrap_or(0))),
                OptArg(_) => vals.push(Val::Text(x.into())),
                OptName(_, names) => {
                    vals.push(Val::Name(names.iter().position(|n| n == x).unwrap_or(0)));
                }
                OptCount => vals.push(Val::Count(x.parse().unwrap_or(1))),
                Flag(f) => vals.push(Val::Flag(f)),
                Num(f) => {
                    i += 1;
                    let n = w
                        .get(i)
                        .and_then(|n| n.parse::<u64>().ok())
                        .ok_or((i, format!("{f}: a decimal number expected")))?;
                    vals.push(Val::Num(f, n));
                }
                Value(f, name) => {
                    i += 1;
                    let text = w.get(i).ok_or((i, format!("{f}: {name} expected")))?;
                    vals.push(Val::Value(f, text.clone()));
                }
                Choice(f, names) => {
                    i += 1;
                    let name = w.get(i).and_then(|n| names.iter().find(|x| *x == n));
                    let name =
                        name.ok_or((i, format!("{f}: one of {} expected", names.join(", "))))?;
                    vals.push(Val::Choice(f, name));
                }
                _ => {}
            }
            i += 1;
        }
        Ok(Args(vals))
    }

    /// Parse a command line. An empty line is `None`.
    pub fn parse(&self, line: &str) -> Result<Option<Call<C>>, String> {
        let w = self.words(line)?;
        if w.is_empty() {
            return Ok(None);
        }
        let nouns = || self.nouns.iter().map(|&(n, _)| n);
        if !nouns().any(|n| n == w[0]) {
            let hint = nearest(&w[0], nouns())
                .map(|n| format!("; did you mean \"{n}\"?"))
                .unwrap_or_default();
            return Err(format!("unknown noun \"{}\"{hint}", w[0]));
        }
        let mut best: Option<(usize, String)> = None;
        for s in self.commands {
            match self.matches(s, &w) {
                Ok(args) => {
                    return Ok(Some(Call {
                        command: (s.make)(&args)?,
                        halted: s.halted,
                        input: s.input,
                    }));
                }
                Err((n, e)) => {
                    if best.as_ref().is_none_or(|b| n > b.0) {
                        best = Some((n, e));
                    }
                }
            }
        }
        let (n, e) = best.unwrap_or((0, "unknown command".into()));
        // A wrong verb: name the nearest one of the noun.
        if n >= 1 && n < w.len() {
            let verbs = self.commands.iter().filter_map(|s| {
                let lits: Vec<&str> = s
                    .toks
                    .iter()
                    .filter_map(|t| if let Lit(l) = t { Some(*l) } else { None })
                    .collect();
                (lits.first() == Some(&w[0].as_str()) && lits.len() > 1).then(|| lits[1])
            });
            let verbs: Vec<&str> = verbs.collect();
            if !verbs.contains(&w[n].as_str())
                && let Some(v) = nearest(&w[n], verbs.iter().copied())
            {
                return Err(format!("{e}; did you mean \"{v}\"?"));
            }
        }
        Err(e)
    }

    /// The words of a line, with those of a short form in its place.
    fn words(&self, line: &str) -> Result<Vec<String>, String> {
        let mut w = words(line)?;
        if let Some(&(_, long)) = self
            .short
            .iter()
            .find(|s| w.first().is_some_and(|w| w == s.0))
        {
            w.splice(..1, long.split(' ').map(String::from));
        }
        Ok(w)
    }

    /// A line that a person typed, with the complete words. The start of a fixed word is sufficient if only one word can
    /// come there. A script has no such words: a new command can have the same start.
    pub fn expand(&self, line: &str) -> Result<String, String> {
        let mut w = self.words(line)?;
        self.complete_words(&mut w)?;
        Ok(w.iter().map(|x| quote(x)).collect::<Vec<_>>().join(" "))
    }

    fn complete_words(&self, w: &mut [String]) -> Result<(), String> {
        let mut specs: Vec<(&Spec<C>, Vec<Tok>)> =
            self.commands.iter().map(|s| (s, s.fixed())).collect();
        for (i, x) in w.iter_mut().enumerate() {
            let mut found: Vec<&str> = Vec::new();
            for (s, toks) in &specs {
                let optional = |t: &&Tok| matches!(t, OptName(..));
                let known: &[&str] = match toks.get(i).or_else(|| s.toks.iter().find(optional)) {
                    Some(Lit(l)) => std::slice::from_ref(l),
                    Some(Name(_, names) | OptName(_, names)) => names,
                    _ => &[],
                };
                for word in known {
                    if !found.contains(word) && word.starts_with(x.as_str()) && *word != COMPLETE {
                        found.push(word);
                    }
                }
            }
            if !x.is_empty() && !found.contains(&x.as_str()) {
                match found[..] {
                    [] => {}
                    [one] => *x = one.into(),
                    _ => return Err(format!("\"{x}\": one of {}?", found.join(", "))),
                }
            }
            specs.retain(|(_, toks)| toks.get(i).is_none_or(|&t| self.value(t, x).is_ok()));
        }
        Ok(())
    }

    /// The words of a line, and the number of the word that has a file, if the line is a
    /// command with a file.
    pub fn file(&self, line: &str) -> Option<(Vec<String>, usize)> {
        let w = self.words(line).ok()?;
        let s = self.commands.iter().find(|s| self.matches(s, &w).is_ok())?;
        s.file().map(|n| (w, n))
    }

    /// The help text: one line for each command.
    pub fn help(&self) -> String {
        let rows = self.commands.iter().map(|s| (s.usage(), s.help));
        let rows: Vec<(String, &str)> = rows.collect();
        let width = rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
        let mut text: String = rows
            .iter()
            .map(|(u, h)| format!("{u:width$}  {h}\n"))
            .collect();
        text += "\nThe start of a word is sufficient at the prompt, but not in a script. Short forms:\n";
        for (short, long) in self.short {
            text += &format!("{short:width$}  {long}\n");
        }
        text
    }

    /// The document of the commands, for example `console.md` of a machine.
    pub fn markdown(&self) -> String {
        let (title, before, after) = self.markdown;
        let mut s = format!(
            "# {title}\n\n{before}\n\n\
             | Command | Function | Needs a halt |\n|---|---|---|\n"
        );
        for sp in self.commands {
            s += &format!(
                "| `{}` | {} | {} |\n",
                sp.usage().replace('|', "\\|"),
                sp.help.replace('|', "\\|"),
                if sp.halted { "yes" } else { "no" }
            );
        }
        s += &format!("\n{after}\n\n## Short forms\n\n");
        s += "At the prompt, the start of each fixed word is sufficient if no other word has the same start. `quit` \
              needs all its letters. Scripts and the command lines of a shell need the complete words. The forms of this table are good \
              everywhere:\n\n| Short form | Command |\n|---|---|\n";
        for (short, long) in self.short {
            s += &format!("| `{short}` | `{long}` |\n");
        }
        s
    }

    /// The candidates for the word at byte `pos` of `line`, and the byte
    /// where that word starts.
    pub fn complete(&self, line: &str, pos: usize, units: &Units) -> (usize, Vec<Cand>) {
        let head = &line[..pos.min(line.len())];
        let start = head.rfind(char::is_whitespace).map_or(0, |k| k + 1);
        let partial = &head[start..];
        let Ok(mut done) = self.words(&head[..start]) else {
            return (start, Vec::new());
        };
        let _ = self.complete_words(&mut done);
        let mut out: Vec<Cand> = Vec::new();
        let mut push = |value: &str, help: String, space: bool| {
            if value.starts_with(partial) && !out.iter().any(|o| o.value == value) {
                out.push(Cand {
                    value: value.into(),
                    help,
                    space,
                });
            }
        };
        if done.is_empty() {
            for &(n, h) in self.nouns {
                push(n, h.into(), true);
            }
            return (start, out);
        }
        for s in self.commands {
            for t in next_toks(s, &done) {
                match t {
                    Lit(l) => {
                        let last = !s
                            .toks
                            .iter()
                            .skip_while(|&&x| x != Lit(l))
                            .skip(1)
                            .any(|&x| matches!(x, Lit(_)));
                        push(l, if last { s.help.into() } else { String::new() }, true);
                    }
                    Unit(k) | OptUnit(k) => {
                        for (n, d) in units.of(k) {
                            push(&n.to_string(), format!("{} {n}: {d}", k.name()), true);
                        }
                    }
                    Flag(f) | Num(f) | Choice(f, _) => push(f, tok_name(t), true),
                    Name(_, names) | OptName(_, names) => {
                        for n in names {
                            push(n, String::new(), true);
                        }
                    }
                    File(exts) => {
                        for c in files(partial, exts) {
                            push(&c.value, c.help, c.space);
                        }
                    }
                    Range | Addr if self.spaces.len() > 1 => {
                        for s in self.spaces {
                            push(&format!("{}:", s.name), s.help.into(), false);
                        }
                    }
                    _ => {}
                }
            }
        }
        (start, out)
    }
}

/// The units for the completion: number and a description.
#[derive(Clone, Debug, Default)]
pub struct Units {
    pub disk: Vec<(usize, String)>,
    pub tape: Vec<(usize, String)>,
    pub line: Vec<(usize, String)>,
}

impl Units {
    fn of(&self, kind: Unit) -> &[(usize, String)] {
        match kind {
            Unit::Disk => &self.disk,
            Unit::Tape => &self.tape,
            Unit::Line => &self.line,
        }
    }
}

/// A completion candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cand {
    pub value: String,
    pub help: String,
    /// Add a space after the value.
    pub space: bool,
}

/// The tokens of `s` that can come after the words `done`.
fn next_toks<C>(s: &Spec<C>, done: &[String]) -> Vec<Tok> {
    let (fixed, opts) = (s.fixed(), s.optional());
    for (i, x) in done.iter().enumerate() {
        match fixed.get(i) {
            Some(Lit(l)) if x != l => return Vec::new(),
            Some(Unit(_)) if unit(x).is_none() => return Vec::new(),
            Some(_) => {}
            None => {
                // Among the optional words: offer the unused ones.
                let used = &done[fixed.len()..];
                for &t in &opts {
                    match t {
                        Num(f) if used.last().is_some_and(|l| f == l) => return Vec::new(),
                        Choice(f, names) if used.last().is_some_and(|l| f == l) => {
                            return vec![Name("TYPE", names)];
                        }
                        _ => {}
                    }
                }
                return opts
                    .iter()
                    .copied()
                    .filter(|&t| !used.iter().any(|u| opt_matches(t, u)))
                    .collect();
            }
        }
    }
    match fixed.get(done.len()) {
        Some(&t) => vec![t],
        None => opts,
    }
}

/// File candidates for a partial path: directories, and files with one of
/// the extensions.
fn files(partial: &str, exts: &[&str]) -> Vec<Cand> {
    let (dir, prefix) = match partial.rfind('/') {
        Some(k) => (&partial[..=k], &partial[k + 1..]),
        None => ("", partial),
    };
    let read = if dir.is_empty() {
        Path::new(".")
    } else {
        Path::new(dir)
    };
    let Ok(rd) = std::fs::read_dir(read) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
            continue;
        }
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        let ext_ok = Path::new(&name)
            .extension()
            .is_some_and(|x| exts.iter().any(|&e| x == e));
        if is_dir {
            out.push(Cand {
                value: format!("{dir}{name}/"),
                help: "directory".into(),
                space: false,
            });
        } else if ext_ok {
            out.push(Cand {
                value: format!("{dir}{name}"),
                help: String::new(),
                space: true,
            });
        }
    }
    out.sort_by(|a, b| a.value.cmp(&b.value));
    out
}
