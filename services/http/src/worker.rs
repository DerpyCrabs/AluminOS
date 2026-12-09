//! Owned HTTP work and completion accounting independent of a fallible Manager.
//! Caller serializes access and wakes consumers after releasing its lock.
//! No foreign captures/callbacks, scheduling, transport or packet copies here.
use alloc::{collections::VecDeque, string::String, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};
static NEXT_KEY: AtomicU64 = AtomicU64::new(1);
use crate::{Header, client::{Error, Limits, Request, Route}};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key(u64);
impl Key { pub fn get(self) -> u64 { self.0 } }
pub enum Destination {
    Resolved(Route),
    HttpProxy { server_name: String, authority: Vec<u8>, port: u16, proxy_host: String, proxy_port: u16, dns_server: [u8; 4] },
    Resolve { server_name: String, authority: Vec<u8>, port: u16, dns_server: [u8; 4] },
    ResolvePlain { server_name: String, authority: Vec<u8>, port: u16, dns_server: [u8; 4] },
}
/// Policy-authenticated by the caller before submission, like client::Route.
pub struct Work {
    pub destination: Destination,
    pub request: Request,
    pub roots: Vec<Vec<u8>>,
    pub limits: Limits,
}
/// Retained-input policy for Supervisor::new_bounded only.
pub const MAX_WORK_BYTES: usize = 16 * 1024 * 1024;
impl Work {
    fn retained_bytes(&self) -> usize {
        let destination = match &self.destination {
            Destination::HttpProxy { server_name, authority, proxy_host, .. } => server_name.capacity().saturating_add(authority.capacity()).saturating_add(proxy_host.capacity()),
            Destination::Resolved(r) => r.server_name.capacity().saturating_add(r.authority.capacity()),
            Destination::Resolve { server_name, authority, .. }
            | Destination::ResolvePlain { server_name, authority, .. } => server_name.capacity().saturating_add(authority.capacity()),
        };
        let roots = self.roots.iter().fold(self.roots.capacity().saturating_mul(core::mem::size_of::<Vec<u8>>()),
            |n, root| n.saturating_add(root.capacity()));
        destination.saturating_add(roots).saturating_add(self.request.method.capacity())
            .saturating_add(self.request.path.capacity()).saturating_add(self.request.body.capacity())
            .saturating_add(header_bytes(&self.request.headers))
    }
}
fn header_bytes(fields: &Vec<Header>) -> usize {
    fields.iter().fold(fields.capacity().saturating_mul(core::mem::size_of::<Header>()),
        |n, h| n.saturating_add(h.name.capacity()).saturating_add(h.value.capacity()))
}
pub struct Submission { pub key: Key, pub work: Work, pub needs_decision: bool, pub response_paused: Option<bool> }
#[derive(Debug, PartialEq, Eq)]
pub enum Data {
    Destination(aluminos_network::dns_answer::DestinationAnswer),
    Headers { status: u16, fields: Vec<Header> },
    Body(Vec<u8>),
}
impl Data {
    pub(crate) fn retained_bytes(&self) -> usize {
        match self {
            Self::Destination(answer) => answer.aliases.iter().fold(answer.addresses.capacity() * 4 + answer.aliases.capacity() * core::mem::size_of::<String>(), |n, alias| n.saturating_add(alias.capacity())),
            Self::Body(bytes) => bytes.capacity(),
            Self::Headers { fields, .. } => header_bytes(fields),
        }
    }
}
#[derive(Debug, PartialEq)]
pub enum Terminal { Complete, Cancelled, Shutdown, WorkerFailed, Http(Error) }
#[derive(Debug, PartialEq)]
pub enum Output { Data(Data), Terminal(Terminal) }
#[derive(Debug, PartialEq)]
pub struct Completion { pub key: Key, pub output: Output }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection { Closed, Capacity, Exhausted, Unknown, Finished, NotRunning, OutputFull, Oversized }
pub struct Rejected<T> { pub reason: Rejection, pub value: T }
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase { Waiting, Running, Terminal }
struct Flow { paused: bool, bodies: usize, dirty: bool }
struct Entry { decision_ready: bool, decision_allowed: bool, key: Key, phase: Phase, worker_live: bool, delivered: bool, flow: Option<Flow> }
struct InFlight { key: Key }
/// Noncloneable owner delivery. Dropping without acknowledgment pins capacity;
/// it never silently authorizes resource reuse or claims callback delivery.
pub struct Delivery { completion: Completion, slot: usize }
impl Delivery { pub fn completion(&self) -> &Completion { &self.completion } }

