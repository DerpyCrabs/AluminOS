//! Persistent, bounded native HTTPS ownership. No foreign callbacks run here.
//!
//! Caller serializes access and holds its allocator/IRQ mask across construction,
//! every call, and every drop (including returned events and rejected inputs).
//! Deliver returned owned events later on the engine owner, outside service
//! mutation. Call `shutdown` and deliver its events before dropping a live owner.
use alloc::{collections::VecDeque, string::String, vec::Vec};
use aluminos_net::NetworkDevice;
use aluminos_network::{Connection, Endpoint, Network, Received, State as TcpState};
use aluminos_tls::{Client, EncryptedInput, Plaintext, Runtime, State as TlsState, TimeSource};
use crate::{Header, Response};

pub const MAX_SESSIONS: usize = 4;
const CIPHERTEXT_LIMIT: usize = 262_144;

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
    pub timeout_ms: u32,
    pub max_polls: u32,
    pub max_body: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId(u64);
impl RequestId { pub fn get(self) -> u64 { self.0 } }
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Capacity, Exhausted, InvalidRoute, InvalidLimits, InvalidTime, Timeout, Cancelled,
    Http(crate::Error), Network(aluminos_network::Error), Tls(aluminos_tls::Error),
}
#[derive(Debug, PartialEq)]
pub enum Event {
    Headers { id: RequestId, status: u16, headers: Vec<Header> },
    Body { id: RequestId, bytes: Vec<u8> },
    Finish { id: RequestId, result: Result<(), Error> },
}
struct Ciphertext { chunks: VecDeque<Vec<u8>>, bytes: usize }
impl Ciphertext {
    fn new() -> Self { Self { chunks: VecDeque::new(), bytes: 0 } }
    fn append(&mut self, bytes: Vec<u8>) -> Result<(), Error> {
        if bytes.len() > CIPHERTEXT_LIMIT - self.bytes { return Err(Error::Capacity); }
        self.bytes += bytes.len();
        for chunk in bytes.chunks(aluminos_network::BUFFER_BYTES) {
            self.chunks.push_back(chunk.to_vec());
        }
        Ok(())
    }
    fn send_one(&mut self, network: &mut Network, connection: Connection) -> Result<(), Error> {
        if let Some(chunk) = self.chunks.pop_front() {
            let len = chunk.len();
            match network.write(connection, chunk) {
                Ok(()) => self.bytes -= len,
                Err(e) if e.error == aluminos_network::Error::WouldBlock => self.chunks.push_front(e.bytes),
                Err(e) => return Err(Error::Network(e.error)),
            }
        }
        Ok(())
    }
}
struct Session {
    id: RequestId, connection: Connection, tls: Client, pending: Ciphertext,
    request: Vec<u8>, sent: usize, response: Response, deadline: u64, polls: u32,
}
/// IDs are scoped to this owner and never reused, including after shutdown.
/// Owns the network so connections cannot be mixed between stacks. Drop destroys
/// all storage; shutdown is required to obtain terminal events for live requests.
pub struct Manager { network: Network, sessions: Vec<Session>, next: u64, now: u64 }
impl Manager {
    pub fn new(network: Network) -> Self {
        Self { network, sessions: Vec::with_capacity(MAX_SESSIONS), next: 1, now: 0 }
    }
    pub fn active(&self) -> usize { self.sessions.len() }
    /// Err rejects the request before acceptance (no ID or terminal event).
    /// Ok transfers ownership and guarantees one Finish through poll/cancel/shutdown.
    #[allow(clippy::too_many_arguments)]
    pub fn start(&mut self, route: Route, request: Request, trusted_roots: Vec<Vec<u8>>,
        time: &'static dyn TimeSource, runtime: &'static Runtime, limits: Limits, now_ms: u64,
    ) -> Result<RequestId, Error> {
        if self.sessions.len() == MAX_SESSIONS { return Err(Error::Capacity); }
        if self.next == u64::MAX { return Err(Error::Exhausted); }
        if now_ms < self.now { return Err(Error::InvalidTime); }
        if limits.timeout_ms == 0 || limits.max_polls == 0 || limits.max_body > crate::BODY_LIMIT {
            return Err(Error::InvalidLimits);
        }
        let deadline = now_ms.checked_add(u64::from(limits.timeout_ms)).ok_or(Error::InvalidTime)?;
        validate_route(&route)?;
        let head = request.method == b"HEAD";
        let bytes = crate::request(&request.method, &request.path, &route.authority, &request.headers, &request.body).map_err(Error::Http)?;
        let tls = Client::new(aluminos_tls::Config { trusted_roots, server_name: route.server_name, time }, runtime).map_err(Error::Tls)?;
        let connection = self.network.connect(route.endpoint, now_ms).map_err(Error::Network)?;
        self.now = now_ms;
        let id = RequestId(self.next); self.next += 1;
        self.sessions.push(Session { id, connection, tls, pending: Ciphertext::new(), request: bytes,
            sent: 0, response: Response::new(limits.max_body, head), deadline, polls: limits.max_polls });
        Ok(id)
    }
    pub fn cancel(&mut self, id: RequestId) -> Option<Event> {
        let index = self.sessions.iter().position(|s| s.id == id)?;
        Some(self.finish(index, Err(Error::Cancelled)))
    }
    pub fn shutdown(&mut self) -> Vec<Event> {
        self.fail_all(Error::Cancelled)
    }
    fn fail_all(&mut self, error: Error) -> Vec<Event> {
        let mut events = Vec::new();
        while !self.sessions.is_empty() { events.push(self.finish(0, Err(error.clone()))); }
        events
    }
    fn finish(&mut self, index: usize, result: Result<(), Error>) -> Event {
        let session = self.sessions.remove(index);
        let id = session.id;
        // Private ownership guarantees a live connection. Release also destroys
        // TCP's retained queues. Frames already handed to a NIC cannot be recalled.
        let released = self.network.release(session.connection);
        debug_assert!(released.is_ok());
        drop(session);
        Event::Finish { id, result }
    }
    /// One bounded NetworkDevice pass, then at most one send/receive/TLS advance
    /// and one application record per session. Returned events retain no borrows.
    /// Time is real caller monotonic milliseconds; max_polls bounds a stalled clock.
    pub fn poll(&mut self, device: &mut impl NetworkDevice, now_ms: u64) -> Vec<Event> {
        if now_ms < self.now { return self.fail_all(Error::InvalidTime); }
        self.now = now_ms;
        if let Err(e) = self.network.poll(device, now_ms) { return self.fail_all(Error::Network(e)); }
        let mut events = Vec::new();
        let mut i = 0;
        while i < self.sessions.len() {
            let s = &mut self.sessions[i];
            let result = if now_ms >= s.deadline || s.polls == 0 { Err(Error::Timeout) }
                else { s.polls -= 1; s.step(&mut self.network) };
            match result {
                Err(e) => events.push(self.finish(i, Err(e))),
                Ok(batch) => {
                    let done = self.sessions[i].response.complete();
                    events.extend(batch);
                    if done { events.push(self.finish(i, Ok(()))); } else { i += 1; }
                }
            }
        }
        events
    }
}
fn validate_route(route: &Route) -> Result<(), Error> {
    let authority = core::str::from_utf8(&route.authority).map_err(|_| Error::InvalidRoute)?;
    let host = if let Some((host, port)) = authority.split_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().ok().is_none_or(|p| p == 0) {
            return Err(Error::InvalidRoute);
        }
        host
    } else { authority };
    if host.is_empty() || !host.eq_ignore_ascii_case(&route.server_name) { return Err(Error::InvalidRoute); }
    Ok(())
}
impl Session {
    fn step(&mut self, network: &mut Network) -> Result<Vec<Event>, Error> {
        self.pending.send_one(network, self.connection)?;
        let tcp = network.state(self.connection).map_err(Error::Network)?;
        if matches!(tcp, TcpState::Closed | TcpState::Failed) { return Err(Error::Network(aluminos_network::Error::Closed)); }
        if tcp == TcpState::Connecting || !self.pending.chunks.is_empty() { return Ok(Vec::new()); }
        let bytes = match network.receive(self.connection).map_err(Error::Network)? {
            Received::Bytes(bytes) => bytes,
            Received::Pending => Vec::new(),
            Received::End => {
                self.tls.transport_eof().map_err(Error::Tls)?;
                self.response.eof().map_err(Error::Http)?;
                return Ok(Vec::new());
            }
        };
        let progress = self.tls.advance(EncryptedInput(bytes)).map_err(Error::Tls)?;
        self.pending.append(progress.encrypted.0)?;
        if !progress.plaintext.0.is_empty() && self.sent == 0 { return Err(Error::Http(crate::Error::Invalid)); }
        let mut events = Vec::new();
        for event in self.response.feed(&progress.plaintext.0).map_err(Error::Http)? {
            match event {
                crate::Event::Headers { status, headers } => events.push(Event::Headers { id: self.id, status, headers }),
                crate::Event::Body(bytes) => events.push(Event::Body { id: self.id, bytes }),
                crate::Event::Complete => (),
            }
        }
        if self.response.complete() { return Ok(events); }
        if matches!(progress.state, TlsState::PeerClosed | TlsState::Closed | TlsState::Failed) {
            return Err(Error::Http(crate::Error::Incomplete));
        }
        if progress.state == TlsState::Connected && self.sent < self.request.len() {
            let end = self.request.len().min(self.sent + aluminos_tls::MAX_PLAINTEXT);
            let encrypted = self.tls.write(Plaintext(self.request[self.sent..end].to_vec())).map_err(|e| Error::Tls(e.error))?;
            self.pending.append(encrypted.0)?;
            self.sent = end;
        }
        Ok(events)
    }
}
