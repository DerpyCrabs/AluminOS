#![no_std]
#![deny(unsafe_code)]
extern crate alloc;
pub mod client;
pub mod engine;
mod http_ffi;
pub mod origin;
pub mod websocket;
pub mod worker;
use http_ffi as ffi;
#[expect(
    dead_code,
    reason = "The session uses Decoder directly with the stream's output credit"
)]
mod gzip;
use alloc::vec::Vec;

/// Default streamed-body policy: checked usize accounting, not a byte quota.
/// Individual owned buffers are admitted by fallible Vec allocation.
pub const BODY_LIMIT: usize = usize::MAX;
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
fn append(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), Error> {
    out.try_reserve(bytes.len()).map_err(|_| Error::Limit)?;
    out.extend_from_slice(bytes);
    Ok(())
}
fn push<T>(out: &mut Vec<T>, item: T) -> Result<(), Error> {
    out.try_reserve(1).map_err(|_| Error::Limit)?;
    out.push(item);
    Ok(())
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
    let fields = ffi::Fields::headers(headers)?;
    let (r, wire) = ffi::bytes(|out| {
        ffi::http_request(
            method,
            path,
            authority,
            &fields.layout,
            &fields.data,
            body,
            0,
            out,
        )
    })?;
    r.checked()?;
    Ok(wire)
}

/// Incremental response parser. The stream retains framing state between calls.
pub struct Response {
    stream: Option<ffi::Handle>,
    allow_gzip: bool,
}

impl Response {
    pub fn new(max_body: usize, head_request: bool) -> Self {
        let r = ffi::http_stream_new(max_body, head_request as u32);
        Self {
            stream: (r.error == 0).then(|| ffi::Handle::new(r)),
            allow_gzip: false,
        }
    }

    pub fn complete(&self) -> bool {
        self.stream
            .as_ref()
            .is_some_and(|s| ffi::http_stream_info(s.id()).kind & 1 != 0)
    }

    pub fn eof(&mut self) -> Result<(), Error> {
        let stream = self.stream.as_ref().ok_or(Error::Incomplete)?;
        ffi::http_stream_eof(stream.id()).checked()?;
        Ok(())
    }

    pub fn feed(&mut self, input: &[u8]) -> Result<Vec<Event>, Error> {
        let id = self.stream.as_ref().ok_or(Error::Failed)?.id();
        let batch = ffi::http_stream_feed(id, input, 0).checked()?;
        let result = events(id, batch);
        if result.is_err() {
            self.stream = None;
        }
        result
    }
}

fn event(id: usize, index: usize) -> Result<Event, Error> {
    let (r, data) = ffi::bytes(|dst| ffi::http_stream_event(id, index, dst))?;
    match r.checked()?.kind {
        1 => {
            let mut headers = Vec::new();
            headers
                .try_reserve_exact(r.value)
                .map_err(|_| Error::Limit)?;
            for i in 0..r.value {
                let field = |value| {
                    let (r, bytes) = ffi::bytes(|dst| ffi::http_stream_field(id, i, value, dst))?;
                    r.checked()?;
                    Ok(bytes)
                };
                headers.push(Header {
                    name: field(false)?,
                    value: field(true)?,
                });
            }
            Ok(Event::Headers {
                status: r.detail as u16,
                headers,
            })
        }
        2 => Ok(Event::Body(data)),
        3 => Ok(Event::Complete),
        _ => Err(Error::Failed),
    }
}

fn events(id: usize, batch: ffi::Reply) -> Result<Vec<Event>, Error> {
    let mut events = Vec::new();
    events
        .try_reserve_exact(batch.value)
        .map_err(|_| Error::Limit)?;
    for index in 0..batch.value {
        events.push(event(id, index)?);
    }
    Ok(events)
}
