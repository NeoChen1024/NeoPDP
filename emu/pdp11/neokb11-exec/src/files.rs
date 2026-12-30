//! The open files of all processes.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use crate::error::{EBADF, EINVAL, EIO, EPIPE, ESPIPE, number};
use crate::terminal::Terminal;

/// The bytes that wait in a pipe.
const PIPE: usize = 4096;
/// The block of a directory. No entry goes over its end.
const BLOCK: usize = 512;
/// The longest name in a directory.
const NAME: usize = 63;

pub enum Object {
    File(File),
    /// The bytes of a directory, as a program reads them, the position, and its name for the program.
    Directory(Vec<u8>, usize, PathBuf),
    Null,
    Input,
    Output,
    Error,
    Terminal,
    /// The ends of a pipe: its number, and if it is the end for the writes.
    Pipe(usize, bool),
}

struct Open {
    object: Object,
    /// The descriptors of all processes that have it.
    count: usize,
}

#[derive(Default)]
struct Pipe {
    bytes: VecDeque<u8>,
    readers: usize,
    writers: usize,
}

/// The result of a read or a write.
pub enum Transfer<T> {
    Done(T),
    /// The other end of the pipe must do something first.
    Waits,
    Error(u16),
}

#[derive(Default)]
pub struct Files {
    pub terminal: Option<Terminal>,
    open: Vec<Option<Open>>,
    pipes: Vec<Pipe>,
}

impl Files {
    pub fn add(&mut self, object: Object) -> usize {
        if let Object::Pipe(pipe, writes) = object {
            let pipe = &mut self.pipes[pipe];
            *(if writes {
                &mut pipe.writers
            } else {
                &mut pipe.readers
            }) += 1;
        }
        let open = Some(Open { object, count: 1 });
        match self.open.iter().position(Option::is_none) {
            Some(n) => {
                self.open[n] = open;
                n
            }
            None => {
                self.open.push(open);
                self.open.len() - 1
            }
        }
    }

    /// A new pipe: the end for the reads, and that for the writes.
    pub fn pipe(&mut self) -> (usize, usize) {
        self.pipes.push(Pipe::default());
        let pipe = self.pipes.len() - 1;
        (
            self.add(Object::Pipe(pipe, false)),
            self.add(Object::Pipe(pipe, true)),
        )
    }

    /// One more descriptor for the file.
    pub fn share(&mut self, n: usize) {
        if let Some(open) = &mut self.open[n] {
            open.count += 1;
        }
    }

    pub fn close(&mut self, n: usize) {
        let Some(open) = &mut self.open[n] else {
            return;
        };
        open.count -= 1;
        if open.count == 0 {
            if let Object::Pipe(pipe, writes) = open.object {
                let pipe = &mut self.pipes[pipe];
                *(if writes {
                    &mut pipe.writers
                } else {
                    &mut pipe.readers
                }) -= 1;
            }
            self.open[n] = None;
        }
    }

    pub fn object(&mut self, n: usize) -> &mut Object {
        &mut self.open[n]
            .as_mut()
            .expect("a descriptor has an open file")
            .object
    }

    pub fn read(&mut self, n: usize, count: usize) -> Transfer<Vec<u8>> {
        let mut buffer = vec![0; count];
        let result = match self.object(n) {
            Object::File(file) => file.read(&mut buffer),
            Object::Input => std::io::stdin().read(&mut buffer),
            Object::Terminal => match &mut self.terminal {
                Some(terminal) => match terminal.line.read(count) {
                    Some(bytes) => return Transfer::Done(bytes),
                    None if terminal.is_closed() => Ok(0),
                    None => return Transfer::Waits,
                },
                None => return Transfer::Error(EIO),
            },
            Object::Null => Ok(0),
            Object::Directory(bytes, at, _) => {
                let part = &bytes[(*at).min(bytes.len())..];
                let count = count.min(part.len());
                buffer[..count].copy_from_slice(&part[..count]);
                *at += count;
                Ok(count)
            }
            &mut Object::Pipe(pipe, false) => {
                let pipe = &mut self.pipes[pipe];
                if pipe.bytes.is_empty() && pipe.writers != 0 && count != 0 {
                    return Transfer::Waits;
                }
                let count = count.min(pipe.bytes.len());
                buffer = pipe.bytes.drain(..count).collect();
                Ok(count)
            }
            _ => return Transfer::Error(EBADF),
        };
        match result {
            Ok(count) => {
                buffer.truncate(count);
                Transfer::Done(buffer)
            }
            Err(e) => Transfer::Error(number(&e)),
        }
    }

