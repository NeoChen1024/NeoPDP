//! The names of the code in an executable file (`/usr/include/nlist.h`). The programs of 2.11BSD have none, but most of
//! them have functions of its libraries. This module finds the code of the libraries in them.

use std::collections::{BTreeMap, HashMap};

/// The names by their overlay (0 for the text that is always there) and their address. An empty name is the end of a part
/// with names.
#[derive(Default)]
pub struct Symbols(BTreeMap<(u16, u16), String>);

/// A file of a library: its code, without the words that the linker changes, and the names in it.
struct Member {
    code: Vec<Option<u16>>,
    names: BTreeMap<(u16, u16), String>,
}

/// The libraries of the root directory.
#[derive(Default)]
pub struct Library(Vec<Member>);

/// A part of a program is that of a library if it has this number of words that the linker does not change, and if no
/// other part of the program has the same ones.
const WORDS: usize = 4;

/// The name of all thunks. A call of a function in an overlay goes through its thunk.
const THUNK: &str = "thunks";
const TEXT: u8 = 2;
const EXTERNAL: u8 = 0o40;

impl Symbols {
    /// The names in a file, or those that its code has in the library.
    pub fn new(file: &[u8], library: &Library) -> Self {
        let names = Self::read(file).unwrap_or_default();
        Self(if names.is_empty() {
            library.find(file)
        } else {
            names
        })
    }

    fn read(file: &[u8]) -> Option<BTreeMap<(u16, u16), String>> {
        let word = |at: usize| {
            Some(usize::from(u16::from_le_bytes(
                *file.get(at..)?.first_chunk()?,
            )))
        };
        let [magic, text, data, _, size, _, _, stripped] = [0, 2, 4, 6, 8, 10, 12, 14].map(word);
        let mut code = text?;
        let mut at = 16;
        if matches!(magic?, 0o430 | 0o431) {
            // The largest size, and the sizes of the overlays.
            for n in 1..16 {
                code += word(at + 2 * n)?;
            }
            at += 32;
        }
        // The relocation has the size of the code and of the data.
        let parts = if stripped? == 0 { 2 } else { 1 };
        at += parts * (code + data?);
        let table = file.get(at..at + size?)?;
        let strings = file.get(at + size?..)?;
        let mut names = BTreeMap::new();
        for entry in table.as_chunks::<8>().0 {
            let part = |k: usize| u16::from_le_bytes([entry[k], entry[k + 1]]);
            let (string, kind, overlay, value) = (
                (usize::from(part(0)) << 16) + usize::from(part(2)),
                entry[4],
                entry[5],
                part(6),
            );
            if kind & !EXTERNAL != TEXT {
                continue;
            }
            let bytes = strings.get(string..)?.split(|&b| b == 0).next()?;
            let name = String::from_utf8_lossy(bytes).into_owned();
            // The assembler can leave its own labels.
            if name.is_empty() || name.starts_with('L') || name.ends_with(".o") {
                continue;
            }
            // The compiler gives each function a second name with `~`. A function in an overlay has only this one at its
            // code: the other name is that of its thunk, in the text that is always there.
            let (name, overlay) = match name.strip_prefix('~') {
                Some(own) => (format!("_{own}"), overlay),
                None if overlay != 0 && usize::from(value) < text? => (THUNK.into(), 0),
                None => (name, overlay),
            };
            let place = names
                .entry((overlay.into(), value))
                .or_insert_with(|| name.clone());
            if kind & EXTERNAL != 0 {
                *place = name;
            }
        }
        Some(names)
    }

    /// The place of a function, by its name in C or in assembly.
    pub fn find(&self, name: &str) -> Option<(u16, u16)> {
        let c = format!("_{name}");
        [c.as_str(), name]
            .iter()
            .find_map(|name| self.0.iter().find(|s| s.1 == name).map(|s| *s.0))
    }

    /// The function with this address: its place and its name.
    pub fn function(&self, overlay: u16, address: u16) -> Option<((u16, u16), &str)> {
        let before = |overlay| self.0.range((overlay, 0)..=(overlay, address)).next_back();
        let found = if overlay == 0 {
            before(0)
        } else {
            before(overlay).or_else(|| before(0))
        };
        found
            .filter(|f| !f.1.is_empty())
            .map(|(&place, name)| (place, name.as_str()))
    }
}

