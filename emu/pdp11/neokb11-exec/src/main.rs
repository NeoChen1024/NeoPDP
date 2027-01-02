//! `neokb11-exec`: runs a program of 2.11BSD on the host, without the kernel of 2.11BSD (docs/pdp11/exec.md).
//! `kb11-core-soft` does the instructions, and this program does the system calls.

mod detail;
mod error;
mod files;
mod image;
mod names;
mod process;
mod space;
mod system;
mod terminal;
mod trace;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use detail::Recorder;
use kb11_debug::symbols::Library;
use kb11_mca::programs::{Run, report};
use kb11_soft_jit::Jit;
use names::Names;
use system::System;

const USAGE: &str = "usage: neokb11-exec [OPTION...] PROGRAM [ARGUMENT...]

PROGRAM is the name of an executable file in the root directory, or a name without `/` that is in PATH.

  --root DIR        the root directory of the program (default build/211bsd-root)
  --work DIR        the directory of the host that the program has as /work, and in which it starts (default .)
  --env NAME=TEXT   a variable of the environment
  --jit             accelerate guest execution with SLJIT (experimental)
  --stats           at the end, the number of the instructions and their rate

  --detail          the clocks on the core in the PL: samples of the run on its Verilator model, and a report on
                    the standard error output
  --function NAME   the samples start at calls of this function, and the report has all its instructions
  --sample W,N,P[,F]
                    a sample has N instructions that count, after W that fill the caches. The next one starts P
                    instructions after the start of the last one (default 150000,150000,2000000), and the first one after
                    F instructions (default 0)
  --lines N         the lines of each table of the report (default 20)
  --testbench FILE  (default build/tb/kb11/tb_mca)";

/// The code of these is known in the programs without names.
const LIBRARIES: [&str; 6] = [
    "/lib/libc.a",
    "/usr/lib/libm.a",
    "/usr/lib/libvmf.a",
    "/usr/lib/libtermcap.a",
    "/usr/lib/libcurses.a",
    "/usr/lib/libstubs.a",
];

/// The directory of the host in the names of the program.
const WORK: &str = "/work";
const PATH: &str = "/bin:/usr/bin:/usr/ucb:/usr/local/bin:/etc:/sbin:/usr/sbin";

fn run(mut arguments: std::iter::Peekable<impl Iterator<Item = String>>) -> Result<u8, String> {
    let (mut root, mut work, mut stats, mut use_jit) = (
        PathBuf::from("build/211bsd-root"),
        PathBuf::from("."),
        false,
        false,
    );
    let mut detail = false;
    let mut options = detail::Options {
        testbench: "build/tb/kb11/tb_mca".into(),
        function: None,
        warm: 150_000,
        count: 150_000,
        period: 2_000_000,
        first: 0,
        lines: 20,
    };
    let number = |text: &str| {
        text.parse::<u64>()
            .map_err(|_| format!("{text:?}: a number expected"))
    };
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
            "--jit" => use_jit = true,
            "--stats" => stats = true,
            "--detail" => detail = true,
            "--function" => options.function = Some(value()?),
            "--testbench" => options.testbench = value()?,
            "--lines" => options.lines = number(&value()?)? as usize,
            "--sample" => {
                let text = value()?;
                let numbers: Vec<_> = text.split(',').map(number).collect::<Result<_, _>>()?;
                (options.warm, options.count, options.period, options.first) = match numbers[..] {
                    [warm, count, period] => (warm, count, period, 0),
                    [warm, count, period, first] => (warm, count, period, first),
                    _ => return Err(format!("{text}: three or four numbers expected")),
                };
                if options.count == 0 {
                    return Err(format!("{text}: a sample needs instructions"));
                }
            }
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
    if use_jit && (detail || options.function.is_some()) {
        return Err("--jit cannot be combined with --detail or --function".into());
    }
    if (detail || options.function.is_some()) && !std::path::Path::new(&options.testbench).is_file()
    {
        return Err(format!(
            "{0}: not found (make {0} builds it)",
            options.testbench
        ));
    }
    let mut library = Library::default();
    for name in LIBRARIES {
        let file = names.find("/".as_ref(), name.as_bytes(), true);
        library.add(
            &file
                .map(|(_, host)| std::fs::read(host).unwrap_or_default())
                .unwrap_or_default(),
        );
    }
    // Each run has its own directories for temporary files, because two runs can have a process with the same number.
    let temporary = std::env::temp_dir().join(format!("neokb11-exec-{}", std::process::id()));
    // A run that was killed can have left the directory of this number.
    let _ = std::fs::remove_dir_all(&temporary);
    for (part, name) in [("tmp", "/tmp"), ("usr", "/usr/tmp"), ("var", "/var/tmp")] {
        let host = temporary.join(part);
        std::fs::create_dir_all(&host).map_err(|e| format!("{}: {e}", host.display()))?;
        names.mount(name, host);
    }
    let mut system = System::new(names);
    if detail || options.function.is_some() {
        system.detail = Some(Recorder::new(options, library));
    } else if use_jit {
        system.jit = Some(Jit::new().map_err(|e| format!("jit init failed: {e}"))?);
    }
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
        if let Some(jit) = &system.jit {
            let s = jit.stats;
            eprintln!(
                "neokb11-exec: jit {} insns, soft {} insns, {} blocks, {} chains, {} flushes, {} smc",
                s.jit_instructions,
                s.soft_instructions,
                s.blocks_compiled,
                s.chain_patches,
                s.flushes,
                s.smc_hits
            );
        }
    }
    let instructions = system.instructions;
    if let Some(detail) = &mut system.detail {
        let (sums, warm) = detail.finish()?;
        if let (0, Some(name)) = (detail.samples, &detail.options.function) {
            return Err(format!(
                "no program with the names of its functions called {name}"
            ));
        }
        let run = Run {
            programs: &detail.programs,
            samples: detail.samples,
            instructions,
            warm,
            function: detail.options.function.as_deref(),
            lines: detail.options.lines,
        };
        eprint!("{}", report(&run, &sums));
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