/// Accepted operations grow from actual memory, reserving one terminal each.
/// Construction's request count is an initial reserve, not an admission quota.
/// Data targets and fixed delivery leases apply backpressure until acknowledged;
/// a single already-owned record larger than the byte target is delivered alone.
/// Callers must provide a nonreentrant allocator during submit; its lock is
/// innermost under caller exclusion. No callbacks or transport work run here.
/// Explicit new_bounded retains the caller-selected fixed resource policy.
/// Both queued and owner-held deliveries count toward the limits. Cancellation
/// retires an operation only after worker acknowledgment AND terminal delivery.
pub struct Supervisor {
    entries: Vec<Option<Entry>>,
    input: VecDeque<Submission>,
    output: VecDeque<Completion>,
    inflight: Vec<Option<InFlight>>,
    closed: bool,
    data_limit: usize,
    data_count: usize,
    byte_limit: usize,
    data_bytes: usize,
    bounded: bool,
}
impl Supervisor {
    pub fn new(requests: usize, data_records: usize, data_bytes: usize) -> Result<Self, Rejection> {
        if requests == 0 || data_records == 0 || data_bytes == 0 {
            return Err(Rejection::Capacity);
        }
        let output_slots = requests.checked_add(data_records).ok_or(Rejection::Capacity)?;
        let mut entries = Vec::new();
        entries.try_reserve_exact(requests).map_err(|_| Rejection::Capacity)?;
        entries.resize_with(requests, || None);
        let mut input = VecDeque::new();
        input.try_reserve_exact(requests).map_err(|_| Rejection::Capacity)?;
        let mut output = VecDeque::new();
        output.try_reserve_exact(output_slots).map_err(|_| Rejection::Capacity)?;
        let mut inflight = Vec::new();
        inflight.try_reserve_exact(output_slots).map_err(|_| Rejection::Capacity)?;
        inflight.resize_with(output_slots, || None);
        Ok(Self { entries, input, output, inflight, closed: false,
            data_limit: data_records, data_count: 0, byte_limit: data_bytes, data_bytes: 0, bounded: false })
    }
    /// Explicit fixed admission/input policy for callers that require it.
    pub fn new_bounded(requests: usize, data_records: usize, data_bytes: usize) -> Result<Self, Rejection> {
        let mut supervisor = Self::new(requests, data_records, data_bytes)?;
        supervisor.bounded = true;
        Ok(supervisor)
    }
    pub(crate) fn worker_live(&self, key: Key) -> bool {
        self.index(key).is_some_and(|i| self.entries[i].as_ref().unwrap().worker_live)
    }
    pub fn closed(&self) -> bool { self.closed }
    pub fn active(&self) -> usize { self.entries.iter().flatten().count() }
    /// Includes held delivery leases even after their request entry retired.
    pub fn retired(&self) -> bool {
        self.active() == 0 && self.input.is_empty() && self.output.is_empty()
            && self.inflight.iter().all(Option::is_none)
    }
    pub fn pending(&self) -> usize { self.input.len() }
    pub fn has_output(&self) -> bool { !self.output.is_empty() }
    pub fn submit(&mut self, work: Work) -> Result<Key, Rejected<Work>> {
        self.submit_response(work, false, false)
    }
    pub fn submit_streamed(&mut self, work: Work) -> Result<Key, Rejected<Work>> {
        self.submit_response(work, true, false)
    }
    pub fn submit_with_policy(&mut self, work: Work) -> Result<Key, Rejected<Work>> { self.submit_response(work, true, true) }
    fn submit_response(&mut self, work: Work, streamed: bool, needs_decision: bool) -> Result<Key, Rejected<Work>> {
        if self.closed { return Err(Rejected { reason: Rejection::Closed, value: work }); }
        if self.bounded && work.retained_bytes() > MAX_WORK_BYTES { return Err(Rejected { reason: Rejection::Oversized, value: work }); }
        // Grow metadata before accepting ownership/key. Each admitted operation
        // reserves its terminal independently of data backpressure. Delivery
        // leases remain preallocated to match the native executor reservation.
        let preparation = (|| {
            let available = self.entries.iter().position(Option::is_none);
            if self.bounded && available.is_none() { return Err(Rejection::Capacity); }
            self.input.try_reserve(1).map_err(|_| Rejection::Capacity)?;
            if let Some(index) = available { return Ok(index); }
            let slots = self.entries.len().checked_add(1).and_then(|n| n.checked_add(self.data_limit)).ok_or(Rejection::Capacity)?;
            self.output.try_reserve(slots.saturating_sub(self.output.len())).map_err(|_| Rejection::Capacity)?;
            self.entries.try_reserve(1).map_err(|_| Rejection::Capacity)?;
            self.entries.push(None);
            Ok(self.entries.len() - 1)
        })();
        let index = match preparation { Ok(index) => index, Err(reason) => return Err(Rejected { reason, value: work }) };
        let Ok(serial) = NEXT_KEY.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1)) else {
            return Err(Rejected { reason: Rejection::Exhausted, value: work });
        };
        let key = Key(serial);
        self.entries[index] = Some(Entry { decision_ready: false, decision_allowed: false, key, phase: Phase::Waiting, worker_live: false, delivered: false, flow: streamed.then_some(Flow { paused: true, bodies: 0, dirty: false }) });
        self.input.push_back(Submission { key, work, needs_decision, response_paused: streamed.then_some(true) });
        Ok(key)
    }
    pub fn next_dns_target(&self) -> Option<(String, u16, [u8;4])> {
        let submission = self.input.front()?;
        if submission.needs_decision { return None; }
        match &submission.work.destination {
            Destination::Resolve { server_name, port, dns_server, .. } => Some((server_name.clone(), *port, *dns_server)),
            Destination::ResolvePlain { server_name, port, dns_server, .. } => {
                // Numeric IPv4 endpoints connect directly without DNS lookup.
                if server_name.trim_end_matches('.').parse::<core::net::Ipv4Addr>().is_ok() {
                    None
                } else {
                    Some((server_name.clone(), *port, *dns_server))
                }
            }
            Destination::HttpProxy { proxy_host, proxy_port, dns_server, .. } => {
                // Reachability probes must follow the configured proxy. Numeric
                // proxy endpoints need no DNS lookup.
                if proxy_host.trim_end_matches('.').parse::<core::net::Ipv4Addr>().is_ok() {
                    None
                } else {
                    Some((proxy_host.clone(), *proxy_port, *dns_server))
                }
            }
            Destination::Resolved(_) => None,
        }
    }
    pub fn take_work(&mut self) -> Option<Submission> {
        let mut submission = self.input.pop_front()?;
        let index = self.index(submission.key).expect("queued accepted request");
        let entry = self.entries[index].as_mut().unwrap();
        entry.phase = Phase::Running; entry.worker_live = true;
        if let Some(flow) = entry.flow.as_mut() {
            submission.response_paused = Some(flow.paused || flow.bodies != 0);
            flow.dirty = false;
        }
        Some(submission)
    }
    /// Consumer credit changes are metadata only. The worker applies them to
    /// its Manager after dropping the supervisor lock.
    pub fn pause_response(&mut self, key: Key, paused: bool) -> bool {
        let Some(index) = self.index(key) else { return false; };
        let entry = self.entries[index].as_mut().unwrap();
        if entry.phase == Phase::Terminal { return false; }
        let Some(flow) = entry.flow.as_mut() else { return false; };
        flow.paused = paused; flow.dirty = true;
        true
    }
    pub fn allow_destination(&mut self, key: Key) -> bool {
        let Some(index) = self.index(key) else { return false; };
        let entry = self.entries[index].as_mut().unwrap();
        if entry.phase != Phase::Running || !entry.decision_ready { return false; }
        entry.decision_ready = false;
        entry.decision_allowed = true;
        true
    }
    pub fn take_destination_control(&mut self) -> Option<Key> {
        let entry = self.entries.iter_mut().flatten().find(|e| e.phase == Phase::Running && e.decision_allowed)?;
        entry.decision_allowed = false;
        Some(entry.key)
    }
    pub fn take_response_control(&mut self) -> Option<(Key, bool)> {
        for entry in self.entries.iter_mut().flatten() {
            if entry.phase != Phase::Running { continue; }
            if let Some(flow) = entry.flow.as_mut().filter(|flow| flow.dirty) {
                flow.dirty = false;
                return Some((entry.key, flow.paused || flow.bodies != 0));
            }
        }
        None
    }
    fn index(&self, key: Key) -> Option<usize> {
        self.entries.iter().position(|entry| entry.as_ref().is_some_and(|entry| entry.key == key))
    }
    pub fn publish(&mut self, key: Key, data: Data) -> Result<(), Rejected<Data>> {
        let bytes = data.retained_bytes();
        let reason = match self.index(key).map(|i| self.entries[i].as_ref().unwrap().phase) {
            None => Some(Rejection::Unknown),
            Some(Phase::Terminal) => Some(Rejection::Finished),
            Some(Phase::Waiting) => Some(Rejection::NotRunning),
            Some(Phase::Running) if self.bounded && bytes > self.byte_limit => Some(Rejection::Oversized),
            Some(Phase::Running) if self.data_count == self.data_limit
                || self.data_bytes.checked_add(bytes).is_none()
                || self.data_count != 0 && bytes > self.byte_limit.saturating_sub(self.data_bytes) => Some(Rejection::OutputFull),
            Some(Phase::Running) => None,
        };
        if let Some(reason) = reason { return Err(Rejected { reason, value: data }); }
        if matches!(&data, Data::Destination(_)) {
            let index = self.index(key).unwrap();
            self.entries[index].as_mut().unwrap().decision_ready = true;
        }
        if matches!(&data, Data::Body(_)) {
            let index = self.index(key).unwrap();
            if let Some(flow) = self.entries[index].as_mut().unwrap().flow.as_mut() {
                flow.bodies += 1; flow.dirty = true;
            }
        }
        self.output.push_back(Completion { key, output: Output::Data(data) });
        self.data_count += 1; self.data_bytes += bytes;
        Ok(())
    }
    fn terminal(&mut self, key: Key, terminal: Terminal) -> bool {
        let Some(index) = self.index(key) else { return false; };
        let entry = self.entries[index].as_mut().unwrap();
        if entry.phase == Phase::Terminal { return false; }
        entry.phase = Phase::Terminal;
        if let Some(index) = self.input.iter().position(|work| work.key == key) { self.input.remove(index); }
        self.output.push_back(Completion { key, output: Output::Terminal(terminal) });
        true
    }
    fn retire(&mut self, index: usize) {
        if self.entries[index].as_ref().is_some_and(|entry| entry.delivered && !entry.worker_live) {
            self.entries[index] = None;
        }
    }
    /// Worker acknowledgment: its request/session/resources have been released.
    /// A prior cancellation/terminal wins; return value indicates NEW terminal
    /// publication, not whether an existing cancellation was acknowledged.
    pub fn worker_finished(&mut self, key: Key, terminal: Terminal) -> bool {
        let Some(index) = self.index(key) else { return false; };
        self.entries[index].as_mut().unwrap().worker_live = false;
        let published = self.terminal(key, terminal);
        self.retire(index);
        published
    }
    pub fn cancel(&mut self, key: Key) -> bool { self.terminal(key, Terminal::Cancelled) }
    /// Copy this key out, release the supervisor lock, cancel the actual worker
    /// session, then call worker_finished. No Manager work occurs under this lock.
    pub fn cancellation(&self) -> Option<Key> {
        self.entries.iter().flatten().find(|entry| entry.worker_live && entry.phase == Phase::Terminal).map(|entry| entry.key)
    }
    /// A discarded Manager no longer owns these live keys. Keep submissions
    /// waiting for admission, and live work on any surviving interface.
    pub fn manager_retired(&mut self, survives: impl Fn(Key) -> bool) -> usize {
        let mut published = 0;
        for index in 0..self.entries.len() {
            if let Some(entry) = &self.entries[index] {
                if entry.worker_live && !survives(entry.key) {
                    published += usize::from(self.worker_finished(entry.key, Terminal::WorkerFailed));
                }
            }
        }
        published
    }
    /// Call only AFTER the sole worker's operation/Manager has been destroyed.
    /// Failure itself cannot stop a still-executing worker or revoke its borrows.
    pub fn fail(&mut self) { self.close(true); }
    pub fn shutdown(&mut self) { self.close(false); }
    fn close(&mut self, failed: bool) {
        self.closed = true;
        for index in 0..self.entries.len() {
            if let Some(entry) = &self.entries[index] {
                let key = entry.key;
                if failed { self.worker_finished(key, Terminal::WorkerFailed); }
                else { self.terminal(key, Terminal::Shutdown); }
            }
        }
    }
    /// Transfer a lease to the sole delivery owner without releasing capacity.
    /// Multiple bounded leases permit nested owner callbacks; their dispatch
    /// order must remain FIFO. No callback executes under a supervisor borrow.
    pub fn take_completion(&mut self) -> Option<Delivery> {
        let slot = self.inflight.iter().position(Option::is_none)?;
        let completion = self.output.pop_front()?;
        self.inflight[slot] = Some(InFlight { key: completion.key });
        Some(Delivery { completion, slot })
    }
    /// Consume the lease only after owner callback completion (or explicit owner
    /// teardown). A lease from another supervisor is returned, never discarded.
    pub fn complete_delivery(&mut self, delivery: Delivery) -> Result<(), Delivery> {
        if !self.inflight.get(delivery.slot).and_then(Option::as_ref)
            .is_some_and(|entry| entry.key == delivery.completion.key) { return Err(delivery); }
        match &delivery.completion.output {
            Output::Data(data) => {
                self.data_count -= 1; self.data_bytes -= data.retained_bytes();
                if matches!(data, Data::Body(_)) {
                    if let Some(index) = self.index(delivery.completion.key) {
                        if let Some(flow) = self.entries[index].as_mut().unwrap().flow.as_mut() {
                            flow.bodies -= 1; flow.dirty = true;
                        }
                    }
                }
            }
            Output::Terminal(_) => {
                let index = self.index(delivery.completion.key).expect("terminal accepted request");
                self.entries[index].as_mut().unwrap().delivered = true;
                self.retire(index);
            }
        }
        self.inflight[delivery.slot] = None;
        drop(delivery);
        Ok(())
    }
}

