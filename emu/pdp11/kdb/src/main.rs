//! `kdb`: the debugger for the programs in `neokb11` (docs/pdp11/debugger.md).

use std::io::{BufRead, IsTerminal};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, poll, read};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use engine::terminal;
use reedline::Signal;

use kdb::{Kdb, Key, TABLE};

const USAGE: &str = "\
usage: kdb [OPTION...] [FILE[:MODE]...]
       kdb help [--markdown]

Look at the programs in a neokb11 that runs, and stop them. FILE is an executable file with
names, for the program in a MODE: kernel (default), super or user. The lines of its source
come from FILE.kdbg.

  --control PATH    the control socket (default: the variable NEOKB11_CONTROL, or neokb11.sock)
  --source DIR      a directory with files of the source; more than one is possible
  -c COMMAND        do this command and end; more than one is possible

Without a terminal, the commands come from the standard input.
";

/// The keys while the machine runs: Ctrl-C and Enter.
fn keys(time: Duration) -> Option<Key> {
    let end = Instant::now() + time;
    if enable_raw_mode().is_err() {
        std::thread::sleep(time);
        return None;
    }
    let mut key = None;
    while key.is_none() && poll(end.saturating_duration_since(Instant::now())).unwrap_or(false) {
        if let Ok(Event::Key(KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
            ..
        })) = read()
        {
            key = match code {
                KeyCode::Char('c') if modifiers == KeyModifiers::CONTROL => Some(Key::Halt),
                KeyCode::Enter => Some(Key::Leave),
                _ => None,
            };
        }
    }
    let _ = disable_raw_mode();
    key
}

/// Does a line, and shows its answer. The result is false after an error.
fn command(kdb: &mut Kdb, line: &str) -> bool {
    match kdb.command(line) {
        Ok(text) => {
            let text = text.trim_end();
            if !text.is_empty() {
                println!("{text}");
            }
            true
        }
        Err(e) => {
            eprintln!("error: {}", e.trim_end());
            false
        }
    }
}

fn run() -> Result<bool, String> {
    let (mut control, mut sources, mut commands) = (None, Vec::new(), Vec::new());
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or(format!("{a}: a value expected"));
        match a.as_str() {
            "help" | "--help" | "-h" => {
                let markdown = args.next().is_some_and(|a| a == "--markdown");
                match markdown {
                    true => print!("{}", TABLE.markdown()),
                    false => print!("{USAGE}\nCommands:\n\n{}", TABLE.help()),
                }
                return Ok(true);
            }
            "--control" => control = Some(PathBuf::from(value()?)),
            "--source" => sources.push(value()?),
            "-c" => commands.push(value()?),
            _ if a.starts_with('-') => return Err(format!("{a}: unknown option\n\n{USAGE}")),
            _ => files.push(a),
        }
    }
    let control = control
        .or_else(|| std::env::var_os("NEOKB11_CONTROL").map(PathBuf::from))
        .unwrap_or_else(|| "neokb11.sock".into());
    let terminal = commands.is_empty() && std::io::stdin().is_terminal();
    let mut kdb = Kdb::connect(&control, terminal.then_some(keys as _))?;
    for directory in sources {
        kdb.add_source(directory.into());
    }
    for file in files {
        println!("{}", kdb.load_file(&file)?);
    }
    if !commands.is_empty() {
        return Ok(commands.iter().all(|c| command(&mut kdb, c)));
    }
    if !terminal {
        let mut good = true;
        for line in std::io::stdin().lock().lines() {
            let line = line.map_err(|e| e.to_string())?;
            if line.trim() == "quit" {
                break;
            }
            good &= command(&mut kdb, &line);
        }
        return Ok(good);
    }
    command(&mut kdb, "cpu show");
    let mut editor = terminal::editor(&TABLE, Default::default());
    let prompt = terminal::prompt("kdb");
    loop {
        match editor.read_line(&prompt) {
            Ok(Signal::Success(line)) if line.trim() == "quit" => return Ok(true),
            Ok(Signal::Success(line)) => match kdb.typed(&line) {
                Ok(line) => {
                    command(&mut kdb, &line);
                }
                Err(e) => eprintln!("error: {e}"),
            },
            Ok(Signal::CtrlC(_)) => {}
            Ok(_) => return Ok(true),
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::FAILURE,
        Err(e) => {
            eprintln!("kdb: {e}");
            std::process::ExitCode::from(2)
        }
    }
}
