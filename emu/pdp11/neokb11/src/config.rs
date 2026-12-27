//! The configuration file (docs/common/engine.md, "The configuration of `neokb11`").

use std::path::{Path, PathBuf};

use engine::Kind;
use engine::config::{self, Control, Dz11, Units};
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub machine: MachineCfg,
    /// The RK05 units by number: `[disk.0]`.
    #[serde(default)]
    pub disk: Units,
    pub boot: Option<BootCfg>,
    #[serde(default)]
    pub control: Control,
    pub dz11: Option<Dz11>,
    /// The directory of the file, for the relative paths.
    #[serde(skip)]
    pub dir: PathBuf,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineCfg {
    pub memory_kib: Option<usize>,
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
        config::check_units(Kind::Disk, &self.disk, Some("rk05"))?;
        if self.boot.is_some_and(|b| b.device != Kind::Disk) {
            return Err("boot.device must be \"disk\"".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The example of docs/common/engine.md.
    #[test]
    fn example() {
        let text = include_str!("../../../../docs/common/engine.md");
        let start = text.find("```toml\n").unwrap() + 8;
        let end = start + text[start..].find("```").unwrap();
        let c: Config = toml::from_str(&text[start..end]).unwrap();
        c.check().unwrap();
        assert_eq!(c.machine.memory_kib, Some(1024));
        assert_eq!(c.disk["0"].image, PathBuf::from("rk0.dsk"));
        assert_eq!(c.boot.unwrap().unit, 0);
        assert!(c.dz11.is_some());
        let c: Config = toml::from_str("[boot]\ndevice = \"tape\"\n").unwrap();
        assert!(c.check().is_err());
    }
}
