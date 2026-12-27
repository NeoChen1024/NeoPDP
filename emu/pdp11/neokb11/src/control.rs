//! The control socket. Its only command is `panel`: the frames of the front panel
//! for `neokb11-panel` (docs/common/front-panel.md, "The frames").

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::mpsc::{Sender, sync_channel};

use kb11_panel::table::LAYOUT;

use crate::engine::Request;

pub fn listen(path: &Path, requests: Sender<Request>) -> Result<(), String> {
    let at = |e: std::io::Error| format!("{}: {e}", path.display());
    if UnixStream::connect(path).is_ok() {
        return Err(format!(
            "{}: another neokb11 has this socket",
            path.display()
        ));
    }
    // The socket of a program that did not end well has no listener.
    if std::fs::symlink_metadata(path).is_ok_and(|m| {
        use std::os::unix::fs::FileTypeExt;
        m.file_type().is_socket()
    }) {
        std::fs::remove_file(path).map_err(at)?;
    }
    let listener = UnixListener::bind(path).map_err(at)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(at)?;
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let requests = requests.clone();
            std::thread::spawn(move || serve(s, &requests));
        }
    });
    Ok(())
}

fn serve(s: UnixStream, requests: &Sender<Request>) -> Option<()> {
    let mut line = String::new();
    BufReader::new(s.try_clone().ok()?)
        .read_line(&mut line)
        .ok()?;
    let mut s = s;
    if line.trim() != "panel" {
        return writeln!(s, r#"{{"ok":false,"error":"the only command is panel"}}"#).ok();
    }
    let (client, frames) = sync_channel(4);
    requests.send(Request::Panel(client)).ok()?;
    let names = LAYOUT.names();
    writeln!(
        s,
        r#"{{"ok":true,"result":{{"signals":"{names}","filtered":false}},"text":""}}"#
    )
    .ok()?;
    for frame in frames {
        writeln!(s, "{}", LAYOUT.frame_text(&frame)).ok()?;
    }
    Some(())
}
