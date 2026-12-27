//! The configuration file (docs/pdp10/emulator.md, "Configuration file").
//!
//! Paths in the file are relative to the directory of the file. Unknown
//! keys are errors, so that a typing error does not pass silently.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use engine::Kind;
use engine::config::{self, Control, Dz11, Units};
use ks10_machine::imp::Address;
use ks10_machine::time::Increment;
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub machine: MachineCfg,
    /// Disk units by number: `[disk.0]`.
    #[serde(default)]
    pub disk: Units,
    /// Tape transports by number: `[tape.0]`.
    #[serde(default)]
    pub tape: Units,
    pub boot: Option<BootCfg>,
    #[serde(default)]
    pub control: Control,
    pub dz11: Option<Dz11>,
    pub chaosnet: Option<ChaosCfg>,
    pub imp: Option<ImpCfg>,
    /// The directory of the file, for the relative paths.
    #[serde(skip)]
    pub dir: PathBuf,
}

/// `[chaosnet]`: the cable of the CH11 (`chaos.rs`): UDP datagrams to other hosts,
/// and a time server.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChaosCfg {
    /// The address of the interface. Without it, it is that of ITS `DB`.
    pub address: Option<u16>,
    /// HOST:PORT of the UDP socket.
    pub listen: Option<String>,
    /// Answer the TIME requests to a host that is not in `hosts`.
    #[serde(default = "yes")]
    pub time: bool,
    /// HOST:PORT of the other hosts, by their Chaosnet address in octal.
    #[serde(default)]
    pub hosts: BTreeMap<String, String>,
}

fn yes() -> bool {
    true
}

impl ChaosCfg {
    pub fn hosts(&self) -> Result<BTreeMap<u16, String>, String> {
        self.hosts
            .iter()
            .map(|(k, v)| match u16::from_str_radix(k, 8) {
                Ok(n) if n != 0 => Ok((n, v.clone())),
                _ => Err(format!("[chaosnet.hosts] {k}: an octal address expected")),
            })
            .collect()
    }
}

/// `[imp]`: TCP/IP of ITS through the sockets of the host (`nat.rs`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImpCfg {
    /// The address of ITS and the length of its network part. The default is
    /// the address of the host table of the ITS build.
    #[serde(default = "default_address")]
    pub address: String,
    /// PORT or HOST:PORT of the host, with the port of ITS.
    #[serde(default)]
    pub forward: BTreeMap<String, u16>,
}

fn default_address() -> String {
    "192.168.1.100/24".into()
}

impl ImpCfg {
    pub fn address(&self) -> Result<Address, String> {
        let parse = || {
            let (ip, prefix) = self.address.split_once('/')?;
            let ip = ip.parse::<std::net::Ipv4Addr>().ok()?.octets();
            let prefix = prefix.parse().ok().filter(|p| (8..=30).contains(p))?;
            let a = Address { ip, prefix };
            // `Imp` tells ITS the address by its first byte.
            (ip[0] != 0 && a.gateway() != ip).then_some(a)
        };
        parse().ok_or_else(|| {
            format!(
                "[imp] address = \"{}\": A.B.C.D/N expected, N from 8 to 30, not host 2 of its network",
                self.address
            )
        })
    }