    pub fn write(&mut self, n: usize, bytes: &[u8]) -> Transfer<usize> {
        let result = match self.object(n) {
            Object::File(file) => file.write_all(bytes),
            Object::Output => {
                let mut out = std::io::stdout().lock();
                out.write_all(bytes).and_then(|()| out.flush())
            }
            Object::Error => std::io::stderr().write_all(bytes),
            Object::Terminal => match &self.terminal {
                Some(terminal) => terminal.write(bytes),
                None => return Transfer::Error(EIO),
            },
            Object::Null => Ok(()),
            &mut Object::Pipe(pipe, true) => {
                let pipe = &mut self.pipes[pipe];
                if pipe.readers == 0 {
                    return Transfer::Error(EPIPE);
                }
                let count = bytes.len().min(PIPE - pipe.bytes.len());
                if count == 0 && !bytes.is_empty() {
                    return Transfer::Waits;
                }
                pipe.bytes.extend(&bytes[..count]);
                return Transfer::Done(count);
            }
            _ => return Transfer::Error(EBADF),
        };
        match result {
            Ok(()) => Transfer::Done(bytes.len()),
            Err(e) => Transfer::Error(number(&e)),
        }
    }

    pub fn seek(&mut self, n: usize, offset: i32, whence: u16) -> Result<u32, u16> {
        let to = match (whence, u64::try_from(offset)) {
            (0, Ok(offset)) => SeekFrom::Start(offset),
            (1, _) => SeekFrom::Current(offset.into()),
            (2, _) => SeekFrom::End(offset.into()),
            _ => return Err(EINVAL),
        };
        match self.object(n) {
            Object::File(file) => file.seek(to).map(|at| at as u32).map_err(|e| number(&e)),
            Object::Directory(bytes, at, _) => {
                let new = match to {
                    SeekFrom::Start(n) => n as i64,
                    SeekFrom::Current(n) => *at as i64 + n,
                    SeekFrom::End(n) => bytes.len() as i64 + n,
                };
                *at = usize::try_from(new).map_err(|_| EINVAL)?;
                Ok(*at as u32)
            }
            Object::Null => Ok(0),
            _ => Err(ESPIPE),
        }
    }
}

/// The bytes of a directory: for each file its number, the length of the entry, the length of the name, and the name with
/// one to four zeros behind it (`/usr/include/sys/dir.h`). The last entry of a block goes up to its end.
pub fn directory(names: Vec<Vec<u8>>, number: &mut dyn FnMut(&[u8]) -> u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut last = 0;
    let length = |bytes: &mut Vec<u8>, entry: usize, end: usize| {
        bytes.resize(end, 0);
        bytes[entry + 2..entry + 4].copy_from_slice(&((end - entry) as u16).to_le_bytes());
    };
    for name in names.into_iter().filter(|n| n.len() <= NAME) {
        let size = (6 + name.len() + 4) & !3;
        if bytes.len() % BLOCK + size > BLOCK {
            let end = bytes.len().next_multiple_of(BLOCK);
            length(&mut bytes, last, end);
        }
        last = bytes.len();
        bytes.extend(number(&name).to_le_bytes());
        bytes.extend((size as u16).to_le_bytes());
        bytes.extend((name.len() as u16).to_le_bytes());
        bytes.extend(&name);
        bytes.resize(last + size, 0);
    }
    let end = bytes.len().next_multiple_of(BLOCK);
    length(&mut bytes, last, end);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_entry_goes_over_a_block() {
        let names: Vec<String> = (0..40)
            .map(|n| format!("{}{n:02}", "x".repeat(n)))
            .collect();
        let bytes = directory(
            names.iter().map(|n| n.clone().into_bytes()).collect(),
            &mut |_| 7,
        );
        assert_eq!(bytes.len() % BLOCK, 0);
        let word = |at: usize| usize::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
        let (mut at, mut found) = (0, Vec::new());
        while at < bytes.len() {
            let (size, name) = (word(at + 2), word(at + 4));
            assert!(at % BLOCK + size <= BLOCK && size >= name + 7 && word(at) == 7);
            assert_eq!(bytes[at + 6 + name], 0);
            found.push(String::from_utf8(bytes[at + 6..][..name].to_vec()).unwrap());
            at += size;
        }
        assert_eq!(found, names);
    }

    #[test]
    fn a_pipe() {
        let mut files = Files::default();
        let (reads, writes) = files.pipe();
        assert!(matches!(files.read(reads, 10), Transfer::Waits));
        assert!(matches!(
            files.write(writes, &[1; 5000]),
            Transfer::Done(4096)
        ));
        assert!(matches!(files.write(writes, &[1]), Transfer::Waits));
        assert!(matches!(files.read(reads, 5000), Transfer::Done(b) if b.len() == 4096));
        files.share(writes);
        files.close(writes);
        assert!(matches!(files.read(reads, 1), Transfer::Waits));
        files.close(writes);
        assert!(matches!(files.read(reads, 1), Transfer::Done(b) if b.is_empty()));
        let (reads, writes) = files.pipe();
        files.close(reads);
        assert!(matches!(files.write(writes, &[1]), Transfer::Error(EPIPE)));
    }
}
