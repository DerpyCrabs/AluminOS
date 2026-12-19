#![no_std]
#![deny(unsafe_code)]
//! Memory-backed direct-call IPv4/TCP service. Requires an allocator and periodic polling.
extern crate alloc;
// Keep the existing Cargo dependencies explicit while net_ffi handles the protocols.
use {aes_kw as _, hmac as _, pbkdf2 as _, sha1 as _};
mod adapter;
mod net_ffi;
mod tcp_state;
pub use tcp_state::{TcpInput, TcpReport, TcpStateMachine};
use tcp_state::{Lifecycle, TimeWait};
pub mod dns_answer;
mod sntp;
pub mod wifi;
pub mod reachability;
use adapter::{Adapter, WORK};
use alloc::{vec, vec::Vec};
use aluminos_net::{MacAddress, NetworkDevice};
use smoltcp::{
    iface::{Config as InterfaceConfig, Interface, SocketHandle, SocketSet},
    socket::{dhcpv4, tcp, udp},
    time::{Duration, Instant},
    wire::{EthernetAddress, IpAddress, IpCidr, IpEndpoint, Ipv4Address},
};

/// Explicit bounded-policy defaults; Network::new has no such admission quota.
pub const MAX_CONNECTIONS: usize = 1024;
pub const MAX_UDP_SOCKETS: usize = 64;
const UDP_PACKET_SLOTS: usize = 32;
const UDP_BUFFER_BYTES: usize = 64 * 1024;
const MAX_UDP_PAYLOAD_BYTES: usize = 65_507;
pub const BUFFER_BYTES: usize = 1024 * 1024;
// Receive credit is independent of the application's outbound write quantum.
// 1 MiB activates RFC 7323 window scaling (shift=4) in smoltcp 0.14.0 for
// sustained single- and multi-stream Wi-Fi 6 / multi-Gbps Ethernet transfers.
const TCP_RECEIVE_BYTES: usize = 1024 * 1024;
pub const MAX_DNS_QUERIES: usize = 32;
pub const DNS_TIMEOUT_MS: u64 = 10_000;
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub address: [u8; 4],
    pub prefix_len: u8,
    pub gateway: Option<[u8; 4]>,
    /// Must come from the platform's actual entropy source. Not a TLS RNG.
    pub random_seed: u64,
    /// Zero selects no service connect/inactivity timeout; genuine TCP errors
    /// and explicit close/release still terminate the socket. Nonzero policies
    /// also configure smoltcp's established inactivity timeout.
    pub connect_timeout_ms: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub address: [u8; 4],
    pub port: u16,
}
/// Opaque identity scoped to its issuing Network, not an access-control capability.
/// Never mix handles from different Network instances. Reused slots reject old IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Connection(u64);
/// Opaque UDP socket identity scoped to its issuing Network. Never mix handles
/// from different Network instances. Reused slots reject old IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UdpSocket(u64);
/// Opaque query identity scoped to its issuing Network. Never mix owners.
/// Result consumption or cancellation permanently invalidates this identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DnsQuery(u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidConfig,
    InvalidEndpoint,
    InvalidTime,
    InvalidConnection,
    InvalidQuery,
    InvalidName,
    DnsFailed,
    DnsTimeout,
    Capacity,
    Exhausted,
    WouldBlock,
    Closed,
    Device(aluminos_net::Error),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Connecting,
    Connected,
    Closing,
    Closed,
    Failed,
}
#[derive(Debug)]
pub struct WriteError {
    pub error: Error,
    pub bytes: Vec<u8>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Received {
    Bytes(Vec<u8>),
    Pending,
    End,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiveStatus {
    Bytes(usize),
    Pending,
    End,
}
struct Entry {
    id: Connection,
    socket: SocketHandle,
    connect_by: Option<u64>,
    life: Lifecycle,
}
struct UdpEntry {
    id: UdpSocket,
    socket: SocketHandle,
}
pub trait RuntimeService: Send {
    fn drive(&mut self, network: &mut Network, now_ms: u64) -> u64;
}
pub struct Network {
    tcp_buffer: fn(usize) -> Option<Vec<u8>>,
    time_client: Option<sntp::Client>,
    service: Option<alloc::boxed::Box<dyn RuntimeService>>,
    service_at: Option<u64>,
    interface: Interface,
    sockets: SocketSet<'static>,
    adapter: Adapter,
    dhcp: Option<SocketHandle>,
    lease_dns: Option<[u8; 4]>,
    entries: Vec<Entry>,
    tcp_machine: Option<&'static dyn TcpStateMachine>,
    time_wait: Vec<TimeWait>,
    free_tcp_sockets: Vec<tcp::Socket<'static>>,
    udp_entries: Vec<UdpEntry>,
    next_udp: u64,
    next_udp_port: u16,
    dns_entries: Vec<dns_answer::Query>,
    next_dns: u64,
    config: Config,
    mac: MacAddress,
    now: u64,
    next: u64,
    next_port: u16,
    bounded: bool,
    maintenance: Option<Maintenance>,
}
/// Temporary offline diagnostic session. Keep the existing on-link control
/// peer reachable across TCP reconnects, including its ARP resolution.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Maintenance {
    local: Endpoint,
    peer: [u8; 4],
}

impl Maintenance {
    fn permits(self, bytes: &[u8], outgoing: bool) -> bool {
        use smoltcp::wire::{ArpPacket, EthernetFrame, EthernetProtocol, IpProtocol, Ipv4Packet, TcpPacket};
        let Ok(frame) = EthernetFrame::new_checked(bytes) else { return false };
        let (src, dst) = if outgoing { (self.local.address, self.peer) } else { (self.peer, self.local.address) };
        match frame.ethertype() {
            EthernetProtocol::Arp => {
                let Ok(arp) = ArpPacket::new_checked(frame.payload()) else { return false };
                arp.source_protocol_addr() == src && arp.target_protocol_addr() == dst
            }
            EthernetProtocol::Ipv4 => {
                let Ok(ip) = Ipv4Packet::new_checked(frame.payload()) else { return false };
                if ip.src_addr().octets() != src || ip.dst_addr().octets() != dst
                    || ip.next_header() != IpProtocol::Tcp || ip.more_frags() || ip.frag_offset() != 0
                {
                    return false;
                }
                let Ok(tcp) = TcpPacket::new_checked(ip.payload()) else { return false };
                let port = if outgoing { tcp.src_port() } else { tcp.dst_port() };
                port == self.local.port
            }
            _ => false,
        }
    }
}

fn unicast(a: [u8; 4]) -> bool {
    a[0] != 0 && a[0] < 224 && a[0] != 127 && a != [255; 4]
}
fn valid_udp_destination(a: [u8; 4]) -> bool {
    unicast(a) || a == [255, 255, 255, 255]
}
fn udp_port_occupied(sockets: &SocketSet<'_>, port: u16) -> bool {
    sockets.iter().any(|(_, socket)| {
        matches!(socket, smoltcp::socket::Socket::Udp(u) if u.endpoint().port == port)
    })
}
fn available_ephemeral_udp_port(cursor: &mut u16, sockets: &SocketSet<'_>) -> Option<u16> {
    let mut port = if *cursor < 49152 { 49152 } else { *cursor };
    for _ in 0..16384u16 {
        let candidate = port;
        port = if port == u16::MAX { 49152 } else { port + 1 };
        if !udp_port_occupied(sockets, candidate) {
            *cursor = port;
            return Some(candidate);
        }
    }
    None
}
fn udp_packet_buffer() -> Result<udp::PacketBuffer<'static>, Error> {
    let mut metadata = Vec::new();
    metadata
        .try_reserve_exact(UDP_PACKET_SLOTS)
        .map_err(|_| Error::Capacity)?;
    metadata.resize_with(UDP_PACKET_SLOTS, || udp::PacketMetadata::EMPTY);
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(UDP_BUFFER_BYTES)
        .map_err(|_| Error::Capacity)?;
    bytes.resize(UDP_BUFFER_BYTES, 0);
    Ok(udp::PacketBuffer::new(metadata, bytes))
}
fn instant(ms: u64) -> Result<Instant, Error> {
    // smoltcp stores microseconds in i64; leave arithmetic headroom.
    if ms > (i64::MAX as u64 / 2000) {
        return Err(Error::InvalidTime);
    }
    Ok(Instant::from_millis(ms as i64))
}
/// Walk the complete representable nonzero TCP source-port namespace once.
/// Occupancy is per actual tuple, rather than a global connection-count quota.
fn available_port(cursor:&mut u16,mut occupied:impl FnMut(u16)->bool)->Option<u16> {
    if *cursor==0 {return None;}
    let first=*cursor;
    loop {
        let port=*cursor;
        *cursor=port.checked_add(1).unwrap_or(1);
        if !occupied(port) {return Some(port);}
        if *cursor==first {return None;}
    }
}
fn tcp_port_occupied(sockets:&SocketSet<'_>,local:IpAddress,remote:Endpoint,port:u16)->bool {
    sockets.iter().any(|(_,socket)| {
        let smoltcp::socket::Socket::Tcp(socket)=socket else {return false;};
        if socket.state()==tcp::State::Closed {return false;}
        if socket.state()==tcp::State::Listen {
            let listen=socket.listen_endpoint();
            return listen.port==port && listen.addr.is_none_or(|address|address==local);
        }
        // smoltcp accepts every non-listening live/TIME_WAIT socket by this
        // exact four-tuple. A different remote may safely reuse the local port.
        socket.local_endpoint().is_some_and(|endpoint|endpoint.addr==local&&endpoint.port==port)
            && socket.remote_endpoint().is_some_and(|endpoint|
                endpoint.addr==IpAddress::Ipv4(Ipv4Address::from(remote.address))&&endpoint.port==remote.port)
    })
}

