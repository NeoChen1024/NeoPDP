//! The lines of the source of a program and its types: the file PROGRAM.kdbg, which `kld` writes for `kb11cc -g`
//! (<https://github.com/NeoChen1024/kb11cc>, docs/debug.md).

use std::collections::BTreeMap;

use crate::symbols::Symbols;
use crate::types::Types;

const VERSION: u16 = 1;
/// The bits of a line. Those above them are the number of a file of the function.
const BITS: u32 = 14;
/// The codes: a new address and line, the end of a function, the name of a file, and one or two words of the arguments of the
/// next function that come in R0 and R1. From SHORT on, a step of both.
const PLACE: u8 = 1;
const END: u8 = 2;
const FILE: u8 = 3;
const REGISTER: u8 = 5;
const REGISTERS: u8 = 6;
const SHORT: u8 = 16;

/// The first instruction of each line by its overlay and address: the number of the file and the line, or None for code
/// without a line.
#[derive(Clone, Debug, Default)]
pub struct Lines {
    files: Vec<String>,
    lines: BTreeMap<(u16, u16), Option<(usize, u16)>>,
    /// The words of the arguments that come in registers, by the start of each function.
    registers: BTreeMap<(u16, u16), u16>,
}

/// Reads bytes from the start of a slice.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (first, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(first)
    }

    fn word(&mut self) -> Option<u16> {
        self.bytes(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    /// The high word comes first.
    fn long(&mut self) -> Option<u32> {
        Some(u32::from(self.word()?) << 16 | u32::from(self.word()?))
    }

    fn name(&mut self) -> Option<String> {
        let end = self.0.iter().position(|&b| b == 0)?;
        let name = String::from_utf8_lossy(self.bytes(end)?).into_owned();
        self.bytes(1)?;
        Some(name)
    }
}

impl Lines {
    /// The lines and the types in a file, if it belongs to the program with these symbols.
    pub fn read(file: &[u8], program: &Symbols) -> Result<(Self, Types), String> {
        let mut r = Reader(file);
        if r.bytes(4) != Some(b"kdbg") {
            return Err("it is no file of kld with lines".into());
        }
        let broken = || "it is not complete".to_string();
        let version = r.word().ok_or_else(broken)?;
        if version != VERSION {
            return Err(format!("the version {version} of the format is not known"));
        }
        let text = r.word().ok_or_else(broken)?;
        r.bytes(4).ok_or_else(broken)?;
        if (usize::from(text), r.long().ok_or_else(broken)?) != program.sum() {
            return Err("it belongs to another program".into());
        }
        let (mut all, mut types) = (Self::default(), Types::default());
        while !r.0.is_empty() {
            all.part(&mut r, &mut types).ok_or_else(broken)?;
        }
        Ok((all, types))
    }

    /// The lines of one object.
    fn part(&mut self, r: &mut Reader, types: &mut Types) -> Option<()> {
        let name = r.bytes(4)?;
        let length = r.long()? as usize;
        let mut part = Reader(r.bytes(length)?);
        if length % 2 != 0 {
            r.bytes(1);
        }
        if name == b"klty" {
            return types.part(part.0);
        }
        if name != b"klin" {
            return Some(());
        }
        let (overlay, base) = (part.word()?, part.word()?);
        let (mut address, mut line) = (0u16, 0u16);
        // The lines of a function come before its files. Without files, they are those of the function before.
        let (mut function, mut files, mut new) = (Vec::new(), Vec::new(), Vec::new());
        let mut ended = false;
        let mut registers = 0;
        loop {
            let code = part.bytes(1).map_or(0, |b| b[0]);
            if code == FILE {
                new.push(self.file(part.name()?));
                continue;
            }
            if ended || part.0.is_empty() {
                if !new.is_empty() {
                    files = std::mem::take(&mut new);
                }
                if let Some(&(address, _)) = function.first() {
                    let start = (overlay, base.wrapping_add(address));
                    self.registers.insert(start, std::mem::take(&mut registers));
                }
                for (address, line) in function.drain(..) {
                    let file = files.get(usize::from(line >> BITS));
                    let known = file
                        .filter(|_| line != 0)
                        .map(|&f| (f, line & ((1 << BITS) - 1)));
                    self.lines
                        .insert((overlay, base.wrapping_add(address)), known);
                }
                ended = false;
            }
            match code {
                PLACE => (address, line) = (part.word()?, part.word()?),
                END => {
                    (address, line, ended) = (part.word()?, 0, true);
                    // What follows can be a function without lines.
                    let end = (overlay, base.wrapping_add(address));
                    self.registers.entry(end).or_insert(0);
                }
                SHORT.. => {
                    let step = u16::from(code - SHORT);
                    address = address.wrapping_add(2 * (step / 10));
                    line = line.wrapping_add(step % 10).wrapping_sub(3);
                }
                REGISTER | REGISTERS => {
                    registers = u16::from(code - REGISTER + 1);
                    continue;
                }
                _ if part.0.is_empty() => return Some(()),
                _ => continue,
            }
            function.push((address, line));
        }
    }

    fn file(&mut self, name: String) -> usize {
        self.files
            .iter()
            .position(|f| *f == name)
            .unwrap_or_else(|| {
                self.files.push(name);
                self.files.len() - 1
            })
    }

    pub fn count(&self) -> usize {
        self.lines.values().flatten().count()
    }

    /// The file and the line of the instruction with this address.
    pub fn at(&self, overlay: u16, address: u16) -> Option<(&str, u16)> {
        let (_, line) = self
            .lines
            .range((overlay, 0)..=(overlay, address))
            .next_back()?;
        line.map(|(file, line)| (self.files[file].as_str(), line))
    }

    /// The words of the arguments that the function at this address got in R0 and R1 (`kb11cc -lto`).
    pub fn in_registers(&self, overlay: u16, address: u16) -> u16 {
        let before = self.registers.range((overlay, 0)..=(overlay, address));
        before.last().map_or(0, |(_, &n)| n)
    }

    /// The first instruction of a line, or of the next one with code: its overlay and address. The name can be without the
    /// directory.
    pub fn find(&self, name: &str, line: u16) -> Option<(u16, u16)> {
        let is = |f: &String| f == name || f.rsplit('/').next() == Some(name);
        let known = self
            .lines
            .iter()
            .filter_map(|(&place, l)| l.map(|(f, line)| (f, line, place)));
        let behind = known.filter(|&(f, l, _)| l >= line && is(&self.files[f]));
        behind
            .min_by_key(|&(_, line, place)| (line, place))
            .map(|(_, _, place)| place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbols::tests::file;

    // From `kb11cc -g -O -c` and `kld` for this file, x.c, with `more` from x.h. The address of the object is 100:
    //   int more(n) { return n; }        (line 1 of x.h)
    //   int f(a)                         (line 2 of x.c)
    fn table(sum: u32) -> Vec<u8> {
        let mut t = b"kdbg".to_vec();
        for word in [1, 4, 2, 0, (sum >> 16) as u16, sum as u16] {
            t.extend(word.to_le_bytes());
        }
        // A part that this version does not know, with an odd length
        t.extend(b"klxx\0\0\x03\0abc\0");
        let lines: &[u8] = &[
            &[0, 0, 0o100, 0][..],
            // more: line 1 at 0, up to 6. Its file is x.h.
            &[SHORT + 4, END, 6, 0, FILE],
            b"x.h\0",
            // f: line 3 at 6, line 4 at 12, line 2 of the second file at 14, line 300 at 20, up to 30
            &[
                SHORT + 6,
                SHORT + 30 + 4,
                PLACE,
                0o14,
                0,
                2,
                0o100,
                PLACE,
                0o20,
                0,
                44,
                1,
            ],
            &[END, 0o30, 0, FILE],
            b"../x.c\0",
            &[FILE],
            b"x.y\0",
            // g has the same files, and two arguments in registers
            &[REGISTERS, SHORT + 8, END, 0o34, 0, 0],
        ]
        .concat();
        t.extend(b"klin\0\0");
        t.extend((lines.len() as u16).to_le_bytes());
        t.extend(lines);
        t
    }

    fn program() -> Symbols {
        Symbols::read(&file(0o407, 1, &[], &[("_f", 0o42, 0, 0)])).unwrap()
    }

    #[test]
    fn lines_of_functions() {
        // The text of the program has 4 bytes with all bits.
        let l = Lines::read(&table(2 * 0xffff), &program()).unwrap().0;
        let expected = [
            (0o76, None),
            (0o100, Some(("x.h", 1))),
            (0o104, Some(("x.h", 1))),
            (0o106, Some(("../x.c", 3))),
            (0o112, Some(("../x.c", 3))),
            (0o114, Some(("x.y", 2))),
            (0o120, Some(("../x.c", 300))),
            (0o126, Some(("../x.c", 300))),
            (0o130, Some(("../x.c", 5))),
            (0o134, None),
        ];
        for (address, line) in expected {
            assert_eq!(l.at(0, address), line, "{address:o}");
        }
        assert_eq!(l.at(1, 0o100), None);
        let registers = [0o100, 0o106, 0o126, 0o130, 0o132, 0o134];
        let registers = registers.map(|a| l.in_registers(0, a));
        assert_eq!(registers, [0, 0, 0, 2, 2, 0]);
        for (name, line, place) in [
            ("x.h", 1, Some((0, 0o100))),
            ("x.c", 3, Some((0, 0o106))),
            ("../x.c", 6, Some((0, 0o120))),
            ("x.c", 301, None),
            ("z.c", 1, None),
        ] {
            assert_eq!(l.find(name, line), place, "{name}:{line}");
        }
    }

    #[test]
    fn wrong_files() {
        let good = table(2 * 0xffff);
        for n in 0..good.len() {
            // A file can end between two parts, and the byte behind an odd one says nothing.
            let known = [16, 27, 28].contains(&n);
            assert_eq!(Lines::read(&good[..n], &program()).is_ok(), known, "{n}");
        }
        assert!(
            Lines::read(&table(5), &program())
                .unwrap_err()
                .contains("another program")
        );
        let mut other = good.clone();
        other[4] = 2;
        assert!(
            Lines::read(&other, &program())
                .unwrap_err()
                .contains("version 2")
        );
        // No byte of a file can cause a panic.
        for n in 16..good.len() {
            for byte in [0, 1, 2, 3, 4, 5, 6, 0o377] {
                let mut other = good.clone();
                other[n] = byte;
                let _ = Lines::read(&other, &program());
            }
        }
    }
}
