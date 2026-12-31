//! The names of the code in an executable file (`/usr/include/nlist.h`). The programs of 2.11BSD have none, but most of
//! them have functions of its libraries. This module finds the code of the libraries in them.

use std::collections::{BTreeMap, HashMap};

use crate::lines::Lines;
use crate::types::{Type, Types};

/// The names of the code by their overlay (0 for the text that is always there) and their address. An empty name is the end
/// of a part with names.
type Names = BTreeMap<(u16, u16), String>;

/// The names in a file.
#[derive(Clone, Default)]
pub struct Symbols {
    code: Names,
    /// Those of the data.
    data: BTreeMap<u16, String>,
    constants: BTreeMap<String, u16>,
    /// The functions in overlays, by the address of their code in the text that is always there: a call goes to this code.
    thunks: BTreeMap<u16, String>,
    /// The text that is always there, and that of each overlay.
    text: Vec<Vec<u8>>,
    /// The lines of the source, if there is a file with them.
    pub lines: Option<Lines>,
    pub types: Types,
    /// The first address of the overlays, if the file has some.
    pub overlays: Option<u16>,
}

/// A file of a library: its code, without the words that the linker changes, and the names in it.
struct Member {
    code: Vec<Option<u16>>,
    names: Names,
}

/// The libraries of the root directory.
#[derive(Default)]
pub struct Library(Vec<Member>);

/// A part of a program is that of a library if it has this number of words that the linker does not change, and if no
/// other part of the program has the same ones.
const WORDS: usize = 4;

/// The name of all thunks. A call of a function in an overlay goes through its thunk.
const THUNK: &str = "thunks";
/// More bytes than most variables have.
const FAR: u16 = 0o1000;
const ABSOLUTE: u8 = 1;
const TEXT: u8 = 2;
const DATA: u8 = 3;
const BSS: u8 = 4;
const EXTERNAL: u8 = 0o40;

impl Symbols {
    /// The names in a file, or those that its code has in the library.
    pub fn new(file: &[u8], library: &Library) -> Self {
        let mut names = Self::read(file).unwrap_or_default();
        if names.code.is_empty() {
            names.code = library.find(file);
        }
        names
    }

    /// The names in a file of 2.11BSD or Unix V5. None: it is no executable file.
    pub fn read(file: &[u8]) -> Option<Self> {
        let word = |at: usize| {
            Some(usize::from(u16::from_le_bytes(
                *file.get(at..)?.first_chunk()?,
            )))
        };
        let [magic, text, data, _, size, _, _, stripped] = [0, 2, 4, 6, 8, 10, 12, 14].map(word);
        let (magic, text) = (magic?, text?);
        if !matches!(magic, 0o407..=0o411 | 0o430 | 0o431) {
            return None;
        }
        let mut all = Self::default();
        let mut code = text;
        let mut at = 16;
        let mut sizes = vec![text];
        if matches!(magic, 0o430 | 0o431) {
            // The largest size, and the sizes of the overlays.
            for n in 1..16 {
                sizes.push(word(at + 2 * n)?);
            }
            code = sizes.iter().sum();
            at += 32;
            all.overlays = (text as u16).checked_next_multiple_of(0o20000);
        }
        let mut start = at;
        for size in sizes {
            all.text.push(file.get(start..start + size)?.to_vec());
            start += size;
        }
        // The relocation has the size of the code and of the data.
        let parts = if stripped? == 0 { 2 } else { 1 };
        at += parts * (code + data?);
        let table = file.get(at..at + size?)?;
        let strings = file.get(at + size?..)?;
        let part = |entry: &[u8], k: usize| u16::from_le_bytes([entry[k], entry[k + 1]]);
        let text_of = |bytes: &[u8]| {
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            String::from_utf8_lossy(&bytes[..end]).into_owned()
        };
        if strings.is_empty() {
            // Unix V5 to V7: a name has at most 8 characters, and is in its entry.
            for entry in table.as_chunks::<12>().0 {
                all.add(text_of(&entry[..8]), entry[8], 0, part(entry, 10));
            }
        } else {
            for entry in table.as_chunks::<8>().0 {
                let string = (usize::from(part(entry, 0)) << 16) + usize::from(part(entry, 2));
                let name = text_of(strings.get(string..)?);
                all.add(name, entry[4], entry[5].into(), part(entry, 6));
            }
        }
        Some(all)
    }