/// DHCP metadata for boot diagnostics. The packet payload stays with its owner.
pub fn dhcp_message(frame:&[u8])->Option<(smoltcp::wire::DhcpMessageType,u32)> {
    use smoltcp::wire::{DhcpPacket,DhcpRepr,EthernetFrame,EthernetProtocol,IpProtocol,Ipv4Packet,UdpPacket};
    let ethernet=EthernetFrame::new_checked(frame).ok()?;
    if ethernet.ethertype()!=EthernetProtocol::Ipv4 {return None;}
    let ip=Ipv4Packet::new_checked(ethernet.payload()).ok()?;
    if ip.next_header()!=IpProtocol::Udp {return None;}
    let udp=UdpPacket::new_checked(ip.payload()).ok()?;
    if !matches!((udp.src_port(),udp.dst_port()),(67,68)|(68,67)) {return None;}
    let packet=DhcpPacket::new_checked(udp.payload()).ok()?;
    Some((DhcpRepr::parse(&packet).ok()?.message_type,packet.transaction_id()))
}

// Spread initial DHCPDISCOVER transmissions after loss on a shared link.
fn discover_interval(base_ms: u64, entropy: u64) -> Duration {
    Duration::from_millis(base_ms - 1000 + entropy % 2001)
}

impl Network {
    pub fn enable_sntp(&mut self, server: [u8; 4], nonce: fn() -> Option<u64>, publish: fn(u64, u64)) -> Result<(), Error> {
        if self.time_client.is_none() {
            self.time_client = Some(sntp::Client::new(&mut self.sockets, server, self.config.random_seed, nonce, publish)?);
        }
        Ok(())
    }
    pub fn install_service(&mut self, service: alloc::boxed::Box<dyn RuntimeService>) {
        self.service = Some(service);
        self.service_at = Some(self.now);
    }
    pub fn has_service(&self) -> bool { self.service.is_some() }
    pub fn new(config: Config, device: &impl NetworkDevice, now_ms: u64) -> Result<Self, Error> {
        Self::configure(config, device, now_ms, false)
    }

