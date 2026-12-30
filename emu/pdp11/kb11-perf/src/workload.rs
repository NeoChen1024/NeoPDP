//! A script of `tests/pdp11/`, on the machine without the engine: the disks, `boot disk`,
//! `expect` and `send`. The commands are those of `neokb11` (docs/pdp11/console.md).

use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;

use engine::command::{unescape, words};
use kb11_machine::{DiskType, Machine};

/// The output is quiet after this time without a character, as in `neokb11`.
const QUIET: u64 = 200_000;
/// No program of the scripts works for a longer time without an answer.
const LIMIT: u64 = 9_000_000_000;

enum Step {
    Attach {
        unit: usize,
        file: String,
        create: Option<DiskType>,
    },
    Boot(usize),
    Expect(Vec<u8>),
    Send {
        text: Vec<u8>,
        quiet: bool,
    },
}

pub struct Workload {
    steps: VecDeque<Step>,
    /// The output from here on is new for the next `expect`.
    from: usize,
    deadline: u64,
}

impl Workload {
    pub fn read(path: &str) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let mut steps = VecDeque::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line == "quit" {
                continue;
            }
            let step = step(line).map_err(|e| format!("{path}:{}: {e}", n + 1))?;
            steps.push_back(step);
        }
        Ok(Self {
            steps,
            from: 0,
            deadline: LIMIT,
        })
    }

    /// Only the text of the last `expect` is missing: the last commands of the script work.
    pub fn is_at_the_end(&self) -> bool {
        self.steps.len() == 1
    }

    /// Does the steps that are due. Returns false after the last one. The files are in
    /// `directory`.
    pub fn work(&mut self, m: &mut Machine, directory: &Path) -> Result<bool, String> {
        while let Some(step) = self.steps.front() {
            match step {
                Step::Attach { unit, file, create } => {
                    let path = directory.join(file);
                    let file = File::options()
                        .read(true)
                        .write(true)
                        .create(create.is_some())
                        .truncate(create.is_some())
                        .open(&path)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    m.attach_disk(*unit, file, false, *create)?;
                }
                Step::Boot(unit) => m.boot_disk(*unit)?,
                Step::Expect(text) => {
                    let new = &m.bus.console.output[self.from..];
                    let Some(at) = find(new, text) else {
                        if m.time() > self.deadline {
                            let text = String::from_utf8_lossy(text);
                            let end = String::from_utf8_lossy(&m.bus.console.output);
                            return Err(format!("the text {text:?} did not come: {end:?}"));
                        }
                        // The next look needs only the end of this output.
                        self.from += new.len().saturating_sub(text.len());
                        return Ok(true);
                    };
                    self.from += at + text.len();
                }
                Step::Send { text, quiet } => {
                    let console = &m.bus.console;
                    if *quiet && !(console.input_done() && m.time() > console.output_at + QUIET) {
                        return Ok(true);
                    }
                    m.bus.type_text(text);
                }
            }
            self.steps.pop_front();
            self.deadline = m.time() + LIMIT;
        }
        Ok(false)
    }
}

/// Unix V5 sends a parity bit with each character.
fn find(output: &[u8], text: &[u8]) -> Option<usize> {
    let same = |w: &[u8]| w.iter().zip(text).all(|(a, b)| a & 0o177 == *b);
    output.windows(text.len()).position(same)
}

fn step(line: &str) -> Result<Step, String> {
    let words = words(line)?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let unit = |text: &str| text.parse().map_err(|_| format!("{text}: not a unit"));
    Ok(match words[..] {
        ["disk", n, "attach", file, ref options @ ..] => Step::Attach {
            unit: unit(n)?,
            file: file.into(),
            create: match *options {
                [] => None,
                ["--create", "--type", name] => {
                    let known = DiskType::ALL.into_iter().find(|t| t.name() == name);
                    Some(known.ok_or_else(|| format!("{name}: not a type"))?)
                }
                _ => return Err("other options".into()),
            },
        },
        ["boot", "disk"] => Step::Boot(0),
        ["boot", "disk", n] => Step::Boot(unit(n)?),
        ["expect", text, "--steps", _] => Step::Expect(unescape(text)?),
        ["send", text] | ["cty", "send", text] => Step::Send {
            text: unescape(text)?,
            // As a script of `neokb11`: a `send` comes when the output is quiet.
            quiet: words[0] == "send",
        },
        ["cty", "send", text, "--when-quiet"] => Step::Send {
            text: unescape(text)?,
            quiet: true,
        },
        _ => return Err("not a command of a workload".into()),
    })
}
