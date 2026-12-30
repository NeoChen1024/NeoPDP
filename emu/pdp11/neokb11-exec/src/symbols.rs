//! The names of the code in an executable file (`/usr/include/nlist.h`).

use std::collections::BTreeMap;

/// The names by their overlay (0 for the text that is always there) and their address.
#[derive(Default)]
pub struct Symbols(BTreeMap<(u16, u16), String>);

const TEXT: u8 = 2;
const EXTERNAL: u8 = 0o40;

impl Symbols {
    /// A file without names gives none.
    pub fn new(file: &[u8]) -> Self {
        Self(Self::read(file).unwrap_or_default())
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
            // The compiler gives each function a second name with `~`, and the assembler can leave its own labels.
            if name.is_empty() || name.starts_with(['~', 'L']) || name.ends_with(".o") {
                continue;
            }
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
        found.map(|(&place, name)| (place, name.as_str()))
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
            ("_far", 0o42, 2, 0o20000),
            ("L12", 2, 0, 0o32),
        ];
        for stripped in [0, 1] {
            let s = Symbols::new(&file(0o431, stripped, &[8, 8, 6], &all));
            assert_eq!(s.0.len(), 3);
            assert_eq!(s.find("main"), Some((0, 0o20)));
            assert_eq!(s.find("_far"), Some((2, 0o20000)));
            assert_eq!(s.find("table"), None);
            assert_eq!(s.function(0, 0o34), Some(((0, 0o30), "_help")));
            assert_eq!(s.function(2, 0o20002), Some(((2, 0o20000), "_far")));
            assert_eq!(s.function(1, 0o26), Some(((0, 0o20), "_main")));
            assert_eq!(s.function(0, 0o16), None);
        }
    }

    #[test]
    fn files_without_names() {
        assert!(Symbols::new(b"#!/bin/sh\n").0.is_empty());
        let mut short = file(0o411, 1, &[], &[("_main", 0o42, 0, 0)]);
        short.truncate(28);
        assert!(Symbols::new(&short).0.is_empty());
    }
}
