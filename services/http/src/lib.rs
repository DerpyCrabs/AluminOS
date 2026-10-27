#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
pub mod client;
use alloc::{vec::Vec, string::ToString};

const HEADER_LIMIT: usize = 16_384;
const HEADER_COUNT: usize = 128;
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Invalid, Unsupported, Limit, Incomplete, Failed }
#[derive(Debug, PartialEq, Eq)]
pub struct Header { pub name: Vec<u8>, pub value: Vec<u8> }
impl Header {
    pub fn new(name: &[u8], value: &[u8]) -> Self { Self { name: name.to_vec(), value: value.to_vec() } }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Event { Headers { status: u16, headers: Vec<Header> }, Body(Vec<u8>), Complete }
fn token(b: u8) -> bool { b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b) }
fn value(bytes: &[u8]) -> bool { bytes.iter().all(|b| *b == b'\t' || (32..=126).contains(b)) }
fn trim(mut bytes: &[u8]) -> &[u8] {
    while bytes.first().is_some_and(|b| matches!(b,b' '|b'\t')) { bytes=&bytes[1..]; }
    while bytes.last().is_some_and(|b| matches!(b,b' '|b'\t')) { bytes=&bytes[..bytes.len()-1]; }
    bytes
}
fn decimal(bytes: &[u8]) -> Result<usize, Error> {
    if bytes.is_empty() { return Err(Error::Invalid) }
    bytes.iter().try_fold(0usize, |n,b| {
        if !b.is_ascii_digit() { return Err(Error::Invalid) }
        n.checked_mul(10).and_then(|n|n.checked_add((b-b'0') as usize)).ok_or(Error::Limit)
    })
}

/// Build an origin-form HTTP/1.1 request. Caller binds authority to the actual
/// TLS name and route, and strips URL fragments. No socket/fd enters this API.
/// Hop-by-hop/framing headers are generated here, never accepted from callers.
pub fn request(method: &[u8], path: &[u8], authority: &[u8], headers: &[Header], body: &[u8]) -> Result<Vec<u8>,Error> {
    if method.is_empty() || method.len()>32 || !method.iter().copied().all(token)
        || path.first()!=Some(&b'/') || path.len()>8192 || !path.iter().all(|b|(33..=126).contains(b) && *b!=b'#')
        || authority.is_empty() || authority.len()>255 || !authority.iter().all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(b)) {
        return Err(Error::Invalid);
    }
    if headers.len()>HEADER_COUNT || body.len()>BODY_LIMIT { return Err(Error::Limit) }
    let mut out=Vec::new();
    for part in [method,b" ",path,b" HTTP/1.1\r\nHost: ",authority,b"\r\nConnection: close\r\nAccept-Encoding: identity\r\nContent-Length: ",body.len().to_string().as_bytes(),b"\r\n"] { out.extend_from_slice(part); }
    for h in headers {
        if h.name.is_empty() || !h.name.iter().copied().all(token) || !value(&h.value) { return Err(Error::Invalid) }
        if [b"host".as_slice(),b"connection",b"content-length",b"transfer-encoding",b"upgrade",b"trailer",b"te",b"accept-encoding"].iter().any(|name|h.name.eq_ignore_ascii_case(name)) {
            return Err(Error::Unsupported);
        }
        if out.len().checked_add(h.name.len()).and_then(|n|n.checked_add(h.value.len())).and_then(|n|n.checked_add(4)).is_none_or(|n|n>HEADER_LIMIT-2) { return Err(Error::Limit) }
        out.extend_from_slice(&h.name); out.extend_from_slice(b": "); out.extend_from_slice(&h.value); out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n"); out.extend_from_slice(body); Ok(out)
}

/// Incremental parser for authenticated plaintext. Content-Length framing only;
/// unsupported transfer/close framing is an error, never invented completion.
/// Returned events own their data. Callers deliver them in order, once; after
/// any error discard that request's pending events and report terminal failure.
pub struct Response {
    header: Vec<u8>, remaining: Option<usize>, limit: usize, head: bool, done: bool, failed: bool,
}
impl Response {
    pub fn new(max_body: usize, head_request: bool) -> Self {
        Self { header:Vec::new(), remaining:None,limit:max_body.min(BODY_LIMIT),head:head_request,done:false,failed:false }
    }
    pub fn complete(&self) -> bool { self.done && !self.failed }
    pub fn eof(&mut self) -> Result<(),Error> {
        if self.complete() { Ok(()) } else { self.failed=true; Err(Error::Incomplete) }
    }
    pub fn feed(&mut self, input: &[u8]) -> Result<Vec<Event>,Error> {
        if self.failed { return Err(Error::Failed) }
        let result=self.consume(input);
        if result.is_err() { self.failed=true; }
        result
    }
    fn consume(&mut self, mut input: &[u8]) -> Result<Vec<Event>,Error> {
        let mut events=Vec::new();
        while !input.is_empty() {
            if self.done { return Err(Error::Invalid) }
            if let Some(remaining)=self.remaining {
                let n=remaining.min(input.len());
                events.push(Event::Body(input[..n].to_vec())); input=&input[n..];
                self.remaining=Some(remaining-n);
                if remaining==n { self.done=true; events.push(Event::Complete); }
            } else {
                if self.header.len()==HEADER_LIMIT { return Err(Error::Limit) }
                self.header.push(input[0]); input=&input[1..];
                if self.header.ends_with(b"\r\n\r\n") {
                    let (status,headers,length)=self.headers()?;
                    events.push(Event::Headers {status,headers});
                    self.remaining=Some(length);
                    if length==0 { self.done=true; events.push(Event::Complete); }
                }
            }
        }
        Ok(events)
    }
    fn headers(&self) -> Result<(u16,Vec<Header>,usize),Error> {
        let text=core::str::from_utf8(&self.header[..self.header.len()-4]).map_err(|_|Error::Invalid)?;
        let mut lines=text.split("\r\n");
        let status=lines.next().ok_or(Error::Invalid)?.as_bytes();
        if status.len()<13 || &status[..9]!=b"HTTP/1.1 " || status[12]!=b' ' || !value(&status[13..]) { return Err(Error::Invalid) }
        let code=decimal(&status[9..12])?;
        if !(200..=599).contains(&code) { return Err(Error::Unsupported) }
        let mut headers=Vec::new(); let mut length=None;
        for line in lines {
            let (name,v)=line.split_once(':').ok_or(Error::Invalid)?;
            if name.is_empty() || !name.bytes().all(token) || !value(v.as_bytes()) { return Err(Error::Invalid) }
            if headers.len()==HEADER_COUNT { return Err(Error::Limit) }
            let v=trim(v.as_bytes());
            if name.eq_ignore_ascii_case("transfer-encoding") { return Err(Error::Unsupported) }
            if name.eq_ignore_ascii_case("content-encoding") && !v.eq_ignore_ascii_case(b"identity") { return Err(Error::Unsupported) }
            if name.eq_ignore_ascii_case("content-length") {
                if length.is_some() { return Err(Error::Invalid) }
                length=Some(decimal(v)?);
            }
            headers.push(Header::new(name.as_bytes(),v));
        }
        let length=if self.head || code==304 { 0 }
            else if code==204 { if length.is_some() { return Err(Error::Invalid) } 0 }
            else { length.ok_or(Error::Unsupported)? };
        if length>self.limit { return Err(Error::Limit) }
        Ok((code as u16,headers,length))
    }
}
