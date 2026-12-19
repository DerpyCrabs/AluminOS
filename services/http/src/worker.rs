//! Owned HTTP work and completion accounting independent of a fallible Manager.
//! Caller serializes access and wakes consumers after releasing its lock.
//! No foreign captures/callbacks, scheduling, transport or packet copies here.
use crate::http_ffi as ffi;
use crate::{
    Header,
    client::{Error, Limits, Request, Route},
};
use alloc::{collections::VecDeque, string::String, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key(u64);
impl Key {
    pub fn get(self) -> u64 {
        self.0
    }
}
pub enum Destination {
    Resolved(Route),
    HttpProxy {
        server_name: String,
        authority: Vec<u8>,
        port: u16,
        proxy_host: String,
        proxy_port: u16,
        dns_server: [u8; 4],
    },
    Resolve {
        server_name: String,
        authority: Vec<u8>,
        port: u16,
        dns_server: [u8; 4],
    },
    ResolvePlain {
        server_name: String,
        authority: Vec<u8>,
        port: u16,
        dns_server: [u8; 4],
    },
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
            Destination::HttpProxy {
                server_name,
                authority,
                proxy_host,
                ..
            } => server_name
                .capacity()
                .saturating_add(authority.capacity())
                .saturating_add(proxy_host.capacity()),
            Destination::Resolved(r) => r
                .server_name
                .capacity()
                .saturating_add(r.authority.capacity()),
            Destination::Resolve {
                server_name,
                authority,
                ..
            }
            | Destination::ResolvePlain {
                server_name,
                authority,
                ..
            } => server_name.capacity().saturating_add(authority.capacity()),
        };
        let roots = self.roots.iter().fold(
            self.roots
                .capacity()
                .saturating_mul(core::mem::size_of::<Vec<u8>>()),
            |n, root| n.saturating_add(root.capacity()),
        );
        destination
            .saturating_add(roots)
            .saturating_add(self.request.method.capacity())
            .saturating_add(self.request.path.capacity())
            .saturating_add(self.request.body.capacity())
            .saturating_add(header_bytes(&self.request.headers))
    }
}
fn header_bytes(fields: &Vec<Header>) -> usize {
    fields.iter().fold(
        fields
            .capacity()
            .saturating_mul(core::mem::size_of::<Header>()),
        |n, h| {
            n.saturating_add(h.name.capacity())
                .saturating_add(h.value.capacity())
        },
    )
}
pub struct Submission {
    pub key: Key,
    pub work: Work,
    pub needs_decision: bool,
    pub response_paused: Option<bool>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Data {
    Destination(aluminos_network::dns_answer::DestinationAnswer),
    Headers { status: u16, fields: Vec<Header> },
    Body(Vec<u8>),
}
impl Data {
    pub(crate) fn retained_bytes(&self) -> usize {
        match self {
            Self::Destination(answer) => answer.aliases.iter().fold(
                answer.addresses.capacity() * 4
                    + answer.aliases.capacity() * core::mem::size_of::<String>(),
                |n, alias| n.saturating_add(alias.capacity()),
            ),
            Self::Body(bytes) => bytes.capacity(),
            Self::Headers { fields, .. } => header_bytes(fields),
        }
    }
}
#[derive(Debug, PartialEq)]
pub enum Terminal {
    Complete,
    Cancelled,
    Shutdown,
    WorkerFailed,
    Http(Error),
}
#[derive(Debug, PartialEq)]
pub enum Output {
    Data(Data),
    Terminal(Terminal),
}
#[derive(Debug, PartialEq)]
pub struct Completion {
    pub key: Key,
    pub output: Output,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    Closed,
    Capacity,
    Exhausted,
    Unknown,
    Finished,
    NotRunning,
    OutputFull,
    Oversized,
}
pub struct Rejected<T> {
    pub reason: Rejection,
    pub value: T,
}

impl Key {
    pub(crate) fn raw(self) -> usize {
        self.0 as usize
    }
}

impl Rejection {
    fn from_code(code: u32) -> Self {
        match code {
            1 => Self::Closed,
            3 => Self::Exhausted,
            4 => Self::Unknown,
            5 => Self::Finished,
            6 => Self::NotRunning,
            7 => Self::OutputFull,
            8 => Self::Oversized,
            _ => Self::Capacity,
        }
    }
}

impl Output {
    pub(crate) fn record(&self, key: usize) -> ffi::Record {
        let (kind, bytes) = match self {
            Self::Data(data) => (
                match data {
                    Data::Destination(_) => 1,
                    Data::Headers { .. } => 2,
                    Data::Body(_) => 3,
                },
                data.retained_bytes(),
            ),
            Self::Terminal(t) => (t.kind(), 0),
        };
        ffi::Record {
            key,
            token: key,
            kind,
            bytes,
        }
    }
}
impl Terminal {
    fn kind(&self) -> u32 {
        match self {
            Self::Complete => 4,
            Self::Cancelled => 5,
            Self::Shutdown => 6,
            Self::WorkerFailed => 7,
            Self::Http(_) => 8,
        }
    }
}

/// Dropping an unacknowledged delivery leaves its capacity charged.
pub struct Delivery {
    completion: Completion,
    slot: usize,
    serial: usize,
}
impl Delivery {
    pub fn completion(&self) -> &Completion {
        &self.completion
    }
}

/// Rust owns the allocations behind records. The registry owns ordering,
/// admission, flow control, terminal selection and delivery leases.
pub struct Supervisor {
    owner: ffi::Handle,
    input: Vec<(Key, Work)>,
    running: Vec<Recipient>,
    payloads: VecDeque<Completion>,
    slots: usize,
}
struct Recipient {
    key: Key,
    discard: bool,
}

impl Supervisor {
    pub fn new(requests: usize, data_records: usize, data_bytes: usize) -> Result<Self, Rejection> {
        Self::create(requests, data_records, data_bytes, false)
    }
    pub fn new_bounded(
        requests: usize,
        data_records: usize,
        data_bytes: usize,
    ) -> Result<Self, Rejection> {
        Self::create(requests, data_records, data_bytes, true)
    }
    fn create(
        requests: usize,
        slots: usize,
        budget: usize,
        bounded: bool,
    ) -> Result<Self, Rejection> {
        let r = ffi::http_worker_new(requests, slots, budget, bounded);
        if r.error != 0 {
            return Err(Rejection::from_code(r.error));
        }
        let mut s = Self {
            owner: ffi::Handle::new(r),
            input: Vec::new(),
            running: Vec::new(),
            payloads: VecDeque::new(),
            slots,
        };
        s.reserve(requests)?;
        Ok(s)
    }
    fn reserve(&mut self, n: usize) -> Result<(), Rejection> {
        let output = n.checked_add(self.slots).ok_or(Rejection::Capacity)?;
        self.input
            .try_reserve_exact(n.saturating_sub(self.input.len()))
            .map_err(|_| Rejection::Capacity)?;
        self.running
            .try_reserve_exact(n.saturating_sub(self.running.len()))
            .map_err(|_| Rejection::Capacity)?;
        self.payloads
            .try_reserve_exact(output.saturating_sub(self.payloads.len()))
            .map_err(|_| Rejection::Capacity)
    }
    pub(crate) fn id(&self) -> usize {
        self.owner.id()
    }
    fn info(&self) -> ffi::Reply {
        ffi::http_worker_info(self.id())
    }
    pub fn closed(&self) -> bool {
        self.info().kind & 1 != 0
    }
    pub fn active(&self) -> usize {
        self.info().value
    }
    pub fn retired(&self) -> bool {
        self.info().kind & 4 != 0
    }
    pub fn pending(&self) -> usize {
        self.info().detail
    }
    pub fn has_output(&self) -> bool {
        self.info().kind & 2 != 0
    }
    pub fn submit(&mut self, work: Work) -> Result<Key, Rejected<Work>> {
        self.submit_response(work, 0)
    }
    pub fn submit_streamed(&mut self, work: Work) -> Result<Key, Rejected<Work>> {
        self.submit_response(work, 1)
    }
    pub fn submit_with_policy(&mut self, work: Work) -> Result<Key, Rejected<Work>> {
        self.submit_response(work, 2)
    }
    fn submit_response(&mut self, work: Work, mode: u32) -> Result<Key, Rejected<Work>> {
        let n = self.active() + 1;
        let capacity = self
            .input
            .capacity()
            .min(self.running.capacity())
            .min(self.payloads.capacity() - self.slots);
        if n > capacity
            && let Err(reason) = self.reserve(n.max(capacity.saturating_mul(2)))
        {
            return Err(Rejected {
                reason,
                value: work,
            });
        }
        let r = ffi::http_worker_submit(self.id(), mode, 0, work.retained_bytes());
        if r.error != 0 {
            return Err(Rejected {
                reason: Rejection::from_code(r.error),
                value: work,
            });
        }
        let key = Key(r.value as u64);
        self.input.push((key, work));
        Ok(key)
    }