    fn add(&mut self, name: String, kind: u8, overlay: u16, value: u16) {
        // The assembler can leave its own labels.
        if name.is_empty() || name.starts_with('L') || name.ends_with(".o") {
            return;
        }
        let external = kind & EXTERNAL != 0;
        // The compiler gives each function a second name with `~`. A function in an overlay has only this one at its code:
        // the other name is that of its thunk, in the text that is always there.
        let (name, overlay) = match name.strip_prefix('~') {
            Some(own) => (format!("_{own}"), overlay),
            None if overlay != 0 && self.overlays.is_some_and(|first| value < first) => {
                self.thunks.insert(value, name);
                (THUNK.into(), 0)
            }
            None => (name, overlay),
        };
        match kind & !EXTERNAL {
            TEXT => {
                let place = self
                    .code
                    .entry((overlay, value))
                    .or_insert_with(|| name.clone());
                if external {
                    *place = name;
                }
            }
            DATA | BSS => {
                let place = self.data.entry(value).or_insert_with(|| name.clone());
                if external {
                    *place = name;
                }
            }
            // For example the user structure of the kernel. Most others are no addresses.
            ABSOLUTE if external => {
                self.constants.insert(name, value);
            }
            _ => {}
        }
    }

    /// The types of the program. An absolute name with a type is one of data, for example the user structure of the kernel.
    pub(crate) fn set_types(&mut self, types: Types) {
        for (name, &value) in &self.constants {
            let known = name
                .strip_prefix('_')
                .is_some_and(|n| types.variable(n, None).is_some());
            if known {
                self.data.entry(value).or_insert_with(|| name.clone());
            }
        }
        self.types = types;
    }

    /// The number of the names.
    pub fn count(&self) -> usize {
        self.code.len() + self.data.len()
    }

    /// The place of a function, by its name in C or in assembly.
    pub fn find(&self, name: &str) -> Option<(u16, u16)> {
        both(name)
            .iter()
            .find_map(|name| self.code.iter().find(|s| s.1 == name).map(|s| *s.0))
    }

    /// The address of data, by its name in C or in assembly.
    pub fn find_data(&self, name: &str) -> Option<u16> {
        both(name).iter().find_map(|name| {
            let data = self.data.iter().find(|s| s.1 == name).map(|s| *s.0);
            data.or_else(|| self.constants.get(name).copied())
        })
    }

    /// The function with this address: its place and its name.
    pub fn function(&self, overlay: u16, address: u16) -> Option<((u16, u16), &str)> {
        let before = |overlay| {
            self.code
                .range((overlay, 0)..=(overlay, address))
                .next_back()
        };
        let found = if overlay == 0 {
            before(0)
        } else {
            before(overlay).or_else(|| before(0))
        };
        found
            .filter(|f| !f.1.is_empty())
            .map(|(&place, name)| (place, name.as_str()))
    }

    /// The number of functions with this name before a place.
    pub fn same_name(&self, start: (u16, u16), name: &str) -> usize {
        self.code.range(..start).filter(|(_, n)| *n == name).count()
    }

    /// The last address before the next function.
    pub fn last(&self, overlay: u16, start: u16) -> u16 {
        let behind = self
            .code
            .range((overlay, start)..=(overlay, u16::MAX))
            .nth(1);
        match behind {
            Some((&(_, next), _)) => next - 1,
            None if overlay == 0 => self.overlays.map_or(u16::MAX, |first| first - 1),
            None => u16::MAX,
        }
    }

    /// The size of the text that is always there, and the sum of the words of all text.
    pub(crate) fn sum(&self) -> (usize, u32) {
        let words = self.text.iter().flat_map(|t| t.as_chunks::<2>().0);
        let sum = words.fold(0u32, |sum, &w| {
            sum.wrapping_add(u16::from_le_bytes(w).into())
        });
        (self.text.first().map_or(0, Vec::len), sum)
    }

    /// The place of an overlay behind the start of the text in the memory, if all parts of the text are one after the other.
    /// The memory has blocks of 64 bytes.
    pub(crate) fn start_of(&self, overlay: u16) -> Option<u32> {
        let before = self.text.get(..usize::from(overlay))?;
        let sizes = before.iter().map(|t| t.len().next_multiple_of(64) as u32);
        self.text.get(usize::from(overlay)).map(|_| sizes.sum())
    }

    /// The word of the code at this place in the file.
    pub fn code(&self, overlay: u16, address: u16) -> Option<u16> {
        let first = if overlay == 0 { 0 } else { self.overlays? };
        let text = self.text.get(usize::from(overlay))?;
        let at = usize::from(address.checked_sub(first)?);
        Some(u16::from_le_bytes(*text.get(at..)?.first_chunk()?))
    }

    /// The function in an overlay to which a call of this address goes.
    pub fn thunk(&self, address: u16) -> Option<&str> {
        self.thunks.get(&address).map(String::as_str)
    }

    /// The data with this address: the start and the name. The linker puts `_end` behind the data: there is none from there on.
    /// A name far before the address says nothing about it, if its type does not say that the variable is so large.
    pub fn data(&self, address: u16) -> Option<(u16, &str)> {
        let (&at, name) = self.data.range(..=address).next_back()?;
        let near = address - at < FAR || self.has(name, address - at);
        (name != "_end" && near).then_some((at, name.as_str()))
    }

