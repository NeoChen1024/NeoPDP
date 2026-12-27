//! The host side of a network interface (docs/common/engine.md, "The network"): a NAT
//! between the IP datagrams of the guest and the sockets of the host, as the user-mode
//! network of QEMU.
//!
//! One thread has the TCP implementation of the crate `smoltcp`. It accepts the
//! connections of the guest for each address, and makes one of the host for each.
//! The threads of a connection only move bytes. No function here changes the
//! machine: a datagram for the guest is a request, which the machine thread makes an
//! input of the host layer.

use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use serde_json::{Value, json};
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{ChecksumCapabilities, Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::time::Instant;
use smoltcp::wire::{
    HardwareAddress, IpAddress, IpCidr, IpEndpoint, IpProtocol, Ipv4Packet, Ipv4Repr, TcpPacket,
    UdpPacket, UdpRepr,
};

use crate::Reply;

/// The buffers of a TCP connection, for each direction.
const BUFFER: usize = 32 * 1024;

/// The bytes that wait for a host that does not read.
const PENDING: usize = 64 * 1024;

/// The connections and the UDP flows at one time.
const FLOWS: usize = 128;

const DIAL_TIME: Duration = Duration::from_secs(20);

/// A UDP flow ends after this time without an answer.
const UDP_TIME: Duration = Duration::from_secs(60);

/// The bytes of the headers of a UDP datagram.
const UDP_HEADERS: usize = 28;

/// The network between the guest and the NAT.
#[derive(Clone, Copy, Debug)]
pub struct Network {
    /// The name of the interface in messages.
    pub name: &'static str,
    /// The address of the guest, and the length of its network part in bits.
    pub ip: Ipv4Addr,
    pub prefix: u8,
    /// The address of the NAT: the host.
    pub gateway: Ipv4Addr,
    /// The longest datagram for the guest.
    pub mtu: usize,
}

impl Network {
    /// The reply of the command that shows the interface.
    pub fn show(&self, nat: Option<&Nat>) -> Reply {
        let (name, ip, prefix, gateway) = (self.name, self.ip, self.prefix, self.gateway);
        let mut text = format!("{name}: address {ip}/{prefix}, the host is {gateway}\n");
        let mut value = json!({"address": ip, "gateway": gateway});
        let Some(nat) = nat else {
            return Reply::ok(text + "no connection\n", value);
        };
        for (a, port) in &nat.forwards {
            text += &format!("{a}: port {port} of the guest\n");
        }
        let n = |c: &AtomicU64| c.load(Ordering::SeqCst);
        let c = &nat.counts;
        let (from, refused, to) = (n(&c.from_guest), n(&c.refused), n(&c.to_guest));
        let connections = c.connections.load(Ordering::SeqCst);
        text += &format!(
            "datagrams: {from} from the guest, {refused} refused, {to} to the guest; {connections} TCP connections\n"
        );
        value["forwards"] = json!(nat.forwards);
        value["from_guest"] = json!(from);
        value["refused"] = json!(refused);
        value["to_guest"] = json!(to);
        value["connections"] = json!(connections);
        Reply::ok(text, value)
    }
}

/// The reply of [`Network::show`] for a machine without the interface.
pub fn not_connected(name: &str) -> Reply {
    Reply::ok(format!("{name}: not connected\n"), Value::Null)
}

/// Takes a datagram for the guest. False if the machine is gone.
type Give = Arc<dyn Fn(Vec<u8>) -> bool + Send + Sync>;

enum Event {
    /// A datagram of the guest.
    Guest(Vec<u8>),
    /// The connection `id` to the host is there, or not.
    Dialed(u64, Option<TcpStream>),
    /// A connection from the host to a port of the guest.
    Accepted(TcpStream, u16),
    /// Bytes from the host. The thread waits for a credit after them.
    Data(u64, Vec<u8>),
    /// The host sends no more bytes.
    End(u64),
    /// The connection to the host failed.
    Failed(u64),
    /// The host took bytes.
    Taken,
    Stop,
}

#[derive(Default)]
pub struct Counts {
    pub from_guest: AtomicU64,
    pub to_guest: AtomicU64,
    /// Datagrams from the guest that the NAT cannot send on: another protocol, a
    /// fragment, or too many flows.
    pub refused: AtomicU64,
    /// TCP connections now.
    pub connections: AtomicUsize,
}

pub struct Nat {
    /// The listeners of the host, with the port of the guest of each.
    pub forwards: Vec<(SocketAddr, u16)>,
    pub counts: Arc<Counts>,
    events: Sender<Event>,
    stop: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Drop for Nat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.events.send(Event::Stop);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Nat {
    /// Start the NAT. Each entry of `forwards` is a HOST:PORT of the host and a port of
    /// the guest. `give` takes each datagram for the guest.
    pub fn open(
        network: Network,
        forwards: &[(String, u16)],
        give: impl Fn(Vec<u8>) -> bool + Send + Sync + 'static,
    ) -> Result<Nat, String> {
        let (events, rx) = channel();
        let mut nat = Nat {
            forwards: Vec::new(),
            counts: Arc::default(),
            events,
            stop: Arc::default(),
            threads: Vec::new(),
        };
        for (listen, port) in forwards {
            let e = |x: std::io::Error| format!("{}: forward {listen}: {x}", network.name);
            let l = TcpListener::bind(listen).map_err(e)?;
            l.set_nonblocking(true).map_err(e)?;
            nat.forwards.push((l.local_addr().map_err(e)?, *port));
            let (tx, stop, port) = (nat.events.clone(), nat.stop.clone(), *port);
            nat.threads.push(std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match l.accept() {
                        Ok((s, _)) => {
                            let _ = s.set_nonblocking(false);
                            let _ = tx.send(Event::Accepted(s, port));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(50)),
                    }
                }
            }));
        }
        let stack = Stack::new(
            network,
            nat.events.clone(),
            Arc::new(give),
            nat.counts.clone(),
        );
        nat.threads
            .push(std::thread::spawn(move || stack.serve(&rx)));
        Ok(nat)
    }

    /// The text about the interface at the start of the program.
    pub fn describe(&self, network: &Network) -> String {
        let mut t = format!("{}: the guest is {}", network.name, network.ip);
        for (a, port) in &self.forwards {
            t += &format!(", {a} is its port {port}");
        }
        t
    }

    /// A datagram of the guest.
    pub fn send(&self, datagram: Vec<u8>) {
        let _ = self.events.send(Event::Guest(datagram));
    }
}