    pub fn next_dns_target(&self) -> Option<(String, u16, [u8; 4])> {
        let r = ffi::http_worker_take(self.id(), true);
        if r.value == 0 || r.kind & 2 != 0 {
            return None;
        }
        let (_, work) = self.input.iter().find(|(k, _)| k.raw() == r.value)?;
        let (host, service, dns, plain) = match &work.destination {
            Destination::Resolved(_) => return None,
            Destination::Resolve {
                server_name,
                port,
                dns_server,
                ..
            } => (server_name, *port, *dns_server, false),
            Destination::ResolvePlain {
                server_name,
                port,
                dns_server,
                ..
            } => (server_name, *port, *dns_server, true),
            Destination::HttpProxy {
                proxy_host,
                proxy_port,
                dns_server,
                ..
            } => (proxy_host, *proxy_port, *dns_server, true),
        };
        ffi::http_needs_dns(host.as_bytes(), plain).then(|| (host.clone(), service, dns))
    }
    pub fn take_work(&mut self) -> Option<Submission> {
        let r = ffi::http_worker_take(self.id(), false);
        if r.value == 0 {
            return None;
        }
        let i = self
            .input
            .iter()
            .position(|(key, _)| key.raw() == r.value)
            .expect("accepted work");
        let (key, work) = self.input.swap_remove(i);
        self.running.push(Recipient {
            key,
            discard: false,
        });
        Some(Submission {
            key,
            work,
            needs_decision: r.kind & 2 != 0,
            response_paused: (r.kind & 3 != 0).then_some(r.kind & 4 != 0),
        })
    }
    pub fn pause_response(&mut self, key: Key, paused: bool) -> bool {
        ffi::http_worker_pause(self.id(), key.raw(), paused).value != 0
    }
    pub fn allow_destination(&mut self, key: Key) -> bool {
        ffi::http_worker_allow(self.id(), key.raw()).value != 0
    }
    fn control(&self, mode: u32) -> Option<(Key, bool)> {
        let r = ffi::http_worker_control(self.id(), mode);
        (r.value != 0).then_some((Key(r.value as u64), r.detail != 0))
    }
    pub fn take_destination_control(&mut self) -> Option<Key> {
        self.control(1).map(|p| p.0)
    }
    pub fn take_response_control(&mut self) -> Option<(Key, bool)> {
        self.control(2)
    }
    pub fn cancellation(&self) -> Option<Key> {
        self.control(0).map(|p| p.0)
    }

