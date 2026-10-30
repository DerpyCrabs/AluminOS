#![no_std]
#![forbid(unsafe_code)]
//! Bounded direct-call IPv4/TCP service. Requires an allocator and periodic polling.
extern crate alloc;
mod adapter;
use adapter::{Adapter, WORK};
use alloc::{vec, vec::Vec};
use aluminos_net::{MacAddress, NetworkDevice};
use smoltcp::{
    iface::{Config as InterfaceConfig, Interface, SocketHandle, SocketSet},
    socket::{dns, tcp},
    time::{Duration, Instant},
    wire::{DnsQueryType, EthernetAddress, IpAddress, IpCidr, Ipv4Address},
};

pub const MAX_CONNECTIONS: usize = 4;
pub const BUFFER_BYTES: usize = 4096;
pub const MAX_DNS_QUERIES: usize = 4;
pub const DNS_TIMEOUT_MS: u64 = 10_000;
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub address: [u8; 4],
    pub prefix_len: u8,
    pub gateway: Option<[u8; 4]>,
    /// Must come from the platform's actual entropy source. Not a TLS RNG.
    pub random_seed: u64,
    pub connect_timeout_ms: u32,
}
#[derive(Clone, Copy, Debug)]
pub struct Endpoint {
    pub address: [u8; 4],
    pub port: u16,
}
/// Opaque identity scoped to its issuing Network, not an access-control capability.
/// Never mix handles from different Network instances. Reused slots reject old IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Connection(u64);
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
struct Entry {
    id: Connection,
    socket: SocketHandle,
    deadline: u64,
    established: bool,
    closing: bool,
    failed: bool,
}
struct DnsEntry {
    id: DnsQuery,
    server: [u8; 4],
    socket: SocketHandle,
    query: dns::QueryHandle,
    deadline: u64,
}
pub struct Network {
    interface: Interface,
    sockets: SocketSet<'static>,
    adapter: Adapter,
    entries: Vec<Entry>,
    dns_entries: Vec<DnsEntry>,
    next_dns: u64,
    config: Config,
    mac: MacAddress,
    now: u64,
    next: u64,
}
fn unicast(a: [u8; 4]) -> bool {
    a[0] != 0 && a[0] < 224 && a[0] != 127 && a != [255; 4]
}
fn instant(ms: u64) -> Result<Instant, Error> {
    // smoltcp stores microseconds in i64; leave arithmetic headroom.
    if ms > (i64::MAX as u64 / 2000) {
        return Err(Error::InvalidTime);
    }
    Ok(Instant::from_millis(ms as i64))
}
impl Network {
    pub fn new(config: Config, device: &impl NetworkDevice, now_ms: u64) -> Result<Self, Error> {
        let now = instant(now_ms)?;
        let mac = device.mac_address();
        if !unicast(config.address)
            || config.prefix_len > 32
            || config.connect_timeout_ms == 0
            || mac.0 == [0; 6]
            || mac.0[0] & 1 != 0
        {
            return Err(Error::InvalidConfig);
        }
        let cidr =
            smoltcp::wire::Ipv4Cidr::new(Ipv4Address::from(config.address), config.prefix_len);
        if let Some(g) = config.gateway {
            if !unicast(g) || !cidr.contains_addr(&Ipv4Address::from(g)) {
                return Err(Error::InvalidConfig);
            }
        }
        let mut adapter = Adapter::new();
        let mut cfg = InterfaceConfig::new(EthernetAddress(mac.0).into());
        cfg.random_seed = config.random_seed;
        let mut interface = Interface::new(cfg, &mut adapter, now);
        interface.update_ip_addrs(|addrs| {
            addrs.push(IpCidr::Ipv4(cidr)).expect("one address");
        });
        if let Some(g) = config.gateway {
            interface
                .routes_mut()
                .add_default_ipv4_route(Ipv4Address::from(g))
                .map_err(|_| Error::InvalidConfig)?;
        }
        Ok(Self {
            interface,
            sockets: SocketSet::new(vec![]),
            adapter,
            entries: Vec::with_capacity(MAX_CONNECTIONS),
            dns_entries: Vec::with_capacity(MAX_DNS_QUERIES),
            next_dns: 1,
            config,
            mac,
            now: now_ms,
            next: 1,
        })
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
        self.time(now_ms)?;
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
        if self.dns_entries.len() == MAX_DNS_QUERIES {
            return Err(Error::Capacity);
        }
        let next = self.next_dns.checked_add(1).ok_or(Error::Exhausted)?;
        // smoltcp dispatches DNS replies to the first socket accepting the
        // resolver's source address, before matching the query port/ID. Queries
        // to one resolver must therefore share its bounded query-slot array.
        // Distinct resolvers keep distinct sockets and explicit routing policy.
        let existing = self.dns_entries.iter().find(|e| e.server == server).map(|e| e.socket);
        let socket = existing.unwrap_or_else(|| self.sockets.add(dns::Socket::new(
            &[IpAddress::Ipv4(Ipv4Address::from(server))], (0..MAX_DNS_QUERIES).map(|_|None).collect::<Vec<_>>())));
        let query = match self.sockets.get_mut::<dns::Socket>(socket)
            .start_query(self.interface.context(), host, DnsQueryType::A) {
            Ok(query) => query,
            Err(_) => {
                if existing.is_none() { self.sockets.remove(socket); }
                return Err(Error::InvalidName);
            }
        };
        let id = DnsQuery(self.next_dns);
        self.next_dns = next;
        self.dns_entries.push(DnsEntry {
            id,
            server,
            socket,
            query,
            deadline: now_ms + DNS_TIMEOUT_MS,
        });
        Ok(id)
    }
    /// Pending is Ok(None). A terminal result (including failure/timeout) removes
    /// the query/socket; subsequent use of that identity is InvalidQuery. Bounds
    /// elapsed time from start, including time waiting on a busy device.
    pub fn resolve_result(&mut self, id: DnsQuery, now_ms: u64) -> Result<Option<[u8; 4]>, Error> {
        self.time(now_ms)?;
        let index = self
            .dns_entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(Error::InvalidQuery)?;
        let entry = &self.dns_entries[index];
        let timed_out = now_ms >= entry.deadline;
        let result = if timed_out {
            Err(Error::DnsTimeout)
        } else {
            match self
                .sockets
                .get_mut::<dns::Socket>(entry.socket)
                .get_query_result(entry.query)
            {
                Err(dns::GetQueryResultError::Pending) => return Ok(None),
                Err(dns::GetQueryResultError::Failed) => Err(Error::DnsFailed),
                Ok(addresses) => addresses
                    .into_iter()
                    .find_map(|ip| match ip {
                        IpAddress::Ipv4(a) if unicast(a.octets()) => Some(a.octets()),
                        _ => None,
                    })
                    .map(Some)
                    .ok_or(Error::DnsFailed),
            }
        };
        self.retire_dns(index, timed_out);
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
        self.retire_dns(index, true);
        Ok(())
    }
    fn retire_dns(&mut self, index: usize, cancel: bool) {
        let entry = self.dns_entries.remove(index);
        if cancel { self.sockets.get_mut::<dns::Socket>(entry.socket).cancel_query(entry.query); }
        if !self.dns_entries.iter().any(|e| e.socket == entry.socket) {
            self.sockets.remove(entry.socket);
        }
    }
    pub fn connect(&mut self, endpoint: Endpoint, now_ms: u64) -> Result<Connection, Error> {
        self.time(now_ms)?;
        if !unicast(endpoint.address) || endpoint.port == 0 {
            return Err(Error::InvalidEndpoint);
        }
        // Never reuse a local port within this instance (including after TIME_WAIT).
        if self.next > 16384 {
            return Err(Error::Exhausted);
        }
        if self.entries.len() == MAX_CONNECTIONS {
            let slot = self
                .entries
                .iter()
                .position(|e| {
                    self.sockets.get::<tcp::Socket>(e.socket).state() == tcp::State::Closed
                })
                .ok_or(Error::Capacity)?;
            let old = self.entries.remove(slot);
            self.sockets.remove(old.socket);
        }
        let mut socket = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0; BUFFER_BYTES]),
            tcp::SocketBuffer::new(vec![0; BUFFER_BYTES]),
        );
        socket.set_timeout(Some(Duration::from_millis(
            self.config.connect_timeout_ms as u64,
        )));
        socket
            .connect(
                self.interface.context(),
                (Ipv4Address::from(endpoint.address), endpoint.port),
                49151 + self.next as u16,
            )
            .map_err(|_| Error::InvalidEndpoint)?;
        let id = Connection(self.next);
        self.next += 1;
        let handle = self.sockets.add(socket);
        self.entries.push(Entry {
            id,
            socket: handle,
            deadline: now_ms + self.config.connect_timeout_ms as u64,
            established: false,
            closing: false,
            failed: false,
        });
        Ok(id)
    }
    pub fn state(&self, id: Connection) -> Result<State, Error> {
        let e = &self.entries[self.index(id)?];
        let s = self.sockets.get::<tcp::Socket>(e.socket);
        Ok(if e.failed {
            State::Failed
        } else {
            match s.state() {
                tcp::State::SynSent | tcp::State::SynReceived => State::Connecting,
                tcp::State::Established => State::Connected,
                tcp::State::Closed => {
                    if e.closing {
                        State::Closed
                    } else {
                        State::Failed
                    }
                }
                _ => State::Closing,
            }
        })
    }
    /// Readiness hint only: no queue mutation, delivery claim or buffer transfer.
    pub fn write_ready(&self, id: Connection, bytes: usize) -> Result<bool, Error> {
        let socket = self.sockets.get::<tcp::Socket>(self.entries[self.index(id)?].socket);
        Ok(socket.may_send() && socket.can_send()
            && bytes <= socket.send_capacity() - socket.send_queue())
    }
    /// Soft stack deadline; callers must also arrange ingress notification or a
    /// finite device poll. Persistent driver Busy may keep this immediately due.
    pub fn poll_at(&mut self, now_ms: u64) -> Result<Option<u64>, Error> {
        let now = self.time(now_ms)?;
        if !self.adapter.rx.is_empty() || !self.adapter.tx.is_empty() {
            return Ok(Some(now_ms));
        }
        Ok(self.interface.poll_at(now, &self.sockets)
            .map(|at| at.total_millis().max(0) as u64))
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
    pub fn receive(&mut self, id: Connection) -> Result<Received, Error> {
        let i = self.index(id)?;
        let s = self.sockets.get_mut::<tcp::Socket>(self.entries[i].socket);
        if s.can_recv() {
            return s
                .recv(|bytes| (bytes.len(), Received::Bytes(bytes.to_vec())))
                .map_err(|_| Error::Closed);
        }
        if self.entries[i].failed {
            return Err(Error::Closed);
        }
        if matches!(s.state(), tcp::State::SynSent | tcp::State::SynReceived) {
            return Ok(Received::Pending);
        }
        Ok(if s.may_recv() {
            Received::Pending
        } else {
            Received::End
        })
    }
    /// Immediately abandon and remove a connection and its TCP buffers. No FIN
    /// or RST delivery guarantee; frames already queued in the adapter/device
    /// cannot be recalled. The ID/local port remains spent. Caller serializes
    /// access and holds its allocator/IRQ mask across this call and its drops.
    pub fn release(&mut self, id: Connection) -> Result<(), Error> {
        let index = self.index(id)?;
        let entry = self.entries.remove(index);
        self.sockets.get_mut::<tcp::Socket>(entry.socket).abort();
        self.sockets.remove(entry.socket);
        Ok(())
    }
    /// Initiate graceful FIN after queued bytes; continue polling until terminal state.
    pub fn close(&mut self, id: Connection) -> Result<(), Error> {
        let i = self.index(id)?;
        self.entries[i].closing = true;
        self.sockets
            .get_mut::<tcp::Socket>(self.entries[i].socket)
            .close();
        Ok(())
    }
    /// One bounded driver completion pass, <=16 stack tokens and <=8 TX attempts.
    /// Busy retains the exact unsent frame; hard driver errors are surfaced.
    pub fn poll(&mut self, device: &mut impl NetworkDevice, now_ms: u64) -> Result<(), Error> {
        let now = self.time(now_ms)?;
        if device.mac_address() != self.mac {
            return Err(Error::InvalidConfig);
        }
        device
            .poll(WORK, &mut self.adapter)
            .map_err(Error::Device)?;
        self.adapter.remaining = WORK;
        self.interface
            .poll(now, &mut self.adapter, &mut self.sockets);
        for _ in 0..adapter::FRAMES {
            let Some(frame) = self.adapter.tx.front() else {
                break;
            };
            match device.transmit(frame.as_ref()) {
                Ok(()) => {
                    self.adapter.tx.pop_front();
                }
                Err(aluminos_net::Error::Busy) => break,
                Err(e) => return Err(Error::Device(e)),
            }
        }
        for e in &mut self.entries {
            let s = self.sockets.get_mut::<tcp::Socket>(e.socket);
            if s.state() == tcp::State::Established {
                e.established = true;
            }
            if !e.established && !e.closing && now_ms >= e.deadline {
                s.abort();
                e.failed = true;
            }
            if s.state() == tcp::State::Closed && !e.closing {
                e.failed = true;
            }
        }
        Ok(())
    }
}