/// The datagrams between `smoltcp` and the guest.
struct Queue {
    mtu: usize,
    rx: VecDeque<Vec<u8>>,
    tx: Vec<Vec<u8>>,
}

struct Rx(Vec<u8>);
struct Tx<'a>(&'a mut Vec<Vec<u8>>);

impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut b = vec![0; len];
        let r = f(&mut b);
        self.0.push(b);
        r
    }
}

impl Device for Queue {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx<'_>)> {
        Some((Rx(self.rx.pop_front()?), Tx(&mut self.tx)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        Some(Tx(&mut self.tx))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ip;
        c.max_transmission_unit = self.mtu;
        c
    }
}

/// The host side of a connection.
struct Host {
    stream: TcpStream,
    /// To the thread that writes. Without it, the end of the stream is sent.
    out: Option<Sender<Vec<u8>>>,
    /// The bytes that the thread has not yet written.
    pending: Arc<AtomicUsize>,
    /// Bytes for the guest, and the credit that the thread gets when they are gone.
    data: Vec<u8>,
    credit: Sender<()>,
    ended: bool,
}

impl Host {
    /// Start the two threads of the connection `id`.
    fn new(id: u64, stream: TcpStream, events: &Sender<Event>) -> std::io::Result<Host> {
        let _ = stream.set_nodelay(true);
        let (mut r, mut w) = (stream.try_clone()?, stream.try_clone()?);
        let (credit, credits) = channel::<()>();
        let (out, bytes) = channel::<Vec<u8>>();
        let pending = Arc::new(AtomicUsize::new(0));
        let tx = events.clone();
        std::thread::spawn(move || {
            let mut b = [0; 8192];
            loop {
                let e = match r.read(&mut b) {
                    Ok(0) => Event::End(id),
                    Ok(n) => Event::Data(id, b[..n].to_vec()),
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => Event::Failed(id),
                };
                let last = !matches!(e, Event::Data(..));
                if tx.send(e).is_err() || last || credits.recv().is_err() {
                    return;
                }
            }
        });
        let (tx, left) = (events.clone(), pending.clone());
        std::thread::spawn(move || {
            for b in bytes {
                if w.write_all(&b).is_err() {
                    let _ = tx.send(Event::Failed(id));
                    return;
                }
                left.fetch_sub(b.len(), Ordering::SeqCst);
                let _ = tx.send(Event::Taken);
            }
            let _ = w.shutdown(Shutdown::Write);
        });
        Ok(Host {
            stream,
            out: Some(out),
            pending,
            data: Vec::new(),
            credit,
            ended: false,
        })
    }
}

/// The two ends of a flow that the guest started. The guest can use the address of its
/// Chaosnet interface here too (inet.139, `IPBSLA`), and the answers must go to it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    guest: SocketAddrV4,
    host: SocketAddrV4,
}

