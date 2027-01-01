//! `kb11-mca`: the clocks of a piece of assembly on the core of the PDP-11/70 in the PL (docs/pdp11/mca.md). The core
//! is its Verilator model with tb/pdp11/core/kb11_probe.sv. `kb11-core-soft` does the same instructions, and the
//! results must be the same.

mod program;
mod report;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use kb11_core_soft::Cpu;
use kb11_cosim::bench::{Bench, R, Times};
use kb11_cosim::compare::{Counts, Stop, compare};
use kb11_cosim::machine::{MEMORY, Machine, Small, Words};
use kb11_mca::trace::Trace;

use program::{Program, STACK};
use report::Report;

const USAGE: &str = "usage: kb11-mca [OPTION...] FILE.s [LIBRARY.a|OBJECT.o...]
       kb11-mca [OPTION...] --call 'NAME(ARGUMENT, ...)' LIBRARY.a...

The code runs again and again from the label `body:` on, or all of it. SP has a stack, and the FPS has the double mode.
An argument is a number of 16 bits, a number with a point (a double), \"text\", text:N (N characters), or room:N
(N bytes).

  --iterations N    the iterations that count (default 100)
  --warm N          the iterations before them (default 50)
  --timeline N      the instructions of the timeline (default 24)
  --short           one line for each FILE.s: its name, and the clocks and the instructions of an iteration.
                    All arguments are then files with a source
  --tools DIR       the directory of pdp11-aout-as (default build/pdp11-gcc/bin)
  --testbench FILE  (default build/tb/kb11/tb_mca)";

/// The double mode of the FPS.
const DOUBLE: u16 = 0o200;
/// The longest run, in instructions.
const LIMIT: usize = 20_000_000;

struct Options {
    iterations: usize,
    warm: usize,
    timeline: usize,
    short: bool,
    call: Option<String>,
    tools: PathBuf,
    testbench: String,
    files: Vec<PathBuf>,
}

fn options(arguments: &[String]) -> R<Options> {
    let mut o = Options {
        iterations: 100,
        warm: 50,
        timeline: 24,
        short: false,
        call: None,
        tools: "build/pdp11-gcc/bin".into(),
        testbench: "build/tb/kb11/tb_mca".into(),
        files: Vec::new(),
    };
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let mut value = || {
            arguments
                .next()
                .cloned()
                .ok_or_else(|| format!("{argument} needs a value"))
        };
        let number = |text: String| {
            text.parse()
                .map_err(|_| format!("{text:?}: a number expected"))
        };
        match argument.as_str() {
            "--iterations" => o.iterations = number(value()?)?,
            "--warm" => o.warm = number(value()?)?,
            "--timeline" => o.timeline = number(value()?)?,
            "--short" => o.short = true,
            "--call" => o.call = Some(value()?),
            "--tools" => o.tools = value()?.into(),
            "--testbench" => o.testbench = value()?,
            _ if argument.starts_with('-') => {
                return Err(format!("{argument}: no such option\n{USAGE}"));
            }
            _ => o.files.push(argument.into()),
        }
    }
    if o.iterations == 0 || o.files.is_empty() && o.call.is_none() || o.short && o.call.is_some() {
        return Err(USAGE.into());
    }
    Ok(o)
}

/// The machine at the start of the program.
fn start<'a>(program: &Program, cpu: &'a mut Cpu, bus: &'a mut Small) -> Machine<'a, Small> {
    cpu.set_register(6, STACK);
    cpu.fpp.status = DOUBLE;
    cpu.start(program.start, 0);
    Machine::new(cpu, bus)
}

