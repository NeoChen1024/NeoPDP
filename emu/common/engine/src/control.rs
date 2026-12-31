//! The control socket (docs/pdp10/emulator.md, "Operator console", "The control
//! socket"): a Unix domain socket with mode 0600. One command for each
//! line, in the syntax of the console; one line of JSON for each reply.
//!
//! The server keeps the CTY output position of each connection for
//! `expect`, so that each client waits for text after its last match.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel, sync_channel};

use reedline::Signal;
use serde_json::Value;

use crate::command::{UNITS, Units, quote};
use crate::{Call, Command, Machine, Reply, Request, relative, terminal};

/// The name of the socket in the directory of a run: `neoks10.sock`.
pub fn socket_name<M: Machine>() -> String {
    format!("{}.sock", M::NAME)
}

/// The default socket path for clients: the variable `NEOKS10_CONTROL`, else
/// `neoks10.sock` in the current directory, with the name of the machine.
pub fn client_path<M: Machine>(arg: Option<PathBuf>) -> PathBuf {
    let variable = format!("{}_CONTROL", M::NAME.to_uppercase());
    arg.or_else(|| std::env::var_os(variable).map(PathBuf::from))
        .unwrap_or_else(|| socket_name::<M>().into())
}

/// A path that `bind` and `connect` accept: a Unix socket path has at most
/// about 107 bytes, so use the path relative to the current directory if
/// it is shorter.
fn short(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let cwd = std::env::current_dir().unwrap_or_default();
    let rel = relative(&abs, &cwd);
    if rel.as_os_str().len() < abs.as_os_str().len() {
        rel
    } else {
        abs
    }
}

/// Listen on `path`. A socket file of a program that has ended is
/// removed; a socket that answers is an error.
pub fn listen<M: Machine>(path: &Path, tx: Sender<Request<M>>) -> Result<(), String> {
    let p = short(path);
    if let Ok(md) = std::fs::symlink_metadata(&p) {
        if !md.file_type().is_socket() {
            return Err(format!("{}: exists and is not a socket", path.display()));
        }
        if UnixStream::connect(&p).is_ok() {
            return Err(format!(
                "{}: another {} uses this socket",
                path.display(),
                M::NAME
            ));
        }
        std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let l = UnixListener::bind(&p).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || serve(s, tx));
        }
    });
    Ok(())
}

/// Remove the socket file at the end of `run`.
pub fn remove(path: &Path) {
    let _ = std::fs::remove_file(short(path));
}

/// The machine waits for a connection. The end of the connection ends this too.
struct Hold<'a, M: Machine> {
    tx: &'a Sender<Request<M>>,
    on: bool,
}

impl<M: Machine> Hold<'_, M> {
    fn set(&mut self, on: bool) -> Reply {
        if on != self.on {
            let (tx, done) = channel();
            if self.tx.send(Request::Hold(on, tx)).is_err() || done.recv().is_err() {
                return Reply::err("the machine has stopped");
            }
            self.on = on;
        }
        Reply::ok("", Value::Null)
    }
}

impl<M: Machine> Drop for Hold<'_, M> {
    fn drop(&mut self) {
        self.set(false);
    }
}

fn serve<M: Machine>(s: UnixStream, tx: Sender<Request<M>>) {
    let Ok(mut w) = s.try_clone() else { return };
    let mut from = 0usize;
    let mut hold = Hold { tx: &tx, on: false };
    for line in BufReader::new(s).lines() {
        let Ok(line) = line else { break };
        let reply = match M::TABLE.parse(&line) {
            Ok(None) => continue,
            Ok(Some(c)) if c.command == Command::Panel => return panel(w, &tx),
            Ok(Some(Call {
                command: Command::CpuHold(on),
                ..
            })) => hold.set(on),
            // The processor cannot stop while it waits for the same connection.
            Ok(Some(c)) if c.command == Command::CpuWait && hold.on => {
                Reply::err("cpu wait: `cpu release` first")
            }
            Ok(Some(call)) => {
                let (rtx, rrx) = channel();
                if tx
                    .send(Request::Command {
                        call,
                        from,
                        reply: rtx,
                    })
                    .is_err()
                {
                    Reply::err("the machine has stopped")
                } else {
                    match rrx.recv() {
                        Ok((r, f)) => {
                            from = f;
                            r
                        }
                        Err(_) => Reply::err("no reply"),
                    }
                }
            }
            Err(e) => Reply::err(e),
        };
        if writeln!(w, "{}", reply.json()).is_err() {
            break;
        }
    }
}