/// The text of a file.
fn code(file: &[u8]) -> Option<Vec<u16>> {
    let word = |at: usize| Some(u16::from_le_bytes(*file.get(at..)?.first_chunk()?));
    let first = match word(0)? {
        0o407..=0o411 => 16,
        0o430 | 0o431 => 48,
        _ => return None,
    };
    let bytes = file.get(first..first + usize::from(word(2)?))?;
    Some(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&w| u16::from_le_bytes(w))
            .collect(),
    )
}

impl Library {
    /// Adds the files of an archive (`/usr/include/ar.h`).
    pub fn add(&mut self, archive: &[u8]) {
        let mut rest = archive.strip_prefix(b"!<arch>\n").unwrap_or_default();
        while let Some((header, after)) = rest.split_at_checked(60) {
            let field = |bytes: &[u8]| str::from_utf8(bytes).ok()?.trim().parse::<usize>().ok();
            let Some(size) = field(&header[48..58]) else {
                return;
            };
            let Some(file) = after.get(..size) else {
                return;
            };
            // A long name is a part of the file.
            let name = header
                .strip_prefix(b"#1/")
                .and_then(|h| field(&h[..13]))
                .unwrap_or(0);
            self.0.extend(file.get(name..).and_then(Member::new));
            rest = after.get(size.next_multiple_of(2)..).unwrap_or_default();
        }
    }

    /// The code of the library in a program.
    fn find(&self, file: &[u8]) -> BTreeMap<(u16, u16), String> {
        let code = code(file).unwrap_or_default();
        let mut places: HashMap<u16, Vec<usize>> = HashMap::new();
        for (at, &word) in code.iter().enumerate() {
            places.entry(word).or_default().push(at);
        }
        let mut found: BTreeMap<usize, &Member> = BTreeMap::new();
        for member in &self.0 {
            let fixed = || {
                member
                    .code
                    .iter()
                    .enumerate()
                    .filter_map(|(k, &w)| Some((k, w?)))
            };
            // The word of which the program has the fewest.
            let rare = fixed().min_by_key(|(_, word)| places.get(word).map_or(0, Vec::len));
            let Some((at, word)) = rare.filter(|_| fixed().count() >= WORDS) else {
                continue;
            };
            let starts = places
                .get(&word)
                .into_iter()
                .flatten()
                .filter_map(|place| place.checked_sub(at));
            let mut hits =
                starts.filter(|start| fixed().all(|(k, word)| code.get(start + k) == Some(&word)));
            if let (Some(start), None) = (hits.next(), hits.next()) {
                found.insert(start, member);
            }
        }
        let mut names = BTreeMap::new();
        for (start, member) in found {
            let first = 2 * start as u16;
            for ((_, address), name) in &member.names {
                names.insert((0, first + address), name.clone());
            }
            names
                .entry((0, first + 2 * member.code.len() as u16))
                .or_default();
        }
        names
    }
}