struct Connection {
    id: u64,
    socket: SocketHandle,
    /// The flow, for a connection that the guest started.
    key: Option<Key>,
    /// `None` while the host dials.
    host: Option<Host>,
}

struct Udp {
    socket: UdpSocket,
    ended: Arc<AtomicBool>,
}

struct Stack {
    network: Network,
    events: Sender<Event>,
    give: Give,
    counts: Arc<Counts>,
    start: std::time::Instant,
    iface: Interface,
    device: Queue,
    sockets: SocketSet<'static>,
    connections: Vec<Connection>,
    udp: HashMap<Key, Udp>,
    next: u64,
}

impl Stack {
    fn new(network: Network, events: Sender<Event>, give: Give, counts: Arc<Counts>) -> Stack {
        let mut device = Queue {
            mtu: network.mtu,
            rx: VecDeque::new(),
            tx: Vec::new(),
        };
        let gateway = network.gateway;
        let mut config = Config::new(HardwareAddress::Ip);
        // The start of the sequence numbers and of the ports.
        config.random_seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64);
        let mut iface = Interface::new(config, &mut device, Instant::ZERO);
        iface.update_ip_addrs(|a| {
            let _ = a.push(IpCidr::new(IpAddress::Ipv4(gateway), network.prefix));
        });
        // With a route to itself, the interface takes the datagrams for each address.
        let _ = iface.routes_mut().add_default_ipv4_route(gateway);
        iface.set_any_ip(true);
        Stack {
            network,
            events,
            give,
            counts,
            start: std::time::Instant::now(),
            iface,
            device,
            sockets: SocketSet::new(Vec::new()),
            connections: Vec::new(),
            udp: HashMap::new(),
            next: 1,
        }
    }

    fn serve(mut self, rx: &Receiver<Event>) {
        loop {
            let delay = self.iface.poll_delay(self.now(), &self.sockets);
            let delay = delay.map_or(Duration::from_secs(60), Duration::from);
            match rx.recv_timeout(delay) {
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(e) => self.event(e),
                Err(RecvTimeoutError::Timeout) => {}
            }
            // Bytes that move can make place for more bytes.
            loop {
                self.poll();
                if !self.move_bytes() {
                    break;
                }
            }
            self.poll();
            self.remove_closed();
        }
    }

    fn now(&self) -> Instant {
        Instant::from_micros(self.start.elapsed().as_micros() as i64)
    }

    fn poll(&mut self) {
        let now = self.now();
        self.iface.poll(now, &mut self.device, &mut self.sockets);
        for d in self.device.tx.drain(..) {
            self.counts.to_guest.fetch_add(1, Ordering::SeqCst);
            let _ = (self.give)(d);
        }
    }

    /// The address of the host for an address that the guest uses: the gateway is the
    /// host itself.
    fn target(&self, a: SocketAddrV4) -> SocketAddr {
        if *a.ip() == self.network.gateway {
            SocketAddr::from((Ipv4Addr::LOCALHOST, a.port()))
        } else {
            a.into()
        }
    }

    fn socket() -> tcp::Socket<'static> {
        let buffer = || tcp::SocketBuffer::new(vec![0; BUFFER]);
        let mut s = tcp::Socket::new(buffer(), buffer());
        s.set_nagle_enabled(false);
        // If the guest halts, the connection ends.
        s.set_timeout(Some(Duration::from_secs(300).into()));
        s.set_keep_alive(Some(Duration::from_secs(60).into()));
        s
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Guest(d) => {
                self.counts.from_guest.fetch_add(1, Ordering::SeqCst);
                if self.datagram(d).is_none() {
                    self.counts.refused.fetch_add(1, Ordering::SeqCst);
                }
            }
            Event::Dialed(id, stream) => {
                let Some(k) = self.find(id) else { return };
                let host = stream.and_then(|s| Host::new(id, s, &self.events).ok());
                let c = &mut self.connections[k];
                let s = self.sockets.get_mut::<tcp::Socket>(c.socket);
                // Now the guest gets the answer to its SYN: open or refused.
                s.pause_synack(false);
                if host.is_none() {
                    s.abort();
                }
                c.host = host;
            }
            Event::Accepted(stream, port) => self.accepted(stream, port),
            Event::Data(id, data) => {
                if let Some(h) = self.host(id) {
                    h.data = data;
                }
            }
            Event::End(id) => {
                if let Some(h) = self.host(id) {
                    h.ended = true;
                }
            }
            Event::Failed(id) => {
                if let Some(k) = self.find(id) {
                    let socket = self.connections[k].socket;
                    self.sockets.get_mut::<tcp::Socket>(socket).abort();
                }
            }
            Event::Taken | Event::Stop => {}
        }
    }

    fn find(&self, id: u64) -> Option<usize> {
        self.connections.iter().position(|c| c.id == id)
    }

    fn host(&mut self, id: u64) -> Option<&mut Host> {
        let k = self.find(id)?;
        self.connections[k].host.as_mut()
    }

    /// A datagram of the guest. `None` if the NAT cannot send it on.
    fn datagram(&mut self, mut d: Vec<u8>) -> Option<()> {
        let ip = Ipv4Packet::new_checked(&d[..]).ok()?;
        let (from, dest) = (ip.src_addr(), ip.dst_addr());
        let key = |guest, host| Key {
            guest: SocketAddrV4::new(from, guest),
            host: SocketAddrV4::new(dest, host),
        };
        if ip.more_frags() || ip.frag_offset() != 0 || !ip.verify_checksum() {
            return None;
        }
        // An interface can move whole words only.
        let total = usize::from(ip.total_len());
        match ip.next_header() {
            IpProtocol::Tcp => {
                let t = TcpPacket::new_checked(ip.payload()).ok()?;
                if t.syn() && !t.ack() {
                    self.dial(key(t.src_port(), t.dst_port()))?;
                }
            }
            IpProtocol::Udp => {
                let u = UdpPacket::new_checked(ip.payload()).ok()?;
                if !u.verify_checksum(&IpAddress::Ipv4(from), &IpAddress::Ipv4(dest)) {
                    return None;
                }
                return self.udp(key(u.src_port(), u.dst_port()), u.payload());
            }
            // The gateway answers an echo request. For another host, no answer
            // is better than a wrong one.
            IpProtocol::Icmp if dest == self.network.gateway => {}
            _ => return None,
        }
        d.truncate(total);
        self.device.rx.push_back(d);
        Some(())
    }

    /// The guest starts a connection: dial the host, and let the guest wait.
    fn dial(&mut self, key: Key) -> Option<()> {
        // The SYN again, while the host dials.
        if self.connections.iter().any(|c| c.key == Some(key)) {
            return Some(());
        }
        if self.connections.len() >= FLOWS {
            return None;
        }
        let mut s = Stack::socket();
        s.listen(IpEndpoint::from(key.host)).ok()?;
        s.pause_synack(true);
        let id = self.add(s, Some(key), None);
        let (to, tx) = (self.target(key.host), self.events.clone());
        std::thread::spawn(move || {
            let s = TcpStream::connect_timeout(&to, DIAL_TIME);
            let _ = tx.send(Event::Dialed(id, s.ok()));
        });
        Some(())
    }

    /// The host has a connection for the port `port` of the guest.
    fn accepted(&mut self, stream: TcpStream, port: u16) {
        if self.connections.len() >= FLOWS {
            return;
        }
        let id = self.next;
        let Ok(host) = Host::new(id, stream, &self.events) else {
            return;
        };
        let mut s = Stack::socket();
        let guest = IpEndpoint::new(IpAddress::Ipv4(self.network.ip), port);
        let used = |p: u16| {
            self.connections.iter().any(|c| {
                let s = self.sockets.get::<tcp::Socket>(c.socket);
                s.local_endpoint().is_some_and(|e| e.port == p)
            })
        };
        let first = 0xc000 + (id % 0x4000) as u16;
        let Some(from) = (first..=u16::MAX).chain(0xc000..first).find(|&p| !used(p)) else {
            return;
        };
        let from = IpEndpoint::new(IpAddress::Ipv4(self.network.gateway), from);
        if s.connect(self.iface.context(), guest, from).is_ok() {
            self.add(s, None, Some(host));
        }
    }

    fn add(&mut self, s: tcp::Socket<'static>, key: Option<Key>, host: Option<Host>) -> u64 {
        let id = self.next;
        self.next += 1;
        let socket = self.sockets.add(s);
        self.connections.push(Connection {
            id,
            socket,
            key,
            host,
        });
        self.counts
            .connections
            .store(self.connections.len(), Ordering::SeqCst);
        id
    }

    /// Move the bytes of the connections. True if some moved.
    fn move_bytes(&mut self) -> bool {
        let mut moved = false;
        for c in &mut self.connections {
            let Some(h) = &mut c.host else { continue };
            let s = self.sockets.get_mut::<tcp::Socket>(c.socket);
            // To the host.
            while s.can_recv() && h.pending.load(Ordering::SeqCst) < PENDING {
                let Ok(b) = s.recv(|b| (b.len(), b.to_vec())) else {
                    break;
                };
                h.pending.fetch_add(b.len(), Ordering::SeqCst);
                if let Some(out) = &h.out {
                    let _ = out.send(b);
                }
                moved = true;
            }
            let opens = matches!(
                s.state(),
                tcp::State::Listen | tcp::State::SynSent | tcp::State::SynReceived
            );
            if !opens && !s.may_recv() {
                h.out = None;
            }
            // To the guest.
            if !h.data.is_empty() && s.can_send() {
                let n = s.send_slice(&h.data).unwrap_or(0);
                h.data.drain(..n);
                if h.data.is_empty() {
                    let _ = h.credit.send(());
                }
                moved |= n != 0;
            }
            if h.ended && h.data.is_empty() && s.may_send() {
                s.close();
                moved = true;
            }
        }
        moved
    }

    /// Forget the connections that ended on the side of the guest.
    fn remove_closed(&mut self) {
        let sockets = &mut self.sockets;
        self.connections.retain(|c| {
            let open = sockets.get::<tcp::Socket>(c.socket).state() != tcp::State::Closed;
            if !open {
                sockets.remove(c.socket);
                if let Some(h) = &c.host {
                    // After a normal end, the thread can still write. If it has
                    // nothing left, or if the guest broke the connection, all ends.
                    if h.out.is_some() || h.pending.load(Ordering::SeqCst) == 0 {
                        let _ = h.stream.shutdown(Shutdown::Both);
                    }
                }
            }
            open
        });
        self.counts
            .connections
            .store(self.connections.len(), Ordering::SeqCst);
    }

    /// The data of a UDP datagram of the guest: send it from the socket of its flow.
    fn udp(&mut self, key: Key, data: &[u8]) -> Option<()> {
        self.udp.retain(|_, f| !f.ended.load(Ordering::SeqCst));
        if !self.udp.contains_key(&key) {
            if self.udp.len() >= FLOWS {
                return None;
            }
            let to = self.target(key.host);
            let any = if to.ip().is_loopback() {
                Ipv4Addr::LOCALHOST
            } else {
                Ipv4Addr::UNSPECIFIED
            };
            let socket = UdpSocket::bind((any, 0)).ok()?;
            socket.connect(to).ok()?;
            socket.set_read_timeout(Some(UDP_TIME)).ok()?;
            let r = socket.try_clone().ok()?;
            let ended = Arc::new(AtomicBool::new(false));
            let room = self.network.mtu - UDP_HEADERS;
            let (flag, give, counts) = (ended.clone(), self.give.clone(), self.counts.clone());
            std::thread::spawn(move || {
                let mut b = vec![0; room + 1];
                loop {
                    match r.recv(&mut b) {
                        // The guest cannot take a longer datagram.
                        Ok(n) if n == b.len() => {}
                        Ok(n) => {
                            let d = udp_datagram(key.host, key.guest, &b[..n]);
                            counts.to_guest.fetch_add(1, Ordering::SeqCst);
                            if !give(d) {
                                break;
                            }
                        }
                        // No program has the port: the same flow can try again.
                        Err(e) if e.kind() == ErrorKind::ConnectionRefused => {}
                        Err(_) => break,
                    }
                }
                flag.store(true, Ordering::SeqCst);
            });
            self.udp.insert(key, Udp { socket, ended });
        }
        let _ = self.udp.get(&key)?.socket.send(data);
        Some(())
    }
}

