//! Host-side network handling for a SUT VM (ADR 0007).
//!
//! The VM driver delivers the guest's Ethernet frames as datagrams on a Unix socket. This crate records
//! every outbound connection attempt the guest makes, and answers connections to mocked endpoints with a
//! user-space TCP/IP stack (smoltcp) that acts as the guest's gateway at 10.0.2.2. Connections to endpoints
//! without a mock are refused.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant as StdInstant};

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{self, Device, DeviceCapabilities, Medium};
use smoltcp::socket::tcp;
use smoltcp::time::Instant;
use smoltcp::wire::{
    EthernetAddress, EthernetFrame, EthernetProtocol, HardwareAddress, IpAddress, IpCidr,
    IpListenEndpoint, IpProtocol, Ipv4Packet, TcpPacket, UdpPacket,
};

/// The host's address on the guest network, and the guest's default gateway.
pub const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Protocol {
    Tcp,
    Udp,
}

/// One outbound connection attempt (a TCP SYN) or datagram (UDP) from the guest.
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

/// The network of one VM. Dropping it stops the network thread.
pub struct Network {
    log: Arc<Mutex<Vec<Outbound>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Network {
    /// Binds the framework's frame socket at `path` and serves it on a thread. The VM driver connects to it
    /// from `<path>.vmm`.
    pub fn start(path: &Path, mocks: Vec<Mock>) -> io::Result<Network> {
        let _ = std::fs::remove_file(path);
        let socket = UnixDatagram::bind(path)?;
        socket.set_read_timeout(Some(Duration::from_millis(2)))?;
        let peer = PathBuf::from(format!("{}.vmm", path.display()));
        let log = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (log, stop) = (log.clone(), stop.clone());
            thread::spawn(move || run(socket, peer, mocks, log, stop))
        };
        Ok(Network {
            log,
            stop,
            thread: Some(thread),
        })
    }

    /// The outbound connection attempts so far, in order, each recorded once.
    pub fn outbound(&self) -> Vec<Outbound> {
        self.log.lock().expect("network log").clone()
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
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

/// A connection to a mock, from accept to close.
struct MockConnection {
    reply: Vec<u8>,
    replied: bool,
}

fn run(
    socket: UnixDatagram,
    peer: PathBuf,
    mocks: Vec<Mock>,
    log: Arc<Mutex<Vec<Outbound>>>,
    stop: Arc<AtomicBool>,
) {
    let mut device = Frames {
        socket,
        peer,
        received: VecDeque::new(),
    };
    let start = StdInstant::now();
    let now = || Instant::from_micros(start.elapsed().as_micros() as i64);

    let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress([
        0x02, 0, 0, 0, 0, 0x02,
    ])));
    config.random_seed = 0x5eed;
    let mut iface = Interface::new(config, &mut device, now());
    iface.update_ip_addrs(|addrs| {
        addrs
            .push(IpCidr::new(IpAddress::Ipv4(GATEWAY), 24))
            .expect("one address");
    });
    // With AnyIP and a default route through our own address, the stack accepts packets for any
    // destination, so mocks can stand in for any host.
    iface.set_any_ip(true);
    iface
        .routes_mut()
        .add_default_ipv4_route(GATEWAY)
        .expect("one route");

    let mocks: HashMap<SocketAddrV4, Vec<u8>> =
        mocks.into_iter().map(|m| (m.endpoint, m.reply)).collect();
    let mut sockets = SocketSet::new(Vec::new());
    let mut listening: HashMap<SocketAddrV4, SocketHandle> = HashMap::new();
    let mut connections: HashMap<SocketHandle, MockConnection> = HashMap::new();
    let mut seen: HashSet<(u16, Outbound)> = HashSet::new();
    let mut buf = vec![0; 65536];

    while !stop.load(Ordering::SeqCst) {
        while let Ok(n) = device.socket.recv(&mut buf) {
            let frame = buf[..n].to_vec();
            if let Some((source_port, outbound)) = outbound_of(&frame) {
                if seen.insert((source_port, outbound)) {
                    log.lock().expect("network log").push(outbound);
                }
                // Listen just before the SYN reaches the stack, so that every connection to a mock finds
                // a listening socket.
                if let (Protocol::Tcp, Some(reply)) =
                    (outbound.protocol, mocks.get(&outbound.destination))
                    && !listening.contains_key(&outbound.destination)
                {
                    let handle = sockets.add(tcp::Socket::new(
                        tcp::SocketBuffer::new(vec![0; 65536]),
                        tcp::SocketBuffer::new(vec![0; 65536]),
                    ));
                    let dest = outbound.destination;
                    let endpoint = IpListenEndpoint {
                        addr: Some(IpAddress::Ipv4(*dest.ip())),
                        port: dest.port(),
                    };
                    sockets
                        .get_mut::<tcp::Socket>(handle)
                        .listen(endpoint)
                        .expect("listen");
                    listening.insert(dest, handle);
                    connections.insert(
                        handle,
                        MockConnection {
                            reply: reply.clone(),
                            replied: false,
                        },
                    );
                }
            }
            device.received.push_back(frame);
        }

        iface.poll(now(), &mut device, &mut sockets);

        let mut finished = Vec::new();
        for (&handle, conn) in connections.iter_mut() {
            let socket = sockets.get_mut::<tcp::Socket>(handle);
            while socket.can_recv() {
                let _ = socket.recv(|data| (data.len(), ()));
            }
            // The guest has sent its whole request once it closes its side.
            if !conn.replied && socket.state() == tcp::State::CloseWait {
                let _ = socket.send_slice(&conn.reply);
                socket.close();
                conn.replied = true;
            }
            if socket.state() == tcp::State::Closed && conn.replied {
                finished.push(handle);
            }
        }
        for handle in finished {
            connections.remove(&handle);
            sockets.remove(handle);
            listening.retain(|_, h| *h != handle);
        }
        iface.poll(now(), &mut device, &mut sockets);
    }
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
