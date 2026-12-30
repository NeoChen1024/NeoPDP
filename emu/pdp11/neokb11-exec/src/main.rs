//! `neokb11-exec`: runs a program of 2.11BSD on the host, without the kernel of 2.11BSD (docs/pdp11/exec.md).
//! `kb11-core-soft` does the instructions, and this program does the system calls.

mod error;
mod files;
mod image;
mod names;
mod process;
mod space;
mod system;
mod terminal;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use names::Names;
use system::System;

const USAGE: &str = "usage: neokb11-exec [OPTION...] PROGRAM [ARGUMENT...]

PROGRAM is the name of an executable file in the root directory, or a name without `/` that is in PATH.

  --root DIR        the root directory of the program (default build/211bsd-root)
  --work DIR        the directory of the host that the program has as /work, and in which it starts (default .)
  --env NAME=TEXT   a variable of the environment
  --stats           at the end, the number of the instructions and their rate";

/// The directory of the host in the names of the program.
const WORK: &str = "/work";
const PATH: &str = "/bin:/usr/bin:/usr/ucb:/usr/local/bin:/etc:/sbin:/usr/sbin";

fn run(mut arguments: std::iter::Peekable<impl Iterator<Item = String>>) -> Result<u8, String> {
    let (mut root, mut work, mut stats) = (
        PathBuf::from("build/211bsd-root"),
        PathBuf::from("."),
        false,
    );
    let mut environment = vec![
        format!("PATH={PATH}"),
        "HOME=/".into(),
        "SHELL=/bin/sh".into(),
        "USER=root".into(),
        "TERM=vt100".into(),
    ];
    while let Some(option) = arguments.next_if(|a| a.starts_with("--")) {
        let mut value = || {
            arguments
                .next()
                .ok_or_else(|| format!("{option} needs a value"))
        };
        match option.as_str() {
            "--root" => root = value()?.into(),
            "--work" => work = value()?.into(),
            "--env" => {
                let new = value()?;
                let name = new.split_inclusive('=').next().unwrap_or_default();
                environment.retain(|old: &String| !old.starts_with(name));
                environment.push(new);
            }
            "--stats" => stats = true,
            "--help" => {
                println!("{USAGE}");
                return Ok(0);
            }
            _ => return Err(format!("{option}: no such option\n{USAGE}")),
        }
    }
    let arguments: Vec<String> = arguments.collect();
    let program = arguments.first().ok_or(USAGE)?;
    let full = |p: PathBuf| {
        p.canonicalize()
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    let mut names = Names::new(full(root)?);
    names.mount(WORK, full(work)?);
    let found = |name: &str| {
        names
            .find(WORK.as_ref(), name.as_bytes(), true)
            .is_ok_and(|(_, host)| host.is_file())
    };
    let program = if program.contains('/') {
        program.clone()
    } else {
        let names = PATH.split(':').map(|d| format!("{d}/{program}"));
        names
            .into_iter()
            .find(|name| found(name))
            .ok_or(format!("{program}: not found"))?
    };
    // Each run has its own /tmp, because two runs can have a process with the same number.
    let temporary = std::env::temp_dir().join(format!("neokb11-exec-{}", std::process::id()));
    // A run that was killed can have left the directory of this number.
    let _ = std::fs::remove_dir_all(&temporary);
    std::fs::create_dir(&temporary).map_err(|e| format!("{}: {e}", temporary.display()))?;
    names.mount("/tmp", temporary.clone());
    let mut system = System::new(names);
    let bytes = |list: Vec<String>| list.into_iter().map(String::into_bytes).collect();
    let start = Instant::now();
    let status = system.run(&program, bytes(arguments), bytes(environment), WORK);
    let _ = std::fs::remove_dir_all(&temporary);
    if stats {
        let (n, time) = (system.instructions, start.elapsed().as_secs_f64());
        eprintln!(
            "neokb11-exec: {n} instructions in {time:.3} s, {:.0} MIPS",
            n as f64 / time / 1e6
        );
    }
    // As the shell does it: 128 and the number of the signal.
    status.map(|s| {
        if s & 0o177 != 0 {
            128 | (s & 0o177) as u8
        } else {
            (s >> 8) as u8
        }
    })
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).peekable()) {
        Ok(status) => status.into(),
        Err(e) => {
            eprintln!("neokb11-exec: {e}");
            ExitCode::from(127)
        }
    }
}
