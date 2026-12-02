//! Synthetic DNS frames followed by the existing real TLS fixture. No external
//! resolution, public HTTPS or guest evidence is claimed by these host tests.
use super::*;
use aluminos_http::client::{Error as ClientError, MAX_SESSIONS, RequestId};

fn resolving(m: &mut Manager, root: &[u8], now: u64, limits: Limits) -> RequestId {
    m.start_resolving(
        "localhost".into(),
        b"localhost".to_vec(),
        443,
        [10, 0, 2, 2],
        request(),
        vec![root.to_vec()],
        &CLOCK,
        &RUNTIME,
        limits,
        now,
    )
    .unwrap()
}
// Intercept only the client's DNS UDP packet; ordinary ARP/TCP remains on the
// existing peer stack. IPv4 permits UDP checksum zero; IP header is checksummed.
pub(super) fn answer_dns(peer: &mut Peer, failed: bool) -> bool {
    answer_dns_candidates(peer, failed, &[2])
}
fn answer_dns_candidates(peer: &mut Peer, failed: bool, candidates: &[u8]) -> bool {
    let index = peer.input.borrow().iter().position(|b| {
        b.len() >= 54 && b[12..14] == [8, 0] && b[14] == 0x45 && b[23] == 17 && b[36..38] == [0, 53]
    });
    let Some(index) = index else {
        return false;
    };
    let mut b = peer.input.borrow_mut().remove(index).unwrap();
    assert_eq!(&b[54..], b"\x09localhost\0\0\x01\0\x01");
    for i in 0..6 {
        b.swap(i, i + 6);
    }
    for i in 26..30 {
        b.swap(i, i + 4);
    }
    b.swap(34, 36);
    b.swap(35, 37);
    b[44..54].copy_from_slice(if failed {
        &[0x81, 0x83, 0, 1, 0, 0, 0, 0, 0, 0]
    } else {
        &[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]
    });
    if !failed {
        b[49] = candidates.len() as u8;
        for &last in candidates {
            b.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 10, 0, 2, last]);
        }
    }
    let total = (b.len() - 14) as u16;
    b[16..18].copy_from_slice(&total.to_be_bytes());
    let udp = (b.len() - 34) as u16;
    b[38..40].copy_from_slice(&udp.to_be_bytes());
    b[40..42].fill(0);
    b[24..26].fill(0);
    let mut sum: u32 = b[14..34]
        .chunks_exact(2)
        .map(|p| u16::from_be_bytes([p[0], p[1]]) as u32)
        .sum();
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    b[24..26].copy_from_slice(&(!(sum as u16)).to_be_bytes());
    peer.output.borrow_mut().push_back(b);
    true
}

#[test]
fn synthetic_dns_to_real_tls_keeps_id_authority_and_name() {
    assert_https(Some(&[2]), false, false);
}

#[test]
fn unreachable_first_dns_address_retries_the_next_without_changing_authority() {
    assert_https(Some(&[99, 2]), true, false);
}

#[test]
fn numeric_http_proxy_tunnels_to_the_original_tls_authority_without_dns() {
    assert_https(None, false, false);
}

#[test]
fn proxy_waits_for_policy_then_tunnels_to_the_approved_ip() {
    assert_https(None, false, true);
}

