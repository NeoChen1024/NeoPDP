//! The program `neoks10` (docs/pdp10/emulator.md, "Command line").

mod chaos;
mod checkpoint;
mod cmd;
mod config;
mod cpu;
mod debug;
mod image;
mod input;
mod ks10;
mod nat;
mod network;
mod panel;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::mpsc::channel;

use config::{Config, MachineCfg};
use engine::program::{self, Front, RunOptions};
use engine::script::Script;
use engine::{Kind, Options, Pace, control};
use input::Own;
use ks10::{Engine, Input, Ks10};
use ks10_machine::time::Increment;

const USAGE: &str = "\
usage: neoks10 run [CONFIG] [--control PATH | --no-control] [--record FILE]
                   [--replay FILE] [--script FILE] [--pace normal|fast|realtime]
                   [--no-idle] [--cpu soft|uop|pl] [--mips N] [--ucycle-ns T]
                   [--stats] [--checkpoint FILE] [--microcode FILE]
                   [--pl-model PROGRAM]
       neoks10 console [--control PATH]
       neoks10 ctl [--control PATH] [--json] COMMAND...
       neoks10 help [--markdown]
       neoks10 image create rp06|tape FILE

In `run`, Ctrl-] opens the operator prompt; `help` there lists the commands.
Pace: `normal` takes the clock of the KS10 from the wall clock (as SIMH
does) and cannot be recorded; `fast` does not wait; `realtime` keeps the
virtual time to the wall clock. `run` with a terminal or a control socket
uses `normal`; with --record it needs --pace fast or realtime. A run with
--script or --replay, or with neither a terminal nor a socket, uses
`fast`.
`run` listens on the control socket neoks10.sock in the directory of CONFIG
(or the current directory). `console` and `ctl` use NEOKS10_CONTROL, or
neoks10.sock in the current directory, if --control is not given.
`--cpu` selects the processor: `soft`, the software processor (default),
`uop`, the microcode-level model, or `pl`, the pipelined core in the PL of the
board. `--pl-model PROGRAM` takes the Verilator model of its logic (tb_pl)
in place of the board. `--mips N` is the rate of `soft` and `pl`: N
instructions for each µs of virtual time (default 1 for `soft` and 25 for `pl`,
at most 3 decimals, up to 1000). It sets the rate of the clock in `fast` and `realtime`, and
of the idle passes in `normal`. `--ucycle-ns T` is the time of `uop`: each
microcycle is T ns of virtual time, a whole number or a fraction N/D
(default 40; for example 250 or 10/3). In `normal`, `uop` takes the clock
from the wall clock. These options override `[machine]` of CONFIG. A
replay takes them from its record; `--cpu soft` or `--cpu pl` with --replay
runs the record of one of these two processors on the other one.
`--microcode FILE` loads the control RAM of `--cpu uop` from a RAM file, a
MICRO listing or a MICRO load file (.ULD) before the first instruction, as `microcode load` does;
it overrides `[machine] microcode` of CONFIG. Without it, the control RAM
has the ITS microcode. `boot disk` and `boot tape` load the microcode of
the disk or the tape, unless they have --keep-microcode.
`--checkpoint FILE` starts the run from a checkpoint (`checkpoint save`):
it takes the images, the time setting and the state from it, so CONFIG and
the options must not give images, a boot, a rate or a ucycle_ns. A
checkpoint of the other processor keeps the default time setting of the
processor that loads it. A writable image runs on
a working copy FILE.diskN.run, made again at each load.
`image create` makes a new empty image; the file must not exist.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("run") => run(&args[1..]),
        Some("console") => control::console::<Ks10>(&args[1..]),
        Some("ctl") => control::ctl::<Ks10>(&args[1..]),
        Some("image") => image::cli(&args[1..]),
        Some("help") => {
            if args.get(1).is_some_and(|a| a == "--markdown") {
                print!("{}", cmd::TABLE.markdown());
            } else {
                println!("{USAGE}\n\nOperator commands:\n{}", cmd::TABLE.help());
            }
            Ok(0)
        }
        _ => {
            eprintln!("{USAGE}");
            Ok(2)
        }
    };
    match code {
        Ok(c) => std::process::exit(c),
        Err(e) => {
            eprintln!("neoks10: {e}");
            std::process::exit(2);
        }
    }
}