    pub fn publish(&mut self, key: Key, data: Data) -> Result<(), Rejected<Data>> {
        let output = Output::Data(data);
        let r = ffi::http_worker_publish(self.id(), output.record(key.raw()));
        if r.error != 0 {
            let Output::Data(value) = output else {
                unreachable!()
            };
            return Err(Rejected {
                reason: Rejection::from_code(r.error),
                value,
            });
        }
        self.payloads.push_back(Completion { key, output });
        Ok(())
    }
    fn finish(&mut self, key: Key, terminal: Terminal, ack: bool) -> bool {
        let r = ffi::http_worker_finish(self.id(), key.raw(), terminal.kind(), key.raw(), ack);
        if ack {
            self.running.retain(|p| p.key != key);
        }
        if r.value == 0 {
            return false;
        }
        self.input.retain(|(k, _)| *k != key);
        if !ack && let Some(p) = self.running.iter_mut().find(|p| p.key == key) {
            p.discard = true;
        }
        if matches!(terminal, Terminal::Http(_)) {
            self.payloads.push_back(Completion {
                key,
                output: Output::Terminal(terminal),
            });
        }
        true
    }
    pub fn worker_finished(&mut self, key: Key, terminal: Terminal) -> bool {
        self.finish(key, terminal, true)
    }
    pub fn cancel(&mut self, key: Key) -> bool {
        self.finish(key, Terminal::Cancelled, false)
    }
    pub fn manager_retired(&mut self, survives: impl Fn(Key) -> bool) -> usize {
        self.running.retain(|p| survives(p.key));
        let keep: Vec<_> = self.running.iter().map(|p| p.key.raw()).collect();
        ffi::http_worker_close(self.id(), 2, &keep).value
    }
    pub fn fail(&mut self) {
        ffi::http_worker_close(self.id(), 1, &[]);
        self.running.clear();
        self.input.clear();
    }
    pub fn shutdown(&mut self) {
        ffi::http_worker_close(self.id(), 0, &[]);
        for p in &mut self.running {
            p.discard = true;
        }
        self.input.clear();
    }

