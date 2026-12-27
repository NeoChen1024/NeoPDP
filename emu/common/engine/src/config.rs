//! The parts of a configuration file that all machines have (docs/pdp10/emulator.md,
//! "Configuration file"). Each program has its own file format, made of these.
//!
//! Paths in the file are relative to the directory of the file. The file formats refuse
//! unknown keys, so that a typing error does not pass silently.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::Kind;
use crate::command::UNITS;
use crate::nat::Network;

/// The units of a kind by their numbers: `[disk.0]`.
pub type Units = BTreeMap<String, Image>;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub image: PathBuf,
    #[serde(default)]
    pub read_only: bool,
    /// The type of the unit.
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
}

/// `[dz11]`: the listeners of the 8 lines.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dz11 {
    /// `HOST:PORT` of line 0; line k listens on PORT + k.
    pub listen: String,
}

impl Dz11 {
    /// The address of each line.
    pub fn addresses(&self) -> Result<Vec<String>, String> {
        let bad = || format!("[dz11] listen = \"{}\": HOST:PORT expected", self.listen);
        let (host, port) = self.listen.rsplit_once(':').ok_or_else(bad)?;
        let port: u16 = port.parse().map_err(|_| bad())?;
        if port > u16::MAX - 7 {
            return Err(format!("[dz11] listen: port {port} + 7 is above 65535"));
        }
        Ok((0..8).map(|k| format!("{host}:{}", port + k)).collect())
    }
}

/// A network interface with a NAT to the sockets of the host (`nat.rs`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interface {
    /// The address of the guest and the length of its network part: `A.B.C.D/N`.
    pub address: Option<String>,
    /// PORT or HOST:PORT of the host, with the port of the guest.
    #[serde(default)]
    pub forward: BTreeMap<String, u16>,
}

impl Interface {
    /// The network of the interface `name`: the host is host 2 of it. `default` is the
    /// address, if the file has none.
    pub fn network(
        &self,
        name: &'static str,
        default: &str,
        mtu: usize,
    ) -> Result<Network, String> {
        let address = self.address.as_deref().unwrap_or(default);
        let parse = || {
            let (ip, prefix) = address.split_once('/')?;
            let ip = ip.parse::<Ipv4Addr>().ok()?;
            let prefix = prefix.parse().ok().filter(|p| (8..=30).contains(p))?;
            let gateway = Ipv4Addr::from_bits(ip.to_bits() & u32::MAX << (32 - prefix) | 2);
            let network = Network {
                name,
                ip,
                prefix,
                gateway,
                mtu,
            };
            (ip.octets()[0] != 0 && gateway != ip).then_some(network)
        };
        parse().ok_or_else(|| {
            format!(
                "[{name}] address = \"{address}\": A.B.C.D/N expected, N from 8 to 30, not host 2 of its network"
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

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    /// The path of the control socket.
    pub socket: Option<PathBuf>,
}

fn unit_number(k: &str) -> Option<usize> {
    k.parse::<usize>().ok().filter(|&n| n < UNITS)
}

/// Look at the units of `kind`: their numbers, and their type if they have one. `known`
/// has the types of the machine.
pub fn check_units(kind: Kind, units: &Units, known: &[&str]) -> Result<(), String> {
    let kind = kind.name();
    for (k, image) in units {
        unit_number(k).ok_or_else(|| format!("{kind}.{k}: the unit must be 0 to 7"))?;
        if let Some(t) = &image.kind
            && !known.contains(&t.as_str())
        {
            return Err(format!("{kind}.{k}: type \"{t}\" is not known"));
        }
    }
    Ok(())
}

/// The units with their numbers.
pub fn units(units: &Units) -> impl Iterator<Item = (usize, &Image)> {
    units
        .iter()
        .filter_map(|(k, v)| unit_number(k).map(|n| (n, v)))
}

/// Read a file. Returns also its directory.
pub fn load<T: DeserializeOwned>(path: &Path) -> Result<(T, PathBuf), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let config = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((
        config,
        path.parent().map(Path::to_path_buf).unwrap_or_default(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dz_addresses() {
        let addresses = |listen: &str| {
            let listen = listen.into();
            Dz11 { listen }.addresses()
        };
        let a = addresses("127.0.0.1:10004").unwrap();
        assert_eq!((&*a[0], &*a[7]), ("127.0.0.1:10004", "127.0.0.1:10011"));
        assert!(addresses("[::1]:65530").is_err());
        assert!(addresses("localhost").is_err());
    }

    #[test]
    fn a_network_interface() {
        let network = |t: &str| {
            let i: Interface = toml::from_str(t).unwrap();
            i.network("imp", "10.1.2.3/8", 1000)
        };
        let n = network("").unwrap();
        assert_eq!((n.ip.octets(), n.prefix), ([10, 1, 2, 3], 8));
        assert_eq!(n.gateway.octets(), [10, 0, 0, 2]);
        let n = network("address = \"192.168.1.100/24\"\n").unwrap();
        assert_eq!(n.gateway.octets(), [192, 168, 1, 2]);
        let n = network("address = \"10.0.0.21/28\"\n").unwrap();
        assert_eq!(n.gateway.octets(), [10, 0, 0, 18]);
        for bad in [
            "10.0.0.5",
            "10.0.0.5/31",
            "10.0.0.5/7",
            "10.0.0.2/24",
            "x/24",
            "0.0.0.5/24",
        ] {
            assert!(network(&format!("address = \"{bad}\"\n")).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_units_of_a_file() {
        let parse = |t: &str| toml::from_str::<Units>(t).map_err(|e| e.to_string());
        let good = parse("[3]\nimage = \"x\"\ntype = \"rk05\"\nread_only = true\n").unwrap();
        check_units(Kind::Disk, &good, &["rk05", "rp06"]).unwrap();
        assert!(units(&good).all(|(n, i)| n == 3 && i.read_only));
        assert!(check_units(Kind::Disk, &good, &["rp06"]).is_err());
        assert!(check_units(Kind::Tape, &good, &[]).is_err());
        let bad = parse("[8]\nimage = \"x\"\n").unwrap();
        assert!(check_units(Kind::Disk, &bad, &[]).is_err());
        assert!(parse("[0]\nimgae = \"x\"\n").is_err());
    }
}