#[derive(Default)]
struct RunArgs {
    config: Option<PathBuf>,
    run: RunOptions,
    no_idle: bool,
    /// `--cpu`.
    cpu: Option<cpu::Kind>,
    /// `--mips`, as instructions for each millisecond of virtual time.
    per_ms: Option<u64>,
    /// `--ucycle-ns`.
    ucycle: Option<Increment>,
    checkpoint: Option<PathBuf>,
    microcode: Option<PathBuf>,
    /// `--pl-model`.
    pl_model: Option<PathBuf>,
}

/// The rate of the core in the PL if none is given, near its speed at 100 MHz
/// (docs/pdp10/core.md, "The speed of the core now"). It gives the ticks of the 1 ms
/// clock with `--pace fast`, and the length of a batch with `--pace normal`.
const PL_PER_MS: u64 = 25_000;

fn run_args(args: &[String]) -> Result<RunArgs, String> {
    let mut r = RunArgs::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if r.run.take(a, &mut || it.next().cloned())? {
            continue;
        }
        let mut value = |name: &str| {
            it.next()
                .map(PathBuf::from)
                .ok_or_else(|| format!("{name} needs a file"))
        };
        match a.as_str() {
            "--no-idle" => r.no_idle = true,
            "--mips" => r.per_ms = Some(per_ms(it.next().map_or("", String::as_str))?),
            "--ucycle-ns" => {
                let t = it.next().map_or("", String::as_str);
                r.ucycle = Some(Increment::parse(t).map_err(|e| format!("--ucycle-ns {e}"))?);
            }
            "--cpu" => r.cpu = Some(cpu::Kind::parse(it.next().map_or("", String::as_str))?),
            "--checkpoint" => r.checkpoint = Some(value("--checkpoint")?),
            "--microcode" => r.microcode = Some(value("--microcode")?),
            "--pl-model" => r.pl_model = Some(value("--pl-model")?),
            "--trace" => {
                return Err(format!("{a} is not in this version yet"));
            }
            x if x.starts_with('-') => return Err(format!("unknown option {x}\n{USAGE}")),
            x => {
                if r.config.is_some() {
                    return Err(format!("one configuration file only\n{USAGE}"));
                }
                r.config = Some(PathBuf::from(x));
            }
        }
    }
    r.run.check()?;
    let replay = r.run.replay.is_some();
    if r.per_ms.is_some() && replay {
        return Err("--mips with --replay is not possible: the record has the rate".into());
    }
    if r.ucycle.is_some() && replay {
        return Err("--ucycle-ns with --replay is not possible: the record has it".into());
    }
    if r.microcode.is_some() && replay {
        return Err(
            "--microcode with --replay is not possible: the record has the microcode".into(),
        );
    }
    Ok(r)
}

/// `--mips N`: N instructions for each µs, with at most 3 decimals, as
/// instructions for each millisecond.
fn per_ms(s: &str) -> Result<u64, String> {
    let bad = || format!("--mips \"{s}\": a number of 0.001 to 1000 with at most 3 decimals");
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    if int.is_empty() && frac.is_empty() || !digits(int) || !digits(frac) || frac.len() > 3 {
        return Err(bad());
    }
    let int: u64 = if int.is_empty() {
        0
    } else {
        int.parse().map_err(|_| bad())?
    };
    let frac: u64 = format!("{frac:0<3}").parse().map_err(|_| bad())?;
    let n = int
        .checked_mul(1000)
        .and_then(|n| n.checked_add(frac))
        .ok_or_else(bad)?;
    if !(1..=input::MAX_PER_MS).contains(&n) {
        return Err(bad());
    }
    Ok(n)
}

/// The time setting of the processor `kind`: the rate of the software
/// processor (`--mips`, `[machine] instructions_per_ms`), or `ucycle_ns`
/// of the model (`--ucycle-ns`, `[machine] ucycle_ns`; docs/pdp10/time.md). The
/// setting of the other processor is an error. A run of the model always
/// has its `ucycle_ns`, the default if none is given: its record starts
/// with it.
fn time_input(
    kind: cpu::Kind,
    per_ms: Option<u64>,
    ucycle: Option<Increment>,
    cfg: &MachineCfg,
) -> Result<Option<Own>, String> {
    match kind {
        cpu::Kind::Soft | cpu::Kind::Pl => {
            if ucycle.is_some() || cfg.ucycle_ns.is_some() {
                return Err("--ucycle-ns and [machine] ucycle_ns are for --cpu uop; the software processor takes --mips or [machine] instructions_per_ms".into());
            }
            let default = (kind == cpu::Kind::Pl).then_some(PL_PER_MS);
            Ok(per_ms
                .or(cfg.instructions_per_ms)
                .or(default)
                .map(|per_ms| Own::Rate { per_ms }))
        }
        cpu::Kind::Uop => {
            if per_ms.is_some() || cfg.instructions_per_ms.is_some() {
                return Err("--mips and [machine] instructions_per_ms are for --cpu soft; the model takes --ucycle-ns or [machine] ucycle_ns".into());
            }
            let inc = ucycle.or(cfg.ucycle()?).unwrap_or_default();
            Ok(Some(Own::UcycleNs(inc)))
        }
    }
}

