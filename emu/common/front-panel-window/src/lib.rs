//! The program that shows the front panel of a running emulator
//! (docs/common/front-panel.md, "The host program"). It is a client of the control
//! socket. [`main`] is the complete program for one machine.

mod window;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use front_panel::{Brightness, Layout, MAX_LAMPS, Picture, Shares};

/// The text of `--help`: NAME is the name of the emulator, and VARIABLE that of the
/// variable of the environment.
const USAGE: &str = "\
Usage: NAME-panel [options]

Show the front panel of a running NAME in a window. F11 changes to the
full screen and back, + and - change the size.

  --control PATH   the control socket (default: VARIABLE, else NAME.sock)
  --command TEXT   in place of the socket, a shell command that prints what
                   \"NAME ctl panel\" prints, for example through ssh
  --scale N        N x N screen pixels for each pixel of the picture (default: the
                   scale of the desktop)
  --tau MS         the time constant of the brightness
  --picture FILE   write one picture as a PPM file, and end
  --after MS       the time before the picture (default 500)
";

/// The machine of the panel.
#[derive(Clone, Copy)]
struct Machine {
    layout: &'static Layout,
    /// The name in the title of the window. In lower case, it is the name of the
    /// emulator.
    title: &'static str,
}

impl Machine {
    fn name(self) -> String {
        self.title.to_lowercase()
    }

    /// The variable of the environment with the path of the control socket.
    fn variable(self) -> String {
        format!("{}_CONTROL", self.title.to_uppercase())
    }

    fn usage(self) -> String {
        USAGE
            .replace("VARIABLE", &self.variable())
            .replace("NAME", &self.name())
    }
}

struct Options {
    control: PathBuf,
    command: Option<String>,
    scale: Option<u32>,
    tau: Duration,
    picture: Option<PathBuf>,
    after: Duration,
}

fn options(m: Machine, args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut o = Options {
        control: std::env::var_os(m.variable())
            .map_or_else(|| format!("{}.sock", m.name()).into(), PathBuf::from),
        command: None,
        scale: None,
        tau: Duration::from_millis(m.layout.tau_ms.into()),
        picture: None,
        after: Duration::from_millis(500),
    };
    let mut args = args;
    while let Some(a) = args.next() {
        let v = args
            .next()
            .ok_or_else(|| format!("{a}: no value, or not an option"))?;
        let ms = |v: &str| {
            v.parse()
                .map(Duration::from_millis)
                .map_err(|_| format!("{a} {v}: not a number of milliseconds"))
        };
        match a.as_str() {
            "--control" => o.control = v.into(),
            "--command" => o.command = Some(v),
            "--scale" => match v.parse() {
                Ok(n @ 1..=16) => o.scale = Some(n),
                _ => return Err(format!("{a} {v}: not a number from 1 to 16")),
            },
            "--tau" => o.tau = ms(&v)?,
            "--picture" => o.picture = Some(v.into()),
            "--after" => o.after = ms(&v)?,
            _ => return Err(format!("{a}: not an option")),
        }
    }
    Ok(o)
}

/// The last frame of the connection; `None` after its end.
#[derive(Clone)]
struct Last(Arc<Mutex<Option<Shares>>>);

impl Last {
    fn get(&self) -> Option<Shares> {
        *self.0.lock().unwrap()
    }

    fn set(&self, f: Option<Shares>) {
        *self.0.lock().unwrap() = f;
    }
}

/// The lines of the control socket at `path` after the command `panel`.
fn socket(path: &Path) -> std::io::Result<Box<dyn Read + Send>> {
    let mut s = UnixStream::connect(path)?;
    s.write_all(b"panel\n")?;
    Ok(Box::new(s))
}

/// The output of a command of the shell. The command ends when it writes
/// after the end of this program.
fn shell(command: &str) -> std::io::Result<Box<dyn Read + Send>> {
    let mut c = Command::new("sh")
        .args(["-c", command])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    Ok(Box::new(c.stdout.take().expect("a pipe")))
}

/// Connect to the emulator. A thread keeps the last frame. The result has the
/// time constant of the brightness: 0 if the frames have the filter already.
fn connect(m: Machine, o: &Options) -> Result<(Last, Duration), String> {
    let (name, from) = match &o.command {
        Some(c) => (c.clone(), shell(c)),
        None => (o.control.display().to_string(), socket(&o.control)),
    };
    let at = |e: &dyn std::fmt::Display| format!("{name}: {e}");
    let mut lines = BufReader::new(from.map_err(|e| at(&e))?).lines();
    let first = lines
        .next()
        .unwrap_or_else(|| Err(std::io::ErrorKind::UnexpectedEof.into()))
        .map_err(|e| at(&e))?;
    let v: serde_json::Value = serde_json::from_str(&first).map_err(|e| at(&e))?;
    if let Some(e) = v["error"].as_str() {
        return Err(at(&e));
    }
    if v["result"]["signals"].as_str() != Some(&m.layout.names()) {
        return Err(at(&format!(
            "this {} has other lamps: use programs of the same version",
            m.name()
        )));
    }
    let last = Last(Arc::new(Mutex::new(Some([0; MAX_LAMPS]))));
    let to = last.clone();
    std::thread::spawn(move || {
        let frames = lines.map_while(|l| l.ok().and_then(|l| m.layout.frame_of(&l)));
        for f in frames {
            to.set(Some(f));
        }
        to.set(None);
    });
    let filtered = v["result"]["filtered"].as_bool() == Some(true);
    Ok((last, if filtered { Duration::ZERO } else { o.tau }))
}

fn run(m: Machine, o: &Options) -> Result<(), String> {
    let (last, tau) = connect(m, o)?;
    match &o.picture {
        Some(p) => write_picture(m, &last, tau, o.after, p),
        None => window::run(m, last, tau, o.scale),
    }
}

/// Write the picture after the time `after`.
fn write_picture(
    m: Machine,
    last: &Last,
    tau: Duration,
    after: Duration,
    file: &Path,
) -> Result<(), String> {
    let mut lamps = Brightness::new(tau);
    let mut picture = Picture::new(m.layout);
    let start = Instant::now();
    let mut then = start;
    while let Some(f) = last.get() {
        let now = Instant::now();
        lamps.step(&f, now - then);
        then = now;
        if now - start >= after {
            picture.show(&lamps.get());
            return std::fs::write(file, picture.ppm())
                .map_err(|e| format!("{}: {e}", file.display()));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Err(format!("{} ended", m.name()))
}

/// The program for the machine `title` with the panel `layout`. The names of the
/// program, of the socket and of its variable come from `title`.
pub fn main(layout: &'static Layout, title: &'static str) -> ExitCode {
    let m = Machine { layout, title };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{}", m.usage());
        return ExitCode::SUCCESS;
    }
    match options(m, args.into_iter()).and_then(|o| run(m, &o)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}-panel: {e}", m.name());
            ExitCode::FAILURE
        }
    }
}
