#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
pub mod client;
pub mod worker;
pub mod engine;
use alloc::{string::ToString, vec::Vec};

const HEADER_LIMIT: usize = 16_384;
const HEADER_COUNT: usize = 128;
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unsupported,
    Limit,
    Incomplete,
    Failed,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Header {
    pub name: Vec<u8>,
    pub value: Vec<u8>,
}
impl Header {
    pub fn new(name: &[u8], value: &[u8]) -> Self {
        Self {
            name: name.to_vec(),
            value: value.to_vec(),
        }
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Headers { status: u16, headers: Vec<Header> },
    Body(Vec<u8>),
    Complete,
}
fn token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}
fn value(bytes: &[u8]) -> bool {
    bytes.iter().all(|b| *b == b'\t' || (32..=126).contains(b))
}
fn trim(mut bytes: &[u8]) -> &[u8] {
    while bytes.first().is_some_and(|b| matches!(b, b' ' | b'\t')) {
        bytes = &bytes[1..];
    }
    while bytes.last().is_some_and(|b| matches!(b, b' ' | b'\t')) {
        bytes = &bytes[..bytes.len() - 1];
    }
    bytes
}
fn decimal(bytes: &[u8]) -> Result<usize, Error> {
    if bytes.is_empty() {
        return Err(Error::Invalid);
    }
    bytes.iter().try_fold(0usize, |n, b| {
        if !b.is_ascii_digit() {
            return Err(Error::Invalid);
        }
        n.checked_mul(10)
            .and_then(|n| n.checked_add((b - b'0') as usize))
            .ok_or(Error::Limit)
    })
}

/// Build an origin-form HTTP/1.1 request. Caller binds authority to the actual
/// TLS name and route, and strips URL fragments. No socket/fd enters this API.
/// Hop-by-hop/framing headers are generated here, never accepted from callers.
pub fn request(
    method: &[u8],
    path: &[u8],
    authority: &[u8],
    headers: &[Header],
    body: &[u8],
) -> Result<Vec<u8>, Error> {
    if method.is_empty()
        || method.len() > 32
        || !method.iter().copied().all(token)
        || path.first() != Some(&b'/')
        || path.len() > 8192
        || !path.iter().all(|b| (33..=126).contains(b) && *b != b'#')
        || authority.is_empty()
        || authority.len() > 255
        || !authority
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(b))
    {
        return Err(Error::Invalid);
    }
    if headers.len() > HEADER_COUNT || body.len() > BODY_LIMIT {
        return Err(Error::Limit);
    }
    let mut out = Vec::new();
    for part in [
        method,
        b" ",
        path,
        b" HTTP/1.1\r\nHost: ",
        authority,
        b"\r\nConnection: close\r\nAccept-Encoding: identity\r\nContent-Length: ",
        body.len().to_string().as_bytes(),
        b"\r\n",
    ] {
        out.extend_from_slice(part);
    }
    for h in headers {
        if h.name.is_empty() || !h.name.iter().copied().all(token) || !value(&h.value) {
            return Err(Error::Invalid);
        }
        if [
            b"host".as_slice(),
            b"connection",
            b"content-length",
            b"transfer-encoding",
            b"upgrade",
            b"trailer",
            b"te",
            b"accept-encoding",
        ]
        .iter()
        .any(|name| h.name.eq_ignore_ascii_case(name))
        {
            return Err(Error::Unsupported);
        }
        if out
            .len()
            .checked_add(h.name.len())
            .and_then(|n| n.checked_add(h.value.len()))
            .and_then(|n| n.checked_add(4))
            .is_none_or(|n| n > HEADER_LIMIT - 2)
        {
            return Err(Error::Limit);
        }
        out.extend_from_slice(&h.name);
        out.extend_from_slice(b": ");
        out.extend_from_slice(&h.value);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body);
    Ok(out)
}

