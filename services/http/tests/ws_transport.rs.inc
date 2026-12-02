use super::*;
use aluminos_http::{engine::Engine, websocket::compute_accept_key, worker::*};

fn work(secure: bool, proxy: bool, root: Vec<u8>) -> WsWork {
    let host = if proxy { "10.0.2.2" } else { "localhost" };
    let port = if secure { 443 } else { 80 };
    let destination = if proxy {
        Destination::HttpProxy {
            server_name: host.into(),
            authority: host.as_bytes().into(),
            port,
            proxy_host: "10.0.2.2".into(),
            proxy_port: 443,
            dns_server: [0; 4],
        }
    } else if secure {
        Destination::Resolve {
            server_name: host.into(),
            authority: host.as_bytes().into(),
            port,
            dns_server: [10, 0, 2, 2],
        }
    } else {
        Destination::Resolved(route())
    };
    WsWork {
        destination,
        request: WsRequest {
            url: format!("{}://{host}/chat", if secure { "wss" } else { "ws" }),
            host: host.into(),
            path: "/chat".into(),
            port,
            secure,
            origin: Some("https://app.test".into()),
            protocols: vec!["chat".into()],
            headers: vec![],
            credentials: vec![aluminos_http::Header::new(b"Cookie", b"session=example")],
            limits: WsLimits {
                max_message_bytes: 32,
                max_outbound_bytes: 19,
                handshake_timeout_ms: 30000,
            },
        },
        roots: if secure { vec![root] } else { vec![] },
    }
}

#[test]
fn websocket_policy_rejection_before_syn_and_setup_timeout() {
    for deny in [true, false] {
        let (net, mut wire, ..) = setup();
        let mut engine = Engine::new(net);
        let id = engine
            .submit_ws(work(false, true, vec![]), None, &ENTROPY, 0)
            .unwrap();
        engine.poll(&mut wire, 0).unwrap();
        assert!(matches!(
            engine.take_ws_output(),
            Some((_, WsOutput::Destination(_)))
        ));
        if deny {
            engine.decide_ws_destination(id, false).unwrap();
        } else {
            engine.poll(&mut wire, 30000).unwrap();
        }
        assert_eq!(wire.sent, 0);
        let err = if deny {
            WsError::DestinationDenied
        } else {
            WsError::Timeout
        };
        assert_eq!(
            engine.take_ws_output(),
            Some((id, WsOutput::Event(WsEvent::Error(err))))
        );
        assert!(matches!(
            engine.take_ws_output(),
            Some((
                _,
                WsOutput::Event(WsEvent::Closed {
                    code: 1006,
                    clean: false,
                    ..
                })
            ))
        ));
        assert_eq!(engine.live_ws(), 0);
    }
}

