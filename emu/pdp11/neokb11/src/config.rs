//! The configuration file (docs/common/engine.md, "The configuration of `neokb11`").

use std::path::{Path, PathBuf};

use engine::Kind;
use engine::config::{self, Control, Dz11, Interface, Units};
use kb11_machine::DiskType;
use serde::Deserialize;

/// The types of the disk units, for `type` and `--type`.
pub const DISK_TYPES: [&str; DiskType::ALL.len()] = {
    let mut names = [""; _];
    let mut n = 0;
    while n < names.len() {
        names[n] = DiskType::ALL[n].name();
        n += 1;
    }
    names
};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub machine: MachineCfg,
    /// The disk units by number: `[disk.0]`.
    #[serde(default)]
    pub disk: Units,
    /// The tape units by number: `[tape.0]`.
    #[serde(default)]
    pub tape: Units,
    pub boot: Option<BootCfg>,
    #[serde(default)]
    pub control: Control,
    pub dz11: Option<Dz11>,
    /// A second DL11, with TCP/IP on its serial line (`slip.rs`).
    pub slip: Option<Interface>,
    /// A DEUNA, with TCP/IP on its Ethernet.
    pub deuna: Option<Interface>,
    /// The directory of the file, for the relative paths.
    #[serde(skip)]
    pub dir: PathBuf,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineCfg {
    pub memory_kib: Option<usize>,
    /// The processor: "soft" or "pl" (`--cpu`).
    pub cpu: Option<crate::processor::Kind>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootCfg {
    pub device: Kind,
    #[serde(default)]
    pub unit: usize,
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let (mut c, dir): (Config, _) = config::load(path)?;
        c.check().map_err(|e| format!("{}: {e}", path.display()))?;
        c.dir = dir;
        Ok(c)
    }

    fn check(&self) -> Result<(), String> {
        config::check_units(Kind::Disk, &self.disk, &DISK_TYPES)?;
        config::check_units(Kind::Tape, &self.tape, &[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slip;

    // The example of docs/common/engine.md.
    #[test]
    fn example() {
        let text = include_str!("../../../../docs/common/engine.md");
        let start = text.find("```toml\n").unwrap() + 8;
        let end = start + text[start..].find("```").unwrap();
        let c: Config = toml::from_str(&text[start..end]).unwrap();
        c.check().unwrap();
        assert_eq!(c.machine.memory_kib, Some(1024));
        assert_eq!(c.machine.cpu, Some(crate::processor::Kind::Soft));
        assert_eq!(c.disk["0"].image, PathBuf::from("rk0.dsk"));
        assert_eq!(c.boot.unwrap().unit, 0);
        assert!(c.dz11.is_some());
        let slip = c.slip.unwrap();
        let network = |default| slip.network("slip", default, slip::MTU).unwrap();
        assert_eq!(network("10.9.9.9/8").ip, network(slip::ADDRESS).ip);
        assert_eq!(slip.forwards(), [("127.0.0.1:10023".into(), 23)]);
        let typed = |t: &str| format!("[disk.0]\nimage = \"x\"\ntype = \"{t}\"\n");
        for (t, good) in [("rp06", true), ("rp07", true), ("rl01", false)] {
            let c: Config = toml::from_str(&typed(t)).unwrap();
            assert_eq!(c.check().is_ok(), good, "{t}");
        }
        let c: Config = toml::from_str("[tape.8]\nimage = \"x\"\n").unwrap();
        assert!(c.check().is_err());
    }
}
