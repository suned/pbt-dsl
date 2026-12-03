//! Host-side network handling for a SUT VM (ADR 0007, 0021).
//!
//! The VM driver delivers the guest's Ethernet frames as datagrams on a Unix socket. This crate records
//! every outbound connection attempt the guest makes, and acts as the guest's gateway at 10.0.2.2 with a
//! user-space TCP/IP stack (smoltcp):
//!
//! - it answers every name the guest looks up (DNS on port 53) with an address of its own, so that
//!   connections are recorded by the name the guest looked up;
//! - it accepts connections to the endpoints it is given: for one with a protocol it reads one request
//!   and answers it, both through the protocol's adapter (ADR 0026), and for any other it reads until the
//!   guest closes its side;
//! - it forwards connections to an endpoint with a host address to that address, byte for byte: an imitated
//!   dependency listening on the host (ADR 0038), or another service, reached through the host (ADR 0041).
//!   They are not effects, so they are not logged;
//! - it answers connections to mocks, by address, with a fixed reply (the virtualization tests' mocks).
//!
//! Connections anywhere else are refused.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant as StdInstant};

pub use pbt_runner::{Received, Server};
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{self, Device, DeviceCapabilities, Medium};
use smoltcp::socket::{tcp, udp};
use smoltcp::time::Instant;
use smoltcp::wire::{
    EthernetAddress, EthernetFrame, EthernetProtocol, HardwareAddress, IpAddress, IpCidr,
    IpListenEndpoint, IpProtocol, Ipv4Packet, TcpPacket, UdpPacket,
};

/// The host's address on the guest network, the guest's default gateway and its name server.
pub const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);

/// The gateway's MAC address.
const GATEWAY_MAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x02];

/// The port the gateway answers name lookups on.
const DNS_PORT: u16 = 53;

/// The addresses handed out for names: the benchmarking range 198.18.0.0/15 (RFC 2544), which no real host
/// has.
const NAME_ADDRESSES: Ipv4Addr = Ipv4Addr::new(198, 18, 0, 0);
const NAME_ADDRESS_COUNT: u32 = 1 << 17;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Protocol {
    Tcp,
    Udp,
}

/// One outbound connection attempt (a TCP SYN) or datagram (UDP) from the guest. Name lookups are not
/// included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Outbound {
    pub protocol: Protocol,
    pub destination: SocketAddrV4,
}

/// A mocked TCP endpoint: it reads the request until the guest closes its side, then sends `reply` and
/// closes.
#[derive(Debug, Clone)]
pub struct Mock {
    pub endpoint: SocketAddrV4,
    pub reply: Vec<u8>,
}

/// A destination whose connections are accepted (ADR 0021): a host name or an IPv4 address, and a port.
#[derive(Clone)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    /// How the guest's requests to it are read and answered, when it speaks a protocol the framework
    /// reads: one request, and its answer. Without one, what the guest sends is read until it closes.
    pub server: Option<Arc<dyn Server>>,
    /// Where on the host its connections are forwarded to, for an imitated dependency (ADR 0038) or another
    /// service (ADR 0041), in place of `server`.
    pub forward: Option<SocketAddr>,
    /// Whether it is another service, whose answers a step waits for (ADR 0041).
    pub service: bool,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("server", &self.server.is_some())
            .field("forward", &self.forward)
            .field("service", &self.service)
            .finish()
    }
}

/// One outbound TCP connection, and what was read on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// `<host>:<port>`, with the name the guest looked up, or the address when it looked up none.
    pub destination: String,
    pub received: Received,
    /// When the guest opened it: when its SYN arrived (ADR 0030).
    pub opened: StdInstant,
    /// When `received` became final: when the request was read in full, the guest closed its side, or, for
    /// a refused connection, when it was opened. `None` while it is still being read.
    pub complete: Option<StdInstant>,
}

/// A connection the gateway accepted and holds open without answering (ADR 0067): what a restored guest
/// still waits on, and what the network that takes it over needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub guest_mac: [u8; 6],
    pub guest: SocketAddrV4,
    pub destination: SocketAddrV4,
    /// The host the guest looked up for the destination.
    pub host: String,
    /// The window scale the guest offered in its SYN, which applies to the windows it advertises: the
    /// gateway accepts every one offered.
    pub window_shift: Option<u8>,
    /// What the guest sent on it.
    pub request: Vec<u8>,
}

impl Held {
    /// One line: the guest's MAC address, its address, the destination, the host, the window scale (`-` for
    /// none), and the request in hex.
    pub fn to_line(&self) -> String {
        let hex = |bytes: &[u8], sep: &str| {
            bytes
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(sep)
        };
        format!(
            "{} {} {} {} {} {}",
            hex(&self.guest_mac, ":"),
            self.guest,
            self.destination,
            self.host,
            self.window_shift.map_or("-".to_string(), |s| s.to_string()),
            hex(&self.request, "")
        )
    }

    pub fn from_line(line: &str) -> Option<Held> {
        let mut parts = line.split(' ');
        let mac: Vec<u8> = parts
            .next()?
            .split(':')
            .map(|b| u8::from_str_radix(b, 16).ok())
            .collect::<Option<_>>()?;
        let guest = parts.next()?.parse().ok()?;
        let destination = parts.next()?.parse().ok()?;
        let host = parts.next()?.to_string();
        let window_shift = match parts.next()? {
            "-" => None,
            shift => Some(shift.parse().ok()?),
        };
        let hex = parts.next().unwrap_or("");
        let request = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
            .collect::<Option<_>>()?;
        Some(Held {
            guest_mac: mac.try_into().ok()?,
            guest,
            destination,
            host,
            window_shift,
            request,
        })
    }
}

