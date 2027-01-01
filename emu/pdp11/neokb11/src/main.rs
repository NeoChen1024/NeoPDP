//! `neokb11`: the PDP-11/70 emulator (docs/pdp11/architecture.md, "The program").

mod cmd;
mod config;
mod debug;
mod kb11;
mod panel;
mod processor;
mod slip;
mod stops;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::mpsc::channel;

use engine::program::{self, Front, RunOptions};
use engine::script::Script;
use engine::{Kind, Options, Pace, control};

use cmd::TABLE;
use config::Config;
use kb11::{Engine, Input, Kb11, Own};
use processor::Choice;

const USAGE: &str = "\
usage: neokb11 [OPTION...] DISK...
       neokb11 run [CONFIG] [OPTION...]
       neokb11 console [--control PATH]
       neokb11 ctl [--control PATH] [--json] COMMAND...
       neokb11 help [--markdown]

Run a PDP-11/70. DISK is the image of an RK05, an RP06, an RP07 or an RA92; its
size decides.
The images go to the units 0, 1 and so on, and the system starts from unit 0. The
guest writes to the images. `run` takes the images from CONFIG
(docs/common/engine.md). Without an image, the unit 3 is an empty RD53 in memory,
which ends with the program.

  --ro              do not write to the images
  --memory KIB      the memory, 8 to 3840 (default 3840)
  --cpu CPU         the processor: soft, the emulator (default), or pl, the core in the
                    PL of the PYNQ-Z2. A record is good for both
  --pl-model FILE   the Verilator model of the core in place of the board
  --pace PACE       normal: as fast as possible, and the line clock follows the
                    clock of the host; realtime: the instructions of --mips a second;
                    fast: as fast as possible, and the clock counts instructions.
                    The default is normal, or fast with --script or --replay
  --mips N          a second of the line clock has N million instructions, 0.001 to
                    1000 (default 1); not with --pace normal. With a low N, the
                    clock of --pace fast is ahead of real time
  --no-idle         do each instruction of a loop that only waits
  --script FILE     run the commands of a file; then the system starts only with
                    the command `boot disk`, or with [boot] in CONFIG
  --control PATH    the control socket (default: neokb11.sock in the directory of
                    CONFIG, or in the current directory)
  --no-control      no control socket
  --record FILE     write the inputs with their times; not with --pace normal
  --replay FILE     repeat a run from its record; it needs copies of the images
                    as at the start of that run
  --stats           the number of instructions, the time and a hash of the state

On the terminal, Ctrl-] opens the operator prompt; `help` there lists the commands.
`console` and `ctl` use NEOKB11_CONTROL, or neokb11.sock in the current directory, if
--control is not given.
";

/// The last unit of the UDA50. 2.11BSD has /tmp there.
const SCRATCH_UNIT: usize = 3;

#[derive(Default)]
struct RunArgs {
    config: Option<PathBuf>,
    disks: Vec<PathBuf>,
    run: RunOptions,
    read_only: bool,
    memory: Option<usize>,
    cpu: Option<processor::Kind>,
    pl_model: Option<PathBuf>,
}

/// `config`: the argument is a configuration file and not a disk.
fn run_args(args: &[String], config: bool) -> Result<RunArgs, String> {
    let mut r = RunArgs::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if r.run.take(a, &mut || it.next().cloned())? {
            continue;
        }
        match a.as_str() {
            "--ro" => r.read_only = true,
            "--cpu" => {
                let name = it.next().map_or("", String::as_str);
                r.cpu = Some(processor::Kind::parse(name)?);
            }
            "--pl-model" => {
                let file = it.next().ok_or("--pl-model needs a file")?;
                r.pl_model = Some(file.into());
            }
            "--memory" => {
                let kib = it.next().and_then(|v| v.parse().ok());
                r.memory = Some(kib.ok_or("--memory needs a number of KiB")?);
            }
            x if x.starts_with('-') => return Err(format!("unknown option {x}\n{USAGE}")),
            x if !config => r.disks.push(x.into()),
            x if r.config.is_none() => r.config = Some(x.into()),
            _ => return Err(format!("one configuration file only\n{USAGE}")),
        }
    }
    r.run.check()?;
    if r.run.replay.is_some() && (r.memory.is_some() || r.read_only || !r.disks.is_empty()) {
        return Err("a replay takes the memory and the images from its record".into());
    }
    Ok(r)
}