fn exchange_ws(secure: bool, proxy: bool, peer_initiates: bool, oversized: bool) {
    let (net, mut wire, mut peer, mut iface, mut sockets, h) = setup();
    let (root, tls) = fixture();
    let mut tls = secure.then_some(tls);
    let mut engine = Engine::new(net);
    let id = engine
        .submit_ws(
            work(secure, proxy, root),
            secure.then_some((&CLOCK, &RUNTIME)),
            &ENTROPY,
            0,
        )
        .unwrap();
    let mut tunnel = !proxy;
    let mut upgraded = false;
    let mut input = Vec::new();
    let mut pending = Vec::new();
    let mut seen_masks = Vec::new();
    let mut messages = Vec::new();
    let mut pong = false;
    let mut close_sent = false;
    let mut close_received = false;
    let mut error = None;
    for now in 0..31000 {
        engine.poll(&mut wire, now).unwrap();
        while let Some((key, output)) = engine.take_ws_output() {
            assert_eq!(id, key);
            match output {
                WsOutput::Destination(answer) => {
                    assert_eq!(answer.addresses, vec![[10, 0, 2, 2]]);
                    engine.decide_ws_destination(id, true).unwrap();
                }
                WsOutput::Event(WsEvent::Connected {
                    protocol,
                    extensions,
                }) => {
                    assert_eq!(protocol.as_deref(), Some("chat"));
                    assert!(extensions.is_empty());
                    if !oversized {
                        for (is_text, data) in [(true, b"hello".to_vec()), (false, vec![255, 7])] {
                            engine
                                .ws_command(id, WsCommand::Send { is_text, data }, now)
                                .unwrap();
                        }
                        assert_eq!(
                            engine.ws_command(
                                id,
                                WsCommand::Send {
                                    is_text: false,
                                    data: vec![0; 30]
                                },
                                now
                            ),
                            Err(WsError::Limit)
                        );
                    }
                }
                WsOutput::Event(WsEvent::Message { is_text, data }) => {
                    messages.push((is_text, data));
                    if messages.len() == 3 && !peer_initiates {
                        engine
                            .ws_command(
                                id,
                                WsCommand::Close {
                                    code: 1000,
                                    reason: "bye".into(),
                                },
                                now,
                            )
                            .unwrap();
                    }
                }
                WsOutput::Event(WsEvent::Error(e)) => error = Some(e),
                WsOutput::Event(WsEvent::Closed {
                    code,
                    reason,
                    clean,
                }) => {
                    assert_eq!(engine.live_ws(), 0);
                    if oversized {
                        assert_eq!(error, Some(WsError::Limit));
                        assert!(!clean);
                        assert_eq!(code, 1006);
                    } else {
                        assert_eq!(error, None);
                        assert!(clean && close_received && pong);
                        assert_eq!((code, reason), (1000, "bye".into()));
                        assert_eq!(
                            messages,
                            vec![
                                (true, b"ab".to_vec()),
                                (true, b"hello".to_vec()),
                                (false, vec![255, 7])
                            ]
                        );
                    }
                    return;
                }
            }
        }
        if secure {
            super::dns::answer_dns(&mut peer, false);
        }
        iface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        let sock = sockets.get_mut::<tcp::Socket>(h);
        if sock.can_recv() {
            let bytes = sock.recv(|b| (b.len(), b.to_vec())).unwrap();
            if let Some(tls) = &mut tls {
                let mut src = Cursor::new(bytes);
                while src.position() < src.get_ref().len() as u64 {
                    tls.read_tls(&mut src).unwrap();
                    tls.process_new_packets().unwrap();
                }
                let mut buf = [0; 4096];
                while let Ok(n) = tls.reader().read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    input.extend_from_slice(&buf[..n]);
                }
            } else {
                input.extend(bytes);
            }
        }
        let mut reply = Vec::new();
        if !tunnel && input.ends_with(b"\r\n\r\n") {
            assert_eq!(
                input,
                b"CONNECT 10.0.2.2:80 HTTP/1.1\r\nHost: 10.0.2.2:80\r\n\r\n"
            );
            input.clear();
            reply.extend(b"HTTP/1.1 200 OK\r\n\r\n");
            tunnel = true;
        } else if tunnel && !upgraded && input.ends_with(b"\r\n\r\n") {
            let head = std::str::from_utf8(&input).unwrap();
            assert!(
                head.starts_with("GET /chat HTTP/1.1\r\n")
                    && head.contains("Cookie: session=example\r\n")
            );
            let key = head
                .lines()
                .find_map(|s| s.strip_prefix("Sec-WebSocket-Key: "))
                .unwrap();
            reply.extend(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Protocol: chat\r\nSec-WebSocket-Accept: {}\r\n\r\n",compute_accept_key(key)).bytes());
            if oversized {
                reply.extend([0x82, 33]);
            } else {
                reply.extend([1, 1, b'a', 0x89, 1, 7, 0x80, 1, b'b']);
            }
            input.clear();
            upgraded = true;
        } else if upgraded {
            while input.len() >= 6 {
                assert_ne!(input[1] & 128, 0);
                let len = (input[1] & 127) as usize;
                if input.len() < 6 + len {
                    break;
                }
                let mask: [u8; 4] = input[2..6].try_into().unwrap();
                assert_ne!(mask, [0; 4]);
                assert!(!seen_masks.contains(&mask));
                seen_masks.push(mask);
                let data: Vec<_> = input[6..6 + len]
                    .iter()
                    .enumerate()
                    .map(|(i, b)| b ^ mask[i % 4])
                    .collect();
                match input[0] {
                    op @ (129 | 130) => {
                        reply.extend([op, len as u8]);
                        reply.extend(data);
                    }
                    138 => {
                        assert_eq!(data, [7]);
                        pong = true;
                    }
                    136 => {
                        assert_eq!(data, b"\x03\xe8bye");
                        close_received = true;
                    }
                    op => panic!("unexpected opcode {op}"),
                }
                input.drain(..6 + len);
            }
            if !close_sent && (close_received || peer_initiates && seen_masks.len() == 3) {
                reply.extend(b"\x88\x05\x03\xe8bye");
                close_sent = true;
            }
        }
        if let Some(tls) = &mut tls {
            if !reply.is_empty() {
                tls.writer().write_all(&reply).unwrap();
            }
            if tls.wants_write() {
                tls.write_tls(&mut pending).unwrap();
            }
        } else {
            pending.extend(reply);
        }
        if sock.can_send() && !pending.is_empty() {
            let n = sock.send_slice(&pending).unwrap();
            pending.drain(..n);
        }
        if close_received && pending.is_empty() {
            sock.close();
        }
    }
    panic!("WebSocket exchange failed to retire");
}
#[test]
fn websocket_plain_server_close() {
    exchange_ws(false, false, true, false);
}
#[test]
fn websocket_proxy_client_close() {
    exchange_ws(false, true, false, false);
}
#[test]
fn websocket_tls_client_close() {
    exchange_ws(true, false, false, false);
}
#[test]
fn websocket_oversize_teardown() {
    exchange_ws(false, false, false, true);
}

#[test]
fn websocket_rejects_mismatched_url_and_missing_secure_context_before_connect() {
    let (net, mut wire, ..) = setup();
    let mut engine = Engine::new(net);
    let mut job = work(false, false, vec![]);
    job.request.url = "ws://different.test/chat".into();
    assert_eq!(
        engine.submit_ws(job, None, &ENTROPY, 0),
        Err(WsError::InvalidHandshake)
    );
    assert_eq!(
        engine.submit_ws(work(true, false, vec![]), None, &ENTROPY, 0),
        Err(WsError::Tls)
    );
    engine.poll(&mut wire, 0).unwrap();
    assert_eq!(engine.live_ws(), 0);
    assert_eq!(wire.sent, 0);
}
