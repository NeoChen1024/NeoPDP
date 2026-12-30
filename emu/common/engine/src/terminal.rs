//! The terminal of a run (docs/pdp10/emulator.md, "Operator console"):
//! CTY mode and command mode.
//!
//! - CTY mode: raw mode; each key goes to the CTY, the CTY output goes to
//!   the terminal. An escape character (`Machine::ESCAPES`) opens the prompt.
//! - Command mode: the reedline prompt. The guest goes on; its CTY output
//!   waits until the prompt closes. An empty line, `cty`, Ctrl-C or Ctrl-D
//!   close the prompt.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use crossterm::event::{Event, KeyEvent, KeyEventKind};
use reedline::{
    ColumnarMenu, Completer, CompletionResult, DefaultHinter, DefaultPrompt, DefaultPromptSegment,
    Emacs, FileBackedHistory, KeyCode, KeyModifiers, MenuBuilder, Reedline, ReedlineEvent,
    ReedlineMenu, Signal, Span, Suggestion, default_emacs_keybindings,
};

use crate::command::{Table, Units};
use crate::{Call, Command, Machine, Out, Reply, Request};

/// Ctrl-], an escape character of all machines (docs/pdp10/emulator.md, design
/// decision 3).
pub const ESCAPE: u8 = 0o35;

/// The completer of the console: the command table and the units. The
/// console updates the units after each command.
struct Complete<C: 'static> {
    table: &'static Table<C>,
    units: Arc<Mutex<Units>>,
}

impl<C> Completer for Complete<C> {
    fn complete(&mut self, line: &str, pos: usize) -> CompletionResult {
        let units = self.units.lock().map(|u| u.clone()).unwrap_or_default();
        let (start, cands) = self.table.complete(line, pos, &units);
        let v: Vec<Suggestion> = cands
            .into_iter()
            .map(|c| Suggestion {
                value: c.value,
                description: (!c.help.is_empty()).then_some(c.help),
                span: Span { start, end: pos },
                append_whitespace: c.space,
                ..Default::default()
            })
            .collect();
        CompletionResult::fresh(v)
    }
}

/// A line editor with the command completion, a menu on Tab, and hints
/// from the history.
pub(crate) fn editor<M: Machine>(units: Arc<Mutex<Units>>) -> Reedline {
    let menu = ColumnarMenu::default().with_name("completion_menu");
    let mut keys = default_emacs_keybindings();
    keys.add_binding(
        KeyModifiers::NONE,
        KeyCode::Tab,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::Menu("completion_menu".into()),
            ReedlineEvent::MenuNext,
        ]),
    );
    let history = FileBackedHistory::new(1000).map(Box::new);
    let mut ed = Reedline::create()
        .with_completer(Box::new(Complete {
            table: M::TABLE,
            units,
        }))
        .with_menu(ReedlineMenu::EngineCompleter(Box::new(menu)))
        .with_hinter(Box::new(DefaultHinter::default()))
        .with_edit_mode(Box::new(Emacs::new(keys)))
        .with_quick_completions(true)
        .with_partial_completions(true);
    if let Ok(h) = history {
        ed = ed.with_history(h);
    }
    ed
}

pub(crate) fn prompt<M: Machine>() -> DefaultPrompt {
    DefaultPrompt::new(
        DefaultPromptSegment::Basic(M::NAME.into()),
        DefaultPromptSegment::Empty,
    )
}

/// Ask the engine and wait for the reply.
fn ask<M: Machine>(tx: &Sender<Request<M>>, call: Call<M::Command>) -> Reply {
    let (rtx, rrx) = channel();
    if tx
        .send(Request::Command {
            call,
            from: 0,
            reply: rtx,
        })
        .is_err()
    {
        return Reply::err("the machine has stopped");
    }
    rrx.recv()
        .map(|r| r.0)
        .unwrap_or_else(|_| Reply::err("no reply"))
}