fn run(args: &[String]) -> Result<i32, String> {
    let a = run_args(args)?;
    let cfg = match &a.config {
        Some(p) => Config::load(p)?,
        None => Config::default(),
    };
    // A run that people or programs use through the terminal or the
    // socket takes the clock from the wall clock.
    let connections = cfg.has_connections();
    let pace = match a.run.pace {
        Some(p) => p,
        None if a.run.waits(connections) => {
            // A record must be repeatable, and `normal` is not: the
            // choice of the other two is for the user.
            if a.run.record.is_some() {
                return Err(
                    "a run with a terminal or a socket and --record needs --pace fast or realtime"
                        .into(),
                );
            }
            Pace::Normal
        }
        None => Pace::Fast,
    };
    let mut m = Ks10::new()?;
    m.replay_on = a.cpu.filter(|_| a.run.replay.is_some());
    m.pl_model = a.pl_model;
    let options = Options {
        pace,
        idle: !a.no_idle && cfg.machine.idle.unwrap_or(true),
        record: a.run.record.clone(),
        replay: a.run.replay.clone(),
    };
    let mut e = Engine::new(m, options)?;
    // The processor, its time setting and the configuration are inputs
    // too: a replay has them in its record.
    if !e.replaying() {
        let kind = a.cpu.or(cfg.machine.cpu).unwrap_or_default();
        e.own_input(Own::Cpu(kind))?;
        let time = time_input(kind, a.per_ms, a.ucycle, &cfg.machine)?;
        if a.checkpoint.is_some()
            && (a.per_ms.or(cfg.machine.instructions_per_ms).is_some()
                || a.ucycle.is_some()
                || cfg.machine.ucycle_ns.is_some()
                || !cfg.disk.is_empty()
                || !cfg.tape.is_empty()
                || cfg.boot.is_some())
        {
            return Err("--checkpoint takes the images, the boot and the time setting from the checkpoint; the configuration and the options must not give them".into());
        }
        if let Some(t) = time {
            e.own_input(t)?;
        }
        if let Some(p) = &a.checkpoint {
            let path = std::path::absolute(p).map_err(|x| x.to_string())?;
            e.own_input(Own::Load { path, sha256: None })?;
        }
        if let Some(address) = cfg.chaosnet.as_ref().and_then(|c| c.address) {
            e.own_input(Own::ChaosAddress(address))?;
        }
        if let Some(c) = &cfg.imp {
            e.own_input(Own::ImpAddress(c.address()?))?;
        }
        let microcode = a
            .microcode
            .clone()
            .or_else(|| cfg.machine.microcode.as_ref().map(|p| cfg.path(p)));
        if let Some(p) = microcode {
            if a.checkpoint.is_some() {
                return Err("--checkpoint needs the ITS microcode; --microcode and [machine] microcode are not possible with it".into());
            }
            let path = std::path::absolute(p).map_err(|x| x.to_string())?;
            eprintln!(
                "neoks10: {}",
                e.own_input(Own::Microcode { path, sha256: None })?
            );
        }
        for (kind, map) in [(Kind::Disk, &cfg.disk), (Kind::Tape, &cfg.tape)] {
            for (unit, img) in engine::config::units(map) {
                let path = std::path::absolute(cfg.path(&img.image)).map_err(|x| x.to_string())?;
                e.input(Input::Attach {
                    kind,
                    unit,
                    path,
                    read_only: img.read_only,
                    create: false,
                    sha256: None,
                })?;
            }
        }
        if let Some(b) = cfg.boot {
            e.own_input(Own::Boot {
                kind: b.device,
                unit: usize::from(b.unit),
                diag: b.diag,
                keep_microcode: b.keep_microcode,
            })?;
        }
    }
    if let Some(p) = &a.run.script {
        e.set_script(Script::load(&cmd::TABLE, p)?, true);
    }
    let requests = channel();
    // The DZ11 listeners, the Chaosnet and the IMP send their requests through this channel.
    if a.run.takes_requests(connections) && !e.replaying() {
        let tx = &requests.0;
        e.requests = Some(tx.clone());
        if let Some(d) = &cfg.dz11 {
            for (k, addr) in d.addresses()?.iter().enumerate() {
                eprintln!("neoks10: {}", e.dz_listen(k, addr)?);
            }
        }
        if let Some(c) = &cfg.chaosnet {
            let (listen, hosts) = (c.listen.as_deref(), c.hosts()?);
            let t = e.m.chaos_open(listen, &hosts, c.time, tx.clone())?;
            eprintln!("neoks10: {t}");
        }
        if let Some(c) = &cfg.imp {
            eprintln!("neoks10: {}", e.m.imp_open(&c.forwards(), tx.clone())?);
        }
    }
    let control = (!a.run.no_control).then(|| {
        a.run
            .control
            .clone()
            .or_else(|| cfg.control.socket.as_ref().map(|s| cfg.path(s)))
            .unwrap_or_else(|| cfg.dir.join(control::socket_name::<Ks10>()))
    });
    let front = Front {
        terminal: a.run.interactive(),
        control,
        stats: a.run.stats,
    };
    program::run(e, requests, front)
}