    fn configure(config: Config, device: &impl NetworkDevice, now_ms: u64, dhcp: bool) -> Result<Self, Error> {
        let now = instant(now_ms)?;
        let mac = device.mac_address();
        if mac.0 == [0; 6] || mac.0[0] & 1 != 0 { return Err(Error::InvalidConfig); }
        let mut adapter = Adapter::with_offload(device.checksum_offload())?;
        let mut cfg = InterfaceConfig::new(EthernetAddress(mac.0).into());
        cfg.random_seed = config.random_seed;
        let mut interface = Interface::new(cfg, &mut adapter, now);
        let mut sockets = SocketSet::new(vec![]);
        let dhcp = if dhcp {
            let mut socket = dhcpv4::Socket::new();
            let mut retry = socket.get_retry_config();
            retry.discover_timeout = discover_interval(4000, config.random_seed);
            socket.set_retry_config(retry);
            Some(sockets.add(socket))
        } else {
            if !unicast(config.address) || config.prefix_len > 32 { return Err(Error::InvalidConfig); }
            let cidr = smoltcp::wire::Ipv4Cidr::new(config.address.into(), config.prefix_len);
            interface.update_ip_addrs(|addrs| addrs.push(IpCidr::Ipv4(cidr)).expect("one address"));
            if let Some(g) = config.gateway {
                if !unicast(g) || !cidr.contains_addr(&Ipv4Address::from(g)) { return Err(Error::InvalidConfig); }
                interface.routes_mut().add_default_ipv4_route(Ipv4Address::from(g)).map_err(|_| Error::InvalidConfig)?;
            }
            None
        };
        Ok(Self {
            tcp_buffer: |capacity| {
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(capacity).ok()?;
                bytes.resize(capacity, 0);
                Some(bytes)
            },
            time_client: None, service: None, service_at: None, interface, sockets, adapter, dhcp,
            lease_dns: None,
            entries: Vec::new(),
            tcp_machine: None,
            time_wait: Vec::new(),
            free_tcp_sockets: Vec::new(),
            udp_entries: Vec::new(),
            next_udp: 1,
            next_udp_port: 49152 + ((config.random_seed >> 16) as u16 & 0x3fff),
            dns_entries: Vec::new(),
            next_dns: 1,
            config,
            mac,
            now: now_ms,
            next: 1,
            next_port: 49152 + (config.random_seed as u16 & 0x3fff),
            bounded: false,
            maintenance: None,
        })
    }
    /// Acquire the interface configuration before handing it to its owner.
    pub fn new_dhcp(config: Config, device: &impl NetworkDevice, now_ms: u64) -> Result<Self, Error> {
        Self::configure(Config { address: [0; 4], prefix_len: 0, gateway: None, ..config }, device, now_ms, true)
    }

    pub fn ipv4_configuration(&self) -> Option<Config> {
        (self.config.address != [0; 4]).then_some(self.config)
    }

    pub fn dns_server(&self) -> Option<[u8; 4]> {
        self.lease_dns
    }

    pub fn needs_background_poll(&self) -> bool {
        self.dhcp.is_some()
            || self.has_service()
            || !self.time_wait.is_empty()
            || self.tcp_machine.is_some() && self.entries.iter().any(|e| matches!(e.life, Lifecycle::Live(_)))
            || self.time_client.is_some()
            || !self.udp_entries.is_empty()
    }

    fn update_lease(&mut self) -> Result<(), Error> {
        let Some(handle) = self.dhcp else { return Ok(()); };
        let lease = match self.sockets.get_mut::<dhcpv4::Socket>(handle).poll() {
            Some(dhcpv4::Event::Configured(c)) => Some((c.address, c.router,
                c.dns_servers.iter().map(|a| a.octets()).find(|a| unicast(*a)))),
            Some(dhcpv4::Event::Deconfigured) => None,
            None => return Ok(()),
        };
        self.interface.routes_mut().remove_default_ipv4_route();
        self.interface.update_ip_addrs(|addresses| {
            addresses.clear();
            if let Some((cidr, _, _)) = lease {
                addresses.push(IpCidr::Ipv4(cidr)).expect("one DHCP address");
            }
        });
        self.config.address = lease.map_or([0; 4], |l| l.0.address().octets());
        self.config.prefix_len = lease.map_or(0, |l| l.0.prefix_len());
        self.config.gateway = lease.and_then(|l| l.1).map(|a| a.octets());
        self.lease_dns = lease.and_then(|l| l.2);
        let socket = self.sockets.get_mut::<dhcpv4::Socket>(handle);
        let mut retry = socket.get_retry_config();
        retry.discover_timeout = discover_interval(4000, self.config.random_seed);
        socket.set_retry_config(retry);
        if let Some(router) = lease.and_then(|l| l.1) {
            self.interface.routes_mut().add_default_ipv4_route(router).map_err(|_| Error::InvalidConfig)?;
        }
        Ok(())
    }

