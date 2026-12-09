use aluminos_http::{Event, Header, Response, request};

#[test]
fn real_content_headers_and_body_survive_every_split() {
    let wire = b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 13\r\n\r\n<p>Hello!</p>";
    for split in 0..=wire.len() {
        let mut parser = Response::new(100, false);
        let mut events = parser.feed(&wire[..split]).unwrap();
        events.extend(parser.feed(&wire[split..]).unwrap());
        let mut body = Vec::new();
        let mut headers = 0;
        let mut finished = 0;
        for event in events {
            match event {
                Event::Headers { status, headers: h } => {
                    assert_eq!(status, 200);
                    assert_eq!(h[0].value, b"text/html; charset=utf-8");
                    headers += 1;
                }
                Event::Body(bytes) => body.extend(bytes),
                Event::Complete => finished += 1,
            }
        }
        assert_eq!(body, b"<p>Hello!</p>");
        assert_eq!((headers, finished), (1, 1));
        assert!(parser.complete());
        assert!(parser.eof().is_ok());
    }
}

#[test]
fn framing_and_resource_failures_are_terminal() {
    for wire in [
        &b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n"[..],
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 999999999999999999999999\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\nx",
        b"HTTP/1.1 100 Continue\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\n folded: x\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n",
    ] {
        let mut parser = Response::new(100, false);
        assert!(parser.feed(wire).is_err());
        assert!(parser.feed(b"").is_err());
    }
    let mut p = Response::new(2, false);
    assert!(
        p.feed(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n")
            .is_err()
    );
    let mut p = Response::new(10, false);
    p.feed(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nab")
        .unwrap();
    assert!(p.eof().is_err());
    let mut p = Response::new(10, false);
    assert!(p.feed(&vec![b'x'; 16385]).is_ok());
    assert!(p.eof().is_err());
}

#[test]
fn status_and_head_semantics_are_not_fabricated_success() {
    let mut p = Response::new(0, true);
    let events = p
        .feed(b"HTTP/1.1 404 Not Found\r\nContent-Length: 500\r\n\r\n")
        .unwrap();
    assert!(matches!(&events[0], Event::Headers { status: 404, .. }));
    assert!(matches!(&events[1], Event::Complete));
    let mut p = Response::new(0, false);
    assert!(
        p.feed(b"HTTP/1.1 204 No Content\r\n\r\n")
            .unwrap()
            .iter()
            .any(|e| matches!(e, Event::Complete))
    );
}

#[test]
fn no_content_accepts_explicit_zero_without_consuming_a_body() {
    let mut response = Response::new(0, false);
    let events = response.feed(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n").unwrap();
    assert!(matches!(events.as_slice(), [Event::Headers { status: 204, .. }, Event::Complete]));
    assert!(response.feed(b"x").is_err());
    let mut response = Response::new(1, false);
    assert!(response.feed(b"HTTP/1.1 204 No Content\r\nContent-Length: 1\r\n\r\n").is_err());
}

#[test]
fn requests_own_exact_body_and_reject_header_injection() {
    let headers = vec![Header::new(b"Content-Type", b"text/plain")];
    assert_eq!(request(b"POST",b"/submit?q=a%20b",b"aluminos.test:8443",&headers,b"hello").unwrap(),
        b"POST /submit?q=a%20b HTTP/1.1\r\nHost: aluminos.test:8443\r\nConnection: close\r\nAccept-Encoding: identity\r\nContent-Length: 5\r\nContent-Type: text/plain\r\n\r\nhello");
    for name in [
        b"Host".as_slice(),
        b"connection",
        b"CONTENT-LENGTH",
        b"transfer-encoding",
        b"Accept-Encoding",
    ] {
        assert!(request(b"GET", b"/", b"a", &[Header::new(name, b"x")], b"").is_err());
    }
    assert!(request(b"GET", b"/\r\nBad", b"a", &[], b"").is_err());
    assert!(request(b"GET", b"/", b"a\r\nBad", &[], b"").is_err());
    assert!(
        request(
            b"GET",
            b"/",
            b"a",
            &[Header::new(b"X", b"ok\r\nBad: yes")],
            b""
        )
        .is_err()
    );
}

#[test]
fn chunked_all_splits_and_byte_feeds() {
    let wire=b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3;foo=bar;quoted=\"a;b\"\r\nabc\r\n2\r\nde\r\n0\r\nX-Checksum: checked\r\nServer-Timing: a\r\n\r\n";
    for split in 0..=wire.len() {
        let mut p = Response::new(5, false);
        let mut events = p.feed(&wire[..split]).unwrap();
        events.extend(p.feed(&wire[split..]).unwrap());
        let mut body = Vec::new();
        let mut complete = 0;
        let mut headers = 0;
        for event in events {
            match event {
                Event::Body(b) => body.extend(b),
                Event::Complete => complete += 1,
                Event::Headers { headers: h, .. } => {
                    headers += 1;
                    assert_eq!(h.len(), 1);
                }
            }
        }
        assert_eq!(body, b"abcde");
        assert_eq!((headers, complete), (1, 1));
        assert!(p.complete());
        assert!(p.eof().is_ok());
    }
    let mut p = Response::new(5, false);
    for b in wire {
        p.feed(&[*b]).unwrap();
    }
    assert!(p.complete());
    for n in 0..wire.len() {
        let mut p = Response::new(5, false);
        p.feed(&wire[..n]).unwrap();
        assert!(p.eof().is_err(), "prefix {n}");
    }
}
#[test]
fn chunked_rejects_ambiguity_invalid_data_and_limits() {
    for body in [
        b"z\r\n".as_slice(),
        b"1\na\r\n0\r\n\r\n",
        b"1\r\naX",
        b"1\r\na\rX",
        b"+1\r\n",
        b"ffffffffffffffffffffffffffffffff\r\n",
        b"1;=bad\r\n",
        b"1;x=\"unclosed\r\n",
        b"0\r\nContent-Length: 0\r\n\r\n",
        b"0\r\nAuthorization: evil\r\n\r\n",
        b"0\r\n folded: a\r\n\r\n",
        b"0\r\nX-Trace: bad\n\r\n",
        b"0\r\n\r\nx",
    ] {
        let mut p = Response::new(20, false);
        p.feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
            .unwrap();
        assert!(p.feed(body).is_err(), "{body:?}");
        assert!(!p.complete());
        assert!(p.feed(b"").is_err());
    }
    for fields in [
        "Content-Length: 0\r\nTransfer-Encoding: chunked",
        "Transfer-Encoding: chunked\r\nContent-Length: 0",
        "Transfer-Encoding: chunked, chunked",
        "Transfer-Encoding: gzip, chunked",
        "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked",
    ] {
        let mut p = Response::new(20, false);
        assert!(
            p.feed(format!("HTTP/1.1 200 OK\r\n{fields}\r\n\r\n").as_bytes())
                .is_err()
        );
    }
    let mut p = Response::new(2, false);
    p.feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n")
        .unwrap();
    assert!(p.feed(b"2\r\n").is_err());
    let mut p = Response::new(10, false);
    p.feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
        .unwrap();
    let mut overflowing = vec![b'1'; 4097]; overflowing.extend_from_slice(b"\r\n");
    assert!(p.feed(&overflowing).is_err());
    let mut p = Response::new(10, false);
    p.feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n")
        .unwrap();
    for _ in 0..128 {
        p.feed(b"X-Trace: b\r\n").unwrap();
    }
    p.feed(b"X-Trace: b\r\n\r\n").unwrap();
    assert!(p.complete());
    let mut p = Response::new(10, false);
    p.feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n")
        .unwrap();
    let line = format!("X-Trace: {}\r\n", "b".repeat(4000));
    for _ in 0..4 {
        p.feed(line.as_bytes()).unwrap();
    }
    p.feed(line.as_bytes()).unwrap();
    p.feed(b"\r\n").unwrap();
    assert!(p.complete());
}
#[test]
fn chunked_metadata_does_not_create_head_or_bodyless_bodies() {
    for (status, head) in [(200, true), (304, false)] {
        let mut p = Response::new(0, head);
        p.feed(
            format!("HTTP/1.1 {status} Response\r\nTransfer-Encoding: chunked\r\n\r\n").as_bytes(),
        )
        .unwrap();
        assert!(p.complete());
        assert!(p.feed(b"0\r\n\r\n").is_err());
    }
    let mut p = Response::new(0, false);
    assert!(
        p.feed(b"HTTP/1.1 204 No Content\r\nTransfer-Encoding: chunked\r\n\r\n")
            .is_err()
    );
}

#[test]
fn request_and_response_metadata_and_streamed_bodies_exceed_old_policy_ceilings() {
    let mut path = vec![b'/']; path.extend(vec![b'a'; 9000]);
    let method = vec![b'M'; 40];
    let headers: Vec<_> = (0..141).map(|_| Header::new(b"X-Large", &vec![b'b'; 17000])).collect();
    let body = vec![7; 8*1024*1024+1];
    let request = request(&method, &path, b"example.test", &headers, &body).unwrap();
    assert!(request.ends_with(&body));
    let mut parser = Response::new(usize::MAX, false);
    let mut head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n", body.len()).into_bytes();
    for _ in 0..141 { head.extend_from_slice(b"X-Metadata: "); head.extend(vec![b'b'; 17000]); head.extend_from_slice(b"\r\n"); }
    head.extend_from_slice(b"\r\n");
    let events = parser.feed(&head).unwrap();
    assert!(matches!(&events[0], Event::Headers {headers,..} if headers.len()==142));
    let mut received = 0;
    for chunk in body.chunks(65536) {
        for event in parser.feed(chunk).unwrap() { if let Event::Body(bytes) = event { received += bytes.len(); assert!(bytes.iter().all(|b| *b==7)); } }
    }
    assert_eq!(received, body.len()); assert!(parser.complete());
    let mut parser = Response::new(1,false);
    parser.feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
    let mut extension = b"1;x=".to_vec(); extension.extend(vec![b'a'; 9000]); extension.extend_from_slice(b"\r\nz\r\n0\r\n\r\n");
    parser.feed(&extension).unwrap(); assert!(parser.complete());
}

#[test]
fn early_hints_and_http10_are_accepted() {
    let wire = b"HTTP/1.1 103 Early Hints\r\nLink: </app.css>; rel=preload\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    let mut parser = Response::new(16, false);
    let events = parser.feed(wire).unwrap();
    assert!(matches!(&events[0], Event::Headers { status: 200, .. }));
    assert!(matches!(&events[1], Event::Body(b) if b == b"ok"));
    assert!(matches!(&events[2], Event::Complete));
    assert!(parser.complete());

    let mut p10 = Response::new(16, false);
    let e10 = p10.feed(b"HTTP/1.0 200 OK\r\nContent-Length: 3\r\n\r\nabc").unwrap();
    assert!(matches!(&e10[0], Event::Headers { status: 200, .. }));
    assert!(p10.complete());
}