    /// The variable has a byte with this distance from its start.
    fn has(&self, name: &str, offset: u16) -> bool {
        let variable = name
            .strip_prefix('_')
            .and_then(|n| self.types.variable(n, None));
        variable.is_some_and(|(context, kind)| match kind {
            // Only the file with the definition knows the number of the elements.
            Type::Array(0, _) => true,
            _ => self
                .types
                .size(context, kind)
                .is_some_and(|n| n > offset.into()),
        })
    }

    /// All names with this text in them: the overlay, for code, the address and the name.
    pub fn search(&self, text: &str) -> Vec<(Option<u16>, u16, &str)> {
        let code = self
            .code
            .iter()
            .map(|(&(overlay, at), n)| (Some(overlay), at, n.as_str()));
        let data = self.data.iter().map(|(&at, n)| (None, at, n.as_str()));
        let constants = self.constants.iter().map(|(n, &at)| (None, at, n.as_str()));
        let all = code.chain(data).chain(constants);
        all.filter(|(_, _, n)| n.contains(text) && *n != THUNK)
            .collect()
    }
}

/// A name of C has `_` before it in the file.
fn both(name: &str) -> [String; 2] {
    [format!("_{name}"), name.into()]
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
    fn find(&self, file: &[u8]) -> Names {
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
        let names = Symbols::read(file)?.code;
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
pub(crate) mod tests {
    use super::*;

    /// An executable file with these names: the name, the kind, the overlay and the value.
    pub(crate) fn file(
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

    // The types say how large a variable is, and which of the absolute names is one.
    #[test]
    fn names_from_the_types() {
        let all = [
            ("_table", 0o43, 0, 0o2000),
            ("_two", 0o43, 0, 0o10000),
            ("_end", 0o44, 0, 0o20000),
            ("_u", 0o41, 0, 0o140000),
            ("_limit", 0o41, 0, 0o150000),
        ];
        let mut s = Symbols::read(&file(0o407, 1, &[], &all)).unwrap();
        let places = [0o2776, 0o7776, 0o11776, 0o12000, 0o140002, 0o150000];
        let names = |s: &Symbols| places.map(|at| s.data(at).map(|d| d.1.to_string()));
        let known = |all: [&str; 6]| all.map(|n| (!n.is_empty()).then(|| n.to_string()));
        assert_eq!(names(&s), known(["_table", "", "", "", "", ""]));
        let mut types = Types::default();
        types
            .part(b"e\nvtable [0;i\nvtwo [512;i\nvu [9;i\n")
            .unwrap();
        s.set_types(types);
        assert_eq!(names(&s), known(["_table", "_table", "_two", "", "_u", ""]));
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
            assert_eq!(s.code.len(), 4);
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
    fn names_of_data() {
        let all = [
            ("_main", 0o42, 0, 0o20),
            ("_table", 0o43, 0, 0o24),
            ("_count", 0o44, 0, 0o40),
            ("_end", 0o44, 0, 0o50),
            ("_u", 0o41, 0, 0o140000),
            ("L7", 3, 0, 0o44),
        ];
        let s = Symbols::read(&file(0o411, 0, &[], &all)).unwrap();
        assert_eq!(s.find_data("table"), Some(0o24));
        assert_eq!(s.find_data("u"), Some(0o140000));
        assert_eq!(s.find_data("main"), None);
        assert_eq!(s.data(0o46), Some((0o40, "_count")));
        assert_eq!(
            (s.data(0o22), s.data(0o50), s.data(0o177776)),
            (None, None, None)
        );
        assert_eq!(s.search("ta"), [(None, 0o24, "_table")]);
        assert_eq!(s.search("_ma"), [(Some(0), 0o20, "_main")]);
        assert_eq!(s.overlays, None);
    }

    /// The names of Unix V5 are in their entries.
    #[test]
    fn old_names() {
        let mut bytes: Vec<u8> = [0o407, 4, 2, 0, 24, 0, 0, 1u16]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        bytes.extend([0; 6]);
        for (name, kind, value) in [(b"_main\0\0\0", 0o42u16, 0u16), (b"longname", 0o43, 4)] {
            bytes.extend(name);
            bytes.extend(kind.to_le_bytes());
            bytes.extend(value.to_le_bytes());
        }
        let s = Symbols::read(&bytes).unwrap();
        assert_eq!(
            (s.find("main"), s.find_data("longname")),
            (Some((0, 0)), Some(4))
        );
    }

    #[test]
    fn files_without_names() {
        assert!(
            Symbols::new(b"#!/bin/sh\n", &Library::default())
                .code
                .is_empty()
        );
        let mut short = file(0o411, 1, &[], &[("_main", 0o42, 0, 0)]);
        short.truncate(28);
        assert!(Symbols::new(&short, &Library::default()).code.is_empty());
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
