//! The inputs that change the guest: their form in a record, and what each one does.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::command::UNITS;
use crate::{Engine, Kind, Machine, Work};

/// An input that changes the guest, as the record file has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", bound(deserialize = "I: DeserializeOwned"))]
pub enum Input<I> {
    /// Keys of the console terminal.
    Cty(Vec<u8>),
    Attach {
        kind: Kind,
        unit: usize,
        path: PathBuf,
        read_only: bool,
        /// Make a new empty image first (`Machine::create`); the file must
        /// not exist.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        create: bool,
        /// The type of the unit, if the machine has more than one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The SHA-256 of the image when the record was made: a replay
        /// checks that its image is the same. A new image has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    },
    Detach {
        kind: Kind,
        unit: usize,
    },
    Halt,
    Continue,
    Step(u64),
    Mark(String),
    /// A host connects to a terminal line (carrier on).
    DzConnect(usize),
    /// Characters from the host of a terminal line.
    DzData {
        line: usize,
        data: Vec<u8>,
    },
    /// The host of a terminal line is gone (carrier off).
    DzHangup(usize),
    /// The client of a terminal line does not take the output fast enough
    /// (`on`), or takes it again: the line holds its output.
    DzHold {
        line: usize,
        on: bool,
    },
    /// The end of the run (`quit`); a replay ends here.
    Quit,
    /// An input that only one machine has.
    #[serde(untagged)]
    Machine(I),
}

/// A line of a record.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(bound(deserialize = "I: DeserializeOwned"))]
pub struct Stamped<I> {
    /// The count ([`Machine::count`]) at which the guest sees the input.
    pub count: u64,
    pub input: Input<I>,
}

/// The file of an input, the place for its SHA-256, and if the input makes the file.
pub(crate) fn file<M: Machine>(
    input: &mut Input<M::Input>,
) -> Option<(&mut PathBuf, &mut Option<String>, bool)> {
    match input {
        Input::Attach {
            path,
            sha256,
            create,
            ..
        } => Some((path, sha256, *create)),
        Input::Machine(i) => M::file(i).map(|(path, sha256)| (path, sha256, false)),
        _ => None,
    }
}

/// For an input of a replay with a file: it must have the SHA-256 of the
/// record, if the record has one.
pub(crate) fn check_file<M: Machine>(input: &mut Input<M::Input>) -> Result<(), String> {
    let Some((path, Some(want), _)) = file::<M>(input) else {
        return Ok(());
    };
    let have = sha256_file(path)?;
    if &have != want {
        return Err(format!(
            "{}: the image is not the recorded one (SHA-256 {have}, the record has {want}); a replay needs a copy of the images as at the start of the recorded run",
            path.display()
        ));
    }
    Ok(())
}

/// The SHA-256 of a file, in hexadecimal.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut f = File::open(path).map_err(err)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(h))
}

/// The SHA-256 of `data`, in hexadecimal.
pub fn sha256(data: &[u8]) -> String {
    hex(Sha256::new_with_prefix(data))
}

fn hex(h: Sha256) -> String {
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Make a new image of `bytes` zero bytes, as a sparse file. The file must not exist, so
/// that an image is never written over.
pub fn new_image(path: &Path, bytes: u64) -> Result<(), String> {
    File::create_new(path)
        .and_then(|f| f.set_len(bytes))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// `path` relative to the directory `base`, both absolute, by their
/// components (no access to the file system).
pub fn relative(path: &Path, base: &Path) -> PathBuf {
    let p: Vec<_> = path.components().collect();
    let b: Vec<_> = base.components().collect();
    let common = p.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut r = PathBuf::new();
    for _ in common..b.len() {
        r.push("..");
    }
    for c in &p[common..] {
        r.push(c);
    }
    r
}

fn open(path: &Path, read_only: bool) -> Result<File, String> {
    OpenOptions::new()
        .read(true)
        .write(!read_only)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))
}

