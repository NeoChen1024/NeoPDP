//! `neokb11`: the PDP-11/70 emulator (docs/pdp11/architecture.md, "The program").

mod command;
mod control;
mod engine;
mod panel;
mod terminal;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::channel;

use kb11_machine::{MEMORY, MEMORY_MAX, Machine};

use command::Command;
use engine::{Engine, Pace};

const USAGE: &str = "\
Usage: neokb11 [options] [DISK ...]

Run a PDP-11/70. The images of RK05 disks go to the units 0, 1 and so on, and
the system starts from unit 0. The guest writes to the images.

  --ro              do not write to the images
  --memory KIB      the memory, at most 3840 (default 1024)
  --pace PACE       realtime (default): a million instructions a second;
                    fast: as fast as possible
  --script FILE     run the commands of a file; then nothing starts without
                    the command boot
  --control PATH    the socket for neokb11-panel (default: NEOKB11_CONTROL, else
                    neokb11.sock)
  --no-control      no socket
";

struct Options {
    disks: Vec<PathBuf>,
    read_only: bool,
    memory: usize,
    pace: Pace,
    script: Option<PathBuf>,
    control: Option<PathBuf>,
}

fn options(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let control = std::env::var_os("NEOKB11_CONTROL").unwrap_or("neokb11.sock".into());
    let mut o = Options {
        disks: Vec::new(),
        read_only: false,
        memory: MEMORY,
        pace: Pace::Realtime,
        script: None,
        control: Some(control.into()),
    };
    let mut args = args;
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{a}: no value"));
        match a.as_str() {
            "--ro" => o.read_only = true,
            "--memory" => {
                let v = value()?;
                o.memory = match v.parse::<usize>() {
                    Ok(kib @ 8..) if kib * 1024 <= MEMORY_MAX => kib * 1024,
                    _ => return Err(format!("--memory {v}: not a number from 8 to 3840")),
                };
            }
            "--pace" => {
                o.pace = match value()?.as_str() {
                    "realtime" => Pace::Realtime,
                    "fast" => Pace::Fast,
                    v => return Err(format!("--pace {v}: not realtime or fast")),
                }
            }
            "--script" => o.script = Some(value()?.into()),
            "--control" => o.control = Some(value()?.into()),
            "--no-control" => o.control = None,
            _ if a.starts_with('-') => return Err(format!("{a}: not an option")),
            _ => o.disks.push(a.into()),
        }
    }
    Ok(o)
}

fn run(o: Options) -> Result<u8, String> {
    let mut engine = Engine::new(Machine::new(o.memory), o.pace);
    let boot = o.script.is_none() && !o.disks.is_empty();
    for (unit, path) in o.disks.into_iter().enumerate() {
        engine.command(Command::Attach(unit, path, o.read_only))?;
    }
    if let Some(path) = &o.script {
        let name = path.display().to_string();
        let text = std::fs::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
        let steps = command::script(&name, &text)?;
        engine.set_script(name, steps);
    }
    if boot {
        engine.command(Command::Boot(0))?;
    }
    let (requests, queue) = channel();
    if let Some(path) = &o.control {
        control::listen(path, requests.clone())?;
    }
    terminal::start(requests);
    let status = engine.run(&queue);
    terminal::restore();
    if let Some(path) = &o.control {
        let _ = std::fs::remove_file(path);
    }
    Ok(status)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match options(args.into_iter()).and_then(run) {
        Ok(status) => status.into(),
        Err(e) => {
            eprintln!("neokb11: {e}");
            ExitCode::from(2)
        }
    }
}
