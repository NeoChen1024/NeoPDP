//! The terminal lines on the side of the host.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;

use serde_json::{Value, json};

use crate::command::UNITS;
use crate::{Engine, Input, Machine, Reply, Work, telnet};

/// The host side of one line.
#[derive(Default)]
pub(crate) struct Line {
    pub(crate) listener: Option<telnet::Listener>,
    /// The connection: its number, the address of the host, the channel
    /// to its writer.
    conn: Option<Conn>,
}

struct Conn {
    id: u64,
    peer: SocketAddr,
    out: Sender<Vec<u8>>,
    /// The bytes that the writer has not yet given to the socket.
    pending: Arc<AtomicUsize>,
}

/// All lines.
#[derive(Default)]
pub struct Lines {
    pub(crate) lines: [Line; UNITS],
    /// The number of the last connection.
    last: u64,
}

impl Lines {
    /// The address at which the listener of a line listens.
    pub fn address(&self, line: usize) -> Option<SocketAddr> {
        self.lines[line].listener.as_ref().map(|l| l.addr)
    }

    /// The text of each line for the completion.
    pub(crate) fn units(&self) -> Vec<(usize, String)> {
        let text = |l: &Line| {
            let address = l.listener.as_ref().map(|l| l.addr.to_string());
            let end = if l.conn.is_some() { ", connected" } else { "" };
            format!("{}{end}", address.unwrap_or("no listener".into()))
        };
        self.lines.iter().map(text).enumerate().collect()
    }
}

/// The output that the program holds for a client of a line: above HOLD_HIGH
/// bytes the line is held (`Input::DzHold`), at HOLD_LOW or less it goes
/// on. The socket buffer of the host comes on top.
pub const HOLD_HIGH: usize = 64 * 1024;

pub const HOLD_LOW: usize = 32 * 1024;

impl<M: Machine> Engine<M> {
    /// Give the output of the lines to their clients.
    pub(crate) fn lines_output(&mut self) {
        for k in 0..UNITS {
            let l = &mut self.m.lines().lines[k];
            if l.output.is_empty() {
                continue;
            }
            let b = std::mem::take(&mut l.output);
            self.m.note(Work::Line(k));
            if let Some(c) = &self.lines.lines[k].conn {
                c.pending.fetch_add(b.len(), Ordering::SeqCst);
                if c.out.send(b).is_err() {
                    c.pending.store(0, Ordering::SeqCst);
                }
            }
        }
        // Hold or release the output of each line by the bytes that its client has
        // not taken.
        for line in 0..UNITS {
            let Some(c) = &self.lines.lines[line].conn else {
                continue;
            };
            let pending = c.pending.load(Ordering::SeqCst);
            let held = self.m.lines().lines[line].hold;
            if !held && pending > HOLD_HIGH {
                let _ = self.input(Input::DzHold { line, on: true });
            } else if held && pending <= HOLD_LOW {
                let _ = self.input(Input::DzHold { line, on: false });
            }
        }
    }

    pub(crate) fn line_connect(
        &mut self,
        line: usize,
        peer: SocketAddr,
        out: Sender<Vec<u8>>,
        pending: Arc<AtomicUsize>,
    ) -> Result<u64, String> {
        if self.replaying() {
            return Err("the emulator replays a record".into());
        }
        if self.lines.lines[line].conn.is_some() {
            return Err(format!("line {line} is busy"));
        }
        self.input(Input::DzConnect(line))?;
        self.lines.last += 1;
        let id = self.lines.last;
        self.lines.lines[line].conn = Some(Conn {
            id,
            peer,
            out,
            pending,
        });
        Ok(id)
    }

    /// The connection `id` has the line.
    pub(crate) fn line_has(&self, line: usize, id: u64) -> bool {
        self.lines.lines[line]
            .conn
            .as_ref()
            .is_some_and(|c| c.id == id)
    }

    /// The end of a connection. Dropping the sender ends the writer, which closes the
    /// socket.
    pub(crate) fn line_hangup(&mut self, line: usize) -> Result<String, String> {
        match self.lines.lines[line].conn.take() {
            Some(_) => self.input(Input::DzHangup(line)),
            None => Err(format!("dz line {line} has no connection")),
        }
    }

    /// Listen on `addr` for a line.
    pub fn dz_listen(&mut self, line: usize, addr: &str) -> Result<String, String> {
        if self.replaying() {
            return Err("a replay takes no connections".into());
        }
        let Some(tx) = self.requests.clone() else {
            return Err("this run takes no requests".into());
        };
        // The old listener stops first, so that the same address works.
        self.lines.lines[line].listener = None;
        let l = telnet::listen(line, addr, tx)?;
        let t = format!("dz line {line}: listens on {}", l.addr);
        self.lines.lines[line].listener = Some(l);
        Ok(t)
    }

    pub(crate) fn dz_close(&mut self, line: usize) -> Reply {
        match self.lines.lines[line].listener.take() {
            Some(x) => Reply::ok(format!("dz line {line}: {} closed", x.addr), Value::Null),
            None => Reply::err(format!("dz line {line} does not listen")),
        }
    }

    pub(crate) fn dz_show(&self) -> Reply {
        let mut text = String::new();
        let mut list = Vec::new();
        for (k, l) in self.lines.lines.iter().enumerate() {
            let listen = self.lines.address(k).map(|a| a.to_string());
            let peer = l.conn.as_ref().map(|c| c.peer.to_string());
            text += &format!(
                "dz line {k}: {}, {}\n",
                listen
                    .as_ref()
                    .map_or("no listener".to_string(), |a| format!("listens on {a}")),
                peer.as_ref()
                    .map_or("no connection".to_string(), |p| format!(
                        "connected from {p}"
                    ))
            );
            list.push(json!({"line": k, "listen": listen, "peer": peer}));
        }
        Reply::ok(text, json!({"lines": list}))
    }
}
