//! Synthetic TCP/TLS fixture tests; no external or guest acceptance claim.
use super::*;
use aluminos_http::client::{Error as ClientError, MAX_QUEUED_REQUESTS, MAX_SESSIONS};

#[test]
fn deferred_tls_activation_failure_finishes_accepted_request_once() {
    #[derive(Debug)] struct NoEntropy;
    impl aluminos_tls::Entropy for NoEntropy {
        fn fill(&self, _: &mut [u8])->Result<(),aluminos_tls::EntropyError> {Err(aluminos_tls::EntropyError)}
    }
    static ENTROPY: NoEntropy = NoEntropy;
    static FAILED: aluminos_tls::Runtime = aluminos_tls::Runtime::new(&ENTROPY);
    let (network, mut wire, mut peer, mut iface, mut sockets, _) = setup();
    let (root, _) = fixture_config();
    let mut manager = Manager::new_bounded(network);
    let id = manager.start_queued(route(),request(),vec![root],&CLOCK,&FAILED,limits(),0).unwrap();
    let mut finishes = 0;
    for now in 0..100 {
        for event in manager.poll(&mut wire,now) {
            match event {
                Event::Finish {id: actual, result} => {
                    assert_eq!(actual,id);
                    assert!(matches!(result,Err(ClientError::Tls(aluminos_tls::Error::Tls(rustls::Error::FailedToGetRandomBytes)))));
                    finishes += 1;
                }
                _ => panic!("activation failure exposed an unexpected event"),
            }
        }
        iface.poll(Instant::from_millis(now as i64),&mut peer,&mut sockets);
    }
    assert_eq!(finishes,1);
    assert_eq!(manager.active(),0);
    assert!(manager.cancel(id).is_none());
    assert!(manager.shutdown().is_empty());
}

#[test]
fn queued_fixed_routes_promote_fifo_and_complete_over_real_tls() {
    for suite in [
        rustls::CipherSuite::TLS13_AES_128_GCM_SHA256,
        rustls::CipherSuite::TLS13_AES_256_GCM_SHA384,
        rustls::CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
    ] {
        complete_batch(suite);
    }
}

fn complete_batch(suite: rustls::CipherSuite) {
    let (network, mut wire, mut peer, mut iface, mut sockets, handle) = setup();
    let mut provider = rustls::crypto::ring::default_provider();
    provider.cipher_suites.retain(|candidate| candidate.suite() == suite);
    let (root, config) = fixture_provider(provider);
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
            browser_http_admission::start(
                &mut m, aluminos_http::worker::Destination::Resolved(route()),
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
        assert!(!peer.input.borrow().iter().any(|p| p.len()>=42 && p[12..14]==[8,0]
            && p[23]==17 && p[36..38]==[0,53]), "fixed routes must never query DNS");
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
fn queued_fixed_capacity_validation_cancel_deadline_and_shared_dns_fifo() {
    let (network,mut wire,..)=setup();let(root,_)=fixture();let mut m=Manager::new_bounded(network);
    let live:Vec<_>=(0..MAX_SESSIONS).map(|_|start(&mut m,&root,0)).collect();
    for case in 0..5 {
        let mut route=route();let mut request=request();let mut roots=vec![root.clone()];let mut now=0;
        match case {0=>route.authority=b"other.test".to_vec(),1=>route.endpoint.port=0,
            2=>request.method=b"GET\r\nInjected".to_vec(),3=>roots.clear(),_=>now=u64::MAX/4}
        assert!(m.start_queued(route,request,roots,&CLOCK,&RUNTIME,limits(),now).is_err());
        assert_eq!(m.active(),MAX_SESSIONS);
    }
    let mut short=limits();short.timeout_ms=2;
    let timed=m.start_queued(route(),request(),vec![root.clone()],&CLOCK,&RUNTIME,short,0).unwrap();assert_eq!(timed.get(),MAX_SESSIONS as u64 + 1);
    let dns=m.start_queued_resolving("localhost".into(),b"localhost".to_vec(),443,[10,0,2,2],request(),vec![root.clone()],&CLOCK,&RUNTIME,limits(),0).unwrap();
    assert_eq!(dns.get(),MAX_SESSIONS as u64 + 2);assert_eq!(m.active(),MAX_SESSIONS + 2);
    assert_eq!(m.start(route(),request(),vec![root.clone()],&CLOCK,&RUNTIME,limits(),0),Err(ClientError::Capacity));
    assert!(m.poll(&mut wire,2).contains(&Event::Finish{id:timed,result:Err(ClientError::Timeout)}));assert!(m.cancel(timed).is_none());
    assert_eq!(m.cancel(dns),Some(Event::Finish{id:dns,result:Err(ClientError::Cancelled)}));assert!(m.cancel(dns).is_none());
    let mut stalled=limits();stalled.max_polls=1;
    let id=m.start_queued(route(),request(),vec![root.clone()],&CLOCK,&RUNTIME,stalled,2).unwrap();
    m.poll(&mut wire,2);assert!(m.poll(&mut wire,2).contains(&Event::Finish{id,result:Err(ClientError::Timeout)}));
    while m.active()<MAX_QUEUED_REQUESTS {m.start_queued(route(),request(),vec![root.clone()],&CLOCK,&RUNTIME,limits(),2).unwrap();}
    assert_eq!(m.start_queued(route(),request(),vec![root.clone()],&CLOCK,&RUNTIME,limits(),2),Err(ClientError::Capacity));
    let events=m.shutdown();assert_eq!(events.len(),MAX_QUEUED_REQUESTS);
    let mut ids:Vec<_>=events.iter().map(|e|match e{Event::Finish{id,result:Err(ClientError::Cancelled)}=>id.get(),other=>panic!("{other:?}")}).collect();ids.sort_unstable();ids.dedup();assert_eq!(ids.len(),MAX_QUEUED_REQUESTS);
    for id in live {assert!(m.cancel(id).is_none());}assert!(m.shutdown().is_empty());
}
