//! Persistent, memory-backed native HTTPS ownership. No foreign callbacks run here.
//!
//! Caller exclusively owns this state and supplies an allocator valid during
//! construction, every call and every drop, including returned/rejected values.
//! The SMP kernel allocator provides explicit exclusion; pure HTTP/TLS work does
//! not require a blanket IRQ mask. Device adapters retain their own critical
//! sections. Deliver owned events later on the engine owner, outside mutation.
//! Normal shutdown returns terminal events. A failed owned operation must drop
//! its entire Manager and use an independent supervisor for terminal publication;
//! never call shutdown on partially mutated state after catching a panic.
use crate::{Header, gzip::ContentResponse as Response};
use alloc::{collections::VecDeque, string::String, vec::Vec};
use aluminos_net::NetworkDevice;
use aluminos_network::{Connection, DnsQuery, Endpoint, Network, Received, State as TcpState};
use aluminos_tls::{Client, EncryptedInput, Plaintext, Runtime, State as TlsState, TimeSource};

/// Defaults for explicitly selected bounded-policy owners.
pub const MAX_SESSIONS: usize = 32;
/// Total accepted live and queued requests for Manager::new_bounded.
pub const MAX_QUEUED_REQUESTS: usize = 256;

/// Caller-authenticated mapping, never DNS guessed from an untrusted URL.
/// Authority's DNS host must match server_name. Its optional logical port need
/// not equal endpoint.port: reviewed routes may translate ports. Caller must
/// authorize that mapping before start; this type is not an access capability.
pub struct Route {
    pub server_name: String,
    pub authority: Vec<u8>,
    pub endpoint: Endpoint,
}
pub struct Request {
    pub method: Vec<u8>,
    pub path: Vec<u8>,
    pub headers: Vec<Header>,
    pub body: Vec<u8>,
}
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Zero disables the acceptance-relative deadline (with max_polls=0).
    pub timeout_ms: u32,
    /// Zero disables the stalled-clock poll quota (with timeout_ms=0).
    pub max_polls: u32,
    pub max_body: usize,
}
impl Limits {
    /// Browser operations have no OS-imposed application deadline or body quota.
    /// Explicit cancellation and genuine transport/protocol failure still retire
    /// ownership normally. Finite callers retain the existing field policy.
    pub const fn unbounded() -> Self { Self { timeout_ms: 0, max_polls: 0, max_body: usize::MAX } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId(u64);
impl RequestId {
    pub fn get(self) -> u64 {
        self.0
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Capacity,
    Exhausted,
    InvalidRoute,
    InvalidLimits,
    InvalidTime,
    Timeout,
    Cancelled,
    Http(crate::Error),
    Network(aluminos_network::Error),
    Tls(aluminos_tls::Error),
}
#[derive(Debug, PartialEq)]
pub enum Event {
    Destination { id: RequestId, answer: aluminos_network::dns_answer::DestinationAnswer },
    /// One fresh transport attempt; same request ID and original budgets.
    /// Diagnostic only, never a response or a second acceptance/completion.
    Retrying { id: RequestId, error: Error },
    /// Terminal TLS error after an exactly framed authenticated HTTP response.
    /// Diagnostic only: the failed record contributes no bytes, TLS is Failed,
    /// and the connection is released. This is never another completion.
    TlsFailure { id: RequestId, error: aluminos_tls::Error },
    Headers {
        id: RequestId,
        status: u16,
        headers: Vec<Header>,
    },
    Body {
        id: RequestId,
        bytes: Vec<u8>,
    },
    Finish {
        id: RequestId,
        result: Result<(), Error>,
    },
}
struct Ciphertext {
    chunks: VecDeque<Vec<u8>>,
    bytes: usize,
}
impl Ciphertext {
    fn new() -> Self {
        Self {
            chunks: VecDeque::new(),
            bytes: 0,
        }
    }
    fn append(&mut self, bytes: Vec<u8>) -> Result<(), Error> {
        self.bytes = self.bytes.checked_add(bytes.len()).ok_or(Error::Capacity)?;
        let count = bytes.len() / aluminos_network::BUFFER_BYTES + usize::from(bytes.len() % aluminos_network::BUFFER_BYTES != 0);
        self.chunks.try_reserve(count).map_err(|_| Error::Capacity)?;
        for chunk in bytes.chunks(aluminos_network::BUFFER_BYTES) {
            let mut owned = Vec::new();
            owned.try_reserve_exact(chunk.len()).map_err(|_| Error::Capacity)?;
            owned.extend_from_slice(chunk);
            self.chunks.push_back(owned);
        }
        Ok(())
    }
    fn send_one(&mut self, network: &mut Network, connection: Connection) -> Result<(), Error> {
        if let Some(chunk) = self.chunks.pop_front() {
            let len = chunk.len();
            match network.write(connection, chunk) {
                Ok(()) => self.bytes -= len,
                Err(e) if e.error == aluminos_network::Error::WouldBlock => {
                    self.chunks.push_front(e.bytes)
                }
                Err(e) => return Err(Error::Network(e.error)),
            }
        }
        Ok(())
    }
}
#[derive(Clone, Copy)]
enum Transport {
    Resolving { query: DnsQuery, port: u16 },
    FixedDestination(Endpoint),
    AwaitingDecision,
    Approved,
    Connected(Connection),
    // DNS terminal results consume the query before TCP creation can fail.
    Unbound,
}
// Give another DNS address a turn if TCP/TLS setup makes no progress.
const ALTERNATE_ADDRESS_DELAY_MS: u64 = 3_000;
struct ConnectTunnel {
    request: Vec<u8>,
    response: Vec<u8>,
    sent: bool,
    established: bool,
}

impl ConnectTunnel {
    fn new(target: &str) -> Self {
        Self {
            request: alloc::format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").into_bytes(),
            response: Vec::new(),
            sent: false,
            established: false,
        }
    }

    fn advance(&mut self, network: &mut Network, connection: Connection) -> Result<bool, Error> {
        if self.established { return Ok(true); }
        if !self.sent {
            match network.write(connection, self.request.clone()) {
                Ok(()) => self.sent = true,
                Err(e) if e.error == aluminos_network::Error::WouldBlock => return Ok(false),
                Err(e) => return Err(Error::Network(e.error)),
            }
        }
        let remaining = 16384 - self.response.len();
        if remaining == 0 { return Err(Error::Http(crate::Error::Limit)); }
        match network.receive_up_to(connection, remaining).map_err(Error::Network)? {
            Received::Pending => return Ok(false),
            Received::End => return Err(Error::Http(crate::Error::Incomplete)),
            Received::Bytes(bytes) => self.response.extend_from_slice(&bytes),
        }
        let Some(end) = self.response.windows(4).position(|w| w == b"\r\n\r\n") else { return Ok(false); };
        let line_end = self.response.windows(2).position(|w| w == b"\r\n").ok_or(Error::Http(crate::Error::Invalid))?;
        let status_line = &self.response[..line_end];
        let status = status_line.split(|b| *b == b' ').nth(1).unwrap_or_default();
        if end + 4 != self.response.len() || !(self.response.starts_with(b"HTTP/1.1 ") || self.response.starts_with(b"HTTP/1.0 "))
            || status.len() != 3 || status[0] != b'2' || !status.iter().all(u8::is_ascii_digit) {
            return Err(Error::Http(crate::Error::Invalid));
        }
        self.established = true;
        self.response.clear();
        Ok(true)
    }
}

mod ws_transport;
pub(crate) use ws_transport::WsClientSession;

struct ConnectionSetup {
    transport: Transport,
    needs_decision: bool,
    proxy_peer: Option<QueuedTarget>,
    tunnel: Option<ConnectTunnel>,
    endpoint: Option<Endpoint>,
    alternate_addresses: VecDeque<[u8; 4]>,
    setup_progress_ms: u64,
}
struct Session {
    setup: ConnectionSetup,
    id: RequestId,
    tls: Option<Client>,
    pending: Ciphertext,
    request: Vec<u8>,
    sent: usize,
    response: Response,
    response_limits: (usize, bool),
    deadline: Option<u64>,
    polls: Option<u32>,
    replayable: bool,
    response_started: bool,
    response_paused: bool,
    retried: bool,
}
/// IDs are scoped to this owner and never reused, including after shutdown.
/// Owns the network so connections cannot be mixed between stacks. Drop destroys
/// all storage; shutdown is required to obtain terminal events for live requests.
enum QueuedTarget {
    Fixed(Endpoint),
    Dns { server_name: String, dns_server: [u8; 4], port: u16 },
}
impl QueuedTarget {
    fn start(&self, network: &mut Network, now_ms: u64, needs_decision: bool) -> Result<Transport, aluminos_network::Error> {
        match self {
            Self::Fixed(endpoint) if needs_decision => Ok(Transport::FixedDestination(*endpoint)),
            Self::Fixed(endpoint) => network.connect(*endpoint, now_ms).map(Transport::Connected),
            Self::Dns { server_name, dns_server, port } => network
                .start_resolve_ipv4(*dns_server, server_name, now_ms)
                .map(|query| Transport::Resolving { query, port: *port }),
        }
    }
}

struct Queued {
    session: Session,
    target: QueuedTarget,
}
pub struct Manager {
    network: Network,
    tls_cache: aluminos_tls::ClientCache,
    sessions: Vec<Session>,
    queued: VecDeque<Queued>,
    next: u64,
    now: u64,
    bounded: bool,
}
impl Manager {
    pub(crate) fn network_mut(&mut self) -> &mut Network { &mut self.network }
    pub fn new(network: Network) -> Self {
        Self {
            network,
            tls_cache: aluminos_tls::ClientCache::default(),
            sessions: Vec::new(),
            queued: VecDeque::new(),
            next: 1,
            now: 0,
            bounded: false,
        }
    }
    /// Explicit fixed admission policy for resource-constrained callers/tests.
    pub fn new_bounded(network: Network) -> Self {
        let mut manager = Self::new(network);
        manager.bounded = true;
        manager
    }
    fn transport_capacity(&self) -> usize { if self.bounded { MAX_SESSIONS } else { usize::MAX } }
    pub fn active(&self) -> usize {
        self.sessions.len() + self.queued.len()
    }
    /// Err rejects the request before acceptance (no ID or terminal event).
    /// Ok transfers ownership and guarantees one Finish through poll/cancel/shutdown.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        route: Route,
        request: Request,
        trusted_roots: Vec<Vec<u8>>,
        time: &'static dyn TimeSource,
        runtime: &'static Runtime,
        limits: Limits,
        now_ms: u64,
    ) -> Result<RequestId, Error> {
        self.fixed_inner(route, request, trusted_roots, time, runtime, limits, now_ms, false, false)
    }
    /// Accept a caller-authenticated fixed Route into the same FIFO as
    /// queued DNS requests. No DNS query is made. TLS configuration/request validation happens
    /// before acceptance, and original deadlines/poll budgets include queue time.
    /// Ordinary owners grow from actual memory; bounded owners retain their explicit policy.
    /// Handshake entropy and ticket selection occur only after TCP connects;
    /// activation failures retire the accepted request with one Finish event.
    #[allow(clippy::too_many_arguments)]
    pub fn start_queued(&mut self, route: Route, request: Request,
        trusted_roots: Vec<Vec<u8>>, time: &'static dyn TimeSource,
        runtime: &'static Runtime, limits: Limits, now_ms: u64,
    ) -> Result<RequestId, Error> {
        self.fixed_inner(route, request, trusted_roots, time, runtime, limits, now_ms, true, false)
    }
    #[allow(clippy::too_many_arguments)]
    fn fixed_inner(&mut self, route: Route, request: Request,
        trusted_roots: Vec<Vec<u8>>, time: &'static dyn TimeSource,
        runtime: &'static Runtime, limits: Limits, now_ms: u64, queue: bool, needs_decision: bool,
    ) -> Result<RequestId, Error> {
        let deadline = self.acceptance_with_capacity(limits, now_ms,
            if queue { MAX_QUEUED_REQUESTS } else { MAX_SESSIONS })?;
        validate_route(&route)?;
        let head = request.method == b"HEAD";
        let replayable = head || request.method == b"GET";
        let bytes = session_request(
            &request.method,
            &request.path,
            &route.authority,
            &request.headers,
            &request.body,
        )
        .map_err(Error::Http)?;
        let tls = self.tls_cache.prepare(
            aluminos_tls::Config {
                trusted_roots,
                server_name: route.server_name,
                time,
            },
            runtime,
        )
        .map_err(Error::Tls)?;
        if queue && (route.endpoint.port == 0 || route.endpoint.address[0] == 0
            || route.endpoint.address[0] == 127 || route.endpoint.address[0] >= 224) {
            return Err(Error::Network(aluminos_network::Error::InvalidEndpoint));
        }
        if queue && now_ms > i64::MAX as u64 / 2000 {
            return Err(Error::Network(aluminos_network::Error::InvalidTime));
        }
        let mut wait = queue && (self.sessions.len() == self.transport_capacity() || !self.queued.is_empty());
        let transport = if wait { Transport::Unbound } else {
            match QueuedTarget::Fixed(route.endpoint).start(&mut self.network, now_ms, needs_decision) {
                Ok(transport) => transport,
                Err(aluminos_network::Error::WouldBlock) if queue => { wait = true; Transport::Unbound }
                Err(error) => return Err(Error::Network(error)),
            }
        };
        self.now = now_ms;
        let id = RequestId(self.next);
        self.next += 1;
        let session = Session {
            setup: ConnectionSetup {
                transport,
                needs_decision, proxy_peer: None,
                tunnel: None,
                endpoint: Some(route.endpoint),
                alternate_addresses: VecDeque::new(),
                setup_progress_ms: now_ms,
            },
            id,
            tls: Some(tls),
            pending: Ciphertext::new(),
            request: bytes,
            sent: 0,
            response: Response::new(limits.max_body, head),
            response_limits: (limits.max_body, head),
            deadline,
            polls: (limits.max_polls != 0).then_some(limits.max_polls),
            replayable,
            response_started: false,
            response_paused: false,
            retried: false,
        };
        if wait { self.queued.push_back(Queued { session, target: QueuedTarget::Fixed(route.endpoint) }); }
        else { self.sessions.push(session); }
        Ok(id)
    }
    /// Resolve an authorized DNS hostname asynchronously through the same Network
    /// owner, then connect using that address. DNS never changes the TLS identity
    /// or HTTP authority. Pending DNS shares the selected admission policy and
    /// any explicit start-relative deadline/poll budget; request and TLS setup reject before ID
    /// acceptance. Caller authorizes the hostname, authority, port and DNS server.
    #[allow(clippy::too_many_arguments)]
    pub fn start_resolving(
        &mut self,
        server_name: String,
        authority: Vec<u8>,
        port: u16,
        dns_server: [u8; 4],
        request: Request,
        trusted_roots: Vec<Vec<u8>>,
        time: &'static dyn TimeSource,
        runtime: &'static Runtime,
        limits: Limits,
        now_ms: u64,
    ) -> Result<RequestId, Error> {
        self.resolving_inner(
            server_name,
            authority,
            port,
            dns_server,
            request,
            trusted_roots,
            time,
            runtime,
            limits,
            now_ms,
            false, None, false, true,
        )
    }
    /// Accept an owned DNS request into a bounded FIFO when transport slots are
    /// occupied. IDs, deadlines and poll budgets begin at acceptance, not promotion.
    /// active() includes queued requests. Immediate start APIs retain their limits.
    #[allow(clippy::too_many_arguments)]
    pub fn start_queued_resolving(
        &mut self,
        server_name: String,
        authority: Vec<u8>,
        port: u16,
        dns_server: [u8; 4],
        request: Request,
        trusted_roots: Vec<Vec<u8>>,
        time: &'static dyn TimeSource,
        runtime: &'static Runtime,
        limits: Limits,
        now_ms: u64,
    ) -> Result<RequestId, Error> {
        self.resolving_inner(
            server_name,
            authority,
            port,
            dns_server,
            request,
            trusted_roots,
            time,
            runtime,
            limits,
            now_ms,
            true, None, false, true,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn start_destination(&mut self, destination: crate::worker::Destination, request: Request,
        roots: Vec<Vec<u8>>, time: &'static dyn TimeSource, runtime: &'static Runtime,
        limits: Limits, now_ms: u64) -> Result<RequestId, Error> {
        self.start_destination_with_policy(destination, request, roots, time, runtime, limits, now_ms, false)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_destination_with_policy(&mut self, destination: crate::worker::Destination, request: Request,
        roots: Vec<Vec<u8>>, time: &'static dyn TimeSource, runtime: &'static Runtime,
        limits: Limits, now_ms: u64, needs_decision: bool) -> Result<RequestId, Error> {
        use crate::worker::Destination;
        match destination {
            Destination::Resolved(route) => self.fixed_inner(route, request, roots, time, runtime, limits, now_ms, true, needs_decision),
            Destination::Resolve { server_name, authority, port, dns_server } => self.resolving_inner(
                server_name, authority, port, dns_server, request, roots, time, runtime, limits, now_ms, true, None, needs_decision, true),
            Destination::ResolvePlain { server_name, authority, port, dns_server } => self.resolving_inner(
                server_name, authority, port, dns_server, request, roots, time, runtime, limits, now_ms, true, None, needs_decision, false),
            Destination::HttpProxy { server_name, authority, port, proxy_host, proxy_port, dns_server } => self.resolving_inner(
                server_name, authority, port, dns_server, request, roots, time, runtime, limits, now_ms, true, Some((proxy_host, proxy_port)), needs_decision, true),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn resolving_inner(
        &mut self,
        server_name: String,
        authority: Vec<u8>,
        port: u16,
        dns_server: [u8; 4],
        request: Request,
        trusted_roots: Vec<Vec<u8>>,
        time: &'static dyn TimeSource,
        runtime: &'static Runtime,
        limits: Limits,
        now_ms: u64,
        queue: bool,
        proxy: Option<(String, u16)>,
        needs_decision: bool,
        use_tls: bool,
    ) -> Result<RequestId, Error> {
        let deadline = self.acceptance_with_capacity(
            limits,
            now_ms,
            if queue {
                MAX_QUEUED_REQUESTS
            } else {
                MAX_SESSIONS
            },
        )?;
        if port == 0 {
            return Err(Error::InvalidRoute);
        }
        if now_ms > i64::MAX as u64 / 2000 {
            return Err(Error::Network(aluminos_network::Error::InvalidTime));
        }
        // Reuse the established authority/name validation; no endpoint is used
        // until DNS completes. start(Route,...) retains its reviewed port mapping.
        let route = Route {
            server_name,
            authority,
            endpoint: Endpoint {
                address: dns_server,
                port,
            },
        };
        validate_route(&route)?;
        let head = request.method == b"HEAD";
        let replayable = head || request.method == b"GET";
        let bytes = session_request(
            &request.method,
            &request.path,
            &route.authority,
            &request.headers,
            &request.body,
        )
        .map_err(Error::Http)?;
        let tls = if use_tls {
            Some(
                self.tls_cache
                    .prepare(
                        aluminos_tls::Config {
                            trusted_roots,
                            server_name: route.server_name.clone(),
                            time,
                        },
                        runtime,
                    )
                    .map_err(Error::Tls)?,
            )
        } else {
            None
        };
        // Validate DNS inputs even when no Network slot is available. Matches
        // Network::start_resolve_ipv4 admission, without allocating a socket.
        let origin = route.server_name.clone();
        let origin_port = port;
        let (peer, port, tunnel) = if let Some((peer, proxy_port)) = proxy {
            if proxy_port == 0 { return Err(Error::InvalidRoute); }
            let target = alloc::format!("{}:{}", route.server_name, port);
            (peer, proxy_port, Some(ConnectTunnel::new(&target)))
        } else {
            (route.server_name, port, None)
        };
        let host = peer
            .strip_suffix('.')
            .unwrap_or(&peer);
        let fixed_endpoint = if (tunnel.is_some() || needs_decision || !use_tls) && host.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
            let address = host.parse::<core::net::Ipv4Addr>().map_err(|_| Error::InvalidRoute)?;
            Some(Endpoint { address: address.octets(), port })
        } else {
            None
        };
        if fixed_endpoint.is_none() && (dns_server[0] == 0
            || dns_server[0] == 127
            || dns_server[0] >= 224
            || dns_server == [255; 4])
        {
            return Err(Error::Network(aluminos_network::Error::InvalidEndpoint));
        }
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
            return Err(Error::Network(aluminos_network::Error::InvalidName));
        }
        let target = match fixed_endpoint {
            Some(endpoint) => QueuedTarget::Fixed(endpoint),
            None => QueuedTarget::Dns { server_name: peer, dns_server, port },
        };
        let (target, proxy_peer) = if needs_decision && tunnel.is_some() {
            let origin_target = match origin.parse::<core::net::Ipv4Addr>() {
                Ok(ip) => QueuedTarget::Fixed(Endpoint { address: ip.octets(), port: origin_port }),
                Err(_) => QueuedTarget::Dns { server_name: origin, dns_server, port: origin_port },
            };
            (origin_target, Some(target))
        } else {
            (target, None)
        };
        let mut wait = queue && (self.sessions.len() == self.transport_capacity() || !self.queued.is_empty());
        let transport = if wait {
            Transport::Unbound
        } else {
            match target.start(&mut self.network, now_ms, needs_decision) {
                Ok(transport) => transport,
                Err(aluminos_network::Error::WouldBlock) if queue => {
                    wait = true;
                    Transport::Unbound
                }
                Err(error) => return Err(Error::Network(error)),
            }
        };
        self.now = now_ms;
        let id = RequestId(self.next);
        self.next += 1;
        let session = Session {
            setup: ConnectionSetup {
                transport,
                needs_decision, proxy_peer,
                tunnel,
                endpoint: fixed_endpoint,
                alternate_addresses: VecDeque::new(),
                setup_progress_ms: now_ms,
            },
            id,
            tls,
            pending: Ciphertext::new(),
            request: bytes,
            sent: 0,
            response: Response::new(limits.max_body, head),
            response_limits: (limits.max_body, head),
            deadline,
            polls: (limits.max_polls != 0).then_some(limits.max_polls),
            replayable,
            response_started: false,
            response_paused: false,
            retried: false,
        };
        if wait {
            self.queued.push_back(Queued {
                session,
                target,
            });
        } else {
            self.sessions.push(session);
        }
        Ok(id)
    }
    fn acceptance_with_capacity(
        &mut self,
        limits: Limits,
        now_ms: u64,
        capacity: usize,
    ) -> Result<Option<u64>, Error> {
        if self.bounded && self.active() >= capacity {
            return Err(Error::Capacity);
        }
        if self.next == u64::MAX {
            return Err(Error::Exhausted);
        }
        if now_ms < self.now {
            return Err(Error::InvalidTime);
        }
        if (limits.timeout_ms == 0) != (limits.max_polls == 0) {
            return Err(Error::InvalidLimits);
        }
        let deadline = if limits.timeout_ms == 0 { None } else {
            Some(now_ms.checked_add(u64::from(limits.timeout_ms)).ok_or(Error::InvalidTime)?)
        };
        // Reserve before accepting an ID or acquiring transport ownership. Also
        // reserve space for every queued session's eventual promotion.
        self.sessions.try_reserve(self.queued.len().checked_add(1).ok_or(Error::Capacity)?)
            .map_err(|_| Error::Capacity)?;
        self.queued.try_reserve(1).map_err(|_| Error::Capacity)?;
        Ok(deadline)
    }
    /// Suspend response/TLS reads while preserving TCP maintenance and queued
    /// ciphertext writes. The bounded TCP receive window backpressures the peer;
    /// no decoded body is accumulated by polling a paused session. Existing
    /// finite deadlines still apply. Returns false after terminal retirement.
    pub fn set_response_paused(&mut self, id: RequestId, paused: bool) -> bool {
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
            session.response_paused = paused;
            return true;
        }
        if let Some(queued) = self.queued.iter_mut().find(|q| q.session.id == id) {
            queued.session.response_paused = paused;
            return true;
        }
        false
    }
    pub fn allow_destination(&mut self, id: RequestId) -> bool {
        let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) else { return false; };
        if !matches!(session.setup.transport, Transport::AwaitingDecision) { return false; }
        session.setup.needs_decision = false;
        session.setup.transport = Transport::Approved;
        true
    }

    /// Isolate a newly admitted request from cached TLS tickets before polling.
    /// Used by owners whose ABI does not yet convey a network partition key.
    pub fn disable_session_resumption(&mut self, id: RequestId) -> bool {
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
            return session
                .tls
                .as_mut()
                .map_or(true, |tls| tls.disable_resumption_before_handshake());
        }
        if let Some(queued) = self.queued.iter_mut().find(|q| q.session.id == id) {
            return queued
                .session
                .tls
                .as_mut()
                .map_or(true, |tls| tls.disable_resumption_before_handshake());
        }
        false
    }
    pub fn cancel(&mut self, id: RequestId) -> Option<Event> {
        if let Some(index) = self.sessions.iter().position(|s| s.id == id) {
            return Some(self.finish(index, Err(Error::Cancelled)));
        }
        let index = self.queued.iter().position(|q| q.session.id == id)?;
        self.queued.remove(index);
        Some(Event::Finish {
            id,
            result: Err(Error::Cancelled),
        })
    }
    pub fn shutdown(&mut self) -> Vec<Event> {
        self.tls_cache.clear();
        self.fail_all(Error::Cancelled)
    }
    pub(crate) fn fail_all(&mut self, error: Error) -> Vec<Event> {
        let mut events = Vec::new();
        while let Some(q) = self.queued.pop_front() {
            events.push(Event::Finish {
                id: q.session.id,
                result: Err(error.clone()),
            });
        }
        while !self.sessions.is_empty() {
            events.push(self.finish(0, Err(error.clone())));
        }
        events
    }
    fn finish(&mut self, index: usize, result: Result<(), Error>) -> Event {
        let session = self.sessions.remove(index);
        let id = session.id;
        // Drop the one privately owned DNS query or TCP connection, including
        // retained buffers. Frames already handed to a NIC cannot be recalled.
        let released = match session.setup.transport {
            Transport::Resolving { query, .. } => self.network.cancel_resolve(query),
            Transport::Connected(connection) => self.network.release(connection),
            Transport::Unbound | Transport::FixedDestination(_) | Transport::AwaitingDecision | Transport::Approved => Ok(()),
        };
        debug_assert!(released.is_ok());
        drop(session);
        Event::Finish { id, result }
    }
    /// Scheduling hint without consuming request polls or driving TLS. Local
    /// ciphertext must be writable, not merely retained behind TCP backpressure.
    pub fn poll_at(&mut self, now_ms: u64) -> Result<Option<u64>, Error> {
        if now_ms < self.now { return Err(Error::InvalidTime); }
        if !self.queued.is_empty() && self.sessions.len() < self.transport_capacity() {
            return Ok(Some(now_ms));
        }
        for session in &self.sessions {
            if matches!(session.setup.transport, Transport::FixedDestination(_) | Transport::Approved) { return Ok(Some(now_ms)); }
            if !session.response_paused
                && let (Transport::Connected(connection), Some(tunnel)) = (session.setup.transport, &session.setup.tunnel)
                && !tunnel.sent && self.network.write_ready(connection, tunnel.request.len()).unwrap_or(true)
            {
                return Ok(Some(now_ms));
            }
            if !session.response_paused && session.response.needs_drain() { return Ok(Some(now_ms)); }
            if let Transport::Connected(connection) = session.setup.transport
                && session.tls.is_none()
                && session.sent < session.request.len()
                && session.pending.chunks.is_empty()
                && self.network.state(connection) == Ok(TcpState::Connected)
            {
                return Ok(Some(now_ms));
            }
            if let Transport::Connected(connection) = session.setup.transport
                && !session.response_paused && session.pending.chunks.is_empty()
                && self.network.read_ready(connection).unwrap_or(true)
            {
                return Ok(Some(now_ms));
            }
            if let (Transport::Connected(connection), Some(bytes)) =
                (session.setup.transport, session.pending.chunks.front()) {
                // A stale handle requires normal step/error retirement; the
                // hint itself never changes the request's terminal outcome.
                if self.network.write_ready(connection, bytes.len()).unwrap_or(true) {
                    return Ok(Some(now_ms));
                }
            }
        }
        let network_wake = self.network.poll_at(now_ms).map_err(Error::Network)?;
        let setup_wake = self.sessions.iter().filter_map(Session::alternate_deadline).min();
        Ok(network_wake.into_iter().chain(setup_wake).min().map(|wake| wake.max(now_ms)))
    }
    /// One bounded NetworkDevice pass, then at most one send/receive/TLS advance
    /// and one application record per session. Returned events retain no borrows.
    /// Time is real caller monotonic milliseconds. Explicit finite policies may
    /// bound a stalled clock; unbounded browser requests never expire by poll count.
    pub fn poll(&mut self, device: &mut impl NetworkDevice, now_ms: u64) -> Vec<Event> {
        match self.poll_checked(device, now_ms) {
            Ok(events) => events,
            Err(error) => self.fail_all(error),
        }
    }
    pub(crate) fn poll_checked(&mut self, device: &mut impl NetworkDevice, now_ms: u64) -> Result<Vec<Event>, Error> {
        if now_ms < self.now {
            return Err(Error::InvalidTime);
        }
        self.now = now_ms;
        if let Err(e) = self.network.poll(device, now_ms) {
            return Err(Error::Network(e));
        }
        let mut events = Vec::new();
        // Waiting consumes exactly the same initial budget as an active session.
        let mut i = 0;
        while i < self.queued.len() {
            let s = &mut self.queued[i].session;
            if s.deadline.is_some_and(|deadline| now_ms >= deadline) || s.polls == Some(0) {
                let q = self.queued.remove(i).unwrap();
                events.push(Event::Finish {
                    id: q.session.id,
                    result: Err(Error::Timeout),
                });
            } else {
                if let Some(polls) = &mut s.polls { *polls -= 1; }
                i += 1;
            }
        }
        let mut i = 0;
        while i < self.sessions.len() {
            let s = &mut self.sessions[i];
            let expired = s.deadline.is_some_and(|deadline| now_ms >= deadline) || s.polls == Some(0);
            let try_alternate = !expired && s.alternate_deadline().is_some_and(|deadline| now_ms >= deadline);
            let result = if expired || try_alternate {
                Err(Error::Timeout)
            } else {
                if let Some(polls) = &mut s.polls { *polls -= 1; }
                s.step(&mut self.network, now_ms)
            };
            match result {
                Err(e) if try_alternate || self.sessions[i].can_retry(&e) => {
                    let s = &mut self.sessions[i];
                    events.push(Event::Retrying { id: s.id, error: e });
                    match s.retry(&mut self.network, now_ms) {
                        Ok(()) => i += 1,
                        Err(e) => events.push(self.finish(i, Err(e))),
                    }
                }
                Err(e) => events.push(self.finish(i, Err(e))),
                Ok(batch) => {
                    let done = self.sessions[i].response.complete();
                    events.extend(batch);
                    if done {
                        events.push(self.finish(i, Ok(())));
                    } else {
                        i += 1;
                    }
                }
            }
        }
        while self.sessions.len() < self.transport_capacity() {
            let Some(mut q) = self.queued.pop_front() else {
                break;
            };
            let promoted = q.target.start(&mut self.network, now_ms, q.session.setup.needs_decision);
            match promoted {
                Ok(transport) => {
                    q.session.setup.transport = transport;
                    self.sessions.push(q.session);
                }
                Err(aluminos_network::Error::WouldBlock) => { self.queued.push_front(q); break; }
                Err(e) => events.push(Event::Finish {
                    id: q.session.id,
                    result: Err(Error::Network(e)),
                }),
            }
        }
        Ok(events)
    }
}
fn validate_route(route: &Route) -> Result<(), Error> {
    let authority = core::str::from_utf8(&route.authority).map_err(|_| Error::InvalidRoute)?;
    let host = if let Some((host, port)) = authority.split_once(':') {
        if port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().ok().is_none_or(|p| p == 0)
        {
            return Err(Error::InvalidRoute);
        }
        host
    } else {
        authority
    };
    if host.is_empty() || !host.eq_ignore_ascii_case(&route.server_name) {
        return Err(Error::InvalidRoute);
    }
    Ok(())
}
fn session_request(method: &[u8], path: &[u8], authority: &[u8], headers: &[Header], body: &[u8]) -> Result<Vec<u8>, crate::Error> {
    let ranged = headers.iter().any(|h| h.name.eq_ignore_ascii_case(b"range"));
    crate::request_with_encoding(method, path, authority, headers, body, if ranged { b"identity" } else { b"gzip" })
}

impl Session {
    fn deliver(&self, batch: Vec<crate::Event>) -> Vec<Event> {
        let mut events = Vec::new();
        for event in batch {
            match event {
                crate::Event::Headers { status, headers } => events.push(Event::Headers {
                    id: self.id,
                    status,
                    headers,
                }),
                crate::Event::Body(bytes) => events.push(Event::Body { id: self.id, bytes }),
                crate::Event::Complete => (),
            }
        }
        events
    }
    fn alternate_deadline(&self) -> Option<u64> {
        (matches!(self.setup.transport, Transport::Connected(_))
            && !self.setup.alternate_addresses.is_empty()
            && self
                .tls
                .as_ref()
                .is_some_and(|tls| tls.state() == TlsState::Handshaking))
            .then(|| self.setup.setup_progress_ms.saturating_add(ALTERNATE_ADDRESS_DELAY_MS))
    }
    fn can_retry(&self, error: &Error) -> bool {
        // No authenticated response byte may be discarded or replayed. Before
        // any application write, all methods are safe; after that only GET/HEAD.
        (!self.retried || !self.setup.alternate_addresses.is_empty()) && !self.response_started && self.setup.endpoint.is_some()
            && matches!(self.setup.transport, Transport::Connected(_))
            && (self.sent == 0 || self.replayable)
            && matches!(error, Error::Network(aluminos_network::Error::Closed)
                | Error::Tls(aluminos_tls::Error::Closed) | Error::Http(crate::Error::Incomplete))
    }
    fn retry(&mut self, network: &mut Network, now_ms: u64) -> Result<(), Error> {
        self.retried = true;
        self.setup.setup_progress_ms = now_ms;
        let Transport::Connected(old) = self.setup.transport else { unreachable!() };
        network.release(old).map_err(Error::Network)?;
        self.setup.transport = Transport::Unbound;
        self.pending = Ciphertext::new();
        if let Some(tunnel) = &mut self.setup.tunnel {
            tunnel.sent = false;
            tunnel.established = false;
            tunnel.response.clear();
        }
        if let Some(tls) = &mut self.tls {
            *tls = tls.fresh_connection().map_err(Error::Tls)?;
        }
        self.response = Response::new(self.response_limits.0, self.response_limits.1);
        self.sent = 0;
        let mut endpoint = self.setup.endpoint.unwrap();
        if let Some(address) = self.setup.alternate_addresses.pop_front() { endpoint.address = address; }
        self.setup.endpoint = Some(endpoint);
        self.setup.transport = Transport::Connected(network.connect(endpoint, now_ms)
            .map_err(Error::Network)?);
        // Deliberately retain deadline, remaining polls, request bytes and ID.
        Ok(())
    }
    fn step(&mut self, network: &mut Network, now_ms: u64) -> Result<Vec<Event>, Error> {
        let connection = match self.setup.advance(network, now_ms)? {
            SetupProgress::Pending => return Ok(Vec::new()),
            SetupProgress::Decision(answer) => return Ok(alloc::vec![Event::Destination { id: self.id, answer }]),
            SetupProgress::Connected(connection) => connection,
        };
        if self.response.needs_drain() {
            if self.response_paused { return Ok(Vec::new()); }
            let batch = self.response.drain().map_err(Error::Http)?;
            return Ok(self.deliver(batch));
        }
        self.pending.send_one(network, connection)?;
        let tcp = network.state(connection).map_err(Error::Network)?;
        if matches!(tcp, TcpState::Closed | TcpState::Failed) {
            return Err(Error::Network(aluminos_network::Error::Closed));
        }
        if tcp == TcpState::Connecting || !self.pending.chunks.is_empty() {
            return Ok(Vec::new());
        }
        if self.response_paused { return Ok(Vec::new()); }
        if let Some(tunnel) = &mut self.setup.tunnel && !tunnel.advance(network, connection)? { return Ok(Vec::new()); }
        if self.tls.is_none() {
            if self.sent < self.request.len() {
                let end = self
                    .request
                    .len()
                    .min(self.sent + aluminos_network::BUFFER_BYTES);
                let chunk = crate::copy(&self.request[self.sent..end]).map_err(Error::Http)?;
                self.pending.append(chunk)?;
                self.sent = end;
                self.pending.send_one(network, connection)?;
                return Ok(Vec::new());
            }
            let bytes = match network.receive_up_to(connection, 16384).map_err(Error::Network)? {
                Received::Bytes(bytes) => bytes,
                Received::Pending => Vec::new(),
                Received::End => {
                    self.response.eof().map_err(Error::Http)?;
                    return Ok(Vec::new());
                }
            };
            if !bytes.is_empty() {
                self.setup.setup_progress_ms = now_ms;
                self.response_started = true;
            }
            let batch = self.response.feed(&bytes).map_err(Error::Http)?;
            return Ok(self.deliver(batch));
        }
        let credit = self.tls.as_ref().unwrap().input_capacity();
        if credit == 0 { return Err(Error::Tls(aluminos_tls::Error::Capacity)); }
        let bytes = match network.receive_up_to(connection, credit).map_err(Error::Network)? {
            Received::Bytes(bytes) => bytes,
            Received::Pending => Vec::new(),
            Received::End => {
                let tls = self.tls.as_mut().unwrap();
                let state = tls.state();
                tls.transport_eof().map_err(|error| {
                    if state == TlsState::Connected && error == aluminos_tls::Error::Closed {
                        Error::Http(crate::Error::Incomplete)
                    } else {
                        Error::Tls(error)
                    }
                })?;
                self.response.eof().map_err(Error::Http)?;
                return Ok(Vec::new());
            }
        };
        if !bytes.is_empty() { self.setup.setup_progress_ms = now_ms; }
        let (progress, terminal_error) = match self.tls.as_mut().unwrap().advance_preserving(EncryptedInput(bytes)) {
            Ok(progress) => (progress, None),
            Err(failure) => (aluminos_tls::Progress {
                encrypted: aluminos_tls::EncryptedOutput(Vec::new()),
                plaintext: failure.plaintext, state: TlsState::Failed,
            }, Some(failure.error)),
        };
        self.pending.append(progress.encrypted.0)?;
        self.response_started |= !progress.plaintext.0.is_empty();
        if !progress.plaintext.0.is_empty() && self.sent == 0 {
            return Err(Error::Http(crate::Error::Invalid));
        }
        let batch = self.response.feed(&progress.plaintext.0).map_err(Error::Http)?;
        let mut events = self.deliver(batch);
        if self.response.framed() {
            // Only authenticated prefix bytes can establish exact HTTP framing.
            // Report the terminal TLS error separately before the sole Finish;
            // the failed connection is released and never reused.
            if let Some(error) = terminal_error {
                events.push(Event::TlsFailure { id: self.id, error });
            }
            return Ok(events);
        }
        if let Some(error) = terminal_error { return Err(Error::Tls(error)); }
        if matches!(
            progress.state,
            TlsState::PeerClosed | TlsState::Closed | TlsState::Failed
        ) {
            return Err(Error::Http(crate::Error::Incomplete));
        }
        if progress.state == TlsState::Connected && self.sent < self.request.len() {
            let end = self
                .request
                .len()
                .min(self.sent + aluminos_tls::MAX_PLAINTEXT);
            let encrypted = self
                .tls
                .as_mut()
                .unwrap()
                .write(Plaintext(crate::copy(&self.request[self.sent..end]).map_err(Error::Http)?))
                .map_err(|e| Error::Tls(e.error))?;
            self.pending.append(encrypted.0)?;
            self.sent = end;
        }
        Ok(events)
    }
}

enum SetupProgress { Pending, Decision(aluminos_network::dns_answer::DestinationAnswer), Connected(Connection) }
impl ConnectionSetup {
    fn advance(&mut self, network: &mut Network, now_ms: u64) -> Result<SetupProgress, Error> {
        match self.transport {
            Transport::FixedDestination(endpoint) => {
                self.endpoint = Some(endpoint);
                self.transport = Transport::AwaitingDecision;
                return Ok(SetupProgress::Decision( aluminos_network::dns_answer::DestinationAnswer {
                    aliases: Vec::new(), addresses: alloc::vec![endpoint.address],
                }));
            }
            Transport::AwaitingDecision => return Ok(SetupProgress::Pending),
            Transport::Approved => {
                let endpoint = self.endpoint.ok_or(Error::InvalidRoute)?;
                let target = if let Some(peer) = self.proxy_peer.take() {
                    // CONNECT the approved origin IP through the configured proxy. TLS
                    // and HTTP retain the original server name and authority.
                    let address = core::net::Ipv4Addr::from(endpoint.address);
                    self.tunnel = Some(ConnectTunnel::new(&alloc::format!("{address}:{}", endpoint.port)));
                    self.alternate_addresses.clear();
                    self.endpoint = match &peer { QueuedTarget::Fixed(peer) => Some(*peer), _ => None };
                    peer
                } else {
                    QueuedTarget::Fixed(endpoint)
                };
                self.transport = target.start(network, now_ms, false).map_err(Error::Network)?;
                self.setup_progress_ms = now_ms;
                return Ok(SetupProgress::Pending);
            }
            Transport::Resolving { query, port } => {
                let result = network.resolve_destination(query, now_ms);
                if matches!(result, Ok(None)) {
                    return Ok(SetupProgress::Pending);
                }
                // Every terminal DNS result consumes its query. Record that
                // ownership transition before a failed result/connect can exit.
                self.transport = Transport::Unbound;
                let answer = result
                    .map_err(Error::Network)?
                    .ok_or(Error::Network(aluminos_network::Error::DnsFailed))?;
                self.setup_progress_ms = now_ms;
                self.alternate_addresses = answer.addresses.iter().copied().collect();
                let address = self.alternate_addresses.pop_front().ok_or(Error::Network(aluminos_network::Error::DnsFailed))?;
                let endpoint = Endpoint { address, port };
                if self.needs_decision {
                    self.endpoint = Some(endpoint);
                    self.transport = Transport::AwaitingDecision;
                    return Ok(SetupProgress::Decision(answer));
                }
                let connection = network
                    .connect(endpoint, now_ms)
                    .map_err(Error::Network)?;
                self.transport = Transport::Connected(connection);
                self.endpoint = Some(endpoint);
                return Ok(SetupProgress::Pending);
            }
            Transport::Connected(connection) => Ok(SetupProgress::Connected(connection)),
            Transport::Unbound => return Err(Error::Network(aluminos_network::Error::Closed)),
        }
    }
}