/// The connection of a front panel (docs/common/front-panel.md, "The frames"): the
/// reply gives the signals, then each line is one frame, with two
/// hexadecimal digits for the share of time of each lamp.
fn panel<M: Machine>(mut w: UnixStream, tx: &Sender<Request<M>>) {
    let (ftx, frames) = sync_channel(4);
    let (rtx, filtered) = channel();
    let sent = tx.send(Request::Panel(ftx, rtx)).is_ok();
    let r = match filtered.recv() {
        Ok(filtered) if sent => Reply::ok(
            "",
            serde_json::json!({ "signals": M::PANEL.names(), "filtered": filtered }),
        ),
        _ => Reply::err("the machine has stopped"),
    };
    let mut line = r.json().to_string();
    loop {
        line.push('\n');
        if w.write_all(line.as_bytes()).is_err() {
            return;
        }
        let Ok(f) = frames.recv() else { return };
        line = M::PANEL.frame_text(&f);
    }
}

/// A connection of a client.
pub struct Client {
    w: UnixStream,
    r: BufReader<UnixStream>,
}

impl Client {
    pub fn connect(path: &Path) -> Result<Client, String> {
        let s = UnixStream::connect(short(path)).map_err(|e| format!("{}: {e}", path.display()))?;
        let r = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
        Ok(Client { w: s, r })
    }

    /// Send one line; the reply as JSON.
    pub fn send(&mut self, line: &str) -> Result<Value, String> {
        writeln!(self.w, "{line}").map_err(|e| e.to_string())?;
        let mut l = String::new();
        self.r.read_line(&mut l).map_err(|e| e.to_string())?;
        if l.is_empty() {
            return Err("the connection closed".into());
        }
        serde_json::from_str(&l).map_err(|e| format!("bad reply: {e}"))
    }
}

fn reply_of(v: &Value) -> Reply {
    if v["ok"].as_bool() == Some(true) {
        Reply::ok(v["text"].as_str().unwrap_or(""), v["result"].clone())
    } else {
        Reply::err(v["error"].as_str().unwrap_or("error"))
    }
}

/// The line with its file argument made absolute: the server has another
/// current directory than the client.
pub fn absolutize<M: Machine>(line: &str) -> String {
    let Some((mut w, n)) = M::TABLE.file(line) else {
        return line.to_string();
    };
    w[n] = crate::absolute(&w[n]).to_string_lossy().into_owned();
    w.iter().map(|x| quote(x)).collect::<Vec<_>>().join(" ")
}

/// `ctl [--control PATH] [--json] COMMAND...`.
pub fn ctl<M: Machine>(args: &[String]) -> Result<i32, String> {
    let mut path = None;
    let mut raw = false;
    let mut words = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--control" if words.is_empty() => path = it.next().map(PathBuf::from),
            "--json" if words.is_empty() => raw = true,
            _ => words.push(quote(a)),
        }
    }
    if words.is_empty() {
        return Err(format!(
            "usage: {} ctl [--control PATH] [--json] COMMAND...",
            M::NAME
        ));
    }
    let mut c = Client::connect(&client_path::<M>(path))?;
    let line = absolutize::<M>(&words.join(" "));
    let v = c.send(&line)?;
    let panel = |line| matches!(M::TABLE.parse(line), Ok(Some(c)) if c.command == Command::Panel);
    if v["ok"].as_bool() == Some(true) && panel(&line) {
        // The connection of a panel in another place, for example through
        // ssh (`neoks10-panel --command`): the lines as they come, until one
        // of the two ends stops.
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{v}").and_then(|()| std::io::copy(&mut c.r, &mut out));
        return Ok(0);
    }
    if raw {
        println!("{v}");
    } else {
        let r = reply_of(&v);
        let t = r.text.trim_end();
        if r.ok {
            if !t.is_empty() {
                println!("{t}");
            }
        } else {
            eprintln!("error: {t}");
        }
    }
    Ok(if v["ok"].as_bool() == Some(true) {
        0
    } else {
        1
    })
}

