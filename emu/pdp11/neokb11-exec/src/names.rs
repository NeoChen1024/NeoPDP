//! The names of files: from those of the program to those of the host.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use crate::error::{ELOOP, ENOTDIR};

/// The links that one name can have.
const LINKS: usize = 32;

pub struct Names {
    root: PathBuf,
    /// Directories of the program that are not in the root directory.
    mounts: Vec<(PathBuf, PathBuf)>,
}

impl Names {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            mounts: Vec::new(),
        }
    }

    pub fn mount(&mut self, directory: &str, host: PathBuf) {
        self.mounts.push((directory.into(), host));
    }

    /// The names in a directory of the program: first `.` and `..`, then the others in their order.
    pub fn list(&self, directory: &Path) -> std::io::Result<Vec<Vec<u8>>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(self.host(directory))? {
            names.push(entry?.file_name().as_bytes().to_vec());
        }
        let mounts = self
            .mounts
            .iter()
            .filter(|(d, _)| d.parent() == Some(directory));
        names.extend(mounts.filter_map(|(d, _)| Some(d.file_name()?.as_bytes().to_vec())));
        names.sort_unstable();
        names.dedup();
        names.splice(0..0, [b".".to_vec(), b"..".to_vec()]);
        Ok(names)
    }

    /// The host has this absolute name without a link in it.
    fn host(&self, name: &Path) -> PathBuf {
        for (directory, host) in &self.mounts {
            if let Ok(rest) = name.strip_prefix(directory) {
                return host.join(rest);
            }
        }
        self.root.join(name.strip_prefix("/").unwrap_or(name))
    }

    /// The file of a name, for the program and for the host. The program cannot leave its root directory: this function
    /// follows the links itself, also those to an absolute name. With `last`, it also follows a link at the end. An empty
    /// name is the directory itself: the shells use it for a pattern such as `*.c`.
    pub fn find(
        &self,
        directory: &Path,
        name: &[u8],
        last: bool,
    ) -> Result<(PathBuf, PathBuf), u16> {
        let name = Path::new(OsStr::from_bytes(name));
        let parts = |name: &Path| -> VecDeque<PathBuf> {
            name.components()
                .filter(|c| *c != Component::CurDir)
                .map(|c| c.as_os_str().into())
                .collect()
        };
        let mut rest = parts(name);
        let mut found: PathBuf = directory.into();
        let mut links = 0;
        while let Some(part) = rest.pop_front() {
            if part.as_os_str() == ".." {
                if !self.host(&found).is_dir() {
                    return Err(ENOTDIR);
                }
                found.pop();
                continue;
            }
            // An absolute part replaces all before it.
            found.push(&part);
            if rest.is_empty() && !last {
                break;
            }
            if let Ok(target) = std::fs::read_link(self.host(&found)) {
                links += 1;
                if links > LINKS {
                    return Err(ELOOP);
                }
                found.pop();
                let mut target = parts(&target);
                target.append(&mut rest);
                rest = target;
            }
        }
        let host = self.host(&found);
        Ok((found, host))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn the_program_stays_in_its_directory() {
        let top = std::env::temp_dir().join(format!("neokb11-exec-names-{}", std::process::id()));
        let (root, work) = (top.join("root"), top.join("work"));
        std::fs::create_dir_all(root.join("usr/lib")).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        symlink("/usr/lib", root.join("lib")).unwrap();
        symlink("../../../../../etc", root.join("usr/out")).unwrap();
        symlink("circle", root.join("circle")).unwrap();
        let mut names = Names::new(root.clone());
        names.mount("/work", work.clone());
        let find = |directory: &str, name: &str, last| {
            let found = names.find(Path::new(directory), name.as_bytes(), last);
            found.map(|(name, host)| (name.to_str().unwrap().to_string(), host))
        };
        let good = |name: &str, host: PathBuf| Ok((name.to_string(), host));
        assert_eq!(
            find("/", "lib/libc.a", true),
            good("/usr/lib/libc.a", root.join("usr/lib/libc.a"))
        );
        assert_eq!(
            find("/usr", "../lib", false),
            good("/lib", root.join("lib"))
        );
        assert_eq!(
            find("/usr", "out/passwd", true),
            good("/etc/passwd", root.join("etc/passwd"))
        );
        assert_eq!(find("/", "../../x", true), good("/x", root.join("x")));
        assert_eq!(
            find("/work", "a/./b", true),
            good("/work/a/b", work.join("a/b"))
        );
        assert_eq!(
            find("/work", "../usr", true),
            good("/usr", root.join("usr"))
        );
        assert_eq!(find("/", "circle", true), Err(ELOOP));
        assert_eq!(find("/work", "", true), good("/work", work.join("")));
        std::fs::remove_dir_all(&top).unwrap();
    }
}