fn assert_https(dns_candidates: Option<&[u8]>, expect_retry: bool, policy: bool) {
    let (network, mut wire, mut peer, mut iface, mut sockets, handle) = setup_timeout(0);
    let (root, mut tls) = fixture();
    let mut manager = Manager::new_bounded(network);
    let id = if dns_candidates.is_some() {
        resolving(&mut manager, &root, 0, limits())
    } else {
        manager.start_destination_with_policy(aluminos_http::worker::Destination::HttpProxy {
            server_name: "localhost".into(), authority: b"localhost".to_vec(), port: 443,
            proxy_host: "10.0.2.2".into(), proxy_port: 443, dns_server: if policy { [10, 0, 2, 2] } else { [0; 4] },
        }, request(), vec![root.to_vec()], &CLOCK, &RUNTIME, limits(), 0, policy).unwrap()
    };
    let mut tunnel_ready = dns_candidates.is_some();
    let mut connect_request = Vec::new();
    let mut events = Vec::new();
    let mut received = Vec::new();
    let mut pending = VecDeque::new();
    let mut answered = false;
    let mut dns = false;
    let mut decision_at = None;
    let mut allowed = false;
    for now in 0..5000 {
        events.extend(manager.poll(&mut wire, now));
        if policy && !allowed {
            assert!(peer.input.borrow().iter().all(|frame| frame.get(12..14) != Some(&[8, 0]) || frame.get(23) != Some(&6)));
            if let Some(Event::Destination { id: observed, answer }) = events.last() {
                assert_eq!(*observed, id);
                assert_eq!(answer.addresses, [[10, 0, 2, 7]]);
                if now >= *decision_at.get_or_insert(now + 20) {
                    assert!(manager.allow_destination(id));
                    assert!(!manager.allow_destination(id));
                    allowed = true;
                }
            }
        }
        if let Some(candidates) = dns_candidates.or(if policy { Some(&[7][..]) } else { None }) {
            dns |= answer_dns_candidates(&mut peer, false, candidates);
        }
        iface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        let socket = sockets.get_mut::<tcp::Socket>(handle);
        if socket.can_recv() {
            let bytes = socket.recv(|b| (b.len(), b.to_vec())).unwrap();
            if !tunnel_ready {
                connect_request.extend_from_slice(&bytes);
                if connect_request.ends_with(b"\r\n\r\n") {
                    let target = if policy { "10.0.2.7:443" } else { "localhost:443" };
                    assert_eq!(connect_request, format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes());
                    pending.extend(b"HTTP/1.1 200 Connection established\r\n\r\n");
                    tunnel_ready = true;
                }
                continue;
            }
            let mut cursor = Cursor::new(bytes);
            while cursor.position() < cursor.get_ref().len() as u64 {
                assert!(tls.read_tls(&mut cursor).unwrap() > 0);
                tls.process_new_packets().unwrap();
            }
            let mut plaintext = [0; 4096];
            while let Ok(n) = tls.reader().read(&mut plaintext) {
                if n == 0 {
                    break;
                }
                received.extend_from_slice(&plaintext[..n]);
            }
        }
        if !answered && received.ends_with(b"\r\n\r\n") {
            tls.writer()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\ndns")
                .unwrap();
            answered = true;
        }
        if tls.wants_write() {
            let mut b = Vec::new();
            tls.write_tls(&mut b).unwrap();
            pending.extend(b);
        }
        if socket.can_send() && !pending.is_empty() {
            let bytes: Vec<_> = pending.iter().copied().take(1500).collect();
            let n = socket.send_slice(&bytes).unwrap();
            pending.drain(..n);
        }
        if events.iter().any(|e| matches!(e, Event::Finish { .. })) {
            break;
        }
    }
    assert_eq!(dns, dns_candidates.is_some() || policy);
    assert_eq!(allowed, policy);
    assert!(tunnel_ready && answered);
    assert!(received.starts_with(b"GET /actual HTTP/1.1\r\nHost: localhost\r\n"));
    assert_eq!(events.iter().filter(|e| matches!(e, Event::Retrying { id: got, .. } if *got == id)).count(), usize::from(expect_retry));
    assert!(events.iter().any(|e| matches!(e,Event::Headers{id:got,status:200,..} if *got==id)));
    assert!(
        events
            .iter()
            .any(|e| matches!(e,Event::Body{id:got,bytes} if *got==id && bytes==b"dns"))
    );
    assert_eq!(events.last(), Some(&Event::Finish { id, result: Ok(()) }));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::Finish { .. }))
            .count(),
        1
    );
    assert_eq!(manager.active(), 0);
    assert!(manager.cancel(id).is_none());
}

