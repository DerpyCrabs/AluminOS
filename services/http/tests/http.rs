use aluminos_http::{Header, Response, Event, request};

#[test]
fn real_content_headers_and_body_survive_every_split() {
    let wire = b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 13\r\n\r\n<p>Hello!</p>";
    for split in 0..=wire.len() {
        let mut parser = Response::new(100, false);
        let mut events = parser.feed(&wire[..split]).unwrap();
        events.extend(parser.feed(&wire[split..]).unwrap());
        let mut body = Vec::new(); let mut headers = 0; let mut finished = 0;
        for event in events { match event {
            Event::Headers { status, headers: h } => { assert_eq!(status, 200); assert_eq!(h[0].value, b"text/html; charset=utf-8"); headers += 1; }
            Event::Body(bytes) => body.extend(bytes), Event::Complete => finished += 1,
        }}
        assert_eq!(body, b"<p>Hello!</p>"); assert_eq!((headers, finished), (1, 1));
        assert!(parser.complete()); assert!(parser.eof().is_ok());
    }
}

#[test]
fn framing_and_resource_failures_are_terminal() {
    for wire in [
        &b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n"[..],
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 999999999999999999999999\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\nx",
        b"HTTP/1.1 100 Continue\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\n folded: x\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n",
    ] {
        let mut parser=Response::new(100, false);
        assert!(parser.feed(wire).is_err()); assert!(parser.feed(b"").is_err());
    }
    let mut p=Response::new(2, false);
    assert!(p.feed(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n").is_err());
    let mut p=Response::new(10, false);
    p.feed(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nab").unwrap();
    assert!(p.eof().is_err());
    let mut p=Response::new(10, false);
    assert!(p.feed(&vec![b'x'; 16385]).is_err());
}

#[test]
fn status_and_head_semantics_are_not_fabricated_success() {
    let mut p=Response::new(0, true);
    let events=p.feed(b"HTTP/1.1 404 Not Found\r\nContent-Length: 500\r\n\r\n").unwrap();
    assert!(matches!(&events[0],Event::Headers{status:404,..}));
    assert!(matches!(&events[1],Event::Complete));
    let mut p=Response::new(0, false);
    assert!(p.feed(b"HTTP/1.1 204 No Content\r\n\r\n").unwrap().iter().any(|e| matches!(e,Event::Complete)));
}

#[test]
fn requests_own_exact_body_and_reject_header_injection() {
    let headers=vec![Header::new(b"Content-Type",b"text/plain")];
    assert_eq!(request(b"POST",b"/submit?q=a%20b",b"aluminos.test:8443",&headers,b"hello").unwrap(),
        b"POST /submit?q=a%20b HTTP/1.1\r\nHost: aluminos.test:8443\r\nConnection: close\r\nAccept-Encoding: identity\r\nContent-Length: 5\r\nContent-Type: text/plain\r\n\r\nhello");
    for name in [b"Host".as_slice(),b"connection",b"CONTENT-LENGTH",b"transfer-encoding",b"Accept-Encoding"] {
        assert!(request(b"GET",b"/",b"a",&[Header::new(name,b"x")],b"").is_err());
    }
    assert!(request(b"GET",b"/\r\nBad",b"a",&[],b"").is_err());
    assert!(request(b"GET",b"/",b"a\r\nBad",&[],b"").is_err());
    assert!(request(b"GET",b"/",b"a",&[Header::new(b"X",b"ok\r\nBad: yes")],b"").is_err());
}