fn run(a: RunArgs) -> Result<i32, String> {
    let cfg = match &a.config {
        Some(p) => Config::load(p)?,
        None => Config::default(),
    };
    let connections = cfg.dz11.is_some() || cfg.slip.is_some() || cfg.deuna.is_some();
    let options = Options {
        pace: a.run.pace(connections)?,
        idle: !a.run.no_idle,
        record: a.run.record.clone(),
        replay: a.run.replay.clone(),
    };
    let choice = Choice {
        kind: a.cpu.or(cfg.machine.cpu).unwrap_or_default(),
        model: a.pl_model,
    };
    if a.run.per_ms.is_some() && options.pace == Pace::Normal {
        return Err("--mips needs --pace fast or realtime: with normal, the line clock follows the clock of the host".into());
    }
    let mut e = Engine::new(Kb11::new(choice)?, options)?;
    // The configuration is an input too: a replay has it in its record.
    if !e.replaying() {
        if let Some(kib) = a.memory.or(cfg.machine.memory_kib) {
            e.own_input(Own::Memory { kib })?;
        }
        if let Some(per_ms) = a.run.per_ms {
            e.own_input(Own::Rate { per_ms })?;
        }
        if cfg.slip.is_some() {
            e.own_input(Own::SerialLine)?;
        }
        if let Some(c) = &cfg.deuna {
            let address = Kb11::ethernet_network(c)?.guest_station();
            e.own_input(Own::Deuna(address))?;
        }
        let dir = &cfg.dir;
        let units = [(Kind::Disk, &cfg.disk), (Kind::Tape, &cfg.tape)];
        let units = units.into_iter().flat_map(|(kind, units)| {
            engine::config::units(units).map(move |(unit, i)| {
                let path = dir.join(&i.image);
                (kind, unit, path, i.read_only, i.kind.clone())
            })
        });
        let disks = a.disks.iter().cloned().enumerate();
        let disks = disks.map(|(unit, path)| (Kind::Disk, unit, path, false, None));
        for (kind, unit, path, read_only, model) in units.chain(disks) {
            e.input(Input::Attach {
                kind,
                unit,
                path: std::path::absolute(path).map_err(|x| x.to_string())?,
                read_only: read_only || a.read_only,
                create: false,
                model,
                sha256: None,
            })?;
        }
        if e.images[Kind::Disk as usize][SCRATCH_UNIT].is_none() {
            e.own_input(Own::Scratch { unit: SCRATCH_UNIT })?;
        }
        let short = !a.disks.is_empty() && a.run.script.is_none();
        let boot = cfg.boot.map(|b| (b.device, b.unit));
        if let Some((device, unit)) = boot.or(short.then_some((Kind::Disk, 0))) {
            e.own_input(Own::Boot { device, unit })?;
        }
    }
    if let Some(p) = &a.run.script {
        e.set_script(Script::load(&TABLE, p)?, true);
    }
    let requests = channel();
    if a.run.takes_requests(connections) && !e.replaying() {
        e.requests = Some(requests.0.clone());
        if let Some(d) = &cfg.dz11 {
            for (line, address) in d.addresses()?.iter().enumerate() {
                eprintln!("neokb11: {}", e.dz_listen(line, address)?);
            }
        }
        if let Some(c) = &cfg.slip {
            eprintln!("neokb11: {}", e.m.slip_open(c, requests.0.clone())?);
        }
        if let Some(c) = &cfg.deuna {
            let text = e.m.ethernet_open(c, requests.0.clone())?;
            eprintln!("neokb11: {text}");
        }
    }
    let control = (!a.run.no_control).then(|| {
        let file = cfg.control.socket.clone();
        let file = file.unwrap_or_else(|| control::socket_name::<Kb11>().into());
        a.run.control.clone().unwrap_or_else(|| cfg.dir.join(file))
    });
    let front = Front {
        terminal: a.run.interactive(),
        control,
        stats: a.run.stats,
    };
    program::run(e, requests, front)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    let code = match args.first().map(String::as_str) {
        Some("console") => control::console::<Kb11>(rest),
        Some("ctl") => control::ctl::<Kb11>(rest),
        Some("run") => run_args(rest, true).and_then(run),
        Some("help") if rest.first().is_some_and(|a| a == "--markdown") => {
            print!("{}", TABLE.markdown());
            Ok(0)
        }
        Some("help" | "--help" | "-h") => {
            println!("{USAGE}\nOperator commands:\n{}", TABLE.help());
            Ok(0)
        }
        None => {
            eprint!("{USAGE}");
            Ok(2)
        }
        _ => run_args(&args, false).and_then(run),
    };
    std::process::exit(code.unwrap_or_else(|e| {
        eprintln!("neokb11: {e}");
        2
    }));
}