#[test]
fn dns_capacity_cancel_shutdown_and_preacceptance_rejection() {
    let (network, mut wire, ..) = setup();
    let (root, _) = fixture();
    let mut m = Manager::new_bounded(network);
    let invalid = m.start_resolving(
        "localhost".into(),
        b"wrong.test".to_vec(),
        443,
        [10, 0, 2, 2],
        request(),
        vec![root.clone()],
        &CLOCK,
        &RUNTIME,
        limits(),
        0,
    );
    assert_eq!(invalid, Err(ClientError::InvalidRoute));
    let invalid = m.start_resolving(
        "localhost".into(),
        b"localhost".to_vec(),
        443,
        [10, 0, 2, 2],
        request(),
        vec![],
        &CLOCK,
        &RUNTIME,
        limits(),
        0,
    );
    assert!(matches!(invalid, Err(ClientError::Tls(_))));
    assert_eq!(m.active(), 0);
    let mut invalid_request = request();
    invalid_request.method = b"GET\r\nInjected".to_vec();
    let invalid = m.start_resolving(
        "localhost".into(),
        b"localhost".to_vec(),
        443,
        [10, 0, 2, 2],
        invalid_request,
        vec![root.clone()],
        &CLOCK,
        &RUNTIME,
        limits(),
        0,
    );
    assert!(matches!(invalid, Err(ClientError::Http(_))));
    let invalid = m.start_resolving(
        "localhost".into(),
        b"localhost".to_vec(),
        443,
        [0; 4],
        request(),
        vec![root.clone()],
        &CLOCK,
        &RUNTIME,
        limits(),
        0,
    );
    assert_eq!(
        invalid,
        Err(ClientError::Network(
            aluminos_network::Error::InvalidEndpoint
        ))
    );
    let first = resolving(&mut m, &root, 0, limits());
    assert_eq!(first.get(), 1);
    // Both transport phases consume the exact same total session capacity.
    let second = start(&mut m, &root, 0);
    let mut ids = vec![first, second];
    for _ in 2..MAX_SESSIONS {
        ids.push(resolving(&mut m, &root, 0, limits()));
    }
    assert_eq!(
        m.start_resolving(
            "localhost".into(),
            b"localhost".to_vec(),
            443,
            [10, 0, 2, 2],
            request(),
            vec![root.clone()],
            &CLOCK,
            &RUNTIME,
            limits(),
            0
        ),
        Err(ClientError::Capacity)
    );
    assert_eq!(
        m.cancel(first),
        Some(Event::Finish {
            id: first,
            result: Err(ClientError::Cancelled)
        })
    );
    assert!(m.cancel(first).is_none());
    let next = resolving(&mut m, &root, 0, limits());
    assert!(next.get() > ids.last().unwrap().get());
    let events = m.shutdown();
    assert_eq!(events.len(), MAX_SESSIONS);
    assert!(events.iter().all(|e| matches!(
        e,
        Event::Finish {
            result: Err(ClientError::Cancelled),
            ..
        }
    )));
    assert!(m.poll(&mut wire, 0).is_empty());
    assert!(m.shutdown().is_empty());
    // Repeated cancellation must actually free the bounded DNS socket slots.
    for _ in 0..12 {
        let id = resolving(&mut m, &root, 0, limits());
        assert!(m.cancel(id).is_some());
    }
}

#[test]
fn dns_failure_timeout_and_stalled_clock_finish_once() {
    let (network, mut wire, mut peer, mut iface, mut sockets, _) = setup();
    let (root, _) = fixture();
    let mut m = Manager::new_bounded(network);
    let id = resolving(&mut m, &root, 0, limits());
    let mut events = Vec::new();
    for now in 0..100 {
        events.extend(m.poll(&mut wire, now));
        answer_dns(&mut peer, true);
        iface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        if !events.is_empty() {
            break;
        }
    }
    assert_eq!(
        events,
        vec![Event::Finish {
            id,
            result: Err(ClientError::Network(aluminos_network::Error::DnsFailed))
        }]
    );
    assert!(m.cancel(id).is_none());
    let mut cap = limits();
    cap.max_polls = 1;
    let id = resolving(&mut m, &root, 100, cap);
    assert!(m.poll(&mut wire, 100).is_empty());
    assert_eq!(
        m.poll(&mut wire, 100),
        vec![Event::Finish {
            id,
            result: Err(ClientError::Timeout)
        }]
    );
    let id = resolving(&mut m, &root, 100, limits());
    assert_eq!(
        m.poll(&mut wire, 10_100),
        vec![Event::Finish {
            id,
            result: Err(ClientError::Network(aluminos_network::Error::DnsTimeout))
        }]
    );
    let mut cap = limits();
    cap.timeout_ms = 1;
    let id = resolving(&mut m, &root, 10_100, cap);
    assert_eq!(
        m.poll(&mut wire, 10_101),
        vec![Event::Finish {
            id,
            result: Err(ClientError::Timeout)
        }]
    );
    let id = resolving(&mut m, &root, 10_102, limits());
    assert_eq!(
        m.poll(&mut wire, 10_101),
        vec![Event::Finish {
            id,
            result: Err(ClientError::InvalidTime)
        }]
    );
    let id = resolving(&mut m, &root, 10_102, limits());
    wire.fault = true;
    assert_eq!(
        m.poll(&mut wire, 10_102),
        vec![Event::Finish {
            id,
            result: Err(ClientError::Network(aluminos_network::Error::Device(
                DriverError::Device
            )))
        }]
    );
    assert!(m.cancel(id).is_none());
    assert_eq!(m.active(), 0);
}

