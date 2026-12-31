//! What the machine thread gets, and what it answers.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Sender, SyncSender};

use front_panel::Shares;
use serde_json::{Value, json};

use crate::Machine;
use crate::command::{Call, Units};

/// The reply to a command.
#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub ok: bool,
    /// For a person.
    pub text: String,
    /// For a program.
    pub result: Value,
}

impl Reply {
    pub fn ok(text: impl Into<String>, result: Value) -> Reply {
        Reply {
            ok: true,
            text: text.into(),
            result,
        }
    }

    pub fn err(text: impl Into<String>) -> Reply {
        Reply {
            ok: false,
            text: text.into(),
            result: Value::Null,
        }
    }

    /// The line of the control protocol.
    pub fn json(&self) -> String {
        let v = if self.ok {
            json!({"ok": true, "result": self.result, "text": self.text})
        } else {
            json!({"ok": false, "error": self.text})
        };
        v.to_string()
    }
}

impl From<Result<String, String>> for Reply {
    fn from(r: Result<String, String>) -> Self {
        match r {
            Ok(t) => Reply::ok(t, Value::Null),
            Err(e) => Reply::err(e),
        }
    }
}

/// What the machine thread sends to the terminal and the clients.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    /// Output of the console terminal of the guest.
    Cty(Vec<u8>),
    /// A message of the emulator (a halt, the end of a script).
    Notice(String),
    /// Show what waits (the terminal sends this to its own printer when
    /// the prompt closes).
    Flush,
}

pub enum Request<M: Machine> {
    /// A command; `from` is the output position of the client for `expect`. The
    /// reply has the new position for `expect`.
    Command {
        call: Call<M::Command>,
        from: usize,
        reply: Sender<(Reply, usize)>,
    },
    /// The machine waits for a connection, or goes on. The reply comes when it does so.
    Hold(bool, Sender<()>),
    /// Keys from the terminal.
    Keys(Vec<u8>),
    /// Send the output and the notices to this channel from now on.
    Subscribe(Sender<Out>),
    /// The units and their images, for the completion.
    Units(Sender<Units>),
    /// A connection to a terminal line (`telnet.rs`). The reply is the number of
    /// the connection, or why the line does not take it.
    DzConnect {
        line: usize,
        peer: SocketAddr,
        out: Sender<Vec<u8>>,
        /// The writer subtracts what it has written.
        pending: Arc<AtomicUsize>,
        reply: Sender<Result<u64, String>>,
    },
    DzInput {
        line: usize,
        id: u64,
        data: Vec<u8>,
    },
    DzHangup {
        line: usize,
        id: u64,
    },
    /// A front panel. The reply is true if the frames are the brightness, and false if
    /// they are the shares of time.
    Panel(SyncSender<Shares>, Sender<bool>),
    Machine(M::Request),
}

/// `path` as an absolute path, without a look at the file system.
pub fn absolute(path: &str) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path))
}