/// A UDP datagram with its IP header.
fn udp_datagram(from: SocketAddrV4, to: SocketAddrV4, data: &[u8]) -> Vec<u8> {
    let checksums = ChecksumCapabilities::default();
    let mut d = vec![0; UDP_HEADERS + data.len()];
    let ip = Ipv4Repr {
        src_addr: *from.ip(),
        dst_addr: *to.ip(),
        next_header: IpProtocol::Udp,
        payload_len: UDP_HEADERS - 20 + data.len(),
        hop_limit: 64,
    };
    let mut p = Ipv4Packet::new_unchecked(&mut d);
    ip.emit(&mut p, &checksums);
    let udp = UdpRepr {
        src_port: from.port(),
        dst_port: to.port(),
    };
    udp.emit(
        &mut UdpPacket::new_unchecked(p.payload_mut()),
        &IpAddress::Ipv4(*from.ip()),
        &IpAddress::Ipv4(*to.ip()),
        data.len(),
        |b| b.copy_from_slice(data),
        &checksums,
    );
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUEST: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 100);
    const CHAOS: Ipv4Addr = Ipv4Addr::new(128, 31, 254, 2);
    const GATEWAY: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 2);

    fn open(forwards: &[(String, u16)]) -> (Nat, Receiver<Vec<u8>>) {
        let (tx, rx) = channel();
        let network = Network {
            name: "test",
            ip: GUEST,
            prefix: 24,
            gateway: GATEWAY,
            mtu: 1004,
        };
        let give = move |d| tx.send(d).is_ok();
        (Nat::open(network, forwards, give).unwrap(), rx)
    }

    fn answer(rx: &Receiver<Vec<u8>>) -> Vec<u8> {
        rx.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    /// The Internet checksum (RFC 1071).
    fn sum(parts: &[&[u8]]) -> [u8; 2] {
        let words = parts.iter().flat_map(|p| p.chunks(2));
        let mut s: u32 = words
            .map(|w| u32::from(w[0]) << 8 | u32::from(*w.get(1).unwrap_or(&0)))
            .sum();
        while s >> 16 != 0 {
            s = (s & 0xffff) + (s >> 16);
        }
        (!(s as u16)).to_be_bytes()
    }

    /// An IP datagram by RFC 791, and the checksum of its data at `at`.
    fn ip(from: Ipv4Addr, to: Ipv4Addr, protocol: u8, data: &[u8], at: usize) -> Vec<u8> {
        let mut data = data.to_vec();
        let len = (data.len() as u16).to_be_bytes();
        let ends = [from.octets(), to.octets()].concat();
        let pseudo = [&ends[..], &[0, protocol], &len].concat();
        let c = sum(&[if protocol == 1 { &[] } else { &pseudo[..] }, &data]);
        data[at..at + 2].copy_from_slice(&c);
        let total = (20 + data.len() as u16).to_be_bytes();
        let mut h = [
            &[0x45, 0],
            &total[..],
            &[0, 1, 0, 0, 60, protocol, 0, 0],
            &ends,
        ]
        .concat();
        let c = sum(&[&h]);
        h[10..12].copy_from_slice(&c);
        [h, data].concat()
    }

    fn syn(from: u16, to: u16) -> Vec<u8> {
        let ports = [from.to_be_bytes(), to.to_be_bytes()].concat();
        let t = [
            &ports[..],
            &[0, 0, 0, 7, 0, 0, 0, 0, 0x50, 2, 4, 0, 0, 0, 0, 0],
        ]
        .concat();
        ip(GUEST, GATEWAY, 6, &t, 16)
    }

    // RFC 793: a SYN to a port with a program gets SYN and ACK; without a program,
    // it gets RST. The gateway is the loopback address of the host. A second SYN
    // during the dial makes no second connection.
    #[test]
    fn a_connection_of_the_guest() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (nat, rx) = open(&[]);
        nat.send(syn(1025, port));
        nat.send(syn(1025, port));
        let d = answer(&rx);
        assert_eq!(d[12..20], [GATEWAY.octets(), GUEST.octets()].concat());
        assert_eq!(d[20..24], [port.to_be_bytes(), [4, 1]].concat());
        assert_eq!((d[33], &d[28..32]), (0x12, &[0, 0, 0, 8][..]), "SYN, ACK 8");
        l.accept().unwrap();
        l.set_nonblocking(true).unwrap();
        assert!(l.accept().is_err(), "one connection");
        drop(l);
        nat.send(syn(1026, port));
        let d = std::iter::repeat_with(|| answer(&rx))
            .find(|d| d[22..24] == [4, 2])
            .unwrap();
        assert_eq!(d[33] & 0x17, 0x14, "RST and ACK");
    }

    // A connection to a listener of the host sends a SYN to the port of the guest.
    #[test]
    fn a_connection_to_guest() {
        let (nat, rx) = open(&[("127.0.0.1:0".into(), 23)]);
        let _s = TcpStream::connect(nat.forwards[0].0).unwrap();
        let d = answer(&rx);
        assert_eq!(d[12..20], [GATEWAY.octets(), GUEST.octets()].concat());
        assert_eq!((d[33], &d[22..24]), (2, &[0, 23][..]));
        // The option of RFC 793 with the longest segment: 1004 bytes less two headers.
        assert_eq!(d[40..44], [2, 4, 3, 196]);
        assert_eq!(nat.counts.connections.load(Ordering::SeqCst), 1);
    }

    // The answer goes to the address that the guest used. IDs of RFC 768 and RFC 792.
    #[test]
    fn udp_and_icmp() {
        let host = UdpSocket::bind("127.0.0.1:0").unwrap();
        host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let port = host.local_addr().unwrap().port();
        let (nat, rx) = open(&[]);
        let ports = [[4, 5], port.to_be_bytes(), [0, 11], [0, 0]].concat();
        nat.send(ip(CHAOS, GATEWAY, 17, &[&ports[..], b"abc"].concat(), 6));
        let mut b = [0; 100];
        let (n, from) = host.recv_from(&mut b).unwrap();
        assert_eq!(&b[..n], b"abc");
        // The guest cannot take the first one.
        host.send_to(&[0; 1004 - 27], from).unwrap();
        host.send_to(&[1; 1004 - 28], from).unwrap();
        let d = answer(&rx);
        assert_eq!((d.len(), d[1003]), (1004, 1));
        host.send_to(b"defg", from).unwrap();
        let ports = [port.to_be_bytes(), [4, 5], [0, 12], [0, 0]].concat();
        let want = ip(GATEWAY, CHAOS, 17, &[&ports[..], b"defg"].concat(), 6);
        let d = answer(&rx);
        assert_eq!(d[12..], want[12..]);
        assert_eq!(sum(&[&d[..20]]), [0, 0]);
        // An echo request to another host has no answer.
        let echo = [8, 0, 0, 0, 1, 2, 3, 4, 5, 6];
        nat.send(ip(GUEST, Ipv4Addr::new(192, 0, 2, 1), 1, &echo, 2));
        nat.send(ip(GUEST, GATEWAY, 1, &echo, 2));
        let d = answer(&rx);
        assert_eq!(d[12..16], GATEWAY.octets());
        assert_eq!((d[20], &d[24..]), (0, &echo[4..]));
        assert_eq!(nat.counts.refused.load(Ordering::SeqCst), 1);
    }
}