/// The network of one VM. Dropping it stops the network thread.
pub struct Network {
    log: Arc<Mutex<Log>>,
    /// Connections of an earlier network to take over (`Network::adopt`).
    adopt: Arc<Mutex<Vec<Held>>>,
    /// Endpoints to serve from now on (`Network::retarget`).
    retarget: Arc<Mutex<Option<Vec<Endpoint>>>>,
    stop: Arc<AtomicBool>,
    /// Set to close every forwarded connection, and every one forwarded after.
    close: Arc<AtomicBool>,
    /// Wakes the network thread, which otherwise waits for frames and host connections.
    waker: UnixDatagram,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Log {
    outbound: Vec<Outbound>,
    connections: Vec<Connection>,
    /// The connections to other services whose last bytes were the guest's: requests not yet answered.
    awaiting: usize,
    /// When bytes last passed on a connection to another service.
    service_traffic: Option<StdInstant>,
    /// How many forwarded connections are open.
    forwarded: usize,
    /// The connections accepted and not answered that are open, and when bytes were last read on any.
    held: Vec<Held>,
    held_read: Option<StdInstant>,
}

impl Network {
    /// Binds the framework's frame socket at `path` and serves it on a thread. The VM driver connects to it
    /// from `<path>.vmm`.
    pub fn start(path: &Path, mocks: Vec<Mock>, endpoints: Vec<Endpoint>) -> io::Result<Network> {
        let _ = std::fs::remove_file(path);
        let socket = UnixDatagram::bind(path)?;
        socket.set_nonblocking(true)?;
        let (waker, woken) = UnixDatagram::pair()?;
        woken.set_nonblocking(true)?;
        waker.set_nonblocking(true)?;
        let peer = PathBuf::from(format!("{}.vmm", path.display()));
        let log = Arc::new(Mutex::new(Log::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let close = Arc::new(AtomicBool::new(false));
        let adopt = Arc::new(Mutex::new(Vec::new()));
        let retarget = Arc::new(Mutex::new(None));
        let thread = {
            let shared = Shared {
                log: log.clone(),
                stop: stop.clone(),
                close: close.clone(),
                adopt: adopt.clone(),
                retarget: retarget.clone(),
                woken,
            };
            thread::spawn(move || run(socket, peer, mocks, endpoints, shared))
        };
        Ok(Network {
            log,
            adopt,
            retarget,
            stop,
            close,
            waker,
            thread: Some(thread),
        })
    }

    /// Wakes the network thread, to act on what was just asked of it.
    fn wake(&self) {
        let _ = self.waker.send(&[0]);
    }

    /// Closes every forwarded connection from the host's side, as a server or a load balancer closes an
    /// idle one, and every one forwarded from now on; waits until the guest has closed them too, or
    /// `timeout` has passed. Whether none is left open. Before a VM is saved, so that no connection is open
    /// in the saved state whose other end belongs to this run (ADR 0045).
    pub fn close_forwarded(&self, timeout: Duration) -> bool {
        self.close.store(true, Ordering::SeqCst);
        self.wake();
        let start = StdInstant::now();
        loop {
            if self.log.lock().expect("network log").forwarded == 0 {
                return true;
            }
            if start.elapsed() > timeout {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// The connections the gateway accepted and holds open without answering: those to an endpoint with
    /// neither a server nor a forward.
    pub fn held(&self) -> Vec<Held> {
        self.log.lock().expect("network log").held.clone()
    }

    /// Waits until nothing has been read on a held connection for `quiet`, so that a request the guest
    /// was writing is complete, or until `timeout` has passed. Whether it was quiet.
    pub fn wait_held_quiet(&self, quiet: Duration, timeout: Duration) -> bool {
        let start = StdInstant::now();
        loop {
            let read = self.log.lock().expect("network log").held_read;
            if read.is_none_or(|t| t.elapsed() >= quiet) {
                return true;
            }
            if start.elapsed() > timeout {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Serves `endpoints` in place of those it was started with, for connections opened from now on and
    /// connections taken over after this call: a VM restored before its test case's dependencies were
    /// listening, and resumed once they are.
    pub fn retarget(&self, endpoints: Vec<Endpoint>) {
        *self.retarget.lock().expect("retarget") = Some(endpoints);
        self.wake();
    }

    /// Takes over connections a guest opened on another network, such as the one of the VM it was restored
    /// from, and answers what it sent on them (ADR 0067): each is forwarded to this network's endpoint for
    /// its host, with what the guest sent before, as if it had been opened here. A SYN on an established
    /// connection makes the guest acknowledge it (RFC 5961), which gives the sequence numbers to go on with.
    pub fn adopt(&self, held: Vec<Held>) {
        self.adopt.lock().expect("adopt").extend(held);
        self.wake();
    }

    /// The outbound connection attempts so far, in order, each recorded once.
    pub fn outbound(&self) -> Vec<Outbound> {
        self.log.lock().expect("network log").outbound.clone()
    }

    /// The outbound TCP connections so far, in order, with what has been read on each.
    pub fn connections(&self) -> Vec<Connection> {
        self.log.lock().expect("network log").connections.clone()
    }

    /// The traffic to other services (ADR 0041): how many connections wait for an answer, and when bytes
    /// last passed on any of them.
    pub fn service_traffic(&self) -> (usize, Option<StdInstant>) {
        let log = self.log.lock().expect("network log");
        (log.awaiting, log.service_traffic)
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Frames to and from the VM driver's socket, as a smoltcp device.
struct Frames {
    socket: UnixDatagram,
    peer: PathBuf,
    received: VecDeque<Vec<u8>>,
}

impl Device for Frames {
    type RxToken<'a> = RxToken;
    type TxToken<'a> = TxToken<'a>;

    fn receive(&mut self, _: Instant) -> Option<(RxToken, TxToken<'_>)> {
        let frame = self.received.pop_front()?;
        Some((RxToken(frame), TxToken(self)))
    }

    fn transmit(&mut self, _: Instant) -> Option<TxToken<'_>> {
        Some(TxToken(self))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = 1514;
        caps
    }
}

struct RxToken(Vec<u8>);

impl phy::RxToken for RxToken {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

struct TxToken<'a>(&'a mut Frames);

impl phy::TxToken for TxToken<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut frame = vec![0; len];
        let result = f(&mut frame);
        // The driver may not be connected yet, or may be gone; a lost frame is like a lost packet.
        let _ = self.0.socket.send_to(&frame, &self.0.peer);
        result
    }
}

/// How a connection the gateway accepted is served.
enum Serve {
    /// Read until the guest closes its side, then send the reply and close.
    Mock(Vec<u8>),
    /// Read one request, then answer it and close, as the server says.
    Request(Arc<dyn Server>),
    /// Read until the guest closes its side, then close.
    Bytes,
    /// Pass bytes both ways between the guest and a connection on the host, until both have closed.
    Forward(Forwarded),
}

/// A connection forwarded to the host, with what is still to be passed on each way.
struct Forwarded {
    stream: TcpStream,
    to_host: Vec<u8>,
    to_guest: Vec<u8>,
    host_closed: bool,
    guest_closed: bool,
    /// Whether it goes to another service (ADR 0041).
    service: bool,
    /// Whether the last bytes read were the guest's, so that it waits for an answer.
    awaiting: bool,
    /// Whether bytes were read from either side in the last `pump`.
    moved: bool,
    /// When it was opened, and when the guest's first bytes were passed to the host, for `PBT_TIMINGS`.
    opened: StdInstant,
    sent: Option<StdInstant>,
}

impl Forwarded {
    /// Passes on what each side has sent; whether both sides are done.
    fn pump(&mut self, socket: &mut tcp::Socket) -> bool {
        self.moved = false;
        while socket.can_recv() {
            let _ = socket.recv(|data| {
                self.to_host.extend_from_slice(data);
                if !data.is_empty() {
                    self.awaiting = true;
                    self.moved = true;
                }
                (data.len(), ())
            });
        }
        if !self.to_host.is_empty() {
            match self.stream.write(&self.to_host) {
                Ok(n) => {
                    self.to_host.drain(..n);
                    self.sent.get_or_insert_with(StdInstant::now);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => self.host_closed = true,
            }
        }
        if !self.guest_closed && socket.state() == tcp::State::CloseWait && self.to_host.is_empty()
        {
            self.guest_closed = true;
            let _ = self.stream.shutdown(std::net::Shutdown::Write);
        }
        let mut buf = [0; 16384];
        while !self.host_closed && self.to_guest.len() < FORWARD_BUFFER {
            match self.stream.read(&mut buf) {
                Ok(0) => self.host_closed = true,
                Ok(n) => {
                    if let Some(sent) = self.sent.take() {
                        pbt_runtime::timing::record("net.forwarded: host answers", sent.elapsed());
                    }
                    self.to_guest.extend_from_slice(&buf[..n]);
                    self.awaiting = false;
                    self.moved = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => self.host_closed = true,
            }
        }
        if !self.to_guest.is_empty()
            && socket.can_send()
            && let Ok(n) = socket.send_slice(&self.to_guest)
        {
            self.to_guest.drain(..n);
        }
        if self.host_closed && self.to_guest.is_empty() {
            socket.close();
        }
        self.host_closed && self.to_guest.is_empty() && !socket.is_active()
    }
}

/// A connection the gateway accepted, from listen to close.
struct Accepted {
    serve: Serve,
    /// The guest's side of it.
    guest: Option<Held>,
    destination: SocketAddrV4,
    /// The connection's entry in the log.
    entry: usize,
    read: Vec<u8>,
    /// When bytes were last read on it.
    last_read: Option<StdInstant>,
    done: bool,
}

/// The names the guest has looked up, and the address each was given.
#[derive(Default)]
struct Names {
    by_address: HashMap<Ipv4Addr, String>,
    by_name: HashMap<String, Ipv4Addr>,
}

impl Names {
    /// The name's address, the same in every network whatever else is looked up, unless two names meet:
    /// a guest saved after it looked up a name, and restored into a new network, may still connect to the
    /// address it was given (ADR 0045).
    fn address(&mut self, name: &str) -> Ipv4Addr {
        if let Some(&a) = self.by_name.get(name) {
            return a;
        }
        // FNV-1a, which is stable across runs and platforms; the network and broadcast addresses of the
        // range are skipped.
        let hash = name.bytes().fold(0x811c_9dc5u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
        let mut offset = hash % NAME_ADDRESS_COUNT;
        let a = loop {
            if offset != 0 && offset != NAME_ADDRESS_COUNT - 1 {
                let a = Ipv4Addr::from(u32::from(NAME_ADDRESSES) + offset);
                if !self.by_address.contains_key(&a) {
                    break a;
                }
            }
            offset = (offset + 1) % NAME_ADDRESS_COUNT;
        };
        self.by_name.insert(name.to_string(), a);
        self.by_address.insert(a, name.to_string());
        a
    }

    /// The host as the guest named it: the name it looked up for this address, or the address.
    fn host(&self, address: Ipv4Addr) -> String {
        self.by_address
            .get(&address)
            .cloned()
            .unwrap_or_else(|| address.to_string())
    }
}

/// What the network thread shares with its `Network`.
struct Shared {
    log: Arc<Mutex<Log>>,
    stop: Arc<AtomicBool>,
    close: Arc<AtomicBool>,
    adopt: Arc<Mutex<Vec<Held>>>,
    retarget: Arc<Mutex<Option<Vec<Endpoint>>>>,
    /// Readable when the thread is woken (`Network::wake`).
    woken: UnixDatagram,
}

fn run(
    socket: UnixDatagram,
    peer: PathBuf,
    mocks: Vec<Mock>,
    mut endpoints: Vec<Endpoint>,
    shared: Shared,
) {
    let Shared {
        log,
        stop,
        close,
        adopt,
        retarget,
        woken,
    } = shared;
    let mut device = Frames {
        socket,
        peer,
        received: VecDeque::new(),
    };
    let start = StdInstant::now();
    let now = || Instant::from_micros(start.elapsed().as_micros() as i64);

    let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress(GATEWAY_MAC)));
    config.random_seed = 0x5eed;
    let mut iface = Interface::new(config, &mut device, now());
    iface.update_ip_addrs(|addrs| {
        addrs
            .push(IpCidr::new(IpAddress::Ipv4(GATEWAY), 24))
            .expect("one address");
    });
    // With AnyIP and a default route through our own address, the stack accepts packets for any
    // destination, so that the gateway can stand in for any host.
    iface.set_any_ip(true);
    iface
        .routes_mut()
        .add_default_ipv4_route(GATEWAY)
        .expect("one route");

    let mocks: HashMap<SocketAddrV4, Vec<u8>> =
        mocks.into_iter().map(|m| (m.endpoint, m.reply)).collect();
    let mut names = Names::default();
    let mut sockets = SocketSet::new(Vec::new());
    let dns = sockets.add(udp::Socket::new(
        udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 16], vec![0; 8192]),
        udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 16], vec![0; 8192]),
    ));
    sockets
        .get_mut::<udp::Socket>(dns)
        .bind((IpAddress::Ipv4(GATEWAY), DNS_PORT))
        .expect("bind the name server");
    // The socket listening for the next connection to each destination.
    let mut listening: HashMap<SocketAddrV4, SocketHandle> = HashMap::new();
    let mut accepted: HashMap<SocketHandle, Accepted> = HashMap::new();
    let mut seen: HashSet<(u16, Outbound)> = HashSet::new();
    let mut buf = vec![0; 65536];
    // Connections of an earlier network taken over (ADR 0067).
    let mut adopted: Vec<Adopted> = Vec::new();

    while !stop.load(Ordering::SeqCst) {
        wait_ready(
            &device,
            &woken,
            &accepted,
            &adopted,
            &mut iface,
            &sockets,
            now(),
        );
        if let Some(e) = retarget.lock().expect("retarget").take() {
            endpoints = e;
        }
        adopted.extend(
            std::mem::take(&mut *adopt.lock().expect("adopt"))
                .into_iter()
                .map(Adopted::new),
        );
        for a in &mut adopted {
            a.probe(&device);
        }
        while let Ok(n) = device.socket.recv(&mut buf) {
            let frame = buf[..n].to_vec();
            // A segment of a connection taken over is not the stack's, which would reset it.
            if let Some(a) = adopted.iter_mut().find(|a| a.owns(&frame)) {
                a.receive(&frame, &device, &endpoints);
                continue;
            }
            if let Some((source_port, outbound)) = outbound_of(&frame)
                && outbound.destination != SocketAddrV4::new(GATEWAY, DNS_PORT)
                && seen.insert((source_port, outbound))
            {
                let mut log = log.lock().expect("network log");
                log.outbound.push(outbound);
                if outbound.protocol == Protocol::Tcp {
                    let dest = outbound.destination;
                    let host = names.host(*dest.ip());
                    let opened = StdInstant::now();
                    let serve = if let Some(reply) = mocks.get(&dest) {
                        Some(Serve::Mock(reply.clone()))
                    } else {
                        endpoints
                            .iter()
                            .find(|e| e.host == host && e.port == dest.port())
                            .and_then(|e| match (&e.forward, &e.server) {
                                (Some(to), _) => forward(*to, e.service).map(Serve::Forward),
                                (None, Some(server)) => Some(Serve::Request(server.clone())),
                                (None, None) => Some(Serve::Bytes),
                            })
                    };
                    // A forwarded connection is not an effect of the service's (ADR 0038).
                    let entry = if matches!(serve, Some(Serve::Forward(_))) {
                        usize::MAX
                    } else {
                        log.connections.push(Connection {
                            destination: format!("{host}:{}", dest.port()),
                            received: Received::Refused,
                            opened,
                            complete: serve.is_none().then_some(opened),
                        });
                        log.connections.len() - 1
                    };
                    // Listen just before the SYN reaches the stack, so that the connection finds a
                    // listening socket. Without one, the stack refuses it.
                    if let Some(serve) = serve {
                        let handle = sockets.add(tcp::Socket::new(
                            tcp::SocketBuffer::new(vec![0; 65536]),
                            tcp::SocketBuffer::new(vec![0; 65536]),
                        ));
                        let endpoint = IpListenEndpoint {
                            addr: Some(IpAddress::Ipv4(*dest.ip())),
                            port: dest.port(),
                        };
                        sockets
                            .get_mut::<tcp::Socket>(handle)
                            .listen(endpoint)
                            .expect("listen");
                        if let Some(old) = listening.insert(dest, handle) {
                            // A socket still listening for an earlier SYN to the same destination.
                            accepted.remove(&old);
                            sockets.remove(old);
                        }
                        accepted.insert(
                            handle,
                            Accepted {
                                serve,
                                guest: guest_of(&frame, dest, &host),
                                destination: dest,
                                entry,
                                read: Vec::new(),
                                last_read: None,
                                done: false,
                            },
                        );
                    }
                }
            }
            device.received.push_back(frame);
        }

        iface.poll(now(), &mut device, &mut sockets);

        let socket = sockets.get_mut::<udp::Socket>(dns);
        while let Ok((query, meta)) = socket.recv() {
            if let Some(answer) = answer_lookup(query, &mut names) {
                let _ = socket.send_slice(&answer, meta.endpoint);
            }
        }

        let mut finished = Vec::new();
        let mut awaiting = 0;
        let mut service_moved = false;
        let closing = close.load(Ordering::SeqCst);
        for (&handle, conn) in accepted.iter_mut() {
            let socket = sockets.get_mut::<tcp::Socket>(handle);
            if socket.state() != tcp::State::Listen
                && listening.get(&conn.destination) == Some(&handle)
            {
                listening.remove(&conn.destination);
            }
            if let Serve::Forward(f) = &mut conn.serve {
                if closing && !f.host_closed {
                    let _ = f.stream.shutdown(std::net::Shutdown::Both);
                    f.host_closed = true;
                }
                if socket.state() != tcp::State::Listen && f.pump(socket) {
                    pbt_runtime::timing::record("net.forwarded: connection", f.opened.elapsed());
                    finished.push(handle);
                } else if f.service && f.awaiting && !f.host_closed {
                    awaiting += 1;
                }
                service_moved |= f.service && f.moved;
                continue;
            }
            while socket.can_recv() {
                let _ = socket.recv(|data| {
                    conn.read.extend_from_slice(data);
                    if !data.is_empty() {
                        conn.last_read = Some(StdInstant::now());
                    }
                    (data.len(), ())
                });
            }
            let closed_by_guest = socket.state() == tcp::State::CloseWait;
            if !conn.done {
                let received = match &conn.serve {
                    Serve::Mock(reply) if closed_by_guest => {
                        let _ = socket.send_slice(reply);
                        Some(Received::Bytes(conn.read.clone()))
                    }
                    Serve::Bytes if closed_by_guest => Some(Received::Bytes(conn.read.clone())),
                    Serve::Request(server) => match server.request_end(&conn.read, closed_by_guest)
                    {
                        Some(end) => {
                            let (received, answer) = server.answer(&conn.read[..end]);
                            let _ = socket.send_slice(&answer);
                            Some(received)
                        }
                        None => None,
                    },
                    _ => None,
                };
                if let Some(received) = received {
                    let entry = &mut log.lock().expect("network log").connections[conn.entry];
                    entry.received = received;
                    entry.complete = Some(StdInstant::now());
                    socket.close();
                    conn.done = true;
                }
            }
            // A socket waiting out TIME-WAIT has nothing more to do for the guest.
            if conn.done && matches!(socket.state(), tcp::State::Closed | tcp::State::TimeWait) {
                finished.push(handle);
            }
        }
        for handle in finished {
            accepted.remove(&handle);
            sockets.remove(handle);
        }
        {
            let mut log = log.lock().expect("network log");
            log.awaiting = awaiting;
            log.forwarded = accepted
                .values()
                .filter(|c| matches!(c.serve, Serve::Forward(_)))
                .count();
            let held: Vec<&Accepted> = accepted
                .iter()
                .filter(|&(&handle, c)| {
                    matches!(c.serve, Serve::Bytes)
                        && !c.done
                        && sockets.get::<tcp::Socket>(handle).state() == tcp::State::Established
                })
                .map(|(_, c)| c)
                .collect();
            log.held_read = held.iter().filter_map(|c| c.last_read).max();
            log.held = held
                .iter()
                .filter_map(|c| {
                    let mut held = c.guest.clone()?;
                    held.request = c.read.clone();
                    Some(held)
                })
                .collect();
            if service_moved {
                log.service_traffic = Some(StdInstant::now());
            }
        }
        for a in &mut adopted {
            a.pump(&device);
        }
        adopted.retain(|a| !a.done);
        iface.poll(now(), &mut device, &mut sockets);
    }
}

/// Waits until there is something to do: a frame from the guest, bytes from the host on a connection the
/// gateway passes on (or room to write what waits for it), a wake-up, or the stack's next timer. Nothing is
/// polled, so that what arrives is passed on at once.
fn wait_ready(
    device: &Frames,
    woken: &UnixDatagram,
    accepted: &HashMap<SocketHandle, Accepted>,
    adopted: &[Adopted],
    iface: &mut Interface,
    sockets: &SocketSet,
    now: Instant,
) {
    use std::os::fd::AsRawFd;
    let ready = |fd: i32, events: i16| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let mut fds = vec![
        ready(device.socket.as_raw_fd(), libc::POLLIN),
        ready(woken.as_raw_fd(), libc::POLLIN),
    ];
    let mut host = |stream: &TcpStream, reading: bool, writing: bool| {
        let events =
            if reading { libc::POLLIN } else { 0 } | if writing { libc::POLLOUT } else { 0 };
        if events != 0 {
            fds.push(ready(stream.as_raw_fd(), events));
        }
    };
    for conn in accepted.values() {
        if let Serve::Forward(f) = &conn.serve {
            host(
                &f.stream,
                !f.host_closed && f.to_guest.len() < FORWARD_BUFFER,
                !f.to_host.is_empty(),
            );
        }
    }
    for a in adopted {
        if let Some(stream) = &a.stream {
            host(stream, !a.host_closed, !a.to_host.is_empty());
        }
    }
    // At most this long, so that a missed wake-up costs no more.
    let mut timeout = Duration::from_millis(100);
    if let Some(d) = iface.poll_delay(now, sockets) {
        timeout = timeout.min(Duration::from_micros(d.total_micros()));
    }
    if adopted.iter().any(|a| a.stream.is_none() && !a.done) {
        timeout = timeout.min(Duration::from_millis(10));
    }
    for a in adopted.iter().filter(|a| a.waits_for_guest()) {
        timeout = timeout.min(RESEND_AFTER.saturating_sub(a.progress.elapsed()));
    }
    // `poll` counts in milliseconds; rounding up keeps a timer just short of one from spinning.
    let ms = timeout.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32;
    // SAFETY: `fds` is a valid array of `pollfd` of the length given, alive for the call.
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
    let mut drained = [0; 64];
    while woken.recv(&mut drained).is_ok() {}
}

/// How much a forwarded connection reads from the host ahead of what the guest has taken.
const FORWARD_BUFFER: usize = 65536;

/// A connection of an earlier network taken over (ADR 0067), whose TCP this network speaks itself:
/// smoltcp cannot adopt an established connection. It sends no more than the guest's window allows, and
/// sends again from the last byte acknowledged when nothing has been acknowledged for a while.
struct Adopted {
    held: Held,
    /// When the guest was last sent a SYN to acknowledge, until it has.
    probed: Option<StdInstant>,
    /// The connection to the endpoint, once the guest has acknowledged.
    stream: Option<TcpStream>,
    /// The next sequence number to send, and the next expected from the guest.
    ours: u32,
    theirs: u32,
    /// The first sequence number the guest has not acknowledged, and how much it will take from there.
    acked: u32,
    window: u32,
    /// The bytes sent from `acked` on, until they are acknowledged.
    unacked: Vec<u8>,
    /// When the guest last acknowledged something new, or what was unacknowledged was last sent again.
    progress: StdInstant,
    to_host: Vec<u8>,
    to_guest: Vec<u8>,
    host_closed: bool,
    guest_closed: bool,
    fin_sent: bool,
    done: bool,
}

/// How long the guest may leave sent bytes unacknowledged before they are sent again.
const RESEND_AFTER: Duration = Duration::from_millis(200);

/// The most a segment to the guest carries.
const SEGMENT: usize = 1400;

impl Adopted {
    fn new(held: Held) -> Adopted {
        Adopted {
            to_host: held.request.clone(),
            held,
            probed: None,
            stream: None,
            ours: 0,
            theirs: 0,
            acked: 0,
            window: 0,
            unacked: Vec::new(),
            progress: StdInstant::now(),
            to_guest: Vec::new(),
            host_closed: false,
            guest_closed: false,
            fin_sent: false,
            done: false,
        }
    }

    /// Asks the guest to acknowledge the connection, every 10 ms until it has.
    fn probe(&mut self, device: &Frames) {
        if self.stream.is_some() || self.done {
            return;
        }
        if self
            .probed
            .is_some_and(|t| t.elapsed() < Duration::from_millis(10))
        {
            return;
        }
        self.probed = Some(StdInstant::now());
        self.send(device, Flags::Syn, self.ours, &[]);
    }

    /// Whether `frame` is the guest's, on this connection.
    fn owns(&self, frame: &[u8]) -> bool {
        !self.done
            && tcp_of(frame).is_some_and(|(guest, destination, _)| {
                guest == self.held.guest && destination == self.held.destination
            })
    }

    /// Whether something sent waits for the guest's acknowledgement, so that it may need sending again.
    fn waits_for_guest(&self) -> bool {
        self.stream.is_some() && self.acked != self.ours
    }

    fn receive(&mut self, frame: &[u8], device: &Frames, endpoints: &[Endpoint]) {
        let Some((_, _, tcp)) = tcp_of(frame) else {
            return;
        };
        if tcp.rst {
            self.close();
            return;
        }
        if self.stream.is_none() {
            // The acknowledgement of the SYN: where each side is.
            if !tcp.ack || tcp.syn {
                return;
            }
            self.ours = tcp.ack_number;
            self.acked = tcp.ack_number;
            self.theirs = tcp.seq;
            self.window = self.advertised(&tcp);
            // A connection on which the guest sent nothing is reset, as an idle one is (ADR 0045).
            if self.held.request.is_empty() {
                self.send(device, Flags::Rst, self.ours, &[]);
                self.close();
                return;
            }
            let to = endpoints
                .iter()
                .find(|e| e.host == self.held.host && e.port == self.held.destination.port())
                .and_then(|e| e.forward);
            match to.and_then(|to| forward(to, false)) {
                Some(f) => self.stream = Some(f.stream),
                None => {
                    self.send(device, Flags::Rst, self.ours, &[]);
                    self.close();
                }
            }
            return;
        }
        if tcp.ack {
            // How far past `acked` this acknowledges, if it lies within what was sent.
            let newly = tcp.ack_number.wrapping_sub(self.acked);
            if newly > 0 && newly <= self.ours.wrapping_sub(self.acked) {
                let data = (newly as usize).min(self.unacked.len());
                self.unacked.drain(..data);
                self.acked = tcp.ack_number;
                self.progress = StdInstant::now();
            }
            self.window = self.advertised(&tcp);
        }
        let mut acknowledge = false;
        if tcp.seq == self.theirs && !tcp.payload.is_empty() {
            self.to_host.extend_from_slice(&tcp.payload);
            self.theirs = self.theirs.wrapping_add(tcp.payload.len() as u32);
            acknowledge = true;
        } else if !tcp.payload.is_empty() {
            // A segment again, or out of order: say again where the guest is.
            acknowledge = true;
        }
        if tcp.fin
            && !self.guest_closed
            && tcp.seq.wrapping_add(tcp.payload.len() as u32) == self.theirs
        {
            self.theirs = self.theirs.wrapping_add(1);
            self.guest_closed = true;
            acknowledge = true;
        }
        if acknowledge {
            self.send(device, Flags::Ack, self.ours, &[]);
        }
    }

    /// The window `tcp` advertises, in bytes.
    fn advertised(&self, tcp: &Segment) -> u32 {
        u32::from(tcp.window) << self.held.window_shift.unwrap_or(0).min(14)
    }

    /// Passes on what each side has sent, sends again what the guest has not acknowledged in time, and
    /// closes once both sides have closed and the guest has acknowledged everything.
    fn pump(&mut self, device: &Frames) {
        let Some(stream) = &mut self.stream else {
            return;
        };
        if !self.to_host.is_empty() {
            match stream.write(&self.to_host) {
                Ok(n) => {
                    self.to_host.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => self.host_closed = true,
            }
        }
        if self.guest_closed && self.to_host.is_empty() {
            let _ = stream.shutdown(std::net::Shutdown::Write);
        }
        let mut buf = [0; 16384];
        while !self.host_closed && self.to_guest.len() < FORWARD_BUFFER {
            match stream.read(&mut buf) {
                Ok(0) => self.host_closed = true,
                Ok(n) => self.to_guest.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => self.host_closed = true,
            }
        }
        if self.waits_for_guest() && self.progress.elapsed() >= RESEND_AFTER {
            self.resend(device);
        }
        // New bytes, as far as the window allows.
        while !self.to_guest.is_empty() && !self.fin_sent {
            let in_flight = self.ours.wrapping_sub(self.acked) as usize;
            let room = (self.window as usize).saturating_sub(in_flight);
            let n = self.to_guest.len().min(SEGMENT).min(room);
            if n == 0 {
                break;
            }
            let chunk: Vec<u8> = self.to_guest.drain(..n).collect();
            if self.unacked.is_empty() {
                self.progress = StdInstant::now();
            }
            self.send(device, Flags::Psh, self.ours, &chunk);
            self.unacked.extend_from_slice(&chunk);
            self.ours = self.ours.wrapping_add(n as u32);
        }
        if self.host_closed && self.to_guest.is_empty() && !self.fin_sent {
            if self.unacked.is_empty() {
                self.progress = StdInstant::now();
            }
            self.send(device, Flags::Fin, self.ours, &[]);
            self.ours = self.ours.wrapping_add(1);
            self.fin_sent = true;
        }
        if self.fin_sent && self.guest_closed && self.acked == self.ours {
            self.close();
        }
    }

    /// Sends again, from the first byte the guest has not acknowledged, what the window allows, and the FIN
    /// if it was sent and everything before it fits.
    fn resend(&mut self, device: &Frames) {
        let window = (self.window as usize).max(1);
        let mut seq = self.acked;
        let mut at = 0;
        while at < self.unacked.len() && at < window {
            let n = (self.unacked.len() - at).min(SEGMENT).min(window - at);
            let chunk = self.unacked[at..at + n].to_vec();
            self.send(device, Flags::Psh, seq, &chunk);
            seq = seq.wrapping_add(n as u32);
            at += n;
        }
        if self.fin_sent && at == self.unacked.len() {
            self.send(device, Flags::Fin, seq, &[]);
        }
        self.progress = StdInstant::now();
    }

    fn close(&mut self) {
        self.stream = None;
        self.done = true;
    }

    fn send(&self, device: &Frames, flags: Flags, seq: u32, payload: &[u8]) {
        let frame = segment(&self.held, flags, seq, self.theirs, payload);
        let _ = device.socket.send_to(&frame, &device.peer);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flags {
    /// A SYN, for the guest to acknowledge.
    Syn,
    Ack,
    /// Data, acknowledging the guest's.
    Psh,
    Fin,
    Rst,
}

/// A TCP segment, as far as an adopted connection reads it.
struct Segment {
    seq: u32,
    ack_number: u32,
    syn: bool,
    ack: bool,
    fin: bool,
    rst: bool,
    /// The window it advertises, before scaling.
    window: u16,
    payload: Vec<u8>,
}

/// The source, destination and segment of a TCP frame.
fn tcp_of(frame: &[u8]) -> Option<(SocketAddrV4, SocketAddrV4, Segment)> {
    let eth = EthernetFrame::new_checked(frame).ok()?;
    if eth.ethertype() != EthernetProtocol::Ipv4 {
        return None;
    }
    let ip = Ipv4Packet::new_checked(eth.payload()).ok()?;
    if ip.next_header() != IpProtocol::Tcp {
        return None;
    }
    let tcp = TcpPacket::new_checked(ip.payload()).ok()?;
    Some((
        SocketAddrV4::new(ip.src_addr(), tcp.src_port()),
        SocketAddrV4::new(ip.dst_addr(), tcp.dst_port()),
        Segment {
            seq: tcp.seq_number().0 as u32,
            ack_number: tcp.ack_number().0 as u32,
            syn: tcp.syn(),
            ack: tcp.ack(),
            fin: tcp.fin(),
            rst: tcp.rst(),
            window: tcp.window_len(),
            payload: tcp.payload().to_vec(),
        },
    ))
}

/// The guest's side of the connection `frame`, a SYN to `destination`, opens.
fn guest_of(frame: &[u8], destination: SocketAddrV4, host: &str) -> Option<Held> {
    let eth = EthernetFrame::new_checked(frame).ok()?;
    let (guest, _, _) = tcp_of(frame)?;
    let ip = Ipv4Packet::new_checked(eth.payload()).ok()?;
    let tcp = TcpPacket::new_checked(ip.payload()).ok()?;
    let mut options = tcp.options();
    let mut window_shift = None;
    while !options.is_empty() {
        let Ok((rest, option)) = smoltcp::wire::TcpOption::parse(options) else {
            break;
        };
        match option {
            smoltcp::wire::TcpOption::EndOfList => break,
            smoltcp::wire::TcpOption::WindowScale(shift) => window_shift = Some(shift),
            _ => {}
        }
        options = rest;
    }
    Some(Held {
        guest_mac: eth.src_addr().0,
        guest,
        destination,
        host: host.to_string(),
        window_shift,
        request: Vec::new(),
    })
}

/// A segment from `held`'s destination to the guest.
fn segment(held: &Held, flags: Flags, seq: u32, ack: u32, payload: &[u8]) -> Vec<u8> {
    const ETH: usize = 14;
    const IP: usize = 20;
    const TCP: usize = 20;
    let mut frame = vec![0; ETH + IP + TCP + payload.len()];
    let mut eth = EthernetFrame::new_unchecked(&mut frame[..]);
    eth.set_dst_addr(EthernetAddress(held.guest_mac));
    eth.set_src_addr(EthernetAddress(GATEWAY_MAC));
    eth.set_ethertype(EthernetProtocol::Ipv4);
    let (src, dst) = (*held.destination.ip(), *held.guest.ip());
    let mut ip = Ipv4Packet::new_unchecked(&mut frame[ETH..]);
    ip.set_version(4);
    ip.set_header_len(IP as u8);
    ip.set_total_len((IP + TCP + payload.len()) as u16);
    ip.set_hop_limit(64);
    ip.set_next_header(IpProtocol::Tcp);
    ip.set_src_addr(src);
    ip.set_dst_addr(dst);
    ip.fill_checksum();
    let mut tcp = TcpPacket::new_unchecked(&mut frame[ETH + IP..]);
    tcp.set_src_port(held.destination.port());
    tcp.set_dst_port(held.guest.port());
    tcp.set_header_len(TCP as u8);
    tcp.set_window_len(65535);
    tcp.set_seq_number(smoltcp::wire::TcpSeqNumber(seq as i32));
    match flags {
        Flags::Syn => tcp.set_syn(true),
        Flags::Rst => tcp.set_rst(true),
        Flags::Ack | Flags::Psh | Flags::Fin => {
            tcp.set_ack(true);
            tcp.set_ack_number(smoltcp::wire::TcpSeqNumber(ack as i32));
            tcp.set_psh(flags == Flags::Psh);
            tcp.set_fin(flags == Flags::Fin);
        }
    }
    tcp.payload_mut().copy_from_slice(payload);
    tcp.fill_checksum(&src.into(), &dst.into());
    frame
}

/// A connection to `to` on the host, to forward a guest's connection to; `None` when nothing listens there,
/// so that the guest's is refused.
fn forward(to: SocketAddr, service: bool) -> Option<Forwarded> {
    let stream = TcpStream::connect_timeout(&to, Duration::from_secs(1)).ok()?;
    stream.set_nonblocking(true).ok()?;
    let _ = stream.set_nodelay(true);
    Some(Forwarded {
        stream,
        to_host: Vec::new(),
        to_guest: Vec::new(),
        host_closed: false,
        guest_closed: false,
        service,
        awaiting: false,
        moved: false,
        opened: StdInstant::now(),
        sent: None,
    })
}

/// The answer to a DNS query: for an `A` question, an address of the gateway's own for the name; for any
/// other question, no records. `None` for what is not a query.
fn answer_lookup(query: &[u8], names: &mut Names) -> Option<Vec<u8>> {
    if query.len() < 12 || query[2] & 0x80 != 0 || u16::from_be_bytes([query[4], query[5]]) != 1 {
        return None;
    }
    let mut labels = Vec::new();
    let mut i = 12;
    loop {
        let len = *query.get(i)? as usize;
        i += 1;
        if len == 0 {
            break;
        }
        if len & 0xc0 != 0 {
            return None;
        }
        labels.push(String::from_utf8_lossy(query.get(i..i + len)?).to_ascii_lowercase());
        i += len;
    }
    let question_end = i + 4;
    let qtype = u16::from_be_bytes([*query.get(i)?, *query.get(i + 1)?]);
    let question = query.get(12..question_end)?;
    let a = qtype == 1;

    let mut answer = Vec::with_capacity(question_end + 16);
    answer.extend_from_slice(&query[..2]);
    // A response, recursion desired and available, no error.
    answer.extend_from_slice(&[0x81, 0x80]);
    answer.extend_from_slice(&[0, 1, 0, u8::from(a), 0, 0, 0, 0]);
    answer.extend_from_slice(question);
    if a {
        let address = names.address(&labels.join("."));
        // The name, by a pointer to the question; type A, class IN, a TTL of 60 s, and four bytes.
        answer.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        answer.extend_from_slice(&address.octets());
    }
    Some(answer)
}

/// The source port and destination of an outbound TCP SYN or UDP datagram.
fn outbound_of(frame: &[u8]) -> Option<(u16, Outbound)> {
    let eth = EthernetFrame::new_checked(frame).ok()?;
    if eth.ethertype() != EthernetProtocol::Ipv4 {
        return None;
    }
    let ip = Ipv4Packet::new_checked(eth.payload()).ok()?;
    let dst = ip.dst_addr();
    match ip.next_header() {
        IpProtocol::Tcp => {
            let tcp = TcpPacket::new_checked(ip.payload()).ok()?;
            (tcp.syn() && !tcp.ack()).then(|| {
                let destination = SocketAddrV4::new(dst, tcp.dst_port());
                (
                    tcp.src_port(),
                    Outbound {
                        protocol: Protocol::Tcp,
                        destination,
                    },
                )
            })
        }
        IpProtocol::Udp => {
            let udp = UdpPacket::new_checked(ip.payload()).ok()?;
            let destination = SocketAddrV4::new(dst, udp.dst_port());
            Some((
                udp.src_port(),
                Outbound {
                    protocol: Protocol::Udp,
                    destination,
                },
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_connection_is_read_back_as_written() {
        let held = Held {
            guest_mac: [2, 0, 0, 0, 0, 15],
            guest: "10.0.2.15:33414".parse().unwrap(),
            destination: "198.19.77.228:80".parse().unwrap(),
            host: "sqs.test".into(),
            window_shift: Some(7),
            request: b"POST / HTTP/1.1\r\n\r\n\x00\xff".to_vec(),
        };
        assert_eq!(Held::from_line(&held.to_line()), Some(held.clone()));
        let empty = Held {
            request: Vec::new(),
            window_shift: None,
            ..held
        };
        assert_eq!(Held::from_line(&empty.to_line()), Some(empty));
    }

    #[test]
    fn answers_a_lookup_with_an_address_per_name() {
        let mut names = Names::default();
        let query = |name: &str, qtype: u8| {
            let mut q = vec![0x12, 0x34, 0x01, 0, 0, 1, 0, 0, 0, 0, 0, 0];
            for label in name.split('.') {
                q.push(label.len() as u8);
                q.extend_from_slice(label.as_bytes());
            }
            q.extend_from_slice(&[0, 0, qtype, 0, 1]);
            q
        };
        let address = |answer: &[u8]| {
            let a: [u8; 4] = answer[answer.len() - 4..].try_into().unwrap();
            Ipv4Addr::from(a)
        };
        let a = answer_lookup(&query("hooks.test", 1), &mut names).unwrap();
        assert_eq!(&a[..2], &[0x12, 0x34]);
        let hooks = address(&a);
        assert_eq!(hooks.octets()[..2], [198, 18]);
        let b = answer_lookup(&query("Other.TEST", 1), &mut names).unwrap();
        let other = address(&b);
        assert_ne!(other, hooks);
        assert_eq!(names.host(other), "other.test");
        let again = answer_lookup(&query("hooks.test", 1), &mut names).unwrap();
        assert_eq!(address(&again), hooks);
        let aaaa = answer_lookup(&query("hooks.test", 28), &mut names).unwrap();
        assert_eq!(&aaaa[6..8], &[0, 0], "no answer records");
    }

    #[test]
    fn a_name_has_the_same_address_whatever_was_looked_up_before() {
        let mut first = Names::default();
        let mut second = Names::default();
        let early = first.address("dynamodb.test");
        for n in 0..100 {
            second.address(&format!("other-{n}.test"));
        }
        assert_eq!(second.address("dynamodb.test"), early);
    }

    #[test]
    fn two_names_that_meet_get_different_addresses() {
        let mut names = Names::default();
        let mut seen = std::collections::HashSet::new();
        for n in 0..5000 {
            assert!(seen.insert(names.address(&format!("host-{n}.test"))));
        }
    }
}
