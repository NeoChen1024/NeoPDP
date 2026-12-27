//! An Ethernet with two stations: the guest, and a gateway to the NAT ([`crate::nat`]). The
//! gateway takes the IP datagrams (RFC 894) and answers ARP (RFC 826).

use crate::nat::Network;

pub type Address = [u8; 6];

const IP: [u8; 2] = [8, 0];
const ARP: [u8; 2] = [8, 6];
/// The start of an ARP packet for IP on an Ethernet, before the operation.
const ARP_START: [u8; 6] = [0, 1, 8, 0, 6, 4];
const REQUEST: [u8; 2] = [0, 1];
const REPLY: [u8; 2] = [0, 2];
const BROADCAST: Address = [0xff; 6];

/// What the gateway does with a frame of the guest.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// A datagram for the NAT.
    Send(Vec<u8>),
    /// A frame for the guest.
    Answer(Vec<u8>),
    Nothing,
}

/// The address of a station with an IP address: one that a local administrator gives, and
/// that no manufacturer has.
fn address(ip: std::net::Ipv4Addr) -> Address {
    let [a, b, c, d] = ip.octets();
    [2, 0, a, b, c, d]
}

impl Network {
    /// The address of the interface of the guest.
    pub fn guest_station(&self) -> Address {
        address(self.ip)
    }

    fn gateway_station(&self) -> Address {
        address(self.gateway)
    }

    /// A frame with a datagram for the station `guest`.
    pub fn frame(&self, guest: Address, datagram: &[u8]) -> Vec<u8> {
        [&guest, &self.gateway_station(), &IP[..], datagram].concat()
    }

    /// A frame of the guest arrives.
    pub fn arrives(&self, frame: &[u8]) -> Action {
        let Some((header, data)) = frame.split_at_checked(14) else {
            return Action::Nothing;
        };
        let (to, from) = (&header[..6], &header[6..12]);
        let gateway = self.gateway_station();
        if to != gateway && to != BROADCAST {
            return Action::Nothing;
        }
        if header[12..] == IP && to == gateway {
            // A short frame has more bytes after the datagram: its header has the length.
            let length = data.get(2..4).map(|l| u16::from_be_bytes([l[0], l[1]]));
            let datagram = length.and_then(|l| data.get(..l.into()));
            return datagram.map_or(Action::Nothing, |d| Action::Send(d.into()));
        }
        let ip = self.gateway.octets();
        if header[12..] == ARP
            && let Some(arp) = data.get(..28)
            && arp[..8] == [&ARP_START[..], &REQUEST].concat()
            && arp[24..] == ip
        {
            let answer = [&ARP_START[..], &REPLY, &gateway, &ip, &arp[8..18]].concat();
            return Action::Answer([from, &gateway, &ARP, &answer].concat());
        }
        Action::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NETWORK: Network = Network {
        name: "test",
        ip: std::net::Ipv4Addr::new(10, 0, 2, 15),
        prefix: 24,
        gateway: std::net::Ipv4Addr::new(10, 0, 2, 2),
        mtu: 1500,
    };
    const GUEST: Address = [8, 0, 0x2b, 1, 2, 3];
    const GATEWAY: Address = [2, 0, 10, 0, 2, 2];

    /// The packet of RFC 826: the hardware and the protocol with their lengths, the
    /// operation, then the sender and the target.
    fn arp(operation: u8, sender: (Address, [u8; 4]), target: (Address, [u8; 4])) -> Vec<u8> {
        let mut p = vec![0, 1, 8, 0, 6, 4, 0, operation];
        for (station, ip) in [sender, target] {
            p.extend(station);
            p.extend(ip);
        }
        p
    }

    #[test]
    fn address_resolution() {
        let request = |ip| {
            let p = arp(1, (GUEST, [10, 0, 2, 15]), ([0; 6], ip));
            [&[0xff; 6][..], &GUEST, &[8, 6], &p, &[0; 18]].concat()
        };
        let answer = arp(2, (GATEWAY, [10, 0, 2, 2]), (GUEST, [10, 0, 2, 15]));
        let answer = [&GUEST[..], &GATEWAY, &[8, 6], &answer].concat();
        assert_eq!(
            NETWORK.arrives(&request([10, 0, 2, 2])),
            Action::Answer(answer)
        );
        // The guest asks for its own address at its start: no other station has it.
        for ip in [[10, 0, 2, 15], [10, 0, 2, 3], [192, 0, 2, 1]] {
            assert_eq!(NETWORK.arrives(&request(ip)), Action::Nothing);
        }
        // For another station, not a request, and too short.
        let mut other = request([10, 0, 2, 2]);
        other[..6].copy_from_slice(&[2, 0, 10, 0, 2, 3]);
        assert_eq!(NETWORK.arrives(&other), Action::Nothing);
        let mut reply = request([10, 0, 2, 2]);
        reply[21] = 2;
        assert_eq!(NETWORK.arrives(&reply), Action::Nothing);
        assert_eq!(
            NETWORK.arrives(&request([10, 0, 2, 2])[..41]),
            Action::Nothing
        );
    }

    #[test]
    fn datagrams() {
        let datagram = [0x45, 0, 0, 5, 9];
        let frame = NETWORK.frame(GUEST, &datagram);
        assert_eq!(frame, [&GUEST[..], &GATEWAY, &[8, 0], &datagram].concat());
        let frame = |to: Address, kind: [u8; 2], data: &[u8]| {
            NETWORK.arrives(&[&to[..], &GUEST, &kind, data].concat())
        };
        let long = [&datagram[..], &[0; 41]].concat();
        assert_eq!(frame(GATEWAY, [8, 0], &long), Action::Send(datagram.into()));
        assert_eq!(frame(GATEWAY, [8, 0], &datagram[..4]), Action::Nothing);
        assert_eq!(frame(GATEWAY, [8, 0], &[]), Action::Nothing);
        assert_eq!(frame(GATEWAY, [6, 0], &long), Action::Nothing);
        assert_eq!(frame(GUEST, [8, 0], &long), Action::Nothing);
        assert_eq!(frame([0xff; 6], [8, 0], &long), Action::Nothing);
        assert_eq!(NETWORK.arrives(&[]), Action::Nothing);
    }

    #[test]
    fn stations() {
        assert_eq!(NETWORK.guest_station(), [2, 0, 10, 0, 2, 15]);
    }
}