/// Incremental authenticated plaintext parser: Content-Length or chunked framing.
/// Close-delimited bodies remain unsupported; completion requires exact framing.
/// Returned events own their data. Callers deliver them in order, once; after
/// any error discard that request's pending events and report terminal failure.
#[derive(Clone, Copy)]
enum Chunk {
    Size,
    Data(usize),
    Cr,
    Lf,
    Trailers,
}
pub struct Response {
    chunk: Option<Chunk>,
    line: Vec<u8>,
    decoded: usize,
    trailer_bytes: usize,
    trailer_count: usize,
    header_line_len: usize,
    header: Vec<u8>,
    remaining: Option<usize>,
    limit: usize,
    head: bool,
    done: bool,
    failed: bool,
}
impl Response {
    pub fn new(max_body: usize, head_request: bool) -> Self {
        Self {
            chunk: None,
            line: Vec::new(),
            decoded: 0,
            trailer_bytes: 0,
            trailer_count: 0,
            header_line_len: 0,
            header: Vec::new(),
            remaining: None,
            limit: max_body.min(BODY_LIMIT),
            head: head_request,
            done: false,
            failed: false,
        }
    }
    pub fn complete(&self) -> bool {
        self.done && !self.failed
    }
    pub fn eof(&mut self) -> Result<(), Error> {
        if self.complete() {
            Ok(())
        } else {
            self.failed = true;
            Err(Error::Incomplete)
        }
    }
    pub fn feed(&mut self, input: &[u8]) -> Result<Vec<Event>, Error> {
        if self.failed {
            return Err(Error::Failed);
        }
        let result = self.consume(input);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn consume(&mut self, mut input: &[u8]) -> Result<Vec<Event>, Error> {
        let mut events = Vec::new();
        while !input.is_empty() {
            if self.done {
                return Err(Error::Invalid);
            }
            if let Some(chunk) = self.chunk {
                match chunk {
                    Chunk::Data(remaining) => {
                        let n = remaining.min(input.len());
                        events.push(Event::Body(input[..n].to_vec()));
                        input = &input[n..];
                        self.chunk = Some(if remaining == n {
                            Chunk::Cr
                        } else {
                            Chunk::Data(remaining - n)
                        });
                    }
                    Chunk::Cr | Chunk::Lf => {
                        let expected = if matches!(chunk, Chunk::Cr) {
                            b'\r'
                        } else {
                            b'\n'
                        };
                        if input[0] != expected {
                            return Err(Error::Invalid);
                        }
                        input = &input[1..];
                        self.chunk = Some(if matches!(chunk, Chunk::Cr) {
                            Chunk::Lf
                        } else {
                            Chunk::Size
                        });
                    }
                    Chunk::Size | Chunk::Trailers => {
                        if self.line.len() == 4096 {
                            return Err(Error::Limit);
                        }
                        let b = input[0];
                        input = &input[1..];
                        if b == b'\n' && self.line.last() != Some(&b'\r')
                            || self.line.last() == Some(&b'\r') && b != b'\n'
                        {
                            return Err(Error::Invalid);
                        }
                        self.line.push(b);
                        if matches!(chunk, Chunk::Trailers) {
                            self.trailer_bytes += 1;
                            if self.trailer_bytes > HEADER_LIMIT {
                                return Err(Error::Limit);
                            }
                        }
                        if self.line.ends_with(b"\r\n") {
                            let line = &self.line[..self.line.len() - 2];
                            if matches!(chunk, Chunk::Size) {
                                let size = chunk_size(line)?;
                                self.decoded =
                                    self.decoded.checked_add(size).ok_or(Error::Limit)?;
                                if self.decoded > self.limit {
                                    return Err(Error::Limit);
                                }
                                self.chunk = Some(if size == 0 {
                                    Chunk::Trailers
                                } else {
                                    Chunk::Data(size)
                                });
                            } else if line.is_empty() {
                                self.done = true;
                                events.push(Event::Complete);
                            } else {
                                self.trailer_count += 1;
                                if self.trailer_count > HEADER_COUNT {
                                    return Err(Error::Limit);
                                }
                                validate_trailer(line)?;
                            }
                            self.line.clear();
                        }
                    }
                }
            } else if let Some(remaining) = self.remaining {
                let n = remaining.min(input.len());
                events.push(Event::Body(input[..n].to_vec()));
                input = &input[n..];
                self.remaining = Some(remaining - n);
                if remaining == n {
                    self.done = true;
                    events.push(Event::Complete);
                }
            } else {
                if self.header.len() == HEADER_LIMIT {
                    return Err(Error::Limit);
                }
                self.header.push(input[0]);
                input = &input[1..];
                self.header_line_len += 1;
                if self.header_line_len > 4096 {
                    return Err(Error::Limit);
                }
                if self.header.ends_with(b"\r\n") {
                    self.header_line_len = 0;
                }
                if self.header.ends_with(b"\r\n\r\n") {
                    let (status, headers, length) = self.headers()?;
                    events.push(Event::Headers { status, headers });
                    self.remaining = length;
                    if length.is_none() {
                        self.chunk = Some(Chunk::Size);
                    }
                    if length == Some(0) {
                        self.done = true;
                        events.push(Event::Complete);
                    }
                }
            }
        }
        Ok(events)
    }
    fn headers(&self) -> Result<(u16, Vec<Header>, Option<usize>), Error> {
        let text = core::str::from_utf8(&self.header[..self.header.len() - 4])
            .map_err(|_| Error::Invalid)?;
        let mut lines = text.split("\r\n");
        let status = lines.next().ok_or(Error::Invalid)?.as_bytes();
        if status.len() < 13
            || &status[..9] != b"HTTP/1.1 "
            || status[12] != b' '
            || !value(&status[13..])
        {
            return Err(Error::Invalid);
        }
        let code = decimal(&status[9..12])?;
        if !(200..=599).contains(&code) {
            return Err(Error::Unsupported);
        }
        let mut headers = Vec::new();
        let mut length = None;
        let mut chunked = false;
        for line in lines {
            let (name, v) = line.split_once(':').ok_or(Error::Invalid)?;
            if name.is_empty() || !name.bytes().all(token) || !value(v.as_bytes()) {
                return Err(Error::Invalid);
            }
            if headers.len() == HEADER_COUNT {
                return Err(Error::Limit);
            }
            let v = trim(v.as_bytes());
            if name.eq_ignore_ascii_case("transfer-encoding") {
                if chunked {
                    return Err(Error::Invalid);
                }
                if !v.eq_ignore_ascii_case(b"chunked") {
                    return Err(Error::Unsupported);
                }
                chunked = true;
            }
            if name.eq_ignore_ascii_case("content-encoding") && !v.eq_ignore_ascii_case(b"identity")
            {
                return Err(Error::Unsupported);
            }
            if name.eq_ignore_ascii_case("content-length") {
                if length.is_some() {
                    return Err(Error::Invalid);
                }
                length = Some(decimal(v)?);
            }
            headers.push(Header::new(name.as_bytes(), v));
        }
        if chunked && length.is_some() {
            return Err(Error::Invalid);
        }
        let length = if code == 204 {
            if length.is_some() || chunked {
                return Err(Error::Invalid);
            }
            Some(0)
        } else if self.head || code == 304 {
            Some(0)
        } else if chunked {
            None
        } else {
            Some(length.ok_or(Error::Unsupported)?)
        };
        if length.is_some_and(|n| n > self.limit) {
            return Err(Error::Limit);
        }
        Ok((code as u16, headers, length))
    }
}

// RFC 9112 section 7.1: extensions are bounded, syntax checked, and ignored.
fn chunk_size(line: &[u8]) -> Result<usize, Error> {
    let digits = line.iter().take_while(|b| b.is_ascii_hexdigit()).count();
    if digits == 0 {
        return Err(Error::Invalid);
    }
    let size = line[..digits].iter().try_fold(0usize, |n, b| {
        let d = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            _ => b - b'A' + 10,
        };
        n.checked_mul(16)
            .and_then(|n| n.checked_add(d as usize))
            .ok_or(Error::Limit)
    })?;
    let mut tail = &line[digits..];
    while !tail.is_empty() {
        tail = trim_start(tail);
        if tail.first() != Some(&b';') {
            return Err(Error::Invalid);
        }
        tail = trim_start(&tail[1..]);
        let n = tail.iter().take_while(|b| token(**b)).count();
        if n == 0 {
            return Err(Error::Invalid);
        }
        tail = &tail[n..];
        let next = trim_start(tail);
        if next.first() == Some(&b'=') {
            tail = trim_start(&next[1..]);
            if tail.first() == Some(&b'"') {
                tail = &tail[1..];
                loop {
                    let b = *tail.first().ok_or(Error::Invalid)?;
                    tail = &tail[1..];
                    if b == b'"' {
                        break;
                    }
                    if b == b'\\' {
                        let escaped = *tail.first().ok_or(Error::Invalid)?;
                        if escaped != b'\t' && !(32..=126).contains(&escaped) {
                            return Err(Error::Invalid);
                        }
                        tail = &tail[1..];
                    } else if b != b'\t' && !(32..=126).contains(&b) {
                        return Err(Error::Invalid);
                    }
                }
            } else {
                let n = tail.iter().take_while(|b| token(**b)).count();
                if n == 0 {
                    return Err(Error::Invalid);
                }
                tail = &tail[n..];
            }
        }
    }
    Ok(size)
}
fn trim_start(mut bytes: &[u8]) -> &[u8] {
    while bytes.first().is_some_and(|b| matches!(b, b' ' | b'\t')) {
        bytes = &bytes[1..];
    }
    bytes
}
fn validate_trailer(line: &[u8]) -> Result<(), Error> {
    let colon = line.iter().position(|b| *b == b':').ok_or(Error::Invalid)?;
    let name = &line[..colon];
    if name.is_empty() || !name.iter().copied().all(token) || !value(&line[colon + 1..]) {
        return Err(Error::Invalid);
    }
    // Conservatively accept only application extension fields; trailers never
    // alter routing, framing, authentication, representation or cache policy.
    if ![b"server-timing".as_slice(), b"x-checksum", b"x-trace"]
        .iter()
        .any(|allowed| name.eq_ignore_ascii_case(allowed))
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}
