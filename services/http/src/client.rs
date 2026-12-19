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
use crate::{Header, http_ffi as ffi, worker::Destination};
use alloc::{collections::VecDeque, string::String, vec::Vec};
use aluminos_net::NetworkDevice;
use aluminos_network::{Connection, DnsQuery, Endpoint, Network, Received, State as TcpState};
use aluminos_network::{Error as NetError, dns_answer::DestinationAnswer};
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
    pub const fn unbounded() -> Self {
        Self {
            timeout_ms: 0,
            max_polls: 0,
            max_body: usize::MAX,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId(u64);
impl RequestId {
    pub(crate) fn from_raw(id: usize) -> Self {
        Self(id as u64)
    }
    fn raw(self) -> usize {
        self.0 as usize
    }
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
    Destination {
        id: RequestId,
        answer: aluminos_network::dns_answer::DestinationAnswer,
    },
    /// One fresh transport attempt; same request ID and original budgets.
    /// Diagnostic only, never a response or a second acceptance/completion.
    Retrying {
        id: RequestId,
        error: Error,
    },
    /// Terminal TLS error after an exactly framed authenticated HTTP response.
    /// Diagnostic only: the failed record contributes no bytes, TLS is Failed,
    /// and the connection is released. This is never another completion.
    TlsFailure {
        id: RequestId,
        error: aluminos_tls::Error,
    },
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
        let count = bytes.len() / aluminos_network::BUFFER_BYTES
            + usize::from(bytes.len() % aluminos_network::BUFFER_BYTES != 0);
        self.chunks
            .try_reserve(count)
            .map_err(|_| Error::Capacity)?;
        for chunk in bytes.chunks(aluminos_network::BUFFER_BYTES) {
            let mut owned = Vec::new();
            owned
                .try_reserve_exact(chunk.len())
                .map_err(|_| Error::Capacity)?;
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

const WAIT: u32 = 1;
const RESOLVE: u32 = 2;
const FIXED: u32 = 3;
const DECIDE: u32 = 4;
const APPROVED: u32 = 5;
const CONNECTED: u32 = 6;
const WOULD_BLOCK: u32 = 11;

struct Target {
    name: String,
    authority: Vec<u8>,
    service: u16,
    fixed: Option<[u8; 4]>,
    dns: [u8; 4],
    proxy: Option<(String, u16)>,
    secure: bool,
}

impl From<Destination> for Target {
    fn from(d: Destination) -> Self {
        let secure = !matches!(d, Destination::ResolvePlain { .. });
        match d {
            Destination::Resolved(route) => Self {
                name: route.server_name,
                authority: route.authority,
                service: route.endpoint.port,
                fixed: Some(route.endpoint.address),
                dns: [0; 4],
                proxy: None,
                secure,
            },
            Destination::Resolve {
                server_name,
                authority,
                port,
                dns_server,
            }
            | Destination::ResolvePlain {
                server_name,
                authority,
                port,
                dns_server,
            } => Self {
                name: server_name,
                authority,
                service: port,
                fixed: None,
                dns: dns_server,
                proxy: None,
                secure,
            },
            Destination::HttpProxy {
                server_name,
                authority,
                port,
                dns_server,
                proxy_host,
                proxy_port,
            } => Self {
                name: server_name,
                authority,
                service: port,
                fixed: None,
                dns: dns_server,
                proxy: Some((proxy_host, proxy_port)),
                secure,
            },
        }
    }
}

impl Target {
    fn admit(
        &self,
        owner: usize,
        request: &Request,
        limits: Limits,
        now: u64,
        queue: bool,
        policy: bool,
    ) -> Result<ffi::Reply, Error> {
        let fields = ffi::Fields::headers(&request.headers).map_err(Error::Http)?;
        let (proxy, proxy_service) = self
            .proxy
            .as_ref()
            .map_or((&[][..], 0), |(name, n)| (name.as_bytes(), *n));
        let a = ffi::Admission {
            now: now as usize,
            timeout: limits.timeout_ms,
            polls: limits.max_polls,
            flags: queue as u32
                | (policy as u32) << 1
                | (self.secure as u32) << 2
                | (self.fixed.is_some() as u32) << 3
                | (self.proxy.is_some() as u32) << 4,
            address: u32::from_be_bytes(self.fixed.unwrap_or_default()),
            dns_server: u32::from_be_bytes(self.dns),
            service: self.service,
            proxy_service,
            // Queued I/O starts only when the manager grants the FIFO head.
            start_error: if queue { WOULD_BLOCK } else { 0 },
        };
        let r = ffi::http_manager_start(
            owner,
            a,
            self.name.as_bytes(),
            &self.authority,
            &request.method,
            proxy,
            &request.path,
            &fields.layout,
            &fields.data,
            &request.body,
        );
        Err(match r.error {
            0 => return Ok(r),
            1 => Error::Capacity,
            2 => Error::Exhausted,
            3 => Error::InvalidRoute,
            4 => Error::InvalidLimits,
            5 => Error::InvalidTime,
            8 => {
                // Admission gives the error class. Recover the exact codec error.
                let reply = ffi::http_request(
                    &request.method,
                    &request.path,
                    &self.authority,
                    &fields.layout,
                    &fields.data,
                    &request.body,
                    1,
                    &mut [],
                );
                Error::Http(reply.checked().err().unwrap_or(crate::Error::Limit))
            }
            9 => Error::Network(if now > i64::MAX as u64 / 2000 {
                NetError::InvalidTime
            } else if self.fixed.is_none()
                && self.dns[0] != 0
                && self.dns[0] != 127
                && self.dns[0] < 224
            {
                NetError::InvalidName
            } else {
                NetError::InvalidEndpoint
            }),
            _ => Error::Capacity,
        })
    }
}

/// A session borrows its manager identity for each operation. Only DNS and
/// TCP resources are held here, including a partially written CONNECT.
struct Socket {
    target: Target,
    query: Option<DnsQuery>,
    connection: Option<Connection>,
    tunnel_sent: bool,
}
impl Socket {
    fn new(target: Target) -> Self {
        Self {
            target,
            query: None,
            connection: None,
            tunnel_sent: false,
        }
    }
    fn release(&mut self, net: &mut Network) {
        if let Some(q) = self.query.take() {
            let _ = net.cancel_resolve(q);
        }
        if let Some(c) = self.connection.take() {
            let _ = net.release(c);
        }
    }
    fn start(
        &mut self,
        net: &mut Network,
        r: ffi::Reply,
        origin: bool,
        now: u64,
    ) -> Result<(), NetError> {
        let (name, service) = match &self.target.proxy {
            Some((name, n)) if !origin => (name, *n),
            _ => (&self.target.name, self.target.service),
        };
        match r.kind {
            RESOLVE => self.query = Some(net.start_resolve_ipv4(self.target.dns, name, now)?),
            CONNECTED => {
                self.connection = Some(net.connect(
                    Endpoint {
                        address: (r.detail as u32).to_be_bytes(),
                        port: service,
                    },
                    now,
                )?)
            }
            _ => (),
        }
        Ok(())
    }
    fn advance(
        &mut self,
        net: &mut Network,
        owner: usize,
        r: ffi::Reply,
        now: u64,
    ) -> Result<Option<DestinationAnswer>, Error> {
        let key = r.value;
        let answer = match r.kind {
            APPROVED => {
                let next = ffi::http_manager_update(owner, key, 4, now as usize);
                if next.error != 0 {
                    return Err(Error::Capacity);
                }
                self.start(net, next, false, now).map_err(Error::Network)?;
                return Ok(None);
            }
            FIXED => DestinationAnswer {
                aliases: Vec::new(),
                addresses: alloc::vec![(r.detail as u32).to_be_bytes()],
            },
            RESOLVE => {
                let q = self.query.ok_or(Error::Network(NetError::InvalidQuery))?;
                let result = net.resolve_destination(q, now);
                if matches!(result, Ok(None)) {
                    return Ok(None);
                }
                self.query = None;
                result
                    .map_err(Error::Network)?
                    .ok_or(Error::Network(NetError::DnsFailed))?
            }
            _ => return Ok(None),
        };
        let addresses: Vec<_> = answer
            .addresses
            .iter()
            .copied()
            .map(u32::from_be_bytes)
            .collect();
        let next = ffi::http_manager_resolve(owner, key, &addresses, now as usize);
        if next.error != 0 {
            return Err(if next.error == 1 {
                Error::Capacity
            } else {
                Error::Network(NetError::DnsFailed)
            });
        }
        if next.kind == DECIDE {
            return Ok(Some(answer));
        }
        self.start(net, next, false, now).map_err(Error::Network)?;
        Ok(None)
    }
    fn tunnel(
        &mut self,
        net: &mut Network,
        c: Connection,
        owner: usize,
        key: usize,
        credit: usize,
    ) -> Result<bool, Error> {
        if !self.tunnel_sent {
            let (r, bytes) = ffi::bytes(|dst| ffi::http_manager_proxy(owner, key, false, &[], dst))
                .map_err(Error::Http)?;
            r.checked().map_err(Error::Http)?;
            match net.write(c, bytes) {
                Ok(()) => self.tunnel_sent = true,
                Err(e) if e.error == NetError::WouldBlock => return Ok(false),
                Err(e) => return Err(Error::Network(e.error)),
            }
        }
        if credit == 0 {
            return Err(Error::Http(crate::Error::Limit));
        }
        match net.receive_up_to(c, credit).map_err(Error::Network)? {
            Received::End => Err(Error::Http(crate::Error::Incomplete)),
            Received::Pending => Ok(false),
            Received::Bytes(input) => {
                Ok(ffi::http_manager_proxy(owner, key, true, &input, &mut [])
                    .checked()
                    .map_err(Error::Http)?
                    .value
                    != 0)
            }
        }
    }
}

struct Session {
    id: RequestId,
    socket: Socket,
    tls: Option<Client>,
    pending: Ciphertext,
    body: Option<Body>,
    limit: usize,
    policy: bool,
}

pub struct Manager {
    owner: ffi::Handle,
    network: Network,
    tls_cache: aluminos_tls::ClientCache,
    sessions: Vec<Session>,
}
impl Manager {
    pub(crate) fn network_mut(&mut self) -> &mut Network {
        &mut self.network
    }
    pub fn new(network: Network) -> Self {
        Self::create(network, false)
    }
    pub fn new_bounded(network: Network) -> Self {
        Self::create(network, true)
    }
    fn create(network: Network, bounded: bool) -> Self {
        Self {
            owner: ffi::Handle::new(ffi::http_manager_new(bounded)),
            network,
            tls_cache: Default::default(),
            sessions: Vec::new(),
        }
    }
    fn id(&self) -> usize {
        self.owner.id()
    }
    pub fn active(&self) -> usize {
        ffi::http_manager_info(self.id()).value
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
        self.start_inner(
            Destination::Resolved(route),
            request,
            trusted_roots,
            time,
            runtime,
            limits,
            now_ms,
            false,
            false,
        )
    }
    /// Accept a caller-authenticated fixed Route into the same FIFO as
    /// queued DNS requests. No DNS query is made. TLS configuration/request validation happens
    /// before acceptance, and original deadlines/poll budgets include queue time.
    /// Ordinary owners grow from actual memory; bounded owners retain their explicit policy.
    /// Handshake entropy and ticket selection occur only after TCP connects;
    /// activation failures retire the accepted request with one Finish event.
    #[allow(clippy::too_many_arguments)]
    pub fn start_queued(
        &mut self,
        route: Route,
        request: Request,
        trusted_roots: Vec<Vec<u8>>,
        time: &'static dyn TimeSource,
        runtime: &'static Runtime,
        limits: Limits,
        now_ms: u64,
    ) -> Result<RequestId, Error> {
        self.start_inner(
            Destination::Resolved(route),
            request,
            trusted_roots,
            time,
            runtime,
            limits,
            now_ms,
            true,
            false,
        )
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
        self.start_inner(
            Destination::Resolve {
                server_name,
                authority,
                port,
                dns_server,
            },
            request,
            trusted_roots,
            time,
            runtime,
            limits,
            now_ms,
            false,
            false,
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
        self.start_inner(
            Destination::Resolve {
                server_name,
                authority,
                port,
                dns_server,
            },
            request,
            trusted_roots,
            time,
            runtime,
            limits,
            now_ms,
            true,
            false,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn start_destination(
        &mut self,
        destination: crate::worker::Destination,
        request: Request,
        roots: Vec<Vec<u8>>,
        time: &'static dyn TimeSource,
        runtime: &'static Runtime,
        limits: Limits,
        now_ms: u64,
    ) -> Result<RequestId, Error> {
        self.start_destination_with_policy(
            destination,
            request,
            roots,
            time,
            runtime,
            limits,
            now_ms,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_destination_with_policy(
        &mut self,
        destination: crate::worker::Destination,
        request: Request,
        roots: Vec<Vec<u8>>,
        time: &'static dyn TimeSource,
        runtime: &'static Runtime,
        limits: Limits,
        now_ms: u64,
        needs_decision: bool,
    ) -> Result<RequestId, Error> {
        self.start_inner(
            destination,
            request,
            roots,
            time,
            runtime,
            limits,
            now_ms,
            true,
            needs_decision,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn start_inner(
        &mut self,
        destination: Destination,
        request: Request,
        roots: Vec<Vec<u8>>,
        time: &'static dyn TimeSource,
        runtime: &'static Runtime,
        limits: Limits,
        now: u64,
        queue: bool,
        policy: bool,
    ) -> Result<RequestId, Error> {
        self.sessions.try_reserve(1).map_err(|_| Error::Capacity)?;
        let target = Target::from(destination);
        let tls = if target.secure {
            Some(
                self.tls_cache
                    .prepare(
                        aluminos_tls::Config {
                            server_name: target.name.clone(),
                            trusted_roots: roots,
                            time,
                        },
                        runtime,
                    )
                    .map_err(Error::Tls)?,
            )
        } else {
            None
        };
        let owner = self.id();
        let r = target.admit(owner, &request, limits, now, queue, policy)?;
        let id = RequestId::from_raw(r.value);
        let mut session = Session {
            id,
            socket: Socket::new(target),
            tls,
            pending: Ciphertext::new(),
            body: None,
            limit: limits.max_body,
            policy,
        };
        let initial = if r.kind == WAIT {
            ffi::http_manager_promote(owner, true, 0)
        } else {
            r
        };
        if initial.value == r.value {
            let result = session
                .socket
                .start(&mut self.network, initial, policy, now);
            if r.kind == WAIT {
                ffi::http_manager_promote(owner, false, start_code(&result));
            }
            if let Err(e) = result
                && !(r.kind == WAIT && e == NetError::WouldBlock)
            {
                if r.kind != WAIT {
                    ffi::http_manager_finish(owner, r.value, 9);
                }
                ffi::http_manager_take(owner);
                return Err(Error::Network(e));
            }
        }
        self.sessions.push(session);
        Ok(id)
    }

    pub fn set_response_paused(&mut self, id: RequestId, paused: bool) -> bool {
        ffi::http_manager_update(self.id(), id.raw(), if paused { 1 } else { 2 }, 0).value != 0
    }
    pub fn allow_destination(&mut self, id: RequestId) -> bool {
        ffi::http_manager_update(self.id(), id.raw(), 3, 0).value != 0
    }
    pub fn disable_session_resumption(&mut self, id: RequestId) -> bool {
        ffi::http_manager_update(self.id(), id.raw(), 10, 0).value != 0
            && self
                .session(id.raw())
                .tls
                .as_mut()
                .is_none_or(Client::disable_resumption_before_handshake)
    }
    fn index(&self, key: usize) -> usize {
        self.sessions
            .iter()
            .position(|s| s.id.raw() == key)
            .expect("manager owns socket")
    }
    fn session(&mut self, key: usize) -> &mut Session {
        let i = self.index(key);
        &mut self.sessions[i]
    }
    fn release(&mut self, key: usize, result: Result<(), Error>) -> Event {
        let i = self.index(key);
        let mut s = self.sessions.swap_remove(i);
        s.socket.release(&mut self.network);
        Event::Finish { id: s.id, result }
    }
    pub fn cancel(&mut self, id: RequestId) -> Option<Event> {
        if ffi::http_manager_finish(self.id(), id.raw(), 7).value == 0 {
            return None;
        }
        let r = ffi::http_manager_take(self.id());
        Some(self.release(r.value, Err(Error::Cancelled)))
    }
    pub fn shutdown(&mut self) -> Vec<Event> {
        self.tls_cache.clear();
        self.fail_all(Error::Cancelled)
    }
    pub(crate) fn fail_all(&mut self, error: Error) -> Vec<Event> {
        let mut events = Vec::new();
        ffi::http_manager_shutdown(self.id(), error.code());
        loop {
            let r = ffi::http_manager_take(self.id());
            if r.kind == 0 {
                break;
            }
            if r.kind == 1 {
                events.push(self.release(r.value, Err(error.clone())));
            }
        }
        events
    }

    pub fn poll_at(&mut self, now_ms: u64) -> Result<Option<u64>, Error> {
        let owner = self.id();
        let mut masks = Vec::new();
        loop {
            let r = ffi::http_manager_active(owner, masks.len());
            if r.value == 0 {
                break;
            }
            let session = &self.sessions[self.index(r.value)];
            masks.push(session.readiness(&self.network, owner));
        }
        let hint = ffi::http_manager_wake(owner, now_ms as usize, usize::MAX, &masks);
        if hint.error != 0 {
            return Err(Error::InvalidTime);
        }
        if hint.value == now_ms as usize {
            return Ok(Some(now_ms));
        }
        let net = self.network.poll_at(now_ms).map_err(Error::Network)?;
        let when = ffi::http_manager_wake(
            owner,
            now_ms as usize,
            net.unwrap_or(u64::MAX) as usize,
            &masks,
        )
        .value;
        Ok((when != usize::MAX).then_some(when as u64))
    }

    pub fn poll(&mut self, device: &mut impl NetworkDevice, now_ms: u64) -> Vec<Event> {
        self.poll_checked(device, now_ms)
            .unwrap_or_else(|e| self.fail_all(e))
    }

    pub(crate) fn poll_checked(
        &mut self,
        device: &mut impl NetworkDevice,
        now: u64,
    ) -> Result<Vec<Event>, Error> {
        let owner = self.id();
        if ffi::http_manager_wake(owner, now as usize, usize::MAX, &[]).error != 0 {
            return Err(Error::InvalidTime);
        }
        self.network.poll(device, now).map_err(Error::Network)?;
        if ffi::http_manager_tick(owner, now as usize, 0).error != 0 {
            return Err(Error::Capacity);
        }
        let mut events = Vec::new();
        self.notices(now, Some(Error::Timeout), &mut events)?;
        let aged = events.len();
        let mut i = 0;
        loop {
            let r = ffi::http_manager_active(owner, i);
            if r.value == 0 {
                break;
            }
            let index = self.index(r.value);
            let session = &mut self.sessions[index];
            if events[..aged]
                .iter()
                .any(|e| matches!(e,Event::Retrying{id,..} if *id==session.id))
            {
                i += 1;
                continue;
            }
            let error = match session.step(&mut self.network, owner, r, now) {
                Ok(batch) => {
                    events.extend(batch);
                    if !session.body.as_ref().is_some_and(Body::complete) {
                        i += 1;
                        continue;
                    }
                    None
                }
                Err(e) => Some(e),
            };
            let finish =
                ffi::http_manager_finish(owner, r.value, error.as_ref().map_or(0, Error::code));
            if finish.error != 0 {
                return Err(Error::Capacity);
            }
            self.notices(now, error, &mut events)?;
            if ffi::http_manager_active(owner, i).value == r.value {
                i += 1;
            }
        }
        loop {
            let r = ffi::http_manager_promote(owner, true, 0);
            if r.value == 0 {
                break;
            }
            let index = self.index(r.value);
            let session = &mut self.sessions[index];
            let result = session
                .socket
                .start(&mut self.network, r, session.policy, now);
            let code = start_code(&result);
            let promoted = ffi::http_manager_promote(owner, false, code);
            if promoted.error != 0 {
                return Err(Error::Capacity);
            }
            if code == WOULD_BLOCK {
                break;
            }
            if let Err(e) = result {
                self.notices(now, Some(Error::Network(e)), &mut events)?;
            }
        }
        Ok(events)
    }

    fn notices(
        &mut self,
        now: u64,
        error: Option<Error>,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let mut failures = Vec::new();
        loop {
            let r = ffi::http_manager_take(self.id());
            match r.kind {
                0 => break,
                1 => events.push(self.release(r.value, error.clone().map_or(Ok(()), Err))),
                2 => {
                    let index = self.index(r.value);
                    let s = &mut self.sessions[index];
                    events.push(Event::Retrying {
                        id: s.id,
                        error: error.clone().expect("retry cause"),
                    });
                    if let Err(e) = s.retry(&mut self.network, r, now) {
                        failures.push((r.value, e));
                    }
                }
                _ => return Err(Error::Capacity),
            }
        }
        for (key, e) in failures {
            ffi::http_manager_finish(self.id(), key, 9);
            let r = ffi::http_manager_take(self.id());
            events.push(self.release(r.value, Err(e)));
        }
        Ok(())
    }
}
fn start_code(result: &Result<(), NetError>) -> u32 {
    match result {
        Ok(()) => 0,
        Err(NetError::WouldBlock) => WOULD_BLOCK,
        Err(_) => 9,
    }
}

impl Error {
    fn code(&self) -> u32 {
        match self {
            Self::Capacity => 1,
            Self::Exhausted => 2,
            Self::InvalidRoute => 3,
            Self::InvalidLimits => 4,
            Self::InvalidTime => 5,
            Self::Timeout => 6,
            Self::Cancelled => 7,
            Self::Network(NetError::Closed) => 12,
            Self::Tls(aluminos_tls::Error::Closed) => 13,
            Self::Http(crate::Error::Incomplete) => 14,
            Self::Http(_) => 8,
            Self::Network(_) => 9,
            Self::Tls(_) => 10,
        }
    }
}

/// Compressed bytes stay owned until the decoder has consumed the event.
/// The stream supplies the next event index, input offset and output credit.
struct Body {
    stream: ffi::Handle,
    decoder: Option<crate::gzip::Decoder>,
    cursor: usize,
    offset: usize,
    compressed: Option<Vec<u8>>,
}
impl Body {
    fn new(owner: usize, key: usize, limit: usize) -> Result<Self, Error> {
        let r = ffi::http_manager_stream(owner, key, limit);
        if r.error != 0 {
            return Err(Error::Capacity);
        }
        Ok(Self {
            stream: ffi::Handle::new(r),
            decoder: None,
            cursor: 0,
            offset: 0,
            compressed: None,
        })
    }
    fn info(&self) -> ffi::Reply {
        ffi::http_stream_info(self.stream.id())
    }
    fn complete(&self) -> bool {
        self.info().kind & 17 == 1
    }
    fn needs_drain(&self) -> bool {
        self.info().kind & 16 != 0
    }
    fn feed(
        &mut self,
        owner: usize,
        id: RequestId,
        input: &[u8],
        now: u64,
        status: u32,
        terminal: Option<aluminos_tls::Error>,
    ) -> Result<Vec<Event>, Error> {
        let r = ffi::http_manager_feed(
            owner,
            id.raw(),
            self.stream.id(),
            input,
            status,
            now as usize,
        );
        if r.error == 8 {
            return Err(Error::Tls(terminal.expect("TLS failure")));
        }
        r.checked().map_err(Error::Http)?;
        let mut events = if r.kind & 16 != 0 {
            self.cursor = 0;
            self.offset = 0;
            self.drain(id)?
        } else {
            deliver(id, crate::events(self.stream.id(), r).map_err(Error::Http)?)
        };
        if r.kind & 8 != 0 {
            events.push(Event::TlsFailure {
                id,
                error: terminal.expect("TLS diagnostic"),
            });
        }
        Ok(events)
    }
    fn drain(&mut self, id: RequestId) -> Result<Vec<Event>, Error> {
        let stream = self.stream.id();
        let mut events = Vec::new();
        loop {
            if self.compressed.is_none() {
                match crate::event(stream, self.cursor).map_err(Error::Http)? {
                    crate::Event::Headers { status, headers } => {
                        self.decoder = Some(crate::gzip::Decoder::try_new().map_err(Error::Http)?);
                        events.push(Event::Headers {
                            id,
                            status,
                            headers,
                        });
                    }
                    crate::Event::Body(bytes) => self.compressed = Some(bytes),
                    crate::Event::Complete => self
                        .decoder
                        .as_ref()
                        .unwrap()
                        .finish()
                        .map_err(Error::Http)?,
                }
            }
            let (used, written, capacity) = if let Some(bytes) = &self.compressed {
                let mut out = ffi::buffer(aluminos_tls::MAX_PLAINTEXT).map_err(Error::Http)?;
                let capacity = out.len();
                let (used, written) = self
                    .decoder
                    .as_mut()
                    .unwrap()
                    .read(&bytes[self.offset..], &mut out)
                    .map_err(Error::Http)?;
                if written != 0 {
                    out.truncate(written);
                    events.push(Event::Body { id, bytes: out });
                }
                (used, written, capacity)
            } else {
                (0, 0, 0)
            };
            let r = ffi::http_stream_drain(stream, used, written, capacity, true)
                .checked()
                .map_err(Error::Http)?;
            if r.value != self.cursor {
                self.compressed = None;
            }
            self.cursor = r.value;
            self.offset = r.detail;
            if r.kind == 0 || written != 0 {
                break;
            }
        }
        Ok(events)
    }
}
fn deliver(id: RequestId, events: Vec<crate::Event>) -> Vec<Event> {
    events
        .into_iter()
        .filter_map(|e| match e {
            crate::Event::Headers { status, headers } => Some(Event::Headers {
                id,
                status,
                headers,
            }),
            crate::Event::Body(bytes) => Some(Event::Body { id, bytes }),
            crate::Event::Complete => None,
        })
        .collect()
}
impl Session {
    fn retry(&mut self, net: &mut Network, r: ffi::Reply, now: u64) -> Result<(), Error> {
        self.socket.release(net);
        self.socket.tunnel_sent = false;
        self.pending = Ciphertext::new();
        self.body = None;
        if let Some(tls) = &mut self.tls {
            *tls = tls.fresh_connection().map_err(Error::Tls)?;
        }
        self.socket
            .start(
                net,
                ffi::Reply {
                    kind: CONNECTED,
                    ..r
                },
                false,
                now,
            )
            .map_err(Error::Network)
    }
    fn readiness(&self, net: &Network, owner: usize) -> u32 {
        let Some(c) = self.socket.connection else {
            return 0;
        };
        let mut mask = 0;
        if self.body.as_ref().is_some_and(Body::needs_drain) {
            mask |= 2;
        }
        if let Some(bytes) = self.pending.chunks.front() {
            if net.write_ready(c, bytes.len()).unwrap_or(true) {
                mask |= 16;
            }
        } else {
            if net.read_ready(c).unwrap_or(true) {
                mask |= 8;
            }
            let io = ffi::http_manager_io(owner, self.id.raw(), 0, 0, &mut []);
            if net.write_ready(c, 1).unwrap_or(true) {
                if io.kind == 4 && !self.socket.tunnel_sent {
                    mask |= 1;
                }
                if io.kind == 1 {
                    mask |= 4;
                }
            }
        }
        mask
    }

    fn step(
        &mut self,
        net: &mut Network,
        owner: usize,
        r: ffi::Reply,
        now: u64,
    ) -> Result<Vec<Event>, Error> {
        let id = self.id;
        let key = id.raw();
        if r.kind != CONNECTED {
            let answer = self.socket.advance(net, owner, r, now)?;
            return Ok(answer
                .into_iter()
                .map(|answer| Event::Destination { id, answer })
                .collect());
        }
        let c = self
            .socket
            .connection
            .ok_or(Error::Network(NetError::Closed))?;
        let draining = self.body.as_ref().is_some_and(Body::needs_drain);
        if !draining {
            self.pending.send_one(net, c)?;
        }
        let tcp = net.state(c).map_err(Error::Network)?;
        let mut flags = match tcp {
            TcpState::Connecting => 1,
            TcpState::Closed | TcpState::Failed => 2,
            _ => 0,
        };
        if !self.pending.chunks.is_empty() {
            flags |= 4;
        }
        if draining {
            flags |= 8;
        }
        let mut events = Vec::new();
        loop {
            let action = ffi::http_manager_io(owner, key, 0, flags, &mut []);
            if action.error != 0 {
                return Err(Error::Network(NetError::Closed));
            }
            match action.kind {
                0 | 5 => break,
                6 => return self.body.as_mut().unwrap().drain(id),
                4 => {
                    if !self.socket.tunnel(net, c, owner, key, action.detail)? {
                        break;
                    }
                }
                1 => {
                    let mut data = ffi::buffer(action.detail.min(aluminos_tls::MAX_PLAINTEXT))
                        .map_err(Error::Http)?;
                    let offered = ffi::http_manager_io(owner, key, 0, flags, &mut data);
                    data.truncate(offered.value);
                    let accepted = if let Some(tls) = &mut self.tls {
                        let encrypted = tls
                            .write(Plaintext(data))
                            .map_err(|e| Error::Tls(e.error))?;
                        self.pending.append(encrypted.0)?;
                        offered.value
                    } else {
                        net.write_some(c, &data).map_err(Error::Network)?
                    };
                    let ack = ffi::http_manager_io(owner, key, accepted, flags, &mut []);
                    if ack.error != 0 {
                        return Err(Error::Http(crate::Error::Failed));
                    }
                    break;
                }
                2 if action.detail == 0 => break,
                2 | 3 => {
                    if self.body.is_none() {
                        self.body = Some(Body::new(owner, key, self.limit)?);
                    }
                    let body = self.body.as_mut().unwrap();
                    let credit = self
                        .tls
                        .as_ref()
                        .map_or(action.detail, Client::input_capacity);
                    if credit == 0 {
                        return Err(Error::Tls(aluminos_tls::Error::Capacity));
                    }
                    let input = match net.receive_up_to(c, credit).map_err(Error::Network)? {
                        Received::Pending => Vec::new(),
                        Received::Bytes(bytes) => bytes,
                        Received::End => {
                            if let Some(tls) = &mut self.tls {
                                let state = tls.state();
                                tls.transport_eof().map_err(|error| {
                                    if state == TlsState::Connected
                                        && error == aluminos_tls::Error::Closed
                                    {
                                        Error::Http(crate::Error::Incomplete)
                                    } else {
                                        Error::Tls(error)
                                    }
                                })?;
                            }
                            ffi::http_stream_eof(body.stream.id())
                                .checked()
                                .map_err(Error::Http)?;
                            break;
                        }
                    };
                    let Some(tls) = &mut self.tls else {
                        return body.feed(owner, id, &input, now, 0, None);
                    };
                    if !input.is_empty() {
                        ffi::http_manager_update(owner, key, 7, now as usize);
                    }
                    let (plain, state, terminal) =
                        match tls.advance_preserving(EncryptedInput(input)) {
                            Ok(progress) => {
                                self.pending.append(progress.encrypted.0)?;
                                (progress.plaintext.0, progress.state, None)
                            }
                            Err(failure) => {
                                (failure.plaintext.0, TlsState::Failed, Some(failure.error))
                            }
                        };
                    ffi::http_manager_update(
                        owner,
                        key,
                        if state == TlsState::Connected { 9 } else { 8 },
                        now as usize,
                    );
                    let status = if terminal.is_some() {
                        2
                    } else {
                        u32::from(matches!(
                            state,
                            TlsState::PeerClosed | TlsState::Closed | TlsState::Failed
                        ))
                    };
                    events = body.feed(owner, id, &plain, now, status, terminal)?;
                    if state != TlsState::Connected || body.info().kind & 1 != 0 {
                        break;
                    }
                    flags |= 16;
                }
                _ => return Err(Error::Http(crate::Error::Failed)),
            }
        }
        Ok(events)
    }
}

use crate::websocket::{self as ws, SessionEvent, WsError};
use crate::worker::{WsCommand, WsEvent, WsOutput, WsWork};
use aluminos_tls::Entropy;

/// The same destination and CONNECT operations serve HTTP and WebSocket I/O.
pub(crate) struct WsClientSession {
    route: ffi::Handle,
    key: usize,
    socket: Socket,
    tls: Option<Client>,
    entropy: &'static dyn Entropy,
    parser: ws::Session,
    wire: Ciphertext,
    peer_reason: Option<String>,
    fin: bool,
    pub(crate) output: VecDeque<WsOutput>,
    pub(crate) done: bool,
}
impl WsClientSession {
    pub(crate) fn new(
        network: &mut Network,
        work: WsWork,
        tls_context: Option<(&'static dyn TimeSource, &'static Runtime)>,
        entropy: &'static dyn Entropy,
        now: u64,
    ) -> Result<Self, WsError> {
        let r = work.request;
        let mut target = Target::from(work.destination);
        target.secure = r.secure;
        if target.fixed.is_none() && target.service != r.port
            || !ffi::http_ws_url(
                r.url.as_bytes(),
                r.host.as_bytes(),
                target.name.as_bytes(),
                &target.authority,
                r.path.as_bytes(),
                r.port,
                r.secure,
            )
        {
            return Err(WsError::InvalidHandshake);
        }
        let mut nonce = [0; 16];
        entropy.fill(&mut nonce).map_err(|_| WsError::Entropy)?;
        let parser = ws::Session::create(
            &ws::encode_client_key(nonce),
            r.protocols.iter().map(String::as_str),
            r.limits.max_message_bytes,
        )?;
        let mut fields = ffi::Fields::headers(&r.headers).map_err(|_| WsError::Limit)?;
        for h in &r.credentials {
            fields.add(&h.name, &h.value).map_err(|_| WsError::Limit)?;
        }
        ws::checked(ffi::http_ws_begin(
            parser.id(),
            r.path.as_bytes(),
            &target.authority,
            r.origin.as_deref().unwrap_or_default().as_bytes(),
            r.origin.is_some(),
            &fields.layout,
            &fields.data,
            r.secure,
            r.limits.max_outbound_bytes,
            r.limits.handshake_timeout_ms as usize,
            now as usize,
        ))?;
        let tls = if r.secure {
            let (time, runtime) = tls_context.ok_or(WsError::Tls)?;
            Some(
                Client::new(
                    aluminos_tls::Config {
                        trusted_roots: work.roots,
                        server_name: target.name.clone(),
                        time,
                    },
                    runtime,
                )
                .map_err(|_| WsError::Tls)?,
            )
        } else {
            None
        };
        let route = ffi::Handle::new(ffi::http_manager_new(false));
        let request = Request {
            method: b"GET".to_vec(),
            path: r.path.into_bytes(),
            headers: Vec::new(),
            body: Vec::new(),
        };
        let initial = target
            .admit(route.id(), &request, Limits::unbounded(), now, false, true)
            .map_err(|_| WsError::InvalidHandshake)?;
        let mut socket = Socket::new(target);
        socket
            .start(network, initial, true, now)
            .map_err(|_| WsError::Transport)?;
        Ok(Self {
            route,
            key: initial.value,
            socket,
            tls,
            entropy,
            parser,
            wire: Ciphertext::new(),
            peer_reason: None,
            fin: false,
            output: VecDeque::new(),
            done: false,
        })
    }

    pub(crate) fn id(&self) -> usize {
        self.parser.id()
    }
    fn masks(&self) -> [u32; 4] {
        let mut bytes = [[0; 4]; 4];
        if self.entropy.fill(bytes.as_flattened_mut()).is_err() {
            return [0; 4];
        }
        bytes.map(u32::from_be_bytes)
    }

    pub(crate) fn command(&mut self, command: WsCommand, now: u64) -> Result<(), WsError> {
        let (op, bytes) = match command {
            WsCommand::Send { is_text, data } => (if is_text { 1 } else { 2 }, data),
            WsCommand::Close { code, reason } => (8, ws::close_payload(code, &reason)?),
        };
        ws::checked(ffi::http_ws_command(
            self.id(),
            op,
            &bytes,
            &self.masks(),
            now as usize,
        ))?;
        Ok(())
    }
    pub(crate) fn decide(&mut self, net: &mut Network, allowed: bool) -> Result<(), WsError> {
        let route = self.route.id();
        if ffi::http_manager_update(route, self.key, 0, 0).kind != DECIDE {
            return Err(WsError::InvalidHandshake);
        }
        ws::checked(ffi::http_ws_decide(self.id(), allowed))?;
        if allowed {
            ffi::http_manager_update(route, self.key, 3, 0);
        } else {
            self.fail(net, WsError::DestinationDenied);
        }
        Ok(())
    }
    fn emit(&mut self, event: WsEvent) {
        self.output.push_back(WsOutput::Event(event));
    }
    fn close(&mut self, net: &mut Network, r: ffi::Reply) {
        self.socket.release(net);
        self.tls = None;
        self.wire = Ciphertext::new();
        self.done = true;
        let clean = r.kind == 5;
        let reason = if clean {
            self.peer_reason.take().unwrap_or_default()
        } else {
            String::new()
        };
        self.emit(WsEvent::Closed {
            code: r.value as u16,
            reason,
            clean,
        });
    }
    pub(crate) fn fail(&mut self, net: &mut Network, error: WsError) {
        if self.done {
            return;
        }
        let r = ffi::http_ws_poll(self.id(), 0, 0, error as u32 + 1);
        self.finish_error(net, r);
    }
    fn finish_error(&mut self, net: &mut Network, r: ffi::Reply) {
        self.emit(WsEvent::Error(WsError::from_code(r.value as u32)));
        self.close(net, ffi::http_ws_poll(self.id(), 0, 0, 0));
    }
    pub(crate) fn poll(&mut self, net: &mut Network, now: u64) {
        if self.done {
            return;
        }
        let action = ffi::http_ws_poll(self.id(), now as usize, 0, 0);
        if action.kind == 3 {
            self.finish_error(net, action);
            return;
        }
        if self.output.is_empty()
            && let Err(error) = self.step(net, now, action)
        {
            self.fail(net, error);
        }
    }
    pub(crate) fn wake(&self, net: &Network, now: u64) -> Option<u64> {
        if self.done {
            return None;
        }
        let route = self.route.id();
        let phase = ffi::http_manager_update(route, self.key, 0, 0).kind;
        let mut mask = u32::from(matches!(phase, FIXED | APPROVED));
        if !self.output.is_empty() {
            mask |= 128;
        }
        if let Some(c) = self.socket.connection {
            let tunnel = ffi::http_manager_io(route, self.key, 0, 0, &mut []).kind == 4;
            if matches!(
                net.state(c),
                Ok(TcpState::Closed | TcpState::Failed) | Err(_)
            ) {
                mask |= 2;
            }
            if net.read_ready(c).unwrap_or(true) {
                mask |= 4;
            }
            if net
                .write_ready(c, self.wire.chunks.front().map_or(1, Vec::len))
                .unwrap_or(true)
            {
                mask |= 8;
            }
            if !self.wire.chunks.is_empty() {
                mask |= 16;
            }
            if tunnel && !self.socket.tunnel_sent {
                mask |= 32;
            }
            if tunnel
                || self
                    .tls
                    .as_ref()
                    .is_some_and(|t| t.state() != TlsState::Connected)
            {
                mask |= 64;
            }
        }
        let r = ffi::http_ws_wake(self.id(), now as usize, mask);
        (r.kind != 0).then_some(r.value as u64)
    }

    fn feed(&mut self, mut input: &[u8], now: u64) -> Result<(), WsError> {
        while !input.is_empty() {
            let masks = self.masks();
            let Some(event) = self.parser.receive(&mut input, &masks, now as usize)? else {
                break;
            };
            match event {
                SessionEvent::Upgraded { protocol } => self.emit(WsEvent::Connected {
                    protocol,
                    extensions: String::new(),
                }),
                SessionEvent::Frame(ws::Event::Text(s)) => self.emit(WsEvent::Message {
                    is_text: true,
                    data: s.into_bytes(),
                }),
                SessionEvent::Frame(ws::Event::Binary(data)) => self.emit(WsEvent::Message {
                    is_text: false,
                    data,
                }),
                SessionEvent::Frame(ws::Event::Close { reason, .. }) => {
                    self.peer_reason = Some(reason);
                    break;
                }
                SessionEvent::Frame(ws::Event::Ping(_) | ws::Event::Pong(_)) => (),
            }
        }
        Ok(())
    }
    fn step(&mut self, net: &mut Network, now: u64, action: ffi::Reply) -> Result<(), WsError> {
        let route = self.route.id();
        let state = ffi::http_manager_update(route, self.key, 0, 0);
        if state.kind != CONNECTED {
            if let Some(answer) = self
                .socket
                .advance(net, route, state, now)
                .map_err(|_| WsError::Transport)?
            {
                self.output.push_back(WsOutput::Destination(answer));
            }
            return Ok(());
        }
        let c = self.socket.connection.ok_or(WsError::Transport)?;
        let tcp = net.state(c).map_err(|_| WsError::Transport)?;
        if tcp == TcpState::Connecting {
            return Ok(());
        }
        if tcp == TcpState::Failed {
            return Err(WsError::Transport);
        }
        if self.fin {
            if tcp == TcpState::Closed {
                let r = ws::checked(ffi::http_ws_poll(self.id(), now as usize, 3, 0))?;
                self.close(net, r);
            }
            return Ok(());
        }
        let io = ffi::http_manager_io(route, self.key, 0, 0, &mut []);
        if io.kind == 4
            && !self
                .socket
                .tunnel(net, c, route, self.key, io.detail)
                .map_err(|_| WsError::Transport)?
        {
            return Ok(());
        }
        self.wire.send_one(net, c).map_err(|_| WsError::Transport)?;
        if !self.wire.chunks.is_empty() {
            return Ok(());
        }
        if action.kind == 1 {
            let mut tls = self.tls.take().ok_or(WsError::Tls)?;
            self.wire
                .append(tls.close().map_err(|_| WsError::Tls)?.0)
                .map_err(|_| WsError::Limit)?;
            ws::checked(ffi::http_ws_poll(self.id(), now as usize, 1, 0))?;
            return Ok(());
        }
        if action.kind == 2 {
            net.close(c).map_err(|_| WsError::Transport)?;
            ws::checked(ffi::http_ws_poll(self.id(), now as usize, 2, 0))?;
            self.fin = true;
            return Ok(());
        }
        if self.peer_reason.is_none() {
            let credit = self
                .tls
                .as_ref()
                .map_or(aluminos_network::BUFFER_BYTES, Client::input_capacity);
            let input = match net
                .receive_up_to(c, credit)
                .map_err(|_| WsError::Transport)?
            {
                Received::Bytes(b) => b,
                Received::Pending => Vec::new(),
                Received::End => return Err(WsError::Closed),
            };
            let plain = if let Some(tls) = &mut self.tls {
                let progress = tls
                    .advance(EncryptedInput(input))
                    .map_err(|_| WsError::Tls)?;
                self.wire
                    .append(progress.encrypted.0)
                    .map_err(|_| WsError::Limit)?;
                if progress.state == TlsState::Handshaking {
                    return Ok(());
                }
                if progress.state != TlsState::Connected && progress.plaintext.0.is_empty() {
                    return Err(WsError::Tls);
                }
                progress.plaintext.0
            } else {
                input
            };
            self.feed(&plain, now)?;
        }
        let available = ws::checked(ffi::http_ws_output(self.id(), 0, &mut []))?.detail;
        if available != 0 {
            let mut bytes = ffi::buffer(available.min(aluminos_tls::MAX_PLAINTEXT))
                .map_err(|_| WsError::Limit)?;
            let offered = ws::checked(ffi::http_ws_output(self.id(), 0, &mut bytes))?.value;
            bytes.truncate(offered);
            let sent = if let Some(tls) = &mut self.tls {
                let encrypted = tls.write(Plaintext(bytes)).map_err(|_| WsError::Tls)?;
                self.wire.append(encrypted.0).map_err(|_| WsError::Limit)?;
                offered
            } else {
                net.write_some(c, &bytes).map_err(|_| WsError::Transport)?
            };
            ws::checked(ffi::http_ws_output(self.id(), sent, &mut []))?;
        }
        Ok(())
    }
}
