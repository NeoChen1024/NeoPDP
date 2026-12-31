//! The files of the source, on this computer.

use std::collections::HashMap;
use std::path::PathBuf;

/// The table of the lines has the names that the compiler got, for example `../sys/ufs_namei.c`.
#[derive(Default)]
pub struct Source {
    directories: Vec<PathBuf>,
    files: HashMap<String, Option<Vec<String>>>,
}

impl Source {
    pub fn add(&mut self, directory: PathBuf) {
        self.directories.push(directory);
        self.files.clear();
    }

    /// The lines of a file, if one of the directories has it: by its name, or without the `../` at its start.
    pub fn lines(&mut self, name: &str) -> Option<&[String]> {
        if !self.files.contains_key(name) {
            let mut short = name;
            while let Some(rest) = short.strip_prefix("../").or(short.strip_prefix("./")) {
                short = rest;
            }
            let paths = self.directories.iter();
            let mut paths = paths.flat_map(|d| [d.join(name), d.join(short)]);
            let file = paths.find_map(|p| std::fs::read(p).ok());
            // The old files are not all in ASCII.
            let lines = |f: Vec<u8>| {
                let text = String::from_utf8_lossy(&f);
                text.lines().map(String::from).collect()
            };
            self.files.insert(name.into(), file.map(lines));
        }
        self.files[name].as_deref()
    }

    /// A line, from 1 on.
    pub fn line(&mut self, name: &str, number: u16) -> Option<String> {
        let line = usize::from(number).checked_sub(1)?;
        self.lines(name)?.get(line).cloned()
    }
}
