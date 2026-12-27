//! The threads of a run: the machine, the control socket, the terminal.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crate::{Call, Engine, Machine, Pace, Request, control, terminal};

/// The options of a run that all machines have.
#[derive(Default)]
pub struct RunOptions {
    pub record: Option<PathBuf>,
    pub replay: Option<PathBuf>,
    /// `--pace`; else the default of the run.
    pub pace: Option<Pace>,
    pub control: Option<PathBuf>,
    pub no_control: bool,
    pub script: Option<PathBuf>,
    pub stats: bool,
    pub no_idle: bool,
}

impl RunOptions {
    /// Take the option `name`, if it is one of these. `value` gives the next argument.
    pub fn take(
        &mut self,
        name: &str,
        value: &mut dyn FnMut() -> Option<String>,
    ) -> Result<bool, String> {
        let mut file = || {
            value()
                .map(PathBuf::from)
                .ok_or_else(|| format!("{name} needs a file"))
        };
        match name {
            "--record" => self.record = Some(file()?),
            "--replay" => self.replay = Some(file()?),
            "--control" => self.control = Some(file()?),
            "--script" => self.script = Some(file()?),
            "--no-control" => self.no_control = true,
            "--stats" => self.stats = true,
            "--no-idle" => self.no_idle = true,
            "--pace" => {
                self.pace = Some(match value().as_deref() {
                    Some("normal") => Pace::Normal,
                    Some("fast") => Pace::Fast,
                    Some("realtime") => Pace::Realtime,
                    _ => return Err("--pace needs normal, fast or realtime".into()),
                })
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Look for options that are not possible together.
    pub fn check(&self) -> Result<(), String> {
        if self.replay.is_some() && self.record.is_some() {
            return Err("--record and --replay together are not possible".into());
        }
        if self.replay.is_some() && self.script.is_some() {
            return Err("--script and --replay together are not possible".into());
        }
        Ok(())
    }

    /// A person is at the terminal of the run.
    pub fn interactive(&self) -> bool {
        std::io::stdin().is_terminal() && self.replay.is_none()
    }

    /// People or programs use the run through the terminal, the socket or `connections`.
    /// Such a run takes requests, and it ends only with `quit`.
    pub fn takes_requests(&self, connections: bool) -> bool {
        self.interactive() || !self.no_control || connections
    }

    /// The pace, if no option gives it: a run that people or programs use takes the clock
    /// from the wall clock. A script and a replay do not wait.
    pub fn pace(&self, connections: bool) -> Result<Pace, String> {
        if let Some(p) = self.pace {
            return Ok(p);
        }
        if self.script.is_some() || self.replay.is_some() || !self.takes_requests(connections) {
            return Ok(Pace::Fast);
        }
        // A record must be repeatable, and `normal` is not: the choice of the other two
        // is for the user.
        if self.record.is_some() {
            return Err(
                "a run with a terminal or a socket and --record needs --pace fast or realtime"
                    .into(),
            );
        }
        Ok(Pace::Normal)
    }
}

/// How a run meets the user.
pub struct Front {
    /// Use the terminal, if there is one.
    pub terminal: bool,
    /// The control socket. While it listens, the run ends only with `quit`.
    pub control: Option<PathBuf>,
    /// Print the statistics at the end.
    pub stats: bool,
}

/// Run the machine to its end. `requests` is the channel that the engine and its listeners
/// already have. Returns the exit status.
pub fn run<M: Machine>(
    mut e: Engine<M>,
    requests: (Sender<Request<M>>, Receiver<Request<M>>),
    front: Front,
) -> Result<i32, String> {
    let (tx, rx) = requests;
    if let Some(path) = &front.control {
        control::listen(path, tx.clone())?;
    }
    // Set when the machine thread ends (a quit from the socket or a
    // script), so that the terminal leaves raw mode and returns.
    let ended = Arc::new(AtomicBool::new(false));
    let flag = ended.clone();
    let machine = std::thread::spawn(move || {
        let start = Instant::now();
        e.serve(&rx);
        let time = start.elapsed();
        flag.store(true, Ordering::SeqCst);
        let report = if front.stats { e.m.report() } else { vec![] };
        (e.exit, e.counts(), time, report)
    });
    let mut printer = None;
    if front.terminal {
        terminal::run(tx.clone(), &ended);
        let (reply, _) = channel();
        let _ = tx.send(Request::Command {
            call: Call::QUIT,
            from: 0,
            reply,
        });
    } else {
        // Without a terminal: the output to stdout, until the processor stops.
        let (otx, orx) = channel();
        let _ = tx.send(Request::Subscribe(otx));
        printer = Some(std::thread::spawn(move || {
            for o in orx {
                terminal::show(&o, false);
            }
        }));
    }
    drop(tx);
    let joined = machine.join();
    // The engine and its subscribers end with the machine thread; the
    // printer then writes the rest of the output and ends.
    if let Some(p) = printer {
        let _ = p.join();
    }
    if let Some(p) = &front.control {
        control::remove(p);
    }
    let (exit, (count, skipped), time, report) =
        joined.map_err(|_| "the machine thread failed".to_string())?;
    if front.stats {
        eprintln!("{}: {}", M::NAME, stats(count, skipped, time));
        for t in report {
            eprintln!("{}: {t}", M::NAME);
        }
    }
    Ok(exit)
}

/// The statistics of a run: the instructions that the processor
/// did one by one, the time of the machine thread, and their rate.
fn stats(count: u64, skipped: u64, time: Duration) -> String {
    let done = count - skipped;
    let s = time.as_secs_f64();
    let mips = if s > 0.0 { done as f64 / s / 1e6 } else { 0.0 };
    format!(
        "{done} instructions in {s:.3} s, {mips:.2} MIPS ({skipped} more as idle passes at once)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_options_of_a_run() {
        let options = |args: &[&str]| {
            let mut o = RunOptions::default();
            let mut it = args.iter().map(|a| a.to_string());
            while let Some(a) = it.next() {
                assert!(o.take(&a, &mut || it.next())?, "{a}");
            }
            o.check().map(|()| o)
        };
        let o = options(&["--record", "r", "--pace", "fast", "--no-control"]).unwrap();
        assert_eq!((o.record, o.pace), (Some("r".into()), Some(Pace::Fast)));
        assert!(o.no_control);
        assert!(!RunOptions::default().take("disk", &mut || None).unwrap());
        for bad in [
            &["--record"][..],
            &["--pace", "slow"],
            &["--record", "a", "--replay", "b"],
            &["--script", "a", "--replay", "b"],
        ] {
            assert!(options(bad).is_err(), "{bad:?}");
        }
        // Only a run that people use follows the wall clock.
        let pace = |args: &[&str]| options(args).unwrap().pace(false);
        assert_eq!(pace(&[]), Ok(Pace::Normal));
        assert_eq!(pace(&["--script", "a"]), Ok(Pace::Fast));
        assert_eq!(pace(&["--replay", "a"]), Ok(Pace::Fast));
        assert_eq!(pace(&["--pace", "realtime"]), Ok(Pace::Realtime));
        assert!(pace(&["--record", "a"]).is_err());
    }

    #[test]
    fn stats_count_only_the_instructions_done_one_by_one() {
        assert_eq!(
            stats(3_000_500, 500, Duration::from_millis(1500)),
            "3000000 instructions in 1.500 s, 2.00 MIPS (500 more as idle passes at once)"
        );
    }
}
