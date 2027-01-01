//! A machine for the tests of the engine. It counts, and it prints texts at given counts.

use std::collections::VecDeque;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use front_panel::Layout;
use serde::{Deserialize, Serialize};
use unibus_devices::dz11::Dz11;

use crate::command::{self, Space, Spec, Table, Tok::*, octal};
use crate::{Call, Command, Engine, Input, Kind, Machine, Options, Pace, Reply, Request, Requests};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Deposit(u32, Vec<u64>),
    Set(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Own {
    Word { addr: u32, word: u64 },
}

pub static TABLE: Table<Cmd> = Table {
    commands: &[
        Spec::HELP,
        Spec::CTY,
        Spec::QUIT,
        Spec::CPU_HALT,
        Spec::CPU_CONTINUE,
        Spec::CPU_STEP,
        Spec::DISK_ATTACH,
        Spec::DISK_DETACH,
        Spec::SEND,
        Spec::EXPECT,
        Spec::SCRIPT_RUN,
        Spec {
            toks: &[Lit("mem"), Lit("deposit"), Addr, Words],
            help: "Write words",
            halted: true,
            input: true,
            make: |a| {
                Ok(Command::Machine(Cmd::Deposit(
                    a.addr().1,
                    a.words().collect(),
                )))
            },
        },
        Spec {
            toks: &[Lit("knob"), Name("POSITION", &["left", "right"])],
            help: "Turn the knob",
            halted: false,
            input: false,
            make: |a| Ok(Command::Machine(Cmd::Set(a.name()))),
        },
    ],
    nouns: &[
        ("cpu", "The processor"),
        ("cty", "The terminal"),
        ("disk", "The disks"),
        ("expect", "Wait for text"),
        ("help", "List the commands"),
        ("knob", "The knob"),
        ("mem", "The memory"),
        ("quit", "End the program"),
        ("script", "Run a script"),
        ("send", "Type text"),
    ],
    short: &[command::SHOW, command::STEP, command::CONTINUE],
    spaces: &[Space {
        name: "",
        help: "",
        last: 7,
    }],
    word: |s| octal(s, 0o177777),
    word_text: "an octal word",
    markdown: ("Operator console commands", "Before.", "After."),
};

static LAYOUT: Layout = Layout {
    lamps: 0,
    tau_ms: 1,
    sweep: 1,
    signals: &[],
    palette: &[],
    lamp_off: [0; 4],
    lamp_on: [0; 4],
    segment: [0; 2],
    shape: [0; 256],
    level: [0; 256],
    map: "",
    tiles: "",
};

pub struct Toy {
    pub count: u64,
    pub memory: [u64; 8],
    /// The texts that wait for their counts.
    pub prints: VecDeque<(u64, &'static [u8])>,
    output: Vec<u8>,
    last: u64,
    /// The texts from the host with their counts.
    pub typed: Vec<(u64, Vec<u8>)>,
    /// At this count, another part of the program sends a key and `quit`.
    asks: Option<(u64, Requests<Toy>)>,
    dz: Dz11,
}

impl Toy {
    pub fn new(prints: &[(u64, &'static [u8])]) -> Toy {
        Toy {
            count: 0,
            memory: [0; 8],
            prints: prints.iter().copied().collect(),
            output: Vec::new(),
            last: 0,
            typed: Vec::new(),
            asks: None,
            dz: Dz11::new(1000),
        }
    }
}

/// An engine with a [`Toy`] that stops at no count.
pub fn engine(
    prints: &[(u64, &'static [u8])],
    record: Option<PathBuf>,
    replay: Option<PathBuf>,
) -> Engine<Toy> {
    let options = Options {
        pace: Pace::Fast,
        idle: true,
        record,
        replay,
    };
    Engine::new(Toy::new(prints), options).unwrap()
}

impl Machine for Toy {
    type Command = Cmd;
    type Input = Own;
    type Request = ();

    const NAME: &'static str = "toy";
    const TABLE: &'static Table<Cmd> = &TABLE;
    const PANEL: &'static Layout = &LAYOUT;
    const ESCAPES: &'static [u8] = &[0o35];
    const QUIET: u64 = 500;

    fn batch(&self) -> Option<u64> {
        Some(1000)
    }

    fn count(&self) -> u64 {
        self.count
    }

    fn virtual_ns(&self) -> u64 {
        self.count
    }

    fn step(&mut self) -> Result<(), String> {
        self.count += 1;
        while let Some(&(at, text)) = self.prints.front()
            && at <= self.count
        {
            self.output.extend(text);
            self.last = self.count;
            self.prints.pop_front();
        }
        if let Some((_, requests)) = self.asks.take_if(|a| a.0 == self.count) {
            let _ = requests.send(Request::Keys(b"k".to_vec()));
            let (reply, _) = std::sync::mpsc::channel();
            let _ = requests.send(Request::Command {
                call: Call::QUIT,
                from: 0,
                reply,
            });
        }
        Ok(())
    }

    fn step_idle(&mut self, _limit: u64, _: &AtomicBool) -> Result<u64, String> {
        self.step().map(|()| 0)
    }

    fn output(&self) -> &[u8] {
        &self.output
    }

    fn type_text(&mut self, text: &[u8]) {
        self.typed.push((self.count, text.to_vec()));
    }

    fn input_taken(&self) -> bool {
        true
    }

    fn quiet_at(&self, quiet: u64) -> Option<u64> {
        Some(self.last + quiet)
    }

    fn quiet_bound(&self, quiet: u64) -> u64 {
        self.last + quiet
    }

    fn place(&self) -> String {
        format!("count {}", self.count)
    }

    fn resume(&mut self) {}

    fn show(e: &Engine<Self>) -> Reply {
        Reply::ok(e.state(), serde_json::Value::Null)
    }

    fn attach(
        &mut self,
        kind: Kind,
        _: usize,
        _: File,
        _: bool,
        _: Option<&str>,
    ) -> Result<(), String> {
        match kind {
            Kind::Disk => Ok(()),
            Kind::Tape => Err("no tapes".into()),
        }
    }

    fn detach(&mut self, _: Kind, _: usize) -> Result<(), String> {
        Ok(())
    }

    fn create(_: Kind, path: &Path, _: Option<&str>) -> Result<(), String> {
        crate::new_image(path, 0)
    }

    fn lines(&mut self) -> &mut Dz11 {
        &mut self.dz
    }

    fn command(e: &mut Engine<Self>, command: Cmd) -> Reply {
        if let Cmd::Deposit(addr, words) = command {
            for (addr, word) in (addr..).zip(words) {
                if let Err(t) = e.own_input(Own::Word { addr, word }) {
                    return Reply::err(t);
                }
            }
        }
        Reply::ok("", serde_json::Value::Null)
    }

    fn apply(e: &mut Engine<Self>, input: Own) -> Result<String, String> {
        let Own::Word { addr, word } = input;
        let w = e.m.memory.get_mut(addr as usize).ok_or("no memory")?;
        *w = word;
        Ok(String::new())
    }

    fn request(_: &mut Engine<Self>, (): ()) {}

    fn lamps(_: &mut Engine<Self>, _: Instant) {}
}

mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;
    use crate::Stamped;
    use crate::control::absolutize;
    use crate::script::Script;

    fn call(line: &str) -> Call<Cmd> {
        TABLE.parse(line).unwrap().unwrap()
    }

    fn error(line: &str) -> String {
        TABLE.parse(line).unwrap_err()
    }

    /// Run until the processor stops or a `quit` comes.
    fn serve(e: &mut Engine<Toy>) {
        let (tx, rx) = crate::requests::<Toy>();
        drop(tx);
        e.serve(&rx);
    }

    // The batch has 1000 steps. A request in the middle of it does not wait for its end.
    #[test]
    fn a_request_ends_the_batch() {
        let mut e = engine(&[], None, None);
        let (tx, rx) = crate::requests::<Toy>();
        e.m.asks = Some((300, tx));
        e.start_running();
        e.serve(&rx);
        assert_eq!(e.m.typed, [(300, b"k".to_vec())]);
        assert_eq!(e.m.count, 300);
    }

    #[test]
    fn the_arguments_of_a_machine() {
        let c = call("mem deposit 2 1 2 177777");
        assert_eq!(
            c.command,
            Command::Machine(Cmd::Deposit(2, vec![1, 2, 0o177777]))
        );
        assert!(c.halted && c.input);
        assert_eq!(call("knob right").command, Command::Machine(Cmd::Set(1)));
        assert_eq!(
            error("mem deposit 2"),
            "WORD... expected after \"mem deposit 2\""
        );
        assert_eq!(
            error("mem deposit 2 1 200000"),
            "\"200000\": an octal word expected"
        );
        assert_eq!(
            error("mem deposit 10 1"),
            "\"10\": an octal address up to 7 expected"
        );
        assert_eq!(error("knob up"), "\"up\": one of left, right expected");
        // A machine with one address space has no prefixes.
        assert!(TABLE.parse("mem deposit phys:1 1").is_err());
        let values = |line: &str| -> Vec<String> {
            let found = TABLE.complete(line, line.len(), &Default::default()).1;
            found.into_iter().map(|c| c.value).collect()
        };
        assert_eq!(values("knob "), ["left", "right"]);
        assert!(values("mem deposit ").is_empty());
    }

    #[test]
    fn the_document_has_each_command() {
        let t = TABLE.markdown();
        assert!(t.starts_with("# Operator console commands\n\nBefore.\n\n| Command |"));
        assert!(t.contains("| `mem deposit ADDR WORD...` | Write words | yes |\n"));
        assert!(t.contains("| `knob POSITION` | Turn the knob | no |\n"));
        assert!(t.contains("\n\nAfter.\n"));
        assert!(t.ends_with("| `c` | `cpu continue` |\n"));
    }

    #[test]
    fn few_keys() {
        assert_eq!(call("s 5").command, Command::CpuStep(5));
        let typed = |line: &str| TABLE.expand(line);
        for (line, complete) in [
            ("s", "cpu step"),
            ("cp st 3", "cpu step 3"),
            ("me dep 2 1 7", "mem deposit 2 1 7"),
            ("kn l", "knob left"),
            ("di 0 a a.dsk --ro", "disk 0 attach a.dsk --ro"),
            // The text of a command stays as it is.
            ("exp \"a \\\" b\"", "expect \"a \\\" b\""),
            ("send c", "send c"),
            // One wrong key does not end the run, and an unknown word gives the usual error.
            ("q", "q"),
            ("quit", "quit"),
            ("cpu fly", "cpu fly"),
        ] {
            assert_eq!(typed(line).unwrap(), complete, "{line}");
        }
        assert_eq!(typed("s 5").unwrap(), "cpu step 5");
        assert_eq!(typed("sc").unwrap(), "script");
        assert_eq!(
            TABLE.expand("disk 0").map_err(|_| ()).unwrap(),
            "disk 0",
            "the end is missing: the usual error"
        );
        // A script needs the complete words.
        assert!(error("cp st").starts_with("unknown noun \"cp\""));
        let values = |line: &str| -> Vec<String> {
            let found = TABLE.complete(line, line.len(), &Default::default()).1;
            found.into_iter().map(|c| c.value).collect()
        };
        assert_eq!(values("kn "), ["left", "right"]);
    }

    // The server has another current directory than the client.
    #[test]
    fn absolute_files() {
        let here = std::env::current_dir().unwrap();
        assert_eq!(
            absolutize::<Toy>("disk 0 attach a.dsk --ro"),
            format!("disk 0 attach {}/a.dsk --ro", here.display())
        );
        assert_eq!(
            absolutize::<Toy>("disk 0 attach \"/a b.dsk\""),
            "disk 0 attach \"/a b.dsk\""
        );
        assert_eq!(absolutize::<Toy>("send \"a.dsk\""), "send \"a.dsk\"");
    }

    // The form of a record: the inputs of a machine look as the common ones.
    #[test]
    fn the_form_of_a_record() {
        for (input, text) in [
            (Input::Halt, r#""halt""#),
            (Input::Step(3), r#"{"step":3}"#),
            (Input::Cty(vec![7]), r#"{"cty":[7]}"#),
            (
                Input::Machine(Own::Word { addr: 1, word: 2 }),
                r#"{"word":{"addr":1,"word":2}}"#,
            ),
        ] {
            let line = format!(r#"{{"count":5,"input":{text}}}"#);
            let s = Stamped { count: 5, input };
            assert_eq!(serde_json::to_string(&s).unwrap(), line);
            let back: Stamped<Own> = serde_json::from_str(&line).unwrap();
            assert_eq!((back.count, back.input), (5, s.input));
        }
    }

    // `expect` matches at the count that prints the text, without the parity bit, and `send` comes when the
    // output was quiet for QUIET. The replay gives the same counts, also with a batch
    // of another length.
    #[test]
    fn a_script_and_its_replay() {
        let dir = std::env::temp_dir().join(format!("engine-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let record = dir.join("run.rec");
        let prints: &[(u64, &'static [u8])] = &[(1234, b"log"), (1300, b"in: "), (4000, b"\xefk")];
        let script = "mem deposit 1 5\ncpu continue\nexpect \"in:\"\nsend \"me\\r\"\n\
                      expect ok\ncpu halt\nquit\n";
        let mut a = engine(prints, Some(record.clone()), None);
        a.set_script(Script::parse(&TABLE, "t", script).unwrap(), true);
        serve(&mut a);
        let state = |e: &Engine<Toy>| (e.m.count, e.m.memory, e.m.typed.clone(), e.exit);
        assert_eq!(
            state(&a),
            (
                4000,
                [0, 5, 0, 0, 0, 0, 0, 0],
                vec![(1800, b"me\r".to_vec())],
                0
            )
        );
        let mut b = engine(prints, None, Some(record));
        serve(&mut b);
        assert_eq!(state(&a), state(&b));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_script_that_fails_ends_the_run() {
        let mut e = engine(&[], None, None);
        let s = Script::parse(&TABLE, "t", "cpu continue\nexpect x --steps 5000\n").unwrap();
        e.set_script(s, true);
        serve(&mut e);
        assert_eq!((e.m.count, e.exit), (5000, 1));
        // The output of a stopped processor is never quiet for long enough.
        let mut e = engine(&[], None, None);
        let s = Script::parse(&TABLE, "t", "send x\n").unwrap();
        e.set_script(s, true);
        serve(&mut e);
        assert_eq!((e.m.count, e.exit), (0, 1));
    }

    // After 5 s in which the machine did not run, it does not run faster.
    #[test]
    fn a_late_machine_does_not_catch_up() {
        let mut e = engine(&[], None, None);
        e.opts.pace = Pace::Realtime;
        e.start_running();
        e.base.0 -= Duration::from_secs(5);
        let s = Script::parse(&TABLE, "t", "expect x --steps 3000\n").unwrap();
        e.set_script(s, true);
        serve(&mut e);
        assert!(e.base.0.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn the_lines_of_a_script() {
        let s = Script::parse(&TABLE, "t", "# text\ncpu halt\n\nsend \"a\\r\"\nquit\n").unwrap();
        let lines: Vec<usize> = s.steps.iter().map(|x| x.0).collect();
        assert_eq!(lines, [2, 4, 5]);
        assert_eq!(s.steps[1].1.command, Command::CtySend(b"a\r".to_vec()));
        for (text, start) in [
            ("cpu halt\ndisk 9 detach\n", "t:2: "),
            ("cty\n", "t:1: cty has no use"),
        ] {
            let e = Script::parse(&TABLE, "t", text).err().unwrap();
            assert!(e.starts_with(start), "{e}");
        }
    }

    // A replay takes no input from a command, and the machine keeps an error of its own.
    #[test]
    fn refused_commands() {
        let ask = |e: &mut Engine<Toy>, line: &str| {
            let (tx, rx) = channel();
            e.command(call(line), 0, tx);
            rx.try_recv().unwrap().0
        };
        let mut e = engine(&[], None, None);
        assert!(ask(&mut e, "mem deposit 7 1").ok);
        assert_eq!(ask(&mut e, "mem deposit 7 1 2").text, "no memory");
        assert!(ask(&mut e, "cpu continue").ok);
        assert!(!ask(&mut e, "mem deposit 7 1").ok, "the processor runs");
        let dir = std::env::temp_dir().join(format!("engine-refuse-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let record = dir.join("empty.rec");
        std::fs::write(&record, "").unwrap();
        let mut e = engine(&[], None, Some(record));
        assert_eq!(ask(&mut e, "cpu halt").text, "a replay takes no inputs");
        assert!(ask(&mut e, "help").ok);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
