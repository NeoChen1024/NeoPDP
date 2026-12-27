//! The terminal: the console terminal of the guest, and the operator console
//! behind the escape character.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::mpsc::{Sender, channel};

use crossterm::terminal::{disable_raw_mode, enable_raw_mode};

use crate::command::{self, Command};
use crate::engine::Request;

/// Ctrl-], as `neoks10`.
const ESCAPE: u8 = 0o35;
const PROMPT: &str = "neokb11> ";

/// Starts the thread of the keyboard, if there is one. The terminal is in raw
/// mode until [`restore`].
pub fn start(requests: Sender<Request>) {
    if !std::io::stdin().is_terminal() || enable_raw_mode().is_err() {
        return;
    }
    eprint!("neokb11: Ctrl-] opens the operator console\r\n");
    std::thread::spawn(move || {
        while keys(&requests).is_some() {
            if operator(&requests).is_none() {
                break;
            }
        }
    });
}

pub fn restore() {
    let _ = disable_raw_mode();
}

/// The keys go to the guest until the escape character. None at the end.
fn keys(requests: &Sender<Request>) -> Option<()> {
    let mut input = std::io::stdin().lock();
    loop {
        let bytes = input.fill_buf().ok().filter(|b| !b.is_empty())?;
        let end = bytes.iter().position(|b| *b == ESCAPE);
        let keys = bytes[..end.unwrap_or(bytes.len())].to_vec();
        input.consume(keys.len() + usize::from(end.is_some()));
        requests.send(Request::Keys(keys)).ok()?;
        if end.is_some() {
            return Some(());
        }
    }
}

/// The commands of the operator until an empty line. The guest goes on, and its
/// output waits. None at the end.
fn operator(requests: &Sender<Request>) -> Option<()> {
    requests.send(Request::Hold(true)).ok()?;
    let _ = disable_raw_mode();
    println!();
    loop {
        print!("{PROMPT}");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).ok()?;
        let command = match command::parse(&line) {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                println!("{e}");
                continue;
            }
        };
        let quit = command == Command::Quit;
        let (reply, answer) = channel();
        requests.send(Request::Command(command, reply)).ok()?;
        match answer.recv().ok()? {
            Ok(text) if text.is_empty() => {}
            Ok(text) => println!("{text}"),
            Err(e) => println!("error: {e}"),
        }
        if quit {
            return None;
        }
    }
    let _ = enable_raw_mode();
    requests.send(Request::Hold(false)).ok()
}
