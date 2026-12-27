//! The Chaosnet and the IMP on the side of the host.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use engine::Reply;
use engine::config::Interface;
use engine::nat::{self, Nat, Network};
use ks10_machine::imp::Address;
use serde_json::json;

use crate::chaos;
use crate::ks10::{Ks10, Net, Request, Requests};

/// The longest datagram for ITS **[its]** (imp.369, `%IMMTU`).
const IMP_MTU: usize = 1004;

/// The address of ITS in the host table of the ITS build.
const IMP_ADDRESS: &str = "192.168.1.100/24";

/// The address that the IMP gives to ITS.
pub fn imp_address(imp: &Interface) -> Result<Address, String> {
    let n = imp.network("imp", IMP_ADDRESS, IMP_MTU)?;
    Ok(Address {
        ip: n.ip.octets(),
        prefix: n.prefix,
    })
}

impl Ks10 {
    /// Connect the CH11 to the hosts of its cable. A replay has no
    /// connection: its record has the messages.
    pub fn chaos_open(
        &mut self,
        listen: Option<&str>,
        hosts: &BTreeMap<u16, String>,
        time: bool,
        requests: Requests,
    ) -> Result<String, String> {
        let net = chaos::open(listen, hosts, time, requests)?;
        let mut t = format!("chaosnet: {} hosts", net.hosts.len());
        if let Some(a) = net.addr {
            t += &format!(", on {a}");
        }
        if time {
            t += ", with a time server";
        }
        self.chaos = Some(net);
        Ok(t)
    }

    pub fn chaos_show(&self) -> Reply {
        let address = self.io_ref().chaos.address;
        let mut text = format!("chaosnet: address {address:o}\n");
        let Some(net) = &self.chaos else {
            text += "no connection\n";
            return Reply::ok(text, json!({"address": address}));
        };
        let n = |c: &AtomicU64| c.load(Ordering::SeqCst);
        let c = &net.counts;
        if let Some(a) = net.addr {
            text += &format!("listens on {a}\n");
        }
        for (k, a) in &net.hosts {
            text += &format!("host {k:o}: {a}\n");
        }
        text += &format!(
            "messages: {} sent, {} not sent, {} received, {} refused; {} answers to TIME\n",
            n(&c.sent),
            n(&c.not_sent),
            n(&c.received),
            n(&c.refused),
            n(&c.time)
        );
        Reply::ok(
            text,
            json!({
                "address": address,
                "listen": net.addr,
                "hosts": net.hosts,
                "sent": n(&c.sent),
                "not_sent": n(&c.not_sent),
                "received": n(&c.received),
                "refused": n(&c.refused),
                "time": n(&c.time),
            }),
        )
    }

    /// The network of the IMP, if one is connected.
    fn imp_network(&self) -> Option<Network> {
        let address = self.io_ref().imp.address?;
        Some(Network {
            name: "imp",
            ip: address.ip.into(),
            prefix: address.prefix,
            gateway: address.gateway().into(),
            mtu: IMP_MTU,
        })
    }

    /// Connect the IMP to the sockets of the host. A replay has no connection:
    /// its record has the datagrams.
    pub fn imp_open(
        &mut self,
        forwards: &[(String, u16)],
        requests: Requests,
    ) -> Result<String, String> {
        let network = self.imp_network().ok_or("imp: no address")?;
        let give = move |d| requests.send(Request::Machine(Net::Ip(d))).is_ok();
        let nat = Nat::open(network, forwards, give)?;
        let t = nat.describe(&network);
        self.nat = Some(nat);
        Ok(t)
    }

    pub fn imp_show(&self) -> Reply {
        match self.imp_network() {
            Some(n) => n.show(self.nat.as_ref()),
            None => nat::not_connected("imp"),
        }
    }
}