fn units<M: Machine>(tx: &Sender<Request<M>>) -> Units {
    let (utx, urx) = channel();
    let _ = tx.send(Request::Units(utx));
    urx.recv().unwrap_or_default()
}

/// Write one message of the engine. The terminal has 7 bits for a character. `raw`: the
/// terminal is in raw mode.
pub(crate) fn show(o: &Out, raw: bool) {
    let mut so = std::io::stdout().lock();
    let _ = match o {
        Out::Cty(b) => {
            let b: Vec<u8> = b.iter().map(|c| c & 0o177).filter(|&c| c != 0).collect();
            so.write_all(&b)
        }
        Out::Notice(t) if raw => write!(so, "\r\n{t}\r\n"),
        Out::Notice(t) => writeln!(so, "\n{t}"),
        Out::Flush => Ok(()),
    };
    let _ = so.flush();
}

/// Print the output and the notices; hold them while `held` is set.
fn printer(rx: Receiver<Out>, held: Arc<AtomicBool>) {
    let mut wait: Vec<Out> = Vec::new();
    for o in rx {
        if held.load(Ordering::SeqCst) {
            if o != Out::Flush {
                wait.push(o);
            }
            continue;
        }
        for w in wait.drain(..) {
            show(&w, true);
        }
        show(&o, true);
    }
}

/// The bytes that a key sends on a terminal.
fn terminal_bytes(k: &KeyEvent) -> Option<Vec<u8>> {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let mut b = match k.code {
        KeyCode::Char(c) if ctrl => {
            // crossterm reports bytes 034 to 037 as Ctrl-4 to Ctrl-7.
            let v = match c {
                '4'..='7' => 0o34 + (c as u8 - b'4'),
                ' ' | '2' | '@' => 0,
                c if c.is_ascii() => (c.to_ascii_uppercase() as u8) & 0o37,
                _ => return None,
            };
            vec![v]
        }
        KeyCode::Char(c) if c.is_ascii() => vec![c as u8],
        KeyCode::Char(_) => return None,
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => vec![0o177],
        KeyCode::Esc => vec![0o33],
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        KeyCode::Up => b"\x1b[A".to_vec(),
        KeyCode::Down => b"\x1b[B".to_vec(),
        KeyCode::Right => b"\x1b[C".to_vec(),
        KeyCode::Left => b"\x1b[D".to_vec(),
        _ => return None,
    };
    if alt {
        b.insert(0, 0o33);
    }
    Some(b)
}

/// What a key is: an escape character, or bytes for the guest.
enum Key {
    Escape,
    Bytes(Vec<u8>),
}

/// `None` for a key without bytes.
fn key(k: &KeyEvent, escapes: &[u8]) -> Option<Key> {
    let b = terminal_bytes(k)?;
    Some(match b[..] {
        [c] if escapes.contains(&c) => Key::Escape,
        _ => Key::Bytes(b),
    })
}

/// Text in raw mode: each line ends with CR LF.
fn say(t: &str) {
    let mut so = std::io::stdout().lock();
    for line in t.trim_end().lines() {
        let _ = write!(so, "{line}\r\n");
    }
    let _ = so.flush();
}