impl<M: Machine> Engine<M> {
    /// Do an input now: record it, then apply it. The record has the paths
    /// relative to its own directory, so that it has no directory of the
    /// host and works at another place.
    pub fn input(&mut self, i: Input<M::Input>) -> Result<String, String> {
        self.m.check(&i, self.record.is_some())?;
        if let Some(w) = &mut self.record {
            let mut input = i.clone();
            if let Some((path, sha256, create)) = file::<M>(&mut input) {
                if !create {
                    *sha256 = Some(sha256_file(path)?);
                }
                let base = self.opts.record.as_deref().and_then(Path::parent);
                let base = base
                    .filter(|b| !b.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                // `relative` cannot go up from a `..` in the directory.
                let base = base.canonicalize().map_err(|x| x.to_string())?;
                *path = relative(path, &base);
            }
            let s = Stamped {
                count: self.m.count(),
                input,
            };
            let line = serde_json::to_string(&s).map_err(|e| e.to_string())?;
            writeln!(w, "{line}")
                .and_then(|()| w.flush())
                .map_err(|e| format!("record: {e}"))?;
        }
        self.apply(i)
    }

    /// [`Engine::input`] for an input that only this machine has.
    pub fn own_input(&mut self, i: M::Input) -> Result<String, String> {
        self.input(Input::Machine(i))
    }

    pub(crate) fn apply(&mut self, i: Input<M::Input>) -> Result<String, String> {
        // An input can change the state of the devices or of the console.
        self.m.wake_for(&i);
        self.m.before(&i);
        let line_of = |n: usize| {
            (n < UNITS)
                .then_some(n)
                .ok_or(format!("dz line {n}: no such line"))
        };
        match i {
            Input::Cty(b) => {
                self.m.note(Work::Console);
                self.m.type_text(&b);
                Ok(String::new())
            }
            Input::Attach {
                kind,
                unit,
                path,
                read_only,
                create,
                model,
                ..
            } => {
                if create {
                    if read_only {
                        return Err("--create makes an image to write; it cannot be --ro".into());
                    }
                    M::create(kind, &path, model.as_deref())?;
                }
                let f = open(&path, read_only)?;
                self.m
                    .attach(kind, unit, f, read_only, model.as_deref())
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                let t = format!("{} {unit}: {}", kind.name(), path.display());
                self.images[kind as usize][unit] = Some((path, read_only));
                Ok(t)
            }
            Input::Detach { kind, unit } => {
                self.m.detach(kind, unit)?;
                self.images[kind as usize][unit] = None;
                Ok(format!("{} {unit}: no image", kind.name()))
            }
            Input::Halt => {
                self.running = false;
                self.stopped = Some("halted by the operator".into());
                self.processor_stopped("expect: the processor was halted");
                self.m.halt()?;
                Ok(format!("halted at {}", self.m.place()))
            }
            Input::Continue => {
                self.m.resume();
                self.start_running();
                Ok(format!("running from {}", self.m.place()))
            }
            Input::Step(n) => {
                for _ in 0..n {
                    if let Err(s) = self.m.step() {
                        self.note_stop(s);
                        break;
                    }
                }
                Ok(format!(
                    "{} after {} instructions",
                    self.m.place(),
                    self.m.count()
                ))
            }
            Input::Mark(t) => Ok(format!("mark at {}: {t}", self.m.count())),
            // The notices come from the inputs, so that a replay prints
            // them too.
            Input::DzConnect(n) => {
                self.m.lines().lines[line_of(n)?].carrier = true;
                self.notice(format!("dz line {n}: connected"));
                Ok(format!("dz line {n}: connected"))
            }
            Input::DzHangup(n) => {
                let l = &mut self.m.lines().lines[line_of(n)?];
                l.carrier = false;
                l.hold = false;
                self.notice(format!("dz line {n}: disconnected"));
                Ok(format!("dz line {n}: disconnected"))
            }
            Input::DzHold { line, on } => {
                self.m.lines().lines[line_of(line)?].hold = on;
                Ok(String::new())
            }
            Input::DzData { line, data } => {
                let n = line_of(line)?;
                self.m.note(Work::Line(n));
                self.m.lines().lines[n].input.extend(data);
                Ok(String::new())
            }
            Input::Quit => {
                self.quit = true;
                Ok("quit".into())
            }
            Input::Machine(i) => M::apply(self, i),
        }
    }
}