fn remote_units(c: &mut Client) -> Units {
    let mut u = Units::default();
    for k in 0..UNITS {
        u.disk.push((k, "-".into()));
        u.tape.push((k, "-".into()));
        u.line.push((k, "-".into()));
    }
    if let Ok(v) = c.send("show devices")
        && let Some(list) = v["result"]["units"].as_array()
    {
        for x in list {
            let (Some(kind), Some(n)) = (x["kind"].as_str(), x["unit"].as_u64()) else {
                continue;
            };
            let name = Path::new(x["image"].as_str().unwrap_or(""))
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let d = format!(
                "{name}{}",
                if x["read_only"].as_bool() == Some(true) {
                    " (ro)"
                } else {
                    ""
                }
            );
            let list = if kind == "disk" {
                &mut u.disk
            } else {
                &mut u.tape
            };
            if let Some(e) = list.get_mut(n as usize) {
                e.1 = d;
            }
        }
    }
    if let Ok(v) = c.send("dz show")
        && let Some(list) = v["result"]["lines"].as_array()
    {
        for x in list {
            let Some(n) = x["line"].as_u64() else {
                continue;
            };
            let l = x["listen"].as_str().unwrap_or("no listener");
            let c = if x["peer"].is_null() {
                ""
            } else {
                ", connected"
            };
            if let Some(e) = u.line.get_mut(n as usize) {
                e.1 = format!("{l}{c}");
            }
        }
    }
    u
}

/// `console [--control PATH]`: the prompt on another terminal.
/// Ctrl-D ends it; `quit` ends the emulator.
pub fn console<M: Machine>(args: &[String]) -> Result<i32, String> {
    let path = match args {
        [] => None,
        [f, p] if f == "--control" => Some(PathBuf::from(p)),
        _ => return Err(format!("usage: {} console [--control PATH]", M::NAME)),
    };
    let path = client_path::<M>(path);
    let mut c = Client::connect(&path)?;
    let shared = std::sync::Arc::new(std::sync::Mutex::new(remote_units(&mut c)));
    let mut ed = terminal::editor(M::TABLE, shared.clone());
    let prompt = terminal::prompt(M::NAME);
    println!("{} console on {}; Ctrl-D ends it", M::NAME, path.display());
    loop {
        let line = match ed.read_line(&prompt) {
            Ok(Signal::Success(l)) => l,
            Ok(Signal::CtrlC(_)) => continue,
            Ok(_) => return Ok(0),
            Err(e) => return Err(e.to_string()),
        };
        let line = M::TABLE.expand(&line);
        match line
            .as_ref()
            .map_err(String::clone)
            .and_then(|l| M::TABLE.parse(l))
        {
            Ok(None) => continue,
            Ok(Some(c)) if c.command == Command::Cty => continue,
            Err(e) => {
                println!("{e}");
                continue;
            }
            Ok(Some(call)) => {
                let v = c.send(&absolutize::<M>(&line?))?;
                let r = reply_of(&v);
                let t = r.text.trim_end();
                if r.ok {
                    if !t.is_empty() {
                        println!("{t}");
                    }
                } else {
                    println!("error: {t}");
                }
                if call.command == Command::Quit {
                    return Ok(0);
                }
                if let Ok(mut u) = shared.lock() {
                    *u = remote_units(&mut c);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::words;

    #[test]
    fn quoting() {
        assert_eq!(quote("tape"), "tape");
        assert_eq!(quote("its\\r"), "its\\r");
        assert_eq!(quote("a b"), "\"a b\"");
        assert_eq!(quote("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(words(&quote("say \"hi\"")).unwrap(), ["say \"hi\""]);
    }
}
