#[path="../../../kernel/src/browser_http_admission.rs"]
mod browser_http_admission;
use aluminos_net::{Error as DriverError, Frame, FrameRef, FrameSink, MacAddress, NetworkDevice};
use aluminos_network::*;
use aluminos_http::client::{Manager, Route, Request, Limits, Event};
use smoltcp::{
    iface::{Config as IfConfig, Interface, SocketSet},
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    socket::tcp,
    time::Instant,
    wire::{EthernetAddress, IpCidr, Ipv4Address},
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
type Queue = Rc<RefCell<VecDeque<Vec<u8>>>>;
struct Wire {
    input: Queue,
    output: Queue,
    busy: bool,
    fault: bool,
    sent: usize,
}
impl NetworkDevice for Wire {
    fn mac_address(&self) -> MacAddress {
        MacAddress([2, 0, 0, 0, 0, 1])
    }
    fn transmit(&mut self, frame: FrameRef<'_>) -> Result<(), DriverError> {
        if self.fault {
            return Err(DriverError::Device);
        }
        if self.busy {
            return Err(DriverError::Busy);
        }
        self.output.borrow_mut().push_back(frame.bytes().to_vec());
        self.sent += 1;
        Ok(())
    }
    fn poll(&mut self, budget: usize, sink: &mut dyn FrameSink) -> Result<usize, DriverError> {
        if self.fault { return Err(DriverError::Device); }
        let mut count = 0;
        for _ in 0..budget {
            if !sink.can_receive() { break; }
            let Some(bytes) = self.input.borrow_mut().pop_front() else {
                break;
            };
            sink.receive(Frame::copy_from(FrameRef::new(&bytes).unwrap()).as_ref());
            count += 1;
        }
        Ok(count)
    }
}
struct Peer {
    input: Queue,
    output: Queue,
}
struct Rx(Vec<u8>);
struct Tx(Queue);
impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}
impl TxToken for Tx {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut b = vec![0; len];
        let r = f(&mut b);
        self.0.borrow_mut().push_back(b);
        r
    }
}
impl Device for Peer {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx;
    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx)> {
        self.input
            .borrow_mut()
            .pop_front()
            .map(|b| (Rx(b), Tx(self.output.clone())))
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx> {
        Some(Tx(self.output.clone()))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ethernet;
        c.max_transmission_unit = 1514;
        c
    }
}
fn setup() -> (Network, Wire, Peer, Interface, SocketSet<'static>, smoltcp::iface::SocketHandle) { setup_timeout(1000) }
fn setup_timeout(timeout_ms: u32) -> (
    Network,
    Wire,
    Peer,
    Interface,
    SocketSet<'static>,
    smoltcp::iface::SocketHandle,
) {
    let a = Queue::default();
    let b = Queue::default();
    let wire = Wire {
        input: a.clone(),
        output: b.clone(),
        busy: false,
        fault: false,
        sent: 0,
    };
    let mut peer = Peer {
        input: b,
        output: a,
    };
    let mut cfg = IfConfig::new(EthernetAddress([2, 0, 0, 0, 0, 2]).into());
    cfg.random_seed = 456;
    let mut iface = Interface::new(cfg, &mut peer, Instant::from_millis(0));
    iface.update_ip_addrs(|a| {
        a.push(IpCidr::new(Ipv4Address::new(10, 0, 2, 2).into(), 24))
            .unwrap();
    });
    let mut sockets = SocketSet::new(vec![]);
    let mut socket = tcp::Socket::new(
        tcp::SocketBuffer::new(vec![0; 8192]),
        tcp::SocketBuffer::new(vec![0; 8192]),
    );
    socket.listen(443).unwrap();
    let handle = sockets.add(socket);
    let net = Network::new(
        Config {
            address: [10, 0, 2, 15],
            prefix_len: 24,
            gateway: Some([10, 0, 2, 2]),
            random_seed: 123,
            connect_timeout_ms: timeout_ms,
        },
        &wire,
        0,
    )
    .unwrap();
    (net, wire, peer, iface, sockets, handle)
}
fn endpoint() -> Endpoint {
    Endpoint {
        address: [10, 0, 2, 2],
        port: 443,
    }
}
#[test]
fn manager_starts_empty() {
    let (network, ..) = setup();
    assert_eq!(Manager::new_bounded(network).active(), 0);
}

use aluminos_tls::{Entropy, EntropyError, Runtime, TimeSource};
use std::{io::{Cursor, Read, Write}, sync::Arc, time::{SystemTime, UNIX_EPOCH}};
#[derive(Debug)]
struct OsEntropy;
impl Entropy for OsEntropy {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), EntropyError> { getrandom::getrandom(bytes).map_err(|_| EntropyError) }
}
static ENTROPY: OsEntropy = OsEntropy;
static RUNTIME: Runtime = Runtime::new(&ENTROPY);
#[derive(Debug)]
struct Clock;
impl TimeSource for Clock {
    fn unix_time(&self) -> Option<u64> { SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs()) }
}
static CLOCK: Clock = Clock;
fn fixture() -> (Vec<u8>, rustls::ServerConnection) {
    let (root, config) = fixture_config();
    (root, rustls::ServerConnection::new(config).unwrap())
}
fn fixture_config() -> (Vec<u8>, Arc<rustls::ServerConfig>) {
    fixture_provider(rustls::crypto::ring::default_provider())
}
fn fixture_provider(provider: rustls::crypto::CryptoProvider) -> (Vec<u8>, Arc<rustls::ServerConfig>) {
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(vec![]).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let root = params.self_signed(&key).unwrap();
    let issuer = rcgen::Issuer::from_params(&params, &key);
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let leaf = rcgen::CertificateParams::new(vec!["localhost".into()]).unwrap().signed_by(&leaf_key, &issuer).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13]).unwrap().with_no_client_auth()
        .with_single_cert(vec![leaf.der().clone()], rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into()).unwrap();
    (root.der().to_vec(), Arc::new(config))
}
fn route() -> Route { Route { server_name: "localhost".into(), authority: b"localhost".to_vec(), endpoint: endpoint() } }
fn request() -> Request { Request { method: b"GET".to_vec(), path: b"/actual".to_vec(), headers: vec![], body: vec![] } }
fn limits() -> Limits { Limits { timeout_ms: 30_000, max_polls: 10_000, max_body: 100_000 } }
fn start(m: &mut Manager, root: &[u8], now: u64) -> aluminos_http::client::RequestId {
    m.start(route(), request(), vec![root.to_vec()], &CLOCK, &RUNTIME, limits(), now).unwrap()
}
#[test]
fn cancellation_capacity_nonreuse_and_shutdown() {
    let (network, mut wire, ..) = setup();
    let (root, _) = fixture();
    let mut m = Manager::new_bounded(network);
    let ids: Vec<_> = (0..32).map(|_| start(&mut m, &root, 0)).collect();
    assert_eq!(m.start(route(), request(), vec![root.clone()], &CLOCK, &RUNTIME, limits(), 0), Err(aluminos_http::client::Error::Capacity));
    for id in ids {
        assert_eq!(m.cancel(id), Some(Event::Finish { id, result: Err(aluminos_http::client::Error::Cancelled) }));
        assert!(m.cancel(id).is_none());
    }
    for _ in 0..12 { let id = start(&mut m, &root, 0); assert!(id.get() > 32); assert!(m.cancel(id).is_some()); }
    let id = start(&mut m, &root, 0);
    assert_eq!(m.shutdown(), vec![Event::Finish { id, result: Err(aluminos_http::client::Error::Cancelled) }]);
    assert!(m.shutdown().is_empty());
    assert!(m.poll(&mut wire, 0).is_empty());
}
#[test]
fn timeout_stalled_clock_backward_clock_and_device_failure_finish_once() {
    let (network, mut wire, ..) = setup(); let (root, _) = fixture(); let mut m = Manager::new_bounded(network);
    let mut cap = limits(); cap.max_polls = 2;
    let id = m.start(route(), request(), vec![root.clone()], &CLOCK, &RUNTIME, cap, 0).unwrap();
    for _ in 0..100 { assert!(m.poll_at(0).unwrap().is_some()); }
    assert_eq!(wire.sent, 0, "readiness does not drive the device or TLS");
    assert!(m.poll(&mut wire, 0).is_empty()); assert!(m.poll(&mut wire, 0).is_empty());
    assert_eq!(m.poll(&mut wire, 0), vec![Event::Finish { id, result: Err(aluminos_http::client::Error::Timeout) }]);
    let id = start(&mut m, &root, 1);
    assert_eq!(m.poll(&mut wire, 0), vec![Event::Finish { id, result: Err(aluminos_http::client::Error::InvalidTime) }]);
    let id = start(&mut m, &root, 2); wire.fault = true;
    assert_eq!(m.poll(&mut wire, 2), vec![Event::Finish { id, result: Err(aluminos_http::client::Error::Network(Error::Device(DriverError::Device))) }]);
    assert_eq!(m.active(), 0); assert!(m.cancel(id).is_none());
    wire.fault = false;
    let id = start(&mut m, &root, 3);
    assert_eq!(m.poll(&mut wire, 30_003), vec![Event::Finish { id, result: Err(aluminos_http::client::Error::Timeout) }]);
}
#[test]
fn rejects_unbound_authority_and_accepts_attested_port_translation() {
    let (network, ..) = setup(); let (root, _) = fixture(); let mut m = Manager::new_bounded(network);
    for authority in [b"other.test".as_slice(), b"localhost:0", b"localhost:65536", b"localhost:abc", b"localhost:443:443"] {
        let mut r = route(); r.authority = authority.to_vec();
        assert_eq!(m.start(r, request(), vec![root.clone()], &CLOCK, &RUNTIME, limits(), 0), Err(aluminos_http::client::Error::InvalidRoute));
    }
    let mut r = route(); r.endpoint.port = 8443;
    let id = m.start(r, request(), vec![root], &CLOCK, &RUNTIME, limits(), 0).unwrap();
    assert_eq!(id.get(), 1); assert!(m.cancel(id).is_some());
}

