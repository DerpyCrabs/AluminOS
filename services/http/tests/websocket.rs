use aluminos_http::websocket::*;

const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";
const ACCEPT: &str = "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";
const HEAD: &str = "HTTP/1.1 101 Switching Protocols\r\nuPgRaDe: WebSocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n";

#[test]
fn handshake_vectors_and_request() {
    assert_eq!(encode_client_key(*b"the sample nonce"), KEY);
    assert_eq!(compute_accept_key(KEY), ACCEPT);
    let req = build_upgrade_request(
        "/room?q=x%20y",
        "[::1]:8080",
        Some("https://example.org"),
        KEY,
        &["chat", "v2"],
        &[("X-Test", "ok")],
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(req).unwrap(),
        "GET /room?q=x%20y HTTP/1.1\r\nHost: [::1]:8080\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nOrigin: https://example.org\r\nSec-WebSocket-Protocol: chat, v2\r\nX-Test: ok\r\n\r\n"
    );
}
#[test]
fn rejects_request_injection_and_invalid_fields() {
    let req = |p, a, o, k| build_upgrade_request(p, a, o, k, &[], &[]);
    for p in ["abc", "/\r\nx", "/ x", "/#frag", "/%xy", "/\\evil", "/<"] {
        assert!(req(p, "host", None, KEY).is_err());
    }
    for a in [
        "",
        "host\n",
        "host:99999",
        "u@host",
        "host/path",
        "::1",
        "[invalid]",
        "bad..name",
        "[::1]:oops",
    ] {
        assert!(req("/", a, None, KEY).is_err());
    }
    assert!(req("/", "host", Some("x\r\nY: z"), KEY).is_err());
    assert!(req("/", "host", None, "bad").is_err());
    for protocols in [&["chat", "chat"][..], &["x,y"], &["x\n"]] {
        assert!(build_upgrade_request("/", "host", None, KEY, protocols, &[]).is_err());
    }
    for h in [
        ("Bad Name", "ok"),
        ("X", "a\r\nb"),
        ("sec-WebSocket-KEY", "x"),
        ("host", "x"),
        ("Transfer-Encoding", "x"),
    ] {
        assert!(build_upgrade_request("/", "host", None, KEY, &[], &[h]).is_err());
    }
}
#[test]
fn response_prefixes_and_negotiation() {
    let head = format!("{HEAD}Sec-WebSocket-Protocol: chat\r\n\r\n");
    for i in 0..head.len() {
        assert_eq!(
            parse_upgrade_response(&head.as_bytes()[..i], ACCEPT, &["chat"]),
            UpgradeParse::NeedMore
        );
    }
    let mut wire = head.as_bytes().to_vec();
    wire.extend([129, 1, b'x']);
    assert_eq!(
        parse_upgrade_response(&wire, ACCEPT, &["chat"]),
        UpgradeParse::Upgraded {
            protocol: Some("chat".into()),
            extensions: None,
            consumed: head.len()
        }
    );
    for raw in [
        head.replace("101 ", "200 "),
        head.replace("keep-alive, Upgrade", "keep-alive"),
        head.replace("WebSocket\r", "other\r"),
        head.replace(ACCEPT, "wrong"),
        head.replace("chat", "Chat"),
        head.replace("chat", "chat, v2"),
        format!("{HEAD}Sec-WebSocket-Accept: {ACCEPT}\r\n\r\n"),
        format!("{HEAD} folded\r\n\r\n"),
        head.replace("101 ", "101\n "),
    ] {
        assert_eq!(
            parse_upgrade_response(raw.as_bytes(), ACCEPT, &["chat"]),
            UpgradeParse::Invalid(WsError::InvalidHandshake)
        );
    }
    assert_eq!(
        parse_upgrade_response(
            format!("{HEAD}Sec-WebSocket-Extensions: unknown\r\n\r\n").as_bytes(),
            ACCEPT,
            &[]
        ),
        UpgradeParse::Invalid(WsError::UnsupportedExtension)
    );
    assert_eq!(
        parse_upgrade_response(&vec![65; 65536], ACCEPT, &[]),
        UpgradeParse::Invalid(WsError::Limit)
    );
}
#[test]
fn session_handoff_at_every_split() {
    let mut wire = format!("{HEAD}\r\n").into_bytes();
    wire.extend([129, 1, b'x']);
    for split in 0..=wire.len() {
        let mut session = Session::new(KEY, &[], 1).unwrap();
        let mut events = vec![];
        for mut chunk in [&wire[..split], &wire[split..]] {
            while let Some(e) = session.next(&mut chunk).unwrap() {
                events.push(e);
            }
            assert!(chunk.is_empty());
        }
        assert_eq!(
            events,
            [
                SessionEvent::Upgraded { protocol: None },
                SessionEvent::Frame(Event::Text("x".into()))
            ]
        );
    }
}
#[test]
fn rfc_masking_and_length_boundaries() {
    assert_eq!(
        encode_text("Hello", [0x37, 0xfa, 0x21, 0x3d]).unwrap(),
        [
            0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58
        ]
    );
    for n in [0, 1, 125, 126, 65535, 65536] {
        let payload = vec![173; n];
        let wire = encode_binary(&payload, [1, 2, 3, 4]).unwrap();
        let mut head = vec![130];
        match n {
            0..=125 => head.push(128 | n as u8),
            126..=65535 => {
                head.push(254);
                head.extend((n as u16).to_be_bytes());
            }
            _ => {
                head.push(255);
                head.extend((n as u64).to_be_bytes());
            }
        }
        assert!(wire.starts_with(&head));
        assert_eq!(&wire[head.len()..head.len() + 4], &[1, 2, 3, 4]);
        for (i, b) in wire[head.len() + 4..].iter().enumerate() {
            assert_eq!(*b, payload[i] ^ [1, 2, 3, 4][i % 4]);
        }
        head[1] &= 127;
        head.extend(payload.iter());
        let mut decoder = Decoder::new(n);
        for b in &head[..head.len() - 1] {
            assert_eq!(decoder.next(&mut core::slice::from_ref(b)), Ok(None));
        }
        assert_eq!(
            decoder.next(&mut &head[head.len() - 1..]),
            Ok(Some(Event::Binary(payload)))
        );
    }
}
#[test]
fn fragmented_unicode_binary_and_interleaved_controls() {
    let wire = [
        1, 1, 0xe2, 137, 1, 1, 0, 1, 0x82, 138, 0, 128, 1, 0xac, 2, 2, 5, 6, 128, 0, 136, 4, 3,
        232, b'o', b'k',
    ];
    let mut decoder = Decoder::new(3);
    let mut events = vec![];
    for b in &wire {
        if let Some(e) = decoder.next(&mut core::slice::from_ref(b)).unwrap() {
            events.push(e)
        }
    }
    assert_eq!(
        events,
        [
            Event::Ping(vec![1]),
            Event::Pong(vec![]),
            Event::Text("€".into()),
            Event::Binary(vec![5, 6]),
            Event::Close {
                code: Some(1000),
                reason: "ok".into()
            }
        ]
    );
    assert_eq!(decoder.next(&mut &[129, 0][..]), Err(WsError::Closed));
    assert_eq!(
        Decoder::new(0).next(&mut &[136, 0][..]),
        Ok(Some(Event::Close {
            code: None,
            reason: "".into()
        }))
    );
}
#[test]
fn framing_violations_are_terminal() {
    for wire in [
        &[129, 128][..],
        &[193, 0],
        &[131, 0],
        &[139, 0],
        &[9, 0],
        &[137, 126],
        &[128, 0],
        &[1, 0, 130, 0],
        &[130, 126, 0, 125],
        &[130, 127, 0, 0, 0, 0, 0, 0, 255, 255],
        &[130, 127, 128, 0, 0, 0, 0, 0, 0, 0],
        &[136, 1, 0],
        &[136, 2, 3, 237],
    ] {
        let mut d = Decoder::default();
        assert_eq!(
            d.next(&mut &wire[..]),
            Err(WsError::InvalidFrame),
            "{wire:?}"
        );
        assert_eq!(d.next(&mut &[129, 0][..]), Err(WsError::InvalidFrame));
    }
    for wire in [
        &[129, 1, 255][..],
        &[1, 1, 0xe2, 128, 0],
        &[136, 3, 3, 232, 255],
    ] {
        assert_eq!(
            Decoder::default().next(&mut &wire[..]),
            Err(WsError::InvalidUtf8)
        );
    }
    for wire in [&[130, 126, 1, 0][..], &[2, 1, 1, 128, 1]] {
        assert_eq!(Decoder::new(1).next(&mut &wire[..]), Err(WsError::Limit));
    }
    assert!(encode_pong(&[0; 126], [0; 4]).is_err());
    assert!(encode_client_frame(Opcode::Ping, &[], [0; 4], false).is_err());
    assert!(encode_close(1005, "", [0; 4]).is_err());
    assert_eq!(
        encode_close(1000, "ok", [0; 4]).unwrap(),
        [136, 132, 0, 0, 0, 0, 3, 232, b'o', b'k']
    );
}