#[cfg(test)]
mod options {
    use super::*;

    // --mips gives instructions for each µs with at most 3 decimals; the
    // engine takes them for each ms.
    #[test]
    fn mips_are_read_as_instructions_for_each_millisecond() {
        assert_eq!(per_ms("30"), Ok(30_000));
        assert_eq!(per_ms("0.3"), Ok(300));
        assert_eq!(per_ms(".25"), Ok(250));
        assert_eq!(per_ms("1.5"), Ok(1500));
        assert_eq!(per_ms("0.001"), Ok(1));
        assert_eq!(per_ms("1000"), Ok(1_000_000));
        for bad in [
            "",
            ".",
            "0",
            "0.0001",
            "1000.001",
            "-1",
            "1e3",
            "3,5",
            "99999999999999999999",
        ] {
            assert!(per_ms(bad).is_err(), "{bad:?}");
        }
    }

    // The time setting belongs to its processor: --mips to the software
    // processor, --ucycle-ns to the model, and the model always has one
    // (docs/pdp10/time.md, "Units of the constants").
    #[test]
    fn each_processor_takes_its_own_time_setting() {
        use cpu::Kind::{Soft, Uop};
        let none = MachineCfg::default();
        let inc = |s: &str| Increment::parse(s).unwrap();
        assert_eq!(time_input(Soft, None, None, &none), Ok(None));
        assert_eq!(
            time_input(Soft, Some(300), None, &none),
            Ok(Some(Own::Rate { per_ms: 300 }))
        );
        assert_eq!(
            time_input(Uop, None, None, &none),
            Ok(Some(Own::UcycleNs(Increment::default())))
        );
        assert_eq!(
            time_input(Uop, None, Some(inc("10/3")), &none),
            Ok(Some(Own::UcycleNs(inc("10/3"))))
        );
        assert!(time_input(Uop, Some(300), None, &none).is_err());
        assert!(time_input(Soft, None, Some(inc("40")), &none).is_err());
        let cfg = |t: &str| Config::parse(t).unwrap().machine;
        let u250 = cfg("[machine]\nucycle_ns = 250\n");
        assert_eq!(
            time_input(Uop, None, None, &u250),
            Ok(Some(Own::UcycleNs(inc("250"))))
        );
        assert_eq!(
            time_input(Uop, None, Some(inc("10/3")), &u250),
            Ok(Some(Own::UcycleNs(inc("10/3")))),
            "the option overrides the file"
        );
        assert!(time_input(Soft, None, None, &u250).is_err());
        let rate = cfg("[machine]\ninstructions_per_ms = 3000\n");
        assert!(time_input(Uop, None, None, &rate).is_err());
        assert_eq!(
            time_input(Soft, None, None, &rate),
            Ok(Some(Own::Rate { per_ms: 3000 }))
        );
        let args = |a: &[&str]| run_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            args(&["--ucycle-ns", "10/3"]).map(|r| r.ucycle),
            Ok(Some(inc("10/3")))
        );
        for bad in [
            &["--ucycle-ns"][..],
            &["--ucycle-ns", "0"],
            &["--ucycle-ns", "1/70000"],
        ] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
        assert!(args(&["--ucycle-ns", "40", "--replay", "x.rec"]).is_err());
    }
}