// In-memory Ethernet is a model device only. The production Manager runs the
// actual Network and TLS services; this peer implements TCP and a real TLS server.
fn exchange(response: &[u8], request_body: Vec<u8>, wrong_name: bool) -> (Vec<Event>, Vec<u8>, Manager) {
    exchange_with_cancel(response, request_body, wrong_name, false)
}
fn exchange_with_cancel(response: &[u8], request_body: Vec<u8>, wrong_name: bool, cancel_mid_request: bool) -> (Vec<Event>, Vec<u8>, Manager) {
    exchange_with_tls_corruption(response, request_body, wrong_name, cancel_mid_request, false, false)
}
fn exchange_with_tls_corruption(response: &[u8], request_body: Vec<u8>, wrong_name: bool,
    cancel_mid_request: bool, corrupt_close: bool, corrupt_body: bool) -> (Vec<Event>, Vec<u8>, Manager) {
    exchange_with_response_pause(response, request_body, wrong_name, cancel_mid_request, corrupt_close, corrupt_body, false)
}
fn exchange_with_response_pause(response: &[u8], request_body: Vec<u8>, wrong_name: bool,
    cancel_mid_request: bool, corrupt_close: bool, corrupt_body: bool, pause_response: bool) -> (Vec<Event>, Vec<u8>, Manager) {
    let (network, mut wire, mut peer, mut iface, mut sockets, handle) = setup();
    let (root, mut tls) = fixture(); let mut m = Manager::new_bounded(network);
    let mut req = request(); req.method = b"POST".to_vec(); req.body = request_body.clone();
    req.headers.push(aluminos_http::Header::new(b"X-Owned", b"yes"));
    let mut r = route(); if wrong_name { r.server_name = "wrong.test".into(); r.authority = b"wrong.test".to_vec(); }
    let id = m.start(r, req, vec![root], &CLOCK, &RUNTIME, limits(), 0).unwrap();
    if pause_response { assert!(m.disable_session_resumption(id)); }
    let mut encrypted_received = 0; let mut received = Vec::new(); let mut pending = VecDeque::new(); let mut sent_response = false; let mut events = Vec::new(); let mut mutated = false; let mut response_offset = 0;
    let mut paused_at = None;
    let mut resumed = false;
    for t in 0..10_000 {
        // Delay NIC and peer reads after handshake, exercising retained ciphertext
        // across driver and TCP backpressure with a multi-record request body.
        wire.busy = (10..30).contains(&t) || (70..130).contains(&t);
        if paused_at.is_some_and(|start| t == start + 100) {
            assert!(m.set_response_paused(id, false)); resumed = true;
        }
        let batch = m.poll(&mut wire, t);
        if paused_at.is_some_and(|start| t > start && t < start + 100) {
            assert!(batch.iter().all(|e| !matches!(e, Event::Body { .. } | Event::Finish { .. })), "paused response advanced");
        }
        if pause_response && paused_at.is_none() && batch.iter().any(|e| matches!(e, Event::Body { .. })) {
            assert!(!m.disable_session_resumption(id)); // Handshake is already active.
            assert!(!batch.iter().any(|e| matches!(e, Event::Finish { .. })));
            assert!(m.set_response_paused(id, true)); paused_at = Some(t);
        }
        events.extend(batch);
        iface.poll(Instant::from_millis(t as i64), &mut peer, &mut sockets);
        let socket = sockets.get_mut::<tcp::Socket>(handle);
        if paused_at.is_some_and(|start| t == start + 99) {
            assert!(socket.send_queue() > 0 || !pending.is_empty(), "paused TCP receiver did not backpressure its peer");
        }
        if !(40..200).contains(&t) && socket.can_recv() {
            let bytes = socket.recv(|b| (b.len(), b.to_vec())).unwrap();
            encrypted_received += bytes.len();
            let mut cursor = Cursor::new(bytes);
            while cursor.position() < cursor.get_ref().len() as u64 {
                assert!(tls.read_tls(&mut cursor).unwrap() > 0);
                tls.process_new_packets().unwrap();
            }
            let mut plain = vec![0; 65536];
            loop {
                match tls.reader().read(&mut plain) { Ok(0) | Err(_) => break, Ok(n) => received.extend_from_slice(&plain[..n]) }
            }
        }
        if cancel_mid_request && received.len() >= 16384 {
            events.push(m.cancel(id).expect("live encrypted request"));
            break;
        }
        if !sent_response && received.windows(4).position(|p| p == b"\r\n\r\n").is_some_and(|i| received.len() == i + 4 + request_body.len()) {
            response_offset += tls.writer().write(&response[response_offset..]).unwrap();
            if response_offset == response.len() { tls.send_close_notify(); sent_response = true; }
        }
        if tls.wants_write() {
            let mut bytes = Vec::new(); tls.write_tls(&mut bytes).unwrap();
            if sent_response && !mutated && (corrupt_close || corrupt_body) {
                let index = if corrupt_body { 5 + u16::from_be_bytes([bytes[3],bytes[4]]) as usize - 1 } else { bytes.len()-1 };
                bytes[index] ^= 1; mutated = true;
            }
            pending.extend(bytes);
        }
        if socket.can_send() && !pending.is_empty() {
            let bytes: Vec<_> = pending.iter().copied().take(1500).collect();
            let n = socket.send_slice(&bytes).unwrap(); pending.drain(..n);
        }
        if events.iter().any(|e| matches!(e, Event::Finish { .. })) { break; }
    }
    assert_eq!(events.iter().filter(|e| matches!(e, Event::Finish { id: got, .. } if *got == id)).count(), 1, "events={events:?} received={} pending={} sent_response={} tcp={:?} encrypted_received={} handshake={} rx={} tx={}", received.len(), pending.len(), sent_response, sockets.get::<tcp::Socket>(handle).state(), encrypted_received, tls.is_handshaking(), sockets.get::<tcp::Socket>(handle).recv_queue(), sockets.get::<tcp::Socket>(handle).send_queue());
    assert_eq!(m.active(), 0); assert!(m.cancel(id).is_none()); assert!(m.poll(&mut wire, 10_001).is_empty());
    if pause_response { assert!(paused_at.is_some() && resumed); }
    assert!(!m.set_response_paused(id, true));
    assert!(!m.disable_session_resumption(id));
    (events, received, m)
}
#[test]
fn real_tcp_tls_status_headers_body_and_large_owned_request_under_backpressure() {
    let body: Vec<_> = (0..70_000).map(|i| (i % 251) as u8).collect();
    let response_body = vec![b'x'; 20_000];
    let mut response = b"HTTP/1.1 404 Not Found\r\nContent-Length: 20000\r\nX-Actual: yes\r\n\r\n".to_vec(); response.extend(&response_body);
    let (events, received, mut m) = exchange(&response, body.clone(), false);
    assert!(matches!(events.first(), Some(Event::Headers { status: 404, .. })));
    assert!(matches!(events.last(), Some(Event::Finish { result: Ok(()), .. })));
    let actual: Vec<_> = events.into_iter().filter_map(|e| match e { Event::Body { bytes, .. } => Some(bytes), _ => None }).flatten().collect();
    assert_eq!(actual, response_body);
    assert!(received.starts_with(b"POST /actual HTTP/1.1\r\nHost: localhost\r\n"));
    let offset = received.windows(4).position(|p| p == b"\r\n\r\n").unwrap() + 4;
    assert_eq!(&received[offset..], body);
    let (root, _) = fixture(); let id = start(&mut m, &root, 10_001); assert!(id.get() > 1); assert!(m.cancel(id).is_some());
}
#[test]
fn compressed_tls_response_can_span_multiple_delivery_turns() {
    let gzip = include_bytes!("fixtures/repeated-body.gz");
    let mut response = format!("HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n", gzip.len()).into_bytes();
    response.extend_from_slice(gzip);
    let (events, request, _) = exchange(&response, Vec::new(), false);
    assert!(request.windows(b"Accept-Encoding: gzip".len()).any(|w| w == b"Accept-Encoding: gzip"));
    assert!(matches!(events.last(), Some(Event::Finish { result: Ok(()), .. })));
    let mut decoded = Vec::new();
    for event in events {
        if let Event::Body { bytes, .. } = event {
            assert!(bytes.len() <= aluminos_tls::MAX_PLAINTEXT);
            decoded.extend(bytes);
        }
    }
    assert_eq!(decoded, b"abcde".repeat(20000));
}

