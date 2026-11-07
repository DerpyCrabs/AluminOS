//! Uses the existing actual TCP/TLS model peer, not a synthetic Manager response.
use super::*;
use aluminos_http::{engine::Engine, worker::{Supervisor, Work, Destination, Output, Data, Terminal}};
fn work(root: Vec<u8>) -> Work {
    Work { destination: Destination::Resolved(route()), request: request(), roots: vec![root], limits: limits() }
}
fn admit(supervisor: &mut Supervisor, engine: &mut Engine, root: Vec<u8>) -> aluminos_http::worker::Key {
    let key = supervisor.submit(work(root)).unwrap_or_else(|_| panic!("accepted capacity"));
    engine.accept(supervisor.take_work().unwrap(), &CLOCK, &RUNTIME, 0).unwrap();
    key
}
fn complete(supervisor: &mut Supervisor, delivery: aluminos_http::worker::Delivery) {
    assert!(supervisor.complete_delivery(delivery).is_ok());
}
#[test]
fn engine_real_manager_fault_releases_active_and_queued_before_acknowledgment() {
    let (network, mut wire, ..) = setup();
    let (root, _) = fixture();
    let mut engine = Engine::new(network);
    let mut supervisor = Supervisor::new(32, 1, 64).unwrap();
    let keys: Vec<_> = (0..32).map(|_| admit(&mut supervisor, &mut engine, root.clone())).collect();
    wire.fault = true;
    engine.poll(&mut wire, 1).unwrap();
    assert_eq!(engine.active(), 32); // released Manager sessions, pending terminals
    assert_eq!(engine.pending(), 32);
    assert_eq!(engine.flush(&mut supervisor, 64).unwrap().published, 32);
    assert_eq!(engine.active(), 0);
    let mut remaining = keys;
    for _ in 0..32 {
        let delivery = supervisor.take_completion().unwrap();
        let index = remaining.iter().position(|key| *key == delivery.completion().key).expect("one terminal per accepted key");
        remaining.remove(index);
        assert!(matches!(delivery.completion().output, Output::Terminal(Terminal::Http(_))));
        complete(&mut supervisor, delivery);
    }
    assert_eq!(supervisor.active(), 0);
    wire.fault = false;
    let key = admit(&mut supervisor, &mut engine, root);
    assert!(supervisor.cancel(key));
    engine.cancel(key).unwrap();
    assert!(!supervisor.worker_finished(key, Terminal::Cancelled));
    let delivery = supervisor.take_completion().unwrap();
    complete(&mut supervisor, delivery);
    assert_eq!(engine.active(), 0);
    assert_eq!(supervisor.active(), 0);
}
#[test]
fn engine_terminal_cannot_silently_retire_against_another_supervisor() {
    let (network, mut wire, ..) = setup(); let (root, _) = fixture();
    let mut engine = Engine::new(network);
    let mut accepted = Supervisor::new(1, 1, 64).unwrap();
    admit(&mut accepted, &mut engine, root);
    wire.fault = true; engine.poll(&mut wire, 1).unwrap();
    let mut foreign = Supervisor::new(1, 1, 64).unwrap();
    assert!(engine.flush(&mut foreign, 64).is_err());
    drop(engine); accepted.fail();
    let delivery = accepted.take_completion().unwrap();
    assert_eq!(delivery.completion().output, Output::Terminal(Terminal::WorkerFailed));
    complete(&mut accepted, delivery);
    assert_eq!(accepted.active(), 0);
}
#[test]
fn engine_real_chunked_tls_batch_survives_single_slot_backpressure_and_delayed_delivery() { chunked(false, false); }
#[test]
fn engine_cancel_drops_live_manager_session_and_unpublished_body_before_ack() { chunked(true, false); }
#[test]
fn engine_streamed_response_uses_credit_and_retires_real_tls_session() { chunked(false, true); }
#[test]
fn engine_streamed_cancel_retires_paused_real_tls_session() { chunked(true, true); }
fn chunked(cancel: bool, streamed: bool) {
    let (network, mut wire, mut peer, mut iface, mut sockets, handle) = setup();
    let (root, mut tls) = fixture();
    let mut engine = Engine::new(network);
    let mut supervisor = Supervisor::new(1, 1, 65_536).unwrap();
    let key = if streamed {
        let key = supervisor.submit_streamed(work(root)).unwrap_or_else(|_| panic!("stream admission"));
        engine.accept(supervisor.take_work().unwrap(), &CLOCK, &RUNTIME, 0).unwrap();
        assert!(supervisor.pause_response(key, false));
        key
    } else { admit(&mut supervisor, &mut engine, root) };
    let mut response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    for _ in 0..512 { response.extend_from_slice(b"1\r\na\r\n"); }
    if !cancel { response.extend_from_slice(b"0\r\n\r\n"); }
    let mut received = Vec::new(); let mut pending = VecDeque::new();
    let mut sent = false; let mut headers = 0; let mut bodies = Vec::new();
    let mut finished = false; let mut blocked = false; let mut delayed = false;
    for t in 0..10_000 {
        while let Some((key, paused)) = supervisor.take_response_control() {
            engine.pause_response(key, paused).unwrap();
        }
        if engine.ready() { engine.poll(&mut wire, t).unwrap(); }
        let flush = engine.flush(&mut supervisor, 64).unwrap();
        blocked |= flush.blocked;
        if let Some(delivery) = supervisor.take_completion() {
            assert_eq!(delivery.completion().key, key);
            match &delivery.completion().output {
                Output::Data(Data::Headers { status: 200, .. }) => {
                    headers += 1;
                    let before = engine.pending();
                    assert!(before > 128, "fragmented response needs more than consumer queue capacity");
                    assert!(engine.flush(&mut supervisor, 64).unwrap().blocked);
                    assert_eq!(engine.pending(), before);
                    for _ in 0..100 { assert_eq!(engine.poll_at(t), Ok(None)); }
                    assert_eq!(engine.pending(), before, "hints preserve the retained batch");
                    delayed = true;
                    if cancel {
                        assert!(supervisor.cancel(key));
                        let terminal = supervisor.take_completion().unwrap();
                        assert_eq!(terminal.completion().output, Output::Terminal(Terminal::Cancelled));
                        complete(&mut supervisor, terminal);
                        assert_eq!(supervisor.active(), 1, "live Manager holds admission after owner cancellation delivery");
                        engine.cancel(key).unwrap();
                        assert_eq!(engine.pending(), 0);
                        assert!(!supervisor.worker_finished(key, Terminal::Cancelled));
                        assert_eq!(supervisor.active(), 0);
                        finished = true;
                    }
                }
                Output::Data(Data::Body(bytes)) => bodies.extend_from_slice(bytes),
                Output::Terminal(Terminal::Complete) => finished = true,
                other => panic!("unexpected completion {other:?}"),
            }
            complete(&mut supervisor, delivery);
        }
        if finished { break; }
        iface.poll(Instant::from_millis(t as i64), &mut peer, &mut sockets);
        let socket = sockets.get_mut::<tcp::Socket>(handle);
        if socket.can_recv() {
            let bytes = socket.recv(|b| (b.len(), b.to_vec())).unwrap();
            let mut cursor = Cursor::new(bytes);
            while cursor.position() < cursor.get_ref().len() as u64 {
                assert!(tls.read_tls(&mut cursor).unwrap() > 0);
                tls.process_new_packets().unwrap();
            }
            let mut plain = [0; 4096];
            loop { match tls.reader().read(&mut plain) { Ok(0) | Err(_) => break, Ok(n) => received.extend_from_slice(&plain[..n]) } }
        }
        if !sent && received.windows(4).any(|p| p == b"\r\n\r\n") {
            tls.writer().write_all(&response).unwrap(); if !cancel { tls.send_close_notify(); } sent = true;
        }
        if tls.wants_write() { let mut bytes = Vec::new(); tls.write_tls(&mut bytes).unwrap(); pending.extend(bytes); }
        if socket.can_send() && !pending.is_empty() {
            let bytes: Vec<_> = pending.iter().copied().take(4096).collect();
            let n = socket.send_slice(&bytes).unwrap(); pending.drain(..n);
        }
    }
    assert!(finished && blocked && delayed);
    assert_eq!(headers, 1);
    if cancel { assert!(bodies.is_empty()); } else { assert_eq!(bodies, vec![b'a'; 512]); }
    assert_eq!((engine.active(), engine.pending(), supervisor.active()), (0, 0, 0));
}
#[test]
fn readiness_clock_failure_invalidates_engine_until_drop() {
    let (network, ..) = setup();
    let mut engine = Engine::new(network);
    assert_eq!(engine.poll_at(10), Ok(None));
    assert_eq!(engine.poll_at(9), Err(aluminos_http::engine::Error::Failed));
    assert!(!engine.ready());
    assert_eq!(engine.poll_at(11), Err(aluminos_http::engine::Error::Failed));
}

#[test]
fn memory_backed_engine_accepts_more_than_old_request_and_transport_ceilings() {
    let (network, mut wire, ..) = setup(); let (root, _) = fixture();
    let mut engine = Engine::new(network);
    let mut supervisor = Supervisor::new(1,1,64).unwrap();
    let keys: Vec<_> = (0..129).map(|_| admit(&mut supervisor,&mut engine,root.clone())).collect();
    assert_eq!(engine.active(),129); assert_eq!(engine.live(),129);
    wire.fault = true; engine.poll(&mut wire,1).unwrap();
    assert_eq!(engine.pending(),129);
    let mut delivered = Vec::new();
    while engine.pending()!=0 {
        engine.flush(&mut supervisor,64).unwrap();
        while let Some(delivery) = supervisor.take_completion() {
            assert!(matches!(delivery.completion().output,Output::Terminal(Terminal::Http(_))));
            delivered.push(delivery.completion().key);
            complete(&mut supervisor,delivery);
        }
    }
    assert_eq!(delivered,keys); assert_eq!(engine.active(),0); assert!(supervisor.retired());
}