    /// Move only payloads whose metadata crossed the engine boundary.
    pub(crate) fn transfer(&mut self, completion: Completion) {
        let Some(i) = self.running.iter().position(|p| p.key == completion.key) else {
            return;
        };
        let discard = self.running[i].discard;
        if matches!(completion.output, Output::Terminal(_)) {
            self.running.swap_remove(i);
        }
        if !discard
            && matches!(
                completion.output,
                Output::Data(_) | Output::Terminal(Terminal::Http(_))
            )
        {
            self.payloads.push_back(completion);
        }
    }
    pub fn take_completion(&mut self) -> Option<Delivery> {
        let mut item = ffi::Record::default();
        let r = ffi::http_worker_deliver(self.id(), core::slice::from_mut(&mut item));
        if r.value == 0 {
            return None;
        }
        let key = Key(item.key as u64);
        let output = match item.kind {
            4 => Output::Terminal(Terminal::Complete),
            5 => Output::Terminal(Terminal::Cancelled),
            6 => Output::Terminal(Terminal::Shutdown),
            7 => Output::Terminal(Terminal::WorkerFailed),
            _ => {
                let payload = self.payloads.pop_front().expect("published payload");
                assert_eq!(payload.key, key);
                payload.output
            }
        };
        Some(Delivery {
            completion: Completion { key, output },
            slot: r.detail,
            serial: r.value,
        })
    }
    pub fn complete_delivery(&mut self, delivery: Delivery) -> Result<(), Delivery> {
        if ffi::http_worker_ack(self.id(), delivery.slot, delivery.serial).value == 0 {
            Err(delivery)
        } else {
            Ok(())
        }
    }
}

#[test]
fn delivery_matches_owned_data_across_cancel_and_http_error() {
    let mut worker = Supervisor::new(2, 1, 8).unwrap();
    let mut start = || {
        let r = ffi::http_worker_submit(worker.id(), 0, 0, 0);
        assert_eq!(r.error, 0);
        assert_eq!(ffi::http_worker_take(worker.id(), false).value, r.value);
        let key = Key(r.value as u64);
        worker.running.push(Recipient {
            key,
            discard: false,
        });
        key
    };
    let first = start();
    let second = start();
    let bytes = b"before".to_vec();
    let address = bytes.as_ptr();
    assert!(worker.publish(first, Data::Body(bytes)).is_ok());
    assert!(worker.cancel(first));
    worker.transfer(Completion {
        key: first,
        output: Output::Data(Data::Body(b"after".to_vec())),
    });
    assert!(!worker.worker_finished(first, Terminal::Complete));
    assert!(worker.worker_finished(second, Terminal::Http(Error::Timeout)));

    let data = worker.take_completion().unwrap();
    let Output::Data(Data::Body(bytes)) = &data.completion().output else {
        panic!("body")
    };
    assert_eq!(bytes.as_ptr(), address);
    assert!(worker.complete_delivery(data).is_ok());
    for (key, terminal) in [
        (first, Terminal::Cancelled),
        (second, Terminal::Http(Error::Timeout)),
    ] {
        let delivery = worker.take_completion().unwrap();
        assert_eq!(
            delivery.completion(),
            &Completion {
                key,
                output: Output::Terminal(terminal)
            }
        );
        assert!(worker.complete_delivery(delivery).is_ok());
    }
    assert!(worker.retired());
    assert!(worker.payloads.is_empty());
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
        Self {
            max_message_bytes: crate::websocket::DEFAULT_MAX_MESSAGE_BYTES,
            max_outbound_bytes: crate::websocket::DEFAULT_MAX_MESSAGE_BYTES + 14,
            handshake_timeout_ms: 30_000,
        }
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
    Connected {
        protocol: Option<String>,
        extensions: String,
    },
    Message {
        is_text: bool,
        data: Vec<u8>,
    },
    Error(WsError),
    Closed {
        code: u16,
        reason: String,
        clean: bool,
    },
}
/// Policy decisions precede any socket connection, including proxy CONNECT.
#[derive(Debug, PartialEq)]
pub enum WsOutput {
    Destination(aluminos_network::dns_answer::DestinationAnswer),
    Event(WsEvent),
}
