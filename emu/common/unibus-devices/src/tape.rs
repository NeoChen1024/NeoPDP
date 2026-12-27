//! The image of a magnetic tape.
//!
//! Each record is a count of its frames, the frames, one more byte if the count is odd,
//! and the count again. A count has 32 bits, the low byte first. A count of 0, which stands
//! alone, is a tape mark. This is the format of SIMH and of the tools of the ITS build.

use std::fs::File;
use std::os::unix::fs::FileExt;

use serde::{Deserialize, Serialize};

/// The count that is a tape mark.
const MARK: u32 = 0;
/// The count that SIMH writes for the end of the medium.
const END: u32 = u32::MAX;
/// The largest record that is accepted, in frames.
const MAX: u32 = 0o777777;

/// What a movement of the tape finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Record {
    /// A record with this number of frames.
    Data(u32),
    Mark,
    /// No more records: the end of the image.
    End,
    /// The load point, backward.
    Start,
    /// The image does not have the format here.
    Bad,
}

/// The size of a record in the image.
fn size(frames: u32) -> u64 {
    8 + u64::from(frames) + u64::from(frames & 1)
}

/// A tape and its position. Without a file, there is no tape.
#[derive(Default, Serialize, Deserialize)]
pub struct Tape {
    #[serde(skip)]
    pub file: Option<File>,
    pub read_only: bool,
    /// The position in the image, in bytes.
    pub pos: u64,
}

impl Tape {
    /// A tape at the load point.
    pub fn new(file: File, read_only: bool) -> Self {
        Self {
            file: Some(file),
            read_only,
            pos: 0,
        }
    }

    pub fn loaded(&self) -> bool {
        self.file.is_some()
    }

    fn count(&self, at: u64) -> Option<u32> {
        let mut bytes = [0; 4];
        self.file.as_ref()?.read_exact_at(&mut bytes, at).ok()?;
        Some(u32::from_le_bytes(bytes))
    }

    /// The record at the position. The tape does not move.
    pub fn next(&self) -> Record {
        match self.count(self.pos) {
            None | Some(END) => Record::End,
            Some(MARK) => Record::Mark,
            Some(n) if n > MAX => Record::Bad,
            Some(n) => Record::Data(n),
        }
    }

    /// Moves over the record at the position.
    pub fn forward(&mut self) -> Record {
        let record = self.next();
        match record {
            Record::Data(n) => self.pos += size(n),
            Record::Mark => self.pos += 4,
            _ => {}
        }
        record
    }

    /// Moves back over the record before the position.
    pub fn back(&mut self) -> Record {
        if self.pos < 4 {
            return Record::Start;
        }
        match self.count(self.pos - 4) {
            Some(MARK) => {
                self.pos -= 4;
                Record::Mark
            }
            Some(n) if n <= MAX && size(n) <= self.pos => {
                self.pos -= size(n);
                Record::Data(n)
            }
            _ => Record::Bad,
        }
    }

    /// The first frames, at most `most`, of the record at the position, which has `frames`.
    /// The tape does not move.
    pub fn data(&self, frames: u32, most: usize) -> Option<Vec<u8>> {
        let mut data = vec![0; most.min(frames as usize)];
        let file = self.file.as_ref()?;
        file.read_exact_at(&mut data, self.pos + 4).ok()?;
        Some(data)
    }

    /// Writes a record, or a tape mark if `data` is empty. The image ends after it.
    pub fn put(&mut self, data: &[u8]) -> bool {
        let Some(file) = &self.file else {
            return false;
        };
        let count = (data.len() as u32).to_le_bytes();
        let mut bytes = count.to_vec();
        if !data.is_empty() {
            bytes.extend_from_slice(data);
            bytes.resize(bytes.len() + data.len() % 2, 0);
            bytes.extend_from_slice(&count);
        }
        let written = file.write_all_at(&bytes, self.pos).is_ok();
        self.pos += bytes.len() as u64;
        written && file.set_len(self.pos).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tape(name: &str, image: &[u8]) -> Tape {
        let path = std::env::temp_dir().join(format!("tape-{}-{name}", std::process::id()));
        std::fs::write(&path, image).unwrap();
        let file = File::options().read(true).write(true).open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        Tape::new(file, false)
    }

    // The format "SIMH standard" **[emulator]** (SIMH 87eb7d5e, sim_tape.c). The scripts of
    // tests/pdp11/ compare whole tapes with those of SIMH.
    const IMAGE: [u8; 30] = [
        3, 0, 0, 0, b'a', b'b', b'c', 0, 3, 0, 0, 0, // a record of 3 frames
        0, 0, 0, 0, // a tape mark
        2, 0, 0, 0, b'd', b'e', 2, 0, 0, 0, // a record of 2 frames
        0xFF, 0xFF, 0xFF, 0xFF, // the end of the medium
    ];

    #[test]
    fn the_records_in_both_directions() {
        use Record::*;
        let mut t = tape("both", &IMAGE);
        assert_eq!(t.back(), Start);
        assert_eq!(t.data(3, 2).unwrap(), b"ab");
        let all: Vec<_> = (0..5).map(|_| t.forward()).collect();
        assert_eq!(all, [Data(3), Mark, Data(2), End, End]);
        let all: Vec<_> = (0..4).map(|_| t.back()).collect();
        assert_eq!(all, [Data(2), Mark, Data(3), Start]);
    }

    #[test]
    fn a_write_gives_the_same_image() {
        let mut t = tape("write", &[1; 100]);
        assert!(t.put(b"abc") && t.put(b"") && t.put(b"de"));
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut t.file.as_ref().unwrap(), &mut bytes).unwrap();
        assert_eq!(bytes, IMAGE[..26]);
    }

    #[test]
    fn a_wrong_image() {
        let mut t = tape("wrong", &[1, 0, 1, 1, 9, 0, 0, 0]);
        assert_eq!((t.forward(), t.pos), (Record::Bad, 0));
        t.pos = 8;
        assert_eq!((t.back(), t.pos), (Record::Bad, 8));
        assert_eq!(Tape::default().forward(), Record::End);
    }
}