/// The terminal loop. Returns when the operator quits or the machine
/// thread ends. One reader: crossterm reads the keys in both modes, so
/// that no key waits in a buffer of the other mode.
pub(crate) fn run<M: Machine>(tx: Sender<Request<M>>, ended: &AtomicBool) {
    // Raw mode before the first CTY output, so that the terminal does not
    // change its line ends.
    if crossterm::terminal::enable_raw_mode().is_err() {
        eprintln!("{}: the terminal has no raw mode", M::NAME);
        return;
    }
    let held = Arc::new(AtomicBool::new(false));
    let (otx, orx) = channel();
    let _ = tx.send(Request::Subscribe(otx.clone()));
    let h = held.clone();
    std::thread::spawn(move || printer(orx, h));
    let shared = Arc::new(Mutex::new(units(&tx)));
    let mut ed = editor::<M>(shared.clone());
    let prompt = prompt::<M>();
    loop {
        if ended.load(Ordering::SeqCst) {
            break;
        }
        match crossterm::event::poll(std::time::Duration::from_millis(100)) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(_) => break,
        }
        let Ok(ev) = crossterm::event::read() else {
            break;
        };
        let Event::Key(k) = ev else { continue };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        match key(&k, M::ESCAPES) {
            Some(Key::Escape) => {}
            Some(Key::Bytes(b)) => match tx.send(Request::Keys(b)) {
                Ok(()) => continue,
                Err(_) => break,
            },
            None => continue,
        }
        held.store(true, Ordering::SeqCst);
        say("");
        let quit = command_mode(&tx, &mut ed, &prompt, &shared);
        held.store(false, Ordering::SeqCst);
        let _ = otx.send(Out::Flush);
        if quit {
            break;
        }
    }
    let _ = crossterm::terminal::disable_raw_mode();
}

/// The prompt, until it closes. True if the operator quits. The terminal
/// is in raw mode also while a command runs, so that Ctrl-C and Ctrl-\
/// (SIGQUIT) do not stop the program.
fn command_mode<M: Machine>(
    tx: &Sender<Request<M>>,
    ed: &mut Reedline,
    prompt: &DefaultPrompt,
    shared: &Mutex<Units>,
) -> bool {
    loop {
        let line = ed.read_line(prompt);
        let _ = crossterm::terminal::enable_raw_mode();
        let line = match line {
            Ok(Signal::Success(l)) => l,
            Ok(_) => return false,
            Err(e) => {
                say(&format!("{}: {e}", M::NAME));
                return false;
            }
        };
        let call = match M::TABLE.expand(&line).and_then(|l| M::TABLE.parse(&l)) {
            Ok(None) => return false,
            Ok(Some(c)) if c.command == Command::Cty => return false,
            Ok(Some(c)) => c,
            Err(e) => {
                say(&e);
                continue;
            }
        };
        let quit = call.command == Command::Quit;
        let r = ask(tx, call);
        print_reply(&r);
        if quit {
            return true;
        }
        // The units may have changed (attach, mount).
        if let Ok(mut u) = shared.lock() {
            *u = units(tx);
        }
    }
}

fn print_reply(r: &Reply) {
    if r.ok {
        say(&r.text);
    } else {
        say(&format!("error: {}", r.text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(c: KeyCode, m: KeyModifiers, escapes: &[u8]) -> Option<Vec<u8>> {
        match key(&KeyEvent::new(c, m), escapes)? {
            Key::Escape => None,
            Key::Bytes(b) => Some(b),
        }
    }

    #[test]
    fn keys() {
        let n = KeyModifiers::NONE;
        let c = KeyModifiers::CONTROL;
        let both = &[0o35, 0o34];
        for (code, modifiers, expected) in [
            (KeyCode::Char('a'), n, &b"a"[..]),
            (KeyCode::Char('z'), c, &[0o32]),
            (KeyCode::Char('c'), c, &[3]),
            (KeyCode::Char('6'), c, &[0o36]),
            (KeyCode::Enter, n, b"\r"),
            (KeyCode::Backspace, n, &[0o177]),
            (KeyCode::Char('g'), KeyModifiers::ALT, b"\x1bg"),
            (KeyCode::Char(']'), n, b"]"),
        ] {
            assert_eq!(bytes(code, modifiers, both), Some(expected.to_vec()));
        }
        // Ctrl-] (035) and Ctrl-\ (034): a terminal reports them as Ctrl-5 and Ctrl-4,
        // or as Ctrl-] and Ctrl-\. An escape character is not a key for the guest.
        for ch in ['5', ']', '4', '\\'] {
            assert_eq!(bytes(KeyCode::Char(ch), c, both), None, "{ch}");
        }
        assert_eq!(bytes(KeyCode::Char('4'), c, &[ESCAPE]), Some(vec![0o34]));
    }
}
