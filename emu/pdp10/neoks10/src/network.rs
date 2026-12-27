//! The Chaosnet and the IMP on the side of the host.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering};

use engine::Reply;
use serde_json::{Value, json};

use crate::chaos;
use crate::ks10::{Ks10, Requests};
use crate::nat::Nat;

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

    /// Connect the IMP to the sockets of the host. A replay has no connection:
    /// its record has the datagrams.
    pub fn imp_open(
        &mut self,
        forwards: &[(String, u16)],
        requests: Requests,
    ) -> Result<String, String> {
        let address = self.io_ref().imp.address.ok_or("imp: no address")?;
        let nat = Nat::open(address, forwards, requests)?;
        let mut t = format!("imp: ITS is {}", Ipv4Addr::from(address.ip));
        for (a, port) in &nat.forwards {
            t += &format!(", {a} is its port {port}");
        }
        self.nat = Some(nat);
        Ok(t)
    }

    pub fn imp_show(&self) -> Reply {
        let Some(address) = self.io_ref().imp.address else {
            return Reply::ok("imp: not connected\n", Value::Null);
        };
        let (ip, gateway) = (
            Ipv4Addr::from(address.ip),
            Ipv4Addr::from(address.gateway()),
        );
        let mut text = format!(
            "imp: address {ip}/{}, the host is {gateway}\n",
            address.prefix
        );
        let Some(nat) = &self.nat else {
            text += "no connection\n";
            return Reply::ok(text, json!({"address": ip, "gateway": gateway}));
        };
        for (a, port) in &nat.forwards {
            text += &format!("{a}: port {port} of ITS\n");
        }
        let n = |c: &AtomicU64| c.load(Ordering::SeqCst);
        let c = &nat.counts;
        let connections = c.connections.load(Ordering::SeqCst);
        text += &format!(
            "datagrams: {} from ITS, {} refused, {} to ITS; {connections} TCP connections\n",
            n(&c.from_its),
            n(&c.refused),
            n(&c.to_its)
        );
        Reply::ok(
            text,
            json!({
                "address": ip,
                "gateway": gateway,
                "forwards": nat.forwards,
                "from_its": n(&c.from_its),
                "refused": n(&c.refused),
                "to_its": n(&c.to_its),
                "connections": connections,
            }),
        )
    }
}