fn queued(
    m: &mut Manager,
    root: &[u8],
    now: u64,
    limits: Limits,
) -> Result<RequestId, ClientError> {
    m.start_queued_resolving(
        "localhost".into(),
        b"localhost".to_vec(),
        443,
        [10, 0, 2, 2],
        request(),
        vec![root.to_vec()],
        &CLOCK,
        &RUNTIME,
        limits,
        now,
    )
}
#[test]
fn queued_capacity_cancellation_deadlines_and_rejections() {
    use aluminos_http::client::MAX_QUEUED_REQUESTS;
    let (network, mut wire, ..) = setup();
    let (root, _) = fixture();
    let mut m = Manager::new_bounded(network);
    for _ in 0..MAX_SESSIONS {
        resolving(&mut m, &root, 0, limits());
    }
    // Even a full transport pool must reject invalid inputs before assigning ID.
    for case in 0..4 {
        let mut req = request();
        if case == 0 {
            req.method = b"GET\r\nInjected".to_vec();
        }
        let roots = if case == 1 {
            vec![]
        } else {
            vec![root.clone()]
        };
        let dns = if case == 2 { [0; 4] } else { [10, 0, 2, 2] };
        let port = if case == 3 { 0 } else { 443 };
        assert!(
            m.start_queued_resolving(
                "localhost".into(),
                b"localhost".to_vec(),
                port,
                dns,
                req,
                roots,
                &CLOCK,
                &RUNTIME,
                limits(),
                0
            )
            .is_err()
        );
        assert_eq!(m.active(), MAX_SESSIONS);
    }
    let first = queued(&mut m, &root, 0, limits()).unwrap();
    assert_eq!(first.get(), MAX_SESSIONS as u64 + 1);
    assert_eq!(m.active(), MAX_SESSIONS + 1);
    assert_eq!(
        m.cancel(first),
        Some(Event::Finish {
            id: first,
            result: Err(ClientError::Cancelled)
        })
    );
    assert!(m.cancel(first).is_none());
    let mut short = limits();
    short.timeout_ms = 2;
    let timeout = queued(&mut m, &root, 0, short).unwrap();
    let events = m.poll(&mut wire, 2);
    assert!(events.contains(&Event::Finish {
        id: timeout,
        result: Err(ClientError::Timeout)
    }));
    let mut stalled = limits();
    stalled.max_polls = 1;
    let exhausted = queued(&mut m, &root, 2, stalled).unwrap();
    m.poll(&mut wire, 2);
    assert!(m.poll(&mut wire, 2).contains(&Event::Finish {
        id: exhausted,
        result: Err(ClientError::Timeout)
    }));
    while m.active() < MAX_QUEUED_REQUESTS {
        queued(&mut m, &root, 2, limits()).unwrap();
    }
    assert_eq!(
        queued(&mut m, &root, 2, limits()),
        Err(ClientError::Capacity)
    );
    let events = m.poll(&mut wire, 1);
    assert_eq!(events.len(), MAX_QUEUED_REQUESTS);
    assert!(events.iter().all(|e| matches!(
        e,
        Event::Finish {
            result: Err(ClientError::InvalidTime),
            ..
        }
    )));
    assert!(m.shutdown().is_empty());
    let bad = m.start_queued_resolving(
        "bad_name".into(),
        b"bad_name".to_vec(),
        443,
        [10, 0, 2, 2],
        request(),
        vec![root.clone()],
        &CLOCK,
        &RUNTIME,
        limits(),
        2,
    );
    assert!(bad.is_err());
    assert_eq!(m.active(), 0);
    let next = queued(&mut m, &root, 2, limits()).unwrap();
    assert_eq!(next.get(), MAX_QUEUED_REQUESTS as u64 + 4);
    assert_eq!(
        m.shutdown(),
        vec![Event::Finish {
            id: next,
            result: Err(ClientError::Cancelled)
        }]
    );
}