/// The addresses of the instructions up to the start of iteration `iterations`, counted from 0, and the places of the
/// starts in them.
fn addresses(program: &Program, iterations: usize) -> R<(Vec<u16>, Vec<usize>)> {
    let (mut cpu, mut bus) = (Cpu::new(MEMORY), Small::new(memory(program), 0));
    let mut m = start(program, &mut cpu, &mut bus);
    let (mut addresses, mut starts) = (Vec::new(), Vec::new());
    loop {
        let pc = m.cpu.registers()[7];
        if pc == program.body {
            starts.push(addresses.len());
        }
        addresses.push(pc);
        if starts.len() > iterations {
            return Ok((addresses, starts));
        }
        if addresses.len() > LIMIT {
            return Err(format!(
                "no {iterations} iterations in {LIMIT} instructions"
            ));
        }
        if !program.has_code(pc) {
            return Err(format!(
                "the program goes to {pc:o}, where it has no instruction: a trap or a system call, or the end of the code"
            ));
        }
        m.step();
    }
}

fn memory(program: &Program) -> Vec<u16> {
    let mut words = program.words.clone();
    words.resize(MEMORY as usize / 2, 0);
    words
}

/// Runs the program, and gives the trace.
fn trace(program: &Program, testbench: &str, instructions: u32) -> R<Trace> {
    let (mut cpu, mut bus) = (Cpu::new(MEMORY), Small::new(memory(program), 0));
    let mut m = start(program, &mut cpu, &mut bus);
    let mut bench = Bench::new(testbench, 1)?;
    bench.sync(m.memory.bus.words(), &[])?;
    let (mut counts, mut last) = (Counts::default(), VecDeque::new());
    match compare(
        &mut bench,
        &mut m,
        instructions,
        Times::Board,
        &mut counts,
        &mut last,
    )? {
        Stop::Limit => Trace::new(&bench.probe),
        Stop::Alone(_) => {
            let pc = m.cpu.registers()[7];
            let (text, _) = program.instruction(pc);
            Err(format!(
                "the PS does the instruction at {pc:o}, and not the core: {text}"
            ))
        }
    }
}

fn one(o: &Options, source: &str, libraries: &[PathBuf], work: &Path) -> R<String> {
    let program = Program::new(source, libraries, &o.tools, work)?;
    // One more iteration, so that the end of the run does not change the last one that counts.
    let (addresses, starts) = addresses(&program, o.warm + o.iterations + 1)?;
    let trace = trace(&program, &o.testbench, addresses.len() as u32)?;
    if trace.instructions.len() != addresses.len() {
        let (n, m) = (trace.instructions.len(), addresses.len());
        return Err(format!(
            "{} gave {n} instructions in place of {m}: does it have kb11_probe.sv?",
            o.testbench
        ));
    }
    for (times, address) in trace.instructions.iter().zip(&addresses) {
        if program.instruction(*address).1 != times.next {
            return Err(format!(
                "the testbench: another instruction than that at {address:o}"
            ));
        }
    }
    let report = Report {
        program: &program,
        trace: &trace,
        addresses: &addresses,
        from: starts[o.warm],
        to: starts[o.warm + o.iterations],
        iterations: o.iterations,
    };
    if o.short {
        let (clocks, instructions) = report.mean();
        return Ok(format!("{clocks:9.2} {instructions:9.2}"));
    }
    Ok(report.text(o.timeline))
}

fn run(arguments: &[String]) -> R<()> {
    if arguments.iter().any(|a| a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let o = options(arguments)?;
    let work = std::env::temp_dir().join(format!("kb11-mca-{}", std::process::id()));
    std::fs::create_dir(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    // The first line gives the messages of the assembler the name of the file, and its lines.
    let read = |file: &PathBuf| {
        std::fs::read_to_string(file)
            .map(|text| format!("# 1 \"{0}\"\n{text}", file.display()))
            .map_err(|e| format!("{}: {e}", file.display()))
    };
    let result = (|| {
        if o.short {
            for file in &o.files {
                let name = file.file_stem().unwrap_or_default().to_string_lossy();
                let line = one(&o, &read(file)?, &[], &work).map_err(|e| format!("{name}: {e}"))?;
                println!("{name:<24}{line}");
            }
        } else if let Some(call) = &o.call {
            print!("{}", one(&o, &program::call(call)?, &o.files, &work)?);
        } else {
            print!("{}", one(&o, &read(&o.files[0])?, &o.files[1..], &work)?);
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kb11-mca: {e}");
            ExitCode::FAILURE
        }
    }
}