#[test]
fn real_tls_rejects_wrong_identity_and_codec_unsupported_or_truncated_response() {
    let (events, _, _) = exchange(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", vec![], true);
    assert!(matches!(events.as_slice(), [Event::Finish { result: Err(aluminos_http::client::Error::Tls(_)), .. }]));
    for response in [b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n".as_slice(), b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n", b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort"] {
        let (events, _, _) = exchange(response, vec![], false);
        assert!(matches!(events.last(), Some(Event::Finish { result: Err(aluminos_http::client::Error::Http(_)), .. })));
    }
}

#[test]
fn six_real_exchanges_reuse_one_owner_after_completion_and_cancel() {
    let (network, mut wire, mut peer, mut iface, mut sockets, handle) = setup();
    let mut m = Manager::new_bounded(network); let mut now = 0; let mut last_id = 0;
    for _ in 0..6 {
        let (root, mut tls) = fixture();
        let cancelled = start(&mut m, &root, now); assert!(m.cancel(cancelled).is_some());
        let socket = sockets.get_mut::<tcp::Socket>(handle); socket.abort(); socket.listen(443).unwrap();
        let id = start(&mut m, &root, now); assert!(id.get() > last_id); last_id = id.get();
        let mut received = Vec::new(); let mut pending = VecDeque::new(); let mut answered = false; let mut events = Vec::new();
        for _ in 0..2_000 {
            now += 1; events.extend(m.poll(&mut wire, now));
            iface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
            let socket = sockets.get_mut::<tcp::Socket>(handle);
            if socket.can_recv() {
                let bytes = socket.recv(|b| (b.len(), b.to_vec())).unwrap(); let mut cursor = Cursor::new(bytes);
                while cursor.position() < cursor.get_ref().len() as u64 {
                    assert!(tls.read_tls(&mut cursor).unwrap() > 0); tls.process_new_packets().unwrap();
                }
                let mut plain = [0; 4096];
                while let Ok(n) = tls.reader().read(&mut plain) { if n == 0 { break; } received.extend_from_slice(&plain[..n]); }
            }
            if !answered && received.ends_with(b"\r\n\r\n") {
                tls.writer().write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 3\r\n\r\nyes").unwrap(); answered = true;
            }
            if tls.wants_write() { let mut bytes = Vec::new(); tls.write_tls(&mut bytes).unwrap(); pending.extend(bytes); }
            if socket.can_send() && !pending.is_empty() {
                let bytes: Vec<_> = pending.iter().copied().take(1500).collect(); let n = socket.send_slice(&bytes).unwrap(); pending.drain(..n);
            }
            if events.iter().any(|e| matches!(e, Event::Finish { .. })) { break; }
        }
        assert!(matches!(events.first(), Some(Event::Headers { status: 201, .. })), "{events:?}");
        assert_eq!(events.last(), Some(&Event::Finish { id, result: Ok(()) }));
        assert_eq!(events.iter().filter(|e| matches!(e, Event::Finish { .. })).count(), 1);
        assert_eq!(m.active(), 0);
    }
}

#[test]
fn cancel_destroys_live_tls_and_pending_multirecord_request() {
    let (events, received, mut manager) = exchange_with_cancel(b"", vec![7; 70_000], false, true);
    assert!(matches!(events.as_slice(), [Event::Finish { result: Err(aluminos_http::client::Error::Cancelled), .. }]));
    assert!(received.len() >= 16384 && received.len() < 70_000);
    let (root, _) = fixture();
    let next = start(&mut manager, &root, 10_001);
    assert!(next.get() > 1);
    assert!(manager.cancel(next).is_some());
}

#[path = "dns.rs.inc"]
mod dns;


#[test]
fn real_tls_chunked_response_emits_decoded_body_and_one_finish() {
    // Synthetic in-memory transport with an actual rustls TLS peer. Exercise
    // both the formerly rejected valid empty body and a multi-record response.
    for body in [Vec::new(), vec![b'c'; 20_000]] {
        let mut response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nX-Actual: yes\r\n\r\n".to_vec();
        for chunk in body.chunks(1700) {
            response.extend_from_slice(format!("{:x};part=actual\r\n", chunk.len()).as_bytes());
            response.extend_from_slice(chunk);
            response.extend_from_slice(b"\r\n");
        }
        response.extend_from_slice(b"0\r\nX-Checksum: yes\r\n\r\n");
        let (events, received, _) = exchange(&response, vec![], false);
        assert!(received.starts_with(b"POST /actual HTTP/1.1\r\nHost: localhost\r\n"));
        let id = match events.first() {
            Some(Event::Headers { id, status: 200, .. }) => *id,
            other => panic!("expected authenticated response headers: {other:?}"),
        };
        let actual: Vec<_> = events.iter().filter_map(|event| match event {
            Event::Body { id: got, bytes } => { assert_eq!(*got, id); Some(bytes.as_slice()) }
            _ => None,
        }).flatten().copied().collect();
        assert_eq!(actual, body);
        assert_eq!(events.last(), Some(&Event::Finish { id, result: Ok(()) }));
        assert_eq!(events.iter().filter(|event| matches!(event, Event::Finish { .. })).count(), 1);
    }
}


#[test]
fn exact_authenticated_http_finishes_with_separate_later_tls_failure_diagnostic() {
    for response in [b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".as_slice(),
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n"] {
        let(events,_,mut manager)=exchange_with_tls_corruption(response,vec![],false,false,true,false);
        let id=match events.first(){Some(Event::Headers{id,status:200,..})=>*id,other=>panic!("{other:?}")};
        let body:Vec<u8>=events.iter().filter_map(|event|match event{Event::Body{bytes,..}=>Some(bytes.as_slice()),_=>None}).flatten().copied().collect();
        assert_eq!(body,b"hello");
        assert!(matches!(&events[events.len()-2],Event::TlsFailure{id:got,error:aluminos_tls::Error::Tls(rustls::Error::DecryptError)} if *got==id));
        assert_eq!(events.last(),Some(&Event::Finish{id,result:Ok(())}));
        assert_eq!(events.iter().filter(|event|matches!(event,Event::TlsFailure{..})).count(),1);
        assert!(manager.cancel(id).is_none());
        let(root,_)=fixture();let next=start(&mut manager,&root,10_001);assert!(next.get()>id.get());assert!(manager.cancel(next).is_some());
    }
}
#[test]
fn incomplete_or_tampered_http_cannot_use_authenticated_prefix_as_completion() {
    for response in [b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort".as_slice(),
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n"] {
        let(events,_,_)=exchange_with_tls_corruption(response,vec![],false,false,true,false);
        assert!(matches!(events.last(),Some(Event::Finish{result:Err(aluminos_http::client::Error::Tls(aluminos_tls::Error::Tls(rustls::Error::DecryptError))),..})));
        assert!(!events.iter().any(|event|matches!(event,Event::TlsFailure{..})));
    }
    let(events,_,_)=exchange_with_tls_corruption(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",vec![],false,false,false,true);
    assert!(matches!(events.as_slice(),[Event::Finish{result:Err(aluminos_http::client::Error::Tls(_)),..}]));
    let(events,_,_)=exchange_with_tls_corruption(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhelloEXTRA",vec![],false,false,true,false);
    assert!(matches!(events.last(),Some(Event::Finish{result:Err(aluminos_http::client::Error::Http(_)),..})));
}

#[path = "fixed_queue.rs.inc"]
mod fixed_queue;

#[path = "retry.rs.inc"]
mod retry;

#[path = "support/engine.rs"]
mod engine;

#[test]
fn ordinary_manager_accepts_many_live_tcp_and_dns_requests_and_retires_once() {
    let (network, ..) = setup(); let (root, _) = fixture();
    let mut manager = Manager::new(network);
    let mut ids: Vec<_> = (0..65).map(|_| start(&mut manager,&root,0)).collect();
    for _ in 0..65 {
        ids.push(manager.start_queued_resolving("localhost".into(),b"localhost".to_vec(),443,[10,0,2,2],
            request(),vec![root.clone()],&CLOCK,&RUNTIME,limits(),0).unwrap());
    }
    assert_eq!(manager.active(),130);
    let cancelled = ids.remove(0); assert!(manager.cancel(cancelled).is_some()); assert!(manager.cancel(cancelled).is_none());
    let events = manager.shutdown();
    assert_eq!(events.len(),ids.len());
    for (event,id) in events.into_iter().zip(ids) { assert_eq!(event,Event::Finish {id,result:Err(aluminos_http::client::Error::Cancelled)}); }
    assert_eq!(manager.active(),0); assert!(manager.shutdown().is_empty());
}

#[test]
fn unbounded_request_keeps_actual_chunked_tls_stream_across_long_idle_and_cancels_exactly_once() {
    let (network,mut wire,mut peer,mut iface,mut sockets,handle)=setup_timeout(0);
    let(root,mut tls)=fixture(); let mut manager=Manager::new(network);
    let id=manager.start(route(),request(),vec![root],&CLOCK,&RUNTIME,Limits::unbounded(),0).unwrap();
    let mut received=Vec::new(); let mut pending=VecDeque::new();
    let mut sent=false; let mut body=Vec::new(); let mut idle=0;
    for tick in 0..1000u64 {
        let now=if body.is_empty(){tick}else{u64::from(u32::MAX)+tick};
        let batch=manager.poll(&mut wire,now);
        assert!(!batch.iter().any(|event|matches!(event,Event::Finish{..})),"no OS application deadline: {batch:?}");
        for event in batch {if let Event::Body{bytes,..}=event{body.extend(bytes);}}
        iface.poll(Instant::from_millis(now as i64),&mut peer,&mut sockets);
        let socket=sockets.get_mut::<tcp::Socket>(handle);
        if socket.can_recv() {
            let bytes=socket.recv(|bytes|(bytes.len(),bytes.to_vec())).unwrap(); let mut cursor=Cursor::new(bytes);
            while cursor.position()<cursor.get_ref().len()as u64 {assert!(tls.read_tls(&mut cursor).unwrap()>0);tls.process_new_packets().unwrap();}
            let mut plain=[0;4096]; loop {match tls.reader().read(&mut plain){Ok(0)|Err(_)=>break,Ok(n)=>received.extend_from_slice(&plain[..n])}}
        }
        if !sent && received.windows(4).any(|bytes|bytes==b"\r\n\r\n") {
            tls.writer().write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/event-stream\r\n\r\n3\r\nabc\r\n").unwrap();sent=true;
        }
        if tls.wants_write(){let mut bytes=Vec::new();tls.write_tls(&mut bytes).unwrap();pending.extend(bytes);}
        if socket.can_send()&&!pending.is_empty(){let bytes:Vec<_>=pending.iter().copied().take(1500).collect();let n=socket.send_slice(&bytes).unwrap();pending.drain(..n);}
        if !body.is_empty(){idle+=1;if idle==32 {assert_eq!(body,b"abc");assert_eq!(manager.active(),1);assert!(now>u64::from(u32::MAX));break;}}
    }
    assert_eq!(idle,32,"actual authenticated streaming response stayed open across a long idle");
    assert_eq!(manager.cancel(id),Some(Event::Finish{id,result:Err(aluminos_http::client::Error::Cancelled)}));
    assert!(manager.cancel(id).is_none());assert_eq!(manager.active(),0);
}

#[test]
fn real_tls_response_pause_keeps_body_bounded_and_resumes_without_loss() {
    let body: Vec<_> = (0..96_000).map(|i| (i % 251) as u8).collect();
    let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
    response.extend_from_slice(&body);
    let (events, _, _) = exchange_with_response_pause(&response, Vec::new(), false, false, false, false, true);
    let delivered: Vec<_> = events.iter().filter_map(|event| match event { Event::Body { bytes, .. } => Some(bytes.as_slice()), _ => None }).flatten().copied().collect();
    assert_eq!(delivered, body);
    assert!(events.iter().any(|event| matches!(event, Event::Finish { result: Ok(()), .. })));
}

#[test]
fn paused_request_can_be_cancelled_before_response() {
    let (network, ..) = setup(); let (root, _) = fixture(); let mut manager = Manager::new_bounded(network);
    let id = manager.start(route(), request(), vec![root], &CLOCK, &RUNTIME, limits(), 0).unwrap();
    assert!(manager.set_response_paused(id, true));
    assert!(matches!(manager.cancel(id), Some(Event::Finish { .. })));
    assert!(!manager.set_response_paused(id, false));
    assert_eq!(manager.active(), 0);
}

#[test]
fn paused_request_still_obeys_explicit_deadline_and_queued_cancellation() {
    let (network, mut wire, ..) = setup(); let (root, _) = fixture(); let mut manager = Manager::new_bounded(network);
    let mut cap = limits(); cap.timeout_ms = 10;
    let id = manager.start(route(), request(), vec![root], &CLOCK, &RUNTIME, cap, 0).unwrap();
    assert!(manager.set_response_paused(id, true));
    assert_eq!(manager.poll(&mut wire, 10), vec![Event::Finish { id, result: Err(aluminos_http::client::Error::Timeout) }]);
    assert!(!manager.set_response_paused(id, false));

    let (network, ..) = setup(); let (root, _) = fixture(); let mut manager = Manager::new_bounded(network);
    let mut ids = Vec::new();
    for _ in 0..=aluminos_http::client::MAX_SESSIONS { ids.push(manager.start_queued(route(), request(), vec![root.clone()], &CLOCK, &RUNTIME, limits(), 0).unwrap()); }
    let queued = *ids.last().unwrap();
    assert!(manager.disable_session_resumption(queued));
    assert!(manager.set_response_paused(queued, true));
    assert!(matches!(manager.cancel(queued), Some(Event::Finish { id, .. }) if id == queued));
    assert!(!manager.set_response_paused(queued, false));
    assert_eq!(manager.shutdown().len(), aluminos_http::client::MAX_SESSIONS);
}

#[path = "ws_transport.rs.inc"]
mod ws_transport;