/// Logical URL components must agree with the policy destination. Credentials
/// are caller-supplied Cookie/Authorization headers, scoped to this origin.
pub struct WsRequest {
    pub url: String,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub secure: bool,
    pub origin: Option<String>,
    pub protocols: Vec<String>,
    pub headers: Vec<Header>,
    pub credentials: Vec<Header>,
    pub limits: WsLimits,
}
#[derive(Clone, Copy, Debug)]
pub struct WsLimits {
    pub max_message_bytes: usize,
    /// Maximum framed application bytes waiting for the transport.
    pub max_outbound_bytes: usize,
    /// Each setup and closing handshake has its own monotonic deadline.
    pub handshake_timeout_ms: u32,
}
impl Default for WsLimits {
    fn default() -> Self {
        Self { max_message_bytes: crate::websocket::DEFAULT_MAX_MESSAGE_BYTES,
            max_outbound_bytes: crate::websocket::DEFAULT_MAX_MESSAGE_BYTES + 14,
            handshake_timeout_ms: 30_000 }
    }
}
pub struct WsWork {
    pub destination: Destination,
    pub request: WsRequest,
    pub roots: Vec<Vec<u8>>,
}
pub enum WsCommand {
    Send { is_text: bool, data: Vec<u8> },
    Close { code: u16, reason: String },
}
pub use crate::websocket::WsError;
#[derive(Debug, PartialEq, Eq)]
pub enum WsEvent {
    Connected { protocol: Option<String>, extensions: String },
    Message { is_text: bool, data: Vec<u8> },
    Error(WsError),
    Closed { code: u16, reason: String, clean: bool },
}
/// Policy decisions precede any socket connection, including proxy CONNECT.
#[derive(Debug, PartialEq)]
pub enum WsOutput {
    Destination(aluminos_network::dns_answer::DestinationAnswer),
    Event(WsEvent),
}