    /// The listeners, on the loopback address if the key is only a port.
    pub fn forwards(&self) -> Vec<(String, u16)> {
        let host = |k: &String| match k.contains(':') {
            true => k.clone(),
            false => format!("127.0.0.1:{k}"),
        };
        self.forward.iter().map(|(k, &p)| (host(k), p)).collect()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineCfg {
    /// The memory size in Ki words. The emulator has 512 Ki words.
    #[serde(default = "default_memory")]
    pub memory_kwords: usize,
    /// The processor: "soft" or "uop" (`run --cpu`).
    #[serde(default)]
    pub cpu: Option<crate::cpu::Kind>,
    /// The rate of the software processor: instructions for each
    /// millisecond of virtual time (`run --mips`).
    #[serde(default)]
    pub instructions_per_ms: Option<u64>,
    /// The time of one microcycle of the model in device time, in ns: a
    /// whole number (`40`) or a fraction as text (`"10/3"`) (`run
    /// --ucycle-ns`; docs/pdp10/time.md).
    #[serde(default)]
    pub ucycle_ns: Option<UcycleCfg>,
    /// A RAM file or a MICRO listing for the control RAM of `cpu = "uop"`
    /// (`run --microcode`).
    #[serde(default)]
    pub microcode: Option<PathBuf>,
    /// The passes of idle loops at once (`run --no-idle` sets false).
    #[serde(default)]
    pub idle: Option<bool>,
}

/// `[machine] ucycle_ns`: a number or a text.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum UcycleCfg {
    Ns(u64),
    Text(String),
}

impl MachineCfg {
    /// `ucycle_ns` as the increment of the time base.
    pub fn ucycle(&self) -> Result<Option<Increment>, String> {
        let inc = match &self.ucycle_ns {
            None => return Ok(None),
            Some(UcycleCfg::Ns(n)) => Increment::parse(&n.to_string()),
            Some(UcycleCfg::Text(t)) => Increment::parse(t),
        };
        inc.map(Some)
            .map_err(|e| format!("machine.ucycle_ns = {e}"))
    }
}

fn default_memory() -> usize {
    ks10_machine::MEMORY_WORDS / 1024
}

impl Default for MachineCfg {
    fn default() -> Self {
        MachineCfg {
            memory_kwords: default_memory(),
            cpu: None,
            instructions_per_ms: None,
            ucycle_ns: None,
            microcode: None,
            idle: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootCfg {
    pub device: Kind,
    #[serde(default)]
    pub unit: u16,
    /// The diagnostic pre-boot of a disk (`boot disk --diag`).
    #[serde(default)]
    pub diag: bool,
    /// Keep the control RAM (`--keep-microcode`).
    #[serde(default)]
    pub keep_microcode: bool,
}

impl Config {
    /// Hosts or users can connect to the run.
    pub fn has_connections(&self) -> bool {
        self.dz11.is_some() || self.chaosnet.is_some() || self.imp.is_some()
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let (mut c, dir): (Config, _) = config::load(path)?;
        c.check().map_err(|e| format!("{}: {e}", path.display()))?;
        c.dir = dir;
        Ok(c)
    }

    #[cfg(test)]
    pub fn parse(text: &str) -> Result<Config, String> {
        let c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        c.check()?;
        Ok(c)
    }

    fn check(&self) -> Result<(), String> {
        if self.machine.memory_kwords != default_memory() {
            return Err(format!(
                "machine.memory_kwords = {}: the emulator has {} Ki words only",
                self.machine.memory_kwords,
                default_memory()
            ));
        }
        config::check_units(Kind::Disk, &self.disk, Some("rp06"))?;
        config::check_units(Kind::Tape, &self.tape, None)?;
        self.machine.ucycle()?;
        if let Some(b) = self.boot
            && b.unit > 7
        {
            return Err("boot.unit must be 0 to 7".into());
        }
        Ok(())
    }

    /// A path of the file, relative to its directory.
    pub fn path(&self, p: &Path) -> PathBuf {
        self.dir.join(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The example of docs/pdp10/emulator.md, "Configuration file" (without the
    // sections that do not exist yet).
    #[test]
    fn example() {
        let c = Config::parse(
            r#"
            [machine]
            memory_kwords = 512

            [disk.0]
            type = "rp06"
            image = "rp0.dsk"

            [tape.0]
            image = "minsys.tape"
            read_only = true

            [boot]
            device = "disk"
            "#,
        )
        .unwrap();
        assert_eq!(c.disk["0"].image, PathBuf::from("rp0.dsk"));
        assert!(c.tape["0"].read_only);
        assert_eq!(c.boot.unwrap().device, Kind::Disk);
    }

    #[test]
    fn errors() {
        assert!(Config::parse("[machine]\nmemory_kwords = 256\n").is_err());
        assert!(Config::parse("[tape.8]\nimage = \"x\"\n").is_err());
        assert!(Config::parse("[disk.0]\nimage = \"x\"\ntype = \"rp07\"\n").is_err());
        // A typing error in a key.
        assert!(Config::parse("[disk.0]\nimgae = \"x\"\n").is_err());
        // The time of an instruction is the time base of the processors,
        // not a setting (docs/pdp10/emulator.md, "Time").
        assert!(Config::parse("[machine]\ntime_per_instruction_ns = 2000\n").is_err());
    }

    #[test]
    fn networks() {
        let c = Config::parse(
            "[chaosnet]\naddress = 0o177001\nlisten = \"127.0.0.1:42042\"\n\
             [chaosnet.hosts]\n177002 = \"127.0.0.1:42043\"\n\
             [imp.forward]\n10023 = 23\n\"0.0.0.0:10079\" = 79\n",
        )
        .unwrap();
        assert!(c.has_connections());
        let chaos = c.chaosnet.unwrap();
        assert_eq!(chaos.address, Some(0o177001));
        assert_eq!(chaos.hosts().unwrap()[&0o177002], "127.0.0.1:42043");
        let imp = c.imp.unwrap();
        let a = imp.address().unwrap();
        assert_eq!((a.ip, a.prefix), ([192, 168, 1, 100], 24));
        let f = imp.forwards();
        assert_eq!(f[0], ("0.0.0.0:10079".into(), 79));
        assert_eq!(f[1], ("127.0.0.1:10023".into(), 23));
        for bad in [
            "10.0.0.5",
            "10.0.0.5/31",
            "10.0.0.2/24",
            "x/24",
            "0.0.0.5/24",
        ] {
            let c = Config::parse(&format!("[imp]\naddress = \"{bad}\"\n")).unwrap();
            assert!(c.imp.unwrap().address().is_err(), "{bad}");
        }
        let c = Config::parse("[chaosnet]\nlisten = \"x:1\"\n[chaosnet.hosts]\n188 = \"y:1\"\n");
        assert!(c.unwrap().chaosnet.unwrap().hosts().is_err());
    }

    // `ucycle_ns` of the model: a whole number of ns or a fraction as text
    // (docs/pdp10/time.md, "Device time and the wall clock").
    #[test]
    fn ucycle_ns() {
        let u = |t: &str| {
            Config::parse(t)
                .and_then(|c| c.machine.ucycle())
                .map(|i| i.map(|i| i.ns_parts()))
        };
        assert_eq!(u(""), Ok(None));
        assert_eq!(u("[machine]\nucycle_ns = 250\n"), Ok(Some((250, 0, 1))));
        assert_eq!(u("[machine]\nucycle_ns = \"10/3\"\n"), Ok(Some((3, 1, 3))));
        assert_eq!(u("[machine]\nucycle_ns = \"40\"\n"), Ok(Some((40, 0, 1))));
        for bad in ["0", "\"10/0\"", "1000000", "-1", "2.5", "\"x\""] {
            assert!(
                Config::parse(&format!("[machine]\nucycle_ns = {bad}\n")).is_err(),
                "{bad}"
            );
        }
    }
}