impl Member {
    fn new(file: &[u8]) -> Option<Self> {
        let names = Symbols::read(file)?;
        let word = |at: usize| Some(u16::from_le_bytes(*file.get(at..)?.first_chunk()?));
        let code = code(file)?;
        // A word for each word of the code and of the data, and 0 if the linker does not change it.
        let first = 16 + 2 * code.len() + usize::from(word(4)?);
        let code = (0..)
            .zip(code)
            .map(|(k, w)| Some((word(first + 2 * k)? == 0).then_some(w)));
        let code = code.collect::<Option<Vec<_>>>()?;
        (word(14)? == 0 && !names.is_empty()).then_some(Self { code, names })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(
        magic: u16,
        stripped: u16,
        overlays: &[u16],
        symbols: &[(&str, u8, u8, u16)],
    ) -> Vec<u8> {
        let mut strings = vec![0; 4];
        let mut table = Vec::new();
        for (name, kind, overlay, value) in symbols {
            table.extend([0, 0]);
            table.extend((strings.len() as u16).to_le_bytes());
            table.extend([*kind, *overlay]);
            table.extend(value.to_le_bytes());
            strings.extend(name.bytes().chain([0]));
        }
        let mut words = vec![magic, 4, 2, 0, table.len() as u16, 0, 0, stripped];
        let mut code = 4 + 2;
        if magic == 0o431 {
            words.extend((0..16).map(|n| overlays.get(n).copied().unwrap_or(0)));
            code += usize::from(overlays[1..].iter().sum::<u16>());
        }
        let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        bytes.extend(vec![0xff; if stripped == 0 { 2 * code } else { code }]);
        bytes.extend(table);
        bytes.extend(strings);
        bytes
    }

    #[test]
    fn names() {
        let all = [
            ("crt0.o", 0o37, 0, 0),
            ("_main", 0o42, 0, 0o20),
            ("~main", 2, 0, 0o20),
            ("_table", 0o43, 0, 0o24),
            ("_help", 2, 0, 0o30),
            ("_far", 0o42, 2, 2),
            ("~far", 2, 2, 0o20000),
            ("L12", 2, 0, 0o32),
        ];
        for stripped in [0, 1] {
            let s = Symbols::new(
                &file(0o431, stripped, &[8, 8, 6], &all),
                &Library::default(),
            );
            assert_eq!(s.0.len(), 4);
            assert_eq!(s.function(0, 6), Some(((0, 2), THUNK)));
            assert_eq!(s.find("main"), Some((0, 0o20)));
            assert_eq!(s.find("_far"), Some((2, 0o20000)));
            assert_eq!(s.find("table"), None);
            assert_eq!(s.function(0, 0o34), Some(((0, 0o30), "_help")));
            assert_eq!(s.function(2, 0o20002), Some(((2, 0o20000), "_far")));
            assert_eq!(s.function(1, 0o26), Some(((0, 0o20), "_main")));
            assert_eq!(s.function(0, 0), None);
        }
    }

    #[test]
    fn files_without_names() {
        assert!(
            Symbols::new(b"#!/bin/sh\n", &Library::default())
                .0
                .is_empty()
        );
        let mut short = file(0o411, 1, &[], &[("_main", 0o42, 0, 0)]);
        short.truncate(28);
        assert!(Symbols::new(&short, &Library::default()).0.is_empty());
    }

    fn object(code: &[u16], changed: &[u16], names: &[(&str, u16)]) -> Vec<u8> {
        let mut strings = vec![0; 4];
        let mut table = Vec::new();
        for (name, value) in names {
            for word in [0, strings.len() as u16, 0o42, *value] {
                table.extend(word.to_le_bytes());
            }
            strings.extend(name.bytes().chain([0]));
        }
        let size = 2 * code.len() as u16;
        let header = [0o407, size, 0, 0, table.len() as u16, 0, 0, 0];
        let words = header.iter().chain(code).chain(changed);
        words
            .flat_map(|w| w.to_le_bytes())
            .chain(table)
            .chain(strings)
            .collect()
    }

    // The linker changed a word of `_two`, and `_other` is not in the program.
    #[test]
    fn a_program_without_names() {
        let mut archive = b"!<arch>\n".to_vec();
        for (name, file) in [
            (
                "two.o",
                object(
                    &[1, 2, 3, 0, 4, 5],
                    &[0, 0, 0, 4, 0, 0],
                    &[("_two", 0), ("_part", 8)],
                ),
            ),
            (
                "#1/8",
                [
                    b"other.o\0".to_vec(),
                    object(&[1, 2, 3, 9, 4], &[0; 5], &[("_other", 0)]),
                ]
                .concat(),
            ),
            ("twice.o", object(&[7, 7, 7, 7], &[0; 4], &[("_twice", 0)])),
        ] {
            archive.extend(format!("{name:<48}{:<10}`\n", file.len()).bytes());
            archive.extend(&file);
            archive.resize(archive.len().next_multiple_of(2), 0);
        }
        let mut library = Library::default();
        library.add(&archive);
        assert_eq!(library.0.len(), 3);
        let mut program = object(&[8, 1, 2, 3, 0o123, 4, 5, 6, 7, 7, 7, 7, 7], &[], &[]);
        program[14] = 1;
        let s = Symbols::new(&program, &library);
        assert_eq!(s.function(0, 0), None);
        assert_eq!(s.function(0, 8), Some(((0, 2), "_two")));
        assert_eq!(s.function(0, 10), Some(((0, 10), "_part")));
        assert_eq!(s.function(0, 14), None);
        assert_eq!(s.find("twice"), None);
    }
}