#[test]
fn queued_requests_promote_fifo_and_complete_over_real_tls() {
    let (network, mut wire, mut peer, mut iface, mut sockets, handle) = setup();
    let (root, config) = fixture_config();
    let mut m = Manager::new_bounded(network);
    let mut handles = vec![handle];
    for _ in 1..MAX_SESSIONS {
        let mut socket = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0; 8192]),
            tcp::SocketBuffer::new(vec![0; 8192]),
        );
        socket.listen(443).unwrap();
        handles.push(sockets.add(socket));
    }
    let mut servers: Vec<_> = handles
        .into_iter()
        .map(|handle| {
            (
                handle,
                rustls::ServerConnection::new(config.clone()).unwrap(),
                Vec::<u8>::new(),
                VecDeque::<u8>::new(),
                false,
            )
        })
        .collect();
    let ids: Vec<_> = (1..=2 * MAX_SESSIONS)
        .map(|index| {
            let mut request = request();
            request.path = format!("/queued/{index}").into_bytes();
            m.start_queued_resolving(
                "localhost".into(),
                b"localhost".to_vec(),
                443,
                [10, 0, 2, 2],
                request,
                vec![root.clone()],
                &CLOCK,
                &RUNTIME,
                limits(),
                0,
            )
            .unwrap()
        })
        .collect();
    let mut finished = Vec::new();
    for now in 0..9000 {
        let events = m.poll(&mut wire, now);
        for event in events {
            if let Event::Finish { id, result } = event {
                if ids.contains(&id) {
                    assert_eq!(result, Ok(()), "id={id:?} finished={finished:?}");
                    finished.push(id);
                    let prefix = format!("GET /queued/{} HTTP/1.1", id.get());
                    let (handle, tls, received, pending, answered) = servers
                        .iter_mut()
                        .find(|(_, _, received, _, _)| received.starts_with(prefix.as_bytes()))
                        .unwrap();
                    let socket = sockets.get_mut::<tcp::Socket>(*handle);
                    socket.abort();
                    socket.listen(443).unwrap();
                    *tls = rustls::ServerConnection::new(config.clone()).unwrap();
                    received.clear();
                    pending.clear();
                    *answered = false;
                }
            }
        }
        if finished.len() == ids.len() {
            break;
        }
        while answer_dns(&mut peer, false) {}
        iface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        for (handle, tls, received, pending, answered) in &mut servers {
            let socket = sockets.get_mut::<tcp::Socket>(*handle);
            if socket.state() == tcp::State::Closed {
                socket.listen(443).unwrap();
                *tls = rustls::ServerConnection::new(config.clone()).unwrap();
                received.clear();
                pending.clear();
                *answered = false;
            }
            if socket.can_recv() {
                let bytes = socket.recv(|b| (b.len(), b.to_vec())).unwrap();
                let mut cursor = Cursor::new(bytes);
                while cursor.position() < cursor.get_ref().len() as u64 {
                    assert!(tls.read_tls(&mut cursor).unwrap() > 0);
                    tls.process_new_packets().unwrap();
                }
                let mut plaintext = [0; 4096];
                while let Ok(n) = tls.reader().read(&mut plaintext) {
                    if n == 0 {
                        break;
                    }
                    received.extend_from_slice(&plaintext[..n]);
                }
            }
            if !*answered && received.ends_with(b"\r\n\r\n") {
                tls.writer()
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nyes")
                    .unwrap();
                *answered = true;
            }
            if tls.wants_write() {
                let mut b = Vec::new();
                tls.write_tls(&mut b).unwrap();
                pending.extend(b);
            }
            if socket.can_send() && !pending.is_empty() {
                let b: Vec<_> = pending.iter().copied().take(1500).collect();
                let n = socket.send_slice(&b).unwrap();
                pending.drain(..n);
            }
        }
    }
    assert_eq!(finished.len(), ids.len());
    assert_eq!(
        finished
            .iter()
            .map(|id| id.get())
            .collect::<std::collections::BTreeSet<_>>(),
        ids.iter().map(|id| id.get()).collect()
    );
    assert_eq!(m.active(), 0);
    assert!(m.shutdown().is_empty());
}

#[test]
fn queued_dns_promotion_is_fifo_and_shutdown_is_exactly_once() {
    let (network, mut wire, mut peer, mut iface, mut sockets, ..) = setup();
    let (root, _) = fixture();
    let mut m = Manager::new_bounded(network);
    let live: Vec<_> = (0..MAX_SESSIONS)
        .map(|_| resolving(&mut m, &root, 0, limits()))
        .collect();
    let mut budget = limits();
    budget.max_polls = 3;
    let pending: Vec<_> = (0..4)
        .map(|_| queued(&mut m, &root, 0, budget).unwrap())
        .collect();
    for id in live {
        assert!(m.cancel(id).is_some());
    }
    assert!(m.poll(&mut wire, 0).is_empty()); // FIFO promotion consumes no new IDs.
    let mut finishes = Vec::new();
    for now in 1..5 {
        while answer_dns(&mut peer, true) {}
        iface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        for e in m.poll(&mut wire, now) {
            if let Event::Finish { id, result } = e {
                assert!(result.is_err());
                finishes.push(id);
            }
        }
        if finishes.len() == pending.len() {
            break;
        }
    }
    assert_eq!(finishes, pending);
    assert_eq!(m.active(), 0);
    assert!(m.shutdown().is_empty());
    for _ in 0..8 {
        queued(&mut m, &root, 5000, limits()).unwrap();
    }
    assert_eq!(m.shutdown().len(), 8);
    assert!(m.shutdown().is_empty());
    assert!(m.poll(&mut wire, 5000).is_empty());
}