    /// Explicit fixed-resource policy for callers that require admission quotas.
    /// The browser's ordinary network uses new(), backed by actual memory.
    pub fn new_bounded(config: Config, device: &impl NetworkDevice, now_ms: u64) -> Result<Self, Error> {
        let mut network = Self::new(config, device, now_ms)?;
        network.bounded = true;
        Ok(network)
    }
    fn time(&mut self, now: u64) -> Result<Instant, Error> {
        let value = instant(now)?;
        if now < self.now {
            return Err(Error::InvalidTime);
        }
        self.now = now;
        Ok(value)
    }
    fn index(&self, id: Connection) -> Result<usize, Error> {
        self.entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(Error::InvalidConnection)
    }
    /// Start one bounded A lookup against an explicit DNS server. Continue using
    /// the same owner's poll(). DNS is unauthenticated routing data; TLS must
    /// independently verify the originally requested hostname and certificates.
    /// Names are ASCII DNS hostnames (use caller-provided IDNA A-labels).
    pub fn start_resolve_ipv4(
        &mut self,
        server: [u8; 4],
        name: &str,
        now_ms: u64,
    ) -> Result<DnsQuery, Error> {
        if self.control_only() { return Err(Error::InvalidEndpoint); }
        self.time(now_ms)?;
        let server = if self.dhcp.is_some() { self.lease_dns.ok_or(Error::WouldBlock)? } else { server };
        if !unicast(server) {
            return Err(Error::InvalidEndpoint);
        }
        let host = name.strip_suffix('.').unwrap_or(name);
        if host.is_empty()
            || host.len() > 253
            || !host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label.as_bytes()[0].is_ascii_alphanumeric()
                    && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(Error::InvalidName);
        }
        if self.bounded && self.dns_entries.len() == MAX_DNS_QUERIES {
            return Err(Error::Capacity);
        }
        let next = self.next_dns.checked_add(1).ok_or(Error::Exhausted)?;
        self.dns_entries.try_reserve(1).map_err(|_| Error::Capacity)?;
        let id = DnsQuery(self.next_dns);
        let query = dns_answer::Query::start(&mut self.sockets, id, self.config.random_seed, server, host, now_ms)?;
        self.dns_entries.push(query);
        self.next_dns = next;
        Ok(id)
    }
    /// Pending is Ok(None). A terminal result (including failure/timeout) removes
    /// the query/socket; subsequent use of that identity is InvalidQuery. Bounds
    /// elapsed time from start, including time waiting on a busy device.
    pub fn resolve_result(&mut self, id: DnsQuery, now_ms: u64) -> Result<Option<[u8; 4]>, Error> {
        self.resolve_addresses(id, now_ms).map(|answer| answer.map(|addresses| addresses[0]))
    }
    /// Addresses in resolver order, with duplicates removed. A successful answer is nonempty.
    pub fn resolve_addresses(&mut self, id: DnsQuery, now_ms: u64) -> Result<Option<Vec<[u8; 4]>>, Error> {
        self.resolve_destination(id, now_ms).map(|answer| answer.map(|answer| answer.addresses))
    }

    pub fn resolve_destination(&mut self, id: DnsQuery, now_ms: u64) -> Result<Option<dns_answer::DestinationAnswer>, Error> {
        self.time(now_ms)?;
        let index = self.dns_entries.iter().position(|q| q.id == id).ok_or(Error::InvalidQuery)?;
        let query = &mut self.dns_entries[index];
        let result = if now_ms >= query.deadline() { Err(Error::DnsTimeout) }
            else if let Some(result) = query.result.take() { result.map(Some) }
            else { return Ok(None); };
        self.retire_dns(index);
        result
    }
    /// Cancel and reclaim a query/socket. Already queued network frames cannot
    /// be recalled; no completion will be delivered under the cancelled ID.
    pub fn cancel_resolve(&mut self, id: DnsQuery) -> Result<(), Error> {
        let index = self
            .dns_entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(Error::InvalidQuery)?;
        self.retire_dns(index);
        Ok(())
    }
    fn retire_dns(&mut self, index: usize) {
        self.sockets.remove(self.dns_entries.swap_remove(index).socket);
    }
    pub fn set_tcp_buffer_allocator(&mut self, allocate: fn(usize) -> Option<Vec<u8>>) {
        self.free_tcp_sockets.clear();
        self.tcp_buffer = allocate;
    }

    fn recycle_tcp_socket(&mut self, handle: SocketHandle) {
        if let smoltcp::socket::Socket::Tcp(mut socket) = self.sockets.remove(handle) {
            socket.abort();
            if self.free_tcp_sockets.len() < 8 {
                self.free_tcp_sockets.push(socket);
            }
        }
    }

    fn new_tcp_socket(&mut self) -> Result<tcp::Socket<'static>, Error> {
        if let Some(mut socket) = self.free_tcp_sockets.pop() {
            socket.set_timeout(None);
            socket.set_congestion_control(tcp::CongestionControl::Reno);
            socket.set_nagle_enabled(false);
            return Ok(socket);
        }
        let buffer = |capacity| {
            (self.tcp_buffer)(capacity).filter(|bytes| bytes.len() == capacity)
                .map(tcp::SocketBuffer::new).ok_or(Error::Capacity)
        };
        let mut socket = tcp::Socket::new(buffer(TCP_RECEIVE_BYTES)?, buffer(BUFFER_BYTES)?);
        socket.set_nagle_enabled(false);
        Ok(socket)
    }

    fn admit_connection(&mut self) -> Result<(), Error> {
        if !self.bounded || self.entries.len() < MAX_CONNECTIONS {
            return Ok(());
        }
        let idle = self.entries.iter().position(|entry| {
            let socket = self.sockets.get::<tcp::Socket>(entry.socket);
            socket.state() == tcp::State::Closed && socket.recv_queue() == 0
        }).ok_or(Error::Capacity)?;
        let mut retired = self.entries.remove(idle);
        retired.life.retire(self.now, State::Failed);
        self.recycle_tcp_socket(retired.socket);
        Ok(())
    }

    pub fn listen(&mut self, port: u16) -> Result<Connection, Error> {
        if port == 0 { return Err(Error::InvalidEndpoint); }
        self.admit_connection()?;
        let next = self.next.checked_add(1).ok_or(Error::Exhausted)?;
        self.entries.try_reserve(1).map_err(|_| Error::Capacity)?;
        let mut socket = self.new_tcp_socket()?;
        socket.listen(port).map_err(|_| Error::InvalidEndpoint)?;
        let id = Connection(self.next);
        let life = self.open_tcp(true)?;
        self.entries.push(Entry { id, socket: self.sockets.add(socket), connect_by: None, life });
        self.next = next;
        Ok(id)
    }
    pub fn connect(&mut self, endpoint: Endpoint, now_ms: u64) -> Result<Connection, Error> {
        if self.control_only() { return Err(Error::InvalidEndpoint); }
        self.time(now_ms)?;
        if !unicast(endpoint.address) || endpoint.port == 0 {
            return Err(Error::InvalidEndpoint);
        }
        if self.dhcp.is_some() && self.config.address == [0; 4] { return Err(Error::WouldBlock); }
        let next = self.next.checked_add(1).ok_or(Error::Exhausted)?;
        self.admit_connection()?;
        let local=IpAddress::Ipv4(Ipv4Address::from(self.config.address));
        let port = available_port(&mut self.next_port, |port|
            tcp_port_occupied(&self.sockets,local,endpoint,port)
                || self.time_wait.iter().any(|wait| wait.occupies(local,endpoint,port))).ok_or(Error::WouldBlock)?;
        self.entries.try_reserve(1).map_err(|_| Error::Capacity)?;
        let mut socket = self.new_tcp_socket()?;
        socket.set_timeout((self.config.connect_timeout_ms != 0).then(||
            Duration::from_millis(self.config.connect_timeout_ms as u64)));
        socket
            .connect(
                self.interface.context(),
                (Ipv4Address::from(endpoint.address), endpoint.port),
                port,
            )
            .map_err(|_| Error::InvalidEndpoint)?;
        let life = self.open_tcp(false)?;
        let id = Connection(self.next);
        self.next = next;
        let handle = self.sockets.add(socket);
        self.entries.push(Entry {
            id,
            socket: handle,
            connect_by: (self.config.connect_timeout_ms != 0).then(||
                now_ms + self.config.connect_timeout_ms as u64),
            life,
        });
        Ok(id)
    }
    /// Snapshot queued TCP bytes on the network owner without draining any socket.
    pub fn describe_connections(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        writeln!(out, "tcp connections={} dns-pending={}", self.entries.len(), self.dns_entries.len())?;
        for entry in &self.entries {
            let socket = self.sockets.get::<tcp::Socket>(entry.socket);
            write!(out, "tcp id={} state={:?}", entry.id.0, socket.state())?;
            if let Some(peer) = socket.remote_endpoint() { write!(out, " peer={peer}")?; }
            writeln!(out, " rx-queued={} rx-capacity={} tx-queued={} tx-capacity={}",
                socket.recv_queue(), socket.recv_capacity(), socket.send_queue(), socket.send_capacity())?;
        }
        Ok(())
    }
    /// One-way until the network owner is recreated. No peer or port is
    /// accepted from the command payload. Both endpoints come from the stack.
    pub fn restrict_to_control(&mut self, id: Connection) -> Result<(), Error> {
        let (local, remote) = self.tcp_endpoints(id).ok_or(Error::InvalidConnection)?;
        let mask = u32::MAX.checked_shl(32 - u32::from(self.config.prefix_len)).unwrap_or(0);
        if local.address != self.config.address || !unicast(remote.address)
            || (u32::from_be_bytes(local.address) ^ u32::from_be_bytes(remote.address)) & mask != 0
        {
            return Err(Error::InvalidEndpoint);
        }
        let policy = Maintenance { local, peer: remote.address };
        if self.maintenance.is_some_and(|active| active != policy) {
            return Err(Error::InvalidEndpoint);
        }
        self.maintenance = Some(policy);
        self.adapter.rx.retain(|frame| policy.permits(frame.as_ref().bytes(), false));
        Ok(())
    }

    pub fn control_only(&self) -> bool {
        self.maintenance.is_some()
    }

    /// The stack chooses the actual source port and resolves wildcard binds.
    pub fn tcp_endpoints(&self, id: Connection) -> Option<(Endpoint, Endpoint)> {
        let socket = self.sockets.get::<tcp::Socket>(self.entries[self.index(id).ok()?].socket);
        let endpoint = |ep: IpEndpoint| {
            let IpAddress::Ipv4(address) = ep.addr;
            Endpoint { address: address.octets(), port: ep.port }
        };
        Some((endpoint(socket.local_endpoint()?), endpoint(socket.remote_endpoint()?)))
    }
    pub fn state(&self, id: Connection) -> Result<State, Error> {
        let e = &self.entries[self.index(id)?];
        let s = self.sockets.get::<tcp::Socket>(e.socket);
        Ok(e.life.state(s))
    }
    /// Readiness hint only: no queue mutation, delivery claim or buffer transfer.
    pub fn write_ready(&self, id: Connection, bytes: usize) -> Result<bool, Error> {
        let socket = self.sockets.get::<tcp::Socket>(self.entries[self.index(id)?].socket);
        Ok(socket.may_send() && socket.can_send()
            && bytes <= socket.send_capacity() - socket.send_queue())
    }
    /// Queue as much of this borrowed slice as TCP can currently accept.
    /// The caller owns the unsent suffix until the next writable notification.
    pub fn write_some(&mut self, id: Connection, bytes: &[u8]) -> Result<usize, Error> {
        let i = self.index(id)?;
        let socket = self.sockets.get_mut::<tcp::Socket>(self.entries[i].socket);
        if !socket.may_send() { return Err(Error::Closed); }
        socket.send_slice(bytes).map_err(|_| Error::Closed)
    }
    /// Soft stack deadline; callers must also arrange ingress notification or a
    /// finite device poll. Persistent driver Busy may keep this immediately due.
    pub fn poll_at(&mut self, now_ms: u64) -> Result<Option<u64>, Error> {
        let now = self.time(now_ms)?;
        if !self.adapter.rx.is_empty() || !self.adapter.tx.is_empty() {
            return Ok(Some(now_ms));
        }
        Ok(self.interface.poll_at(now, &self.sockets)
            .map(|at| at.total_millis().max(0) as u64).into_iter().chain(self.tcp_wake()).chain(self.dns_entries.iter().filter_map(dns_answer::Query::next_wake)).chain(self.service_at).chain(self.time_client.as_ref().map(sntp::Client::next_ms)).min())
    }
    /// All-or-nothing local enqueue, not a delivery acknowledgement. Failure retains ownership.
    pub fn write(&mut self, id: Connection, bytes: Vec<u8>) -> Result<(), WriteError> {
        let result = (|| {
            let i = self.index(id)?;
            let socket = self.sockets.get_mut::<tcp::Socket>(self.entries[i].socket);
            if !socket.may_send() {
                return Err(Error::Closed);
            }
            if !socket.can_send() || bytes.len() > socket.send_capacity() - socket.send_queue() {
                return Err(Error::WouldBlock);
            }
            socket.send_slice(&bytes).map_err(|_| Error::Closed)?;
            Ok(())
        })();
        result.map_err(|error| WriteError { error, bytes })
    }
    /// True while bytes already buffered by TCP can be consumed without another packet.
    pub fn read_ready(&self, id: Connection) -> Result<bool, Error> {
        let entry = &self.entries[self.index(id)?];
        Ok(self.sockets.get::<tcp::Socket>(entry.socket).can_recv())
    }

    pub fn receive(&mut self, id: Connection) -> Result<Received, Error> {
        self.receive_up_to(id, usize::MAX)
    }

    pub fn receive_up_to(&mut self, id: Connection, limit: usize) -> Result<Received, Error> {
        let i = self.index(id)?;
        let s = self.sockets.get_mut::<tcp::Socket>(self.entries[i].socket);
        if s.can_recv() {
            let received = s
                .recv(|bytes| {
                    let n = bytes.len().min(limit);
                    let mut received = Vec::new();
                    if received.try_reserve_exact(n).is_err() {
                        return (0, Err(Error::Capacity));
                    }
                    received.extend_from_slice(&bytes[..n]);
                    (n, Ok(Received::Bytes(received)))
                })
                .map_err(|_| Error::Closed)??;
            if let Received::Bytes(bytes) = &received {
                self.entries[i].life.drain(self.now, bytes.len());
            }
            return Ok(received);
        }
        if matches!(self.entries[i].life, Lifecycle::Terminal(State::Failed)) {
            return Err(Error::Closed);
        }
        if matches!(s.state(), tcp::State::Listen | tcp::State::SynSent | tcp::State::SynReceived) {
            return Ok(Received::Pending);
        }
        Ok(if s.may_recv() {
            Received::Pending
        } else {
            Received::End
        })
    }

    /// Zero-allocation receive directly from smoltcp's ring buffer slice into a
    /// caller-supplied consumer closure (eliminates per-chunk heap `Vec<u8>`
    /// allocations on sustained bulk TCP downloads).
    pub fn receive_with(
        &mut self,
        id: Connection,
        limit: usize,
        mut consume: impl FnMut(&[u8]) -> usize,
    ) -> Result<ReceiveStatus, Error> {
        let i = self.index(id)?;
        let s = self.sockets.get_mut::<tcp::Socket>(self.entries[i].socket);
        if s.can_recv() {
            let mut total = 0usize;
            while total < limit && s.can_recv() {
                let rem = limit - total;
                let taken = s
                    .recv(|bytes| {
                        let slice = &bytes[..bytes.len().min(rem)];
                        let n = consume(slice).min(slice.len());
                        (n, n)
                    })
                    .map_err(|_| Error::Closed)?;
                if taken == 0 {
                    break;
                }
                total += taken;
            }
            self.entries[i].life.drain(self.now, total);
            return Ok(ReceiveStatus::Bytes(total));
        }
        if matches!(self.entries[i].life, Lifecycle::Terminal(State::Failed)) {
            return Err(Error::Closed);
        }
        if matches!(s.state(), tcp::State::Listen | tcp::State::SynSent | tcp::State::SynReceived) {
            return Ok(ReceiveStatus::Pending);
        }
        Ok(if s.may_recv() {
            ReceiveStatus::Pending
        } else {
            ReceiveStatus::End
        })
    }
    /// Immediately abandon and remove a connection and its TCP buffers. No FIN
    /// or RST delivery guarantee; frames already queued in the adapter/device
    /// cannot be recalled. The ID remains spent. A retained TIME_WAIT
    /// tuple remains reserved until its protocol deadline.
    /// Caller serializes
    /// access and holds its allocator/IRQ mask across this call and its drops.
    pub fn release(&mut self, id: Connection) -> Result<(), Error> {
        let index = self.index(id)?;
        let mut entry = self.entries.remove(index);
        entry.life.retire(self.now, State::Failed);
        self.recycle_tcp_socket(entry.socket);
        Ok(())
    }
    /// Initiate graceful FIN after queued bytes; continue polling until terminal state.
    pub fn close(&mut self, id: Connection) -> Result<(), Error> {
        let i = self.index(id)?;
        let entry = &mut self.entries[i];
        let socket = self.sockets.get_mut::<tcp::Socket>(entry.socket);
        entry.connect_by = None;
        if matches!(socket.state(), tcp::State::Listen | tcp::State::SynSent | tcp::State::SynReceived) {
            entry.life.retire(self.now, State::Closed);
            socket.abort();
        } else {
            // DerpL commits CLOSE when the device accepts the FIN.
            if matches!(entry.life, Lifecycle::Stack) { entry.life = Lifecycle::StackClosing; }
            socket.close();
        }
        Ok(())
    }
    fn udp_index(&self, id: UdpSocket) -> Result<usize, Error> {
        self.udp_entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(Error::InvalidConnection)
    }
    /// Open and bind an IPv4 UDP socket. Passing `local_port == 0` assigns an
    /// unused ephemeral port in `49152..=65535`.
    pub fn open_udp(&mut self, local_port: u16) -> Result<(UdpSocket, u16), Error> {
        if self.udp_entries.len() >= MAX_UDP_SOCKETS {
            return Err(Error::Capacity);
        }
        let next = self.next_udp.checked_add(1).ok_or(Error::Exhausted)?;
        let port = if local_port == 0 {
            available_ephemeral_udp_port(&mut self.next_udp_port, &self.sockets)
                .ok_or(Error::WouldBlock)?
        } else {
            if udp_port_occupied(&self.sockets, local_port) {
                return Err(Error::InvalidEndpoint);
            }
            local_port
        };
        self.udp_entries.try_reserve(1).map_err(|_| Error::Capacity)?;
        let mut socket = udp::Socket::new(udp_packet_buffer()?, udp_packet_buffer()?);
        socket.bind(port).map_err(|_| Error::InvalidEndpoint)?;
        let id = UdpSocket(self.next_udp);
        self.next_udp = next;
        let handle = self.sockets.add(socket);
        self.udp_entries.push(UdpEntry {
            id,
            socket: handle,
        });
        Ok((id, port))
    }
    /// Enqueue one outbound IPv4 UDP datagram for transmission on the next poll.
    pub fn udp_send_to(&mut self, id: UdpSocket, dst: Endpoint, payload: &[u8]) -> Result<(), Error> {
        if self.control_only() { return Err(Error::InvalidEndpoint); }
        let i = self.udp_index(id)?;
        if !valid_udp_destination(dst.address)
            || dst.port == 0
            || payload.len() > MAX_UDP_PAYLOAD_BYTES
        {
            return Err(Error::InvalidEndpoint);
        }
        if self.dhcp.is_some() && self.config.address == [0; 4] {
            return Err(Error::WouldBlock);
        }
        let endpoint = IpEndpoint::new(IpAddress::Ipv4(Ipv4Address::from(dst.address)), dst.port);
        let socket = self.sockets.get_mut::<udp::Socket>(self.udp_entries[i].socket);
        socket
            .send_slice(payload, endpoint)
            .map_err(|err| match err {
                udp::SendError::BufferFull => Error::WouldBlock,
                udp::SendError::Unaddressable => Error::InvalidEndpoint,
            })
    }
    /// Dequeue the next received IPv4 UDP datagram into `out`, returning its
    /// source endpoint and copied byte count, or `Ok(None)` if no datagram is queued.
    pub fn udp_recv_from(
        &mut self,
        id: UdpSocket,
        out: &mut [u8],
    ) -> Result<Option<(Endpoint, usize)>, Error> {
        let i = self.udp_index(id)?;
        let socket = self.sockets.get_mut::<udp::Socket>(self.udp_entries[i].socket);
        if !socket.can_recv() {
            return Ok(None);
        }
        let Ok((payload, meta)) = socket.recv() else {
            return Ok(None);
        };
        let IpAddress::Ipv4(addr) = meta.endpoint.addr;
        let copied = payload.len().min(out.len());
        out[..copied].copy_from_slice(&payload[..copied]);
        Ok(Some((
            Endpoint {
                address: addr.octets(),
                port: meta.endpoint.port,
            },
            copied,
        )))
    }
    /// Returns true if at least one inbound UDP datagram is queued on `id`.
    pub fn udp_can_recv(&self, id: UdpSocket) -> Result<bool, Error> {
        let i = self.udp_index(id)?;
        Ok(self
            .sockets
            .get::<udp::Socket>(self.udp_entries[i].socket)
            .can_recv())
    }
    /// Close and remove a UDP socket, immediately releasing its bound local port.
    pub fn close_udp(&mut self, id: UdpSocket) -> Result<(), Error> {
        let i = self.udp_index(id)?;
        let entry = self.udp_entries.swap_remove(i);
        self.sockets.remove(entry.socket);
        Ok(())
    }
    /// One bounded driver completion pass, <=16 stack tokens and <=8 TX attempts.
    /// Busy retains the exact unsent frame; hard driver errors are surfaced.
    pub fn poll(&mut self, device: &mut impl NetworkDevice, now_ms: u64) -> Result<(), Error> {
        self.poll_observed(device,now_ms,|_,_|{})
    }

    pub fn poll_observed(&mut self, device:&mut impl NetworkDevice, now_ms:u64,
        mut observe:impl FnMut(bool,&[u8]))->Result<(),Error> {
        let now = self.time(now_ms)?;
        if device.mac_address() != self.mac {
            return Err(Error::InvalidConfig);
        }
        self.tick_tcp();
        self.adapter.offload = device.checksum_offload();
        let queued=self.adapter.rx.len();
        device
            .poll(WORK, &mut self.adapter)
            .map_err(Error::Device)?;
        if let Some(policy) = self.maintenance {
            self.adapter.rx.retain(|frame| policy.permits(frame.as_ref().bytes(), false));
        }
        for frame in self.adapter.rx.iter().skip(queued) {observe(false,frame.as_ref().bytes());}
        for query in &mut self.dns_entries { query.poll(&mut self.sockets, now_ms); }
        self.poll_stack(now);
        for query in &mut self.dns_entries { query.poll(&mut self.sockets, now_ms); }
        self.update_lease()?;
        if let Some(client) = self.time_client.as_mut() {
            client.poll(&mut self.sockets, now_ms, self.config.address != [0; 4]);
        }
        if let Some(mut service) = self.service.take() {
            self.service_at = Some(service.drive(self, now_ms));
            self.service = Some(service);
            // Packetize any challenge or control response queued by `service.drive()`
            // into `self.adapter.tx` immediately so it goes out in this same poll.
            self.poll_stack(now);
        }
        // Apply after service.drive: the mode can change during this poll,
        // with outbound frames from other sockets already queued.
        if let Some(policy) = self.maintenance {
            self.adapter.tx.retain(|frame| policy.permits(frame.as_ref().bytes(), true));
        }
        let mut sent_any = false;
        let tx_budget = self.adapter.tx.len().min(adapter::FRAMES);
        for idx in 0..tx_budget {
            let Some(frame) = self.adapter.tx.front() else {
                break;
            };
            let more = idx + 1 < tx_budget;
            match device.transmit_more(frame.as_ref(), more) {
                Ok(()) => {
                    sent_any = true;
                    if self.config.address == [0; 4] && let Some(handle) = self.dhcp
                        && let Some((smoltcp::wire::DhcpMessageType::Discover, xid)) = dhcp_message(frame.as_ref().bytes()) {
                        // smoltcp has already scheduled this Discover's retry.
                        // Set the interval for the following unanswered Discover.
                        let socket = self.sockets.get_mut::<dhcpv4::Socket>(handle);
                        let mut retry = socket.get_retry_config();
                        let base = (retry.discover_timeout.total_millis() * 2).clamp(4000, 64000);
                        retry.discover_timeout = discover_interval(base, u64::from(xid));
                        socket.set_retry_config(retry);
                    }
                    observe(true,frame.as_ref().bytes());
                    self.tcp_transmitted();
                    self.adapter.tx.pop_front();
                }
                Err(aluminos_net::Error::Busy) => break,
                Err(e) => return Err(Error::Device(e)),
            }
        }
        if sent_any {
            device.flush_tx().map_err(Error::Device)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod port_tests {
    use super::*;
    #[test]
    fn complete_nonzero_namespace_wraps_and_only_real_exhaustion_blocks() {
        let mut cursor=1;
        for expected in 1..=u16::MAX {assert_eq!(available_port(&mut cursor,|_|false),Some(expected));}
        assert_eq!(cursor,1);
        let mut count=0;
        assert_eq!(available_port(&mut cursor,|port|{assert_ne!(port,0);count+=1;true}),None);
        assert_eq!(count,u32::from(u16::MAX));assert_eq!(cursor,1);
        assert_eq!(available_port(&mut cursor,|port|port!=u16::MAX),Some(u16::MAX));
        assert_eq!(cursor,1);
    }
    #[test]
    fn actual_tcp_tuples_share_ports_and_listeners_reserve_their_local_endpoint() {
        let address=Ipv4Address::new(10,0,2,15);let local=IpAddress::Ipv4(address);
        let a=Endpoint{address:[10,0,2,2],port:443};let b=Endpoint{address:[10,0,2,2],port:444};
        let c=Endpoint{address:[10,0,2,3],port:443};
        let mut adapter=Adapter::new().unwrap();
        let mut interface=Interface::new(InterfaceConfig::new(EthernetAddress([2,0,0,0,0,1]).into()),&mut adapter,Instant::from_millis(0));
        interface.update_ip_addrs(|addresses|addresses.push(IpCidr::new(local,24)).unwrap());
        let socket=||tcp::Socket::new(tcp::SocketBuffer::new(vec![0;16]),tcp::SocketBuffer::new(vec![0;16]));
        let mut sockets=SocketSet::new(vec![]);
        let mut first=socket();first.connect(interface.context(),(Ipv4Address::from(a.address),a.port),(address,1)).unwrap();
        let first=sockets.add(first);
        assert!(tcp_port_occupied(&sockets,local,a,1));
        assert!(!tcp_port_occupied(&sockets,local,b,1));assert!(!tcp_port_occupied(&sockets,local,c,1));
        let mut second=socket();second.connect(interface.context(),(Ipv4Address::from(b.address),b.port),(address,1)).unwrap();sockets.add(second);
        assert!(tcp_port_occupied(&sockets,local,b,1));
        sockets.get_mut::<tcp::Socket>(first).abort();
        assert!(!tcp_port_occupied(&sockets,local,a,1));assert!(tcp_port_occupied(&sockets,local,b,1));
        let mut listener=socket();listener.listen((address,2)).unwrap();sockets.add(listener);
        assert!(tcp_port_occupied(&sockets,local,a,2));assert!(tcp_port_occupied(&sockets,local,c,2));
        assert!(!tcp_port_occupied(&sockets,IpAddress::Ipv4(Ipv4Address::new(10,0,2,16)),a,2));
    }
}
