//! Client-side WebSocket handshake and framing over an ordered byte stream.
//! Supply a fresh unpredictable nonce per connection and mask per outgoing frame.
use crate::http_ffi as ffi;
use alloc::{string::String, vec::Vec};
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum WsError {
    InvalidHandshake,
    InvalidFrame,
    InvalidUtf8,
    Limit,
    Closed,
    UnsupportedExtension,
    Transport,
    Tls,
    Entropy,
    DestinationDenied,
    Timeout,
}

impl WsError {
    pub(crate) fn from_code(code: u32) -> Self {
        match code {
            1 => Self::InvalidHandshake,
            2 => Self::InvalidFrame,
            3 => Self::InvalidUtf8,
            4 => Self::Limit,
            5 => Self::Closed,
            6 => Self::UnsupportedExtension,
            7 => Self::Transport,
            8 => Self::Tls,
            9 => Self::Entropy,
            10 => Self::DestinationDenied,
            11 => Self::Timeout,
            _ => Self::InvalidFrame,
        }
    }
}
pub(crate) fn checked(r: ffi::Reply) -> Result<ffi::Reply, WsError> {
    if r.error == 0 {
        Ok(r)
    } else {
        Err(WsError::from_code(r.error))
    }
}

fn key(input: &[u8], accept: bool) -> String {
    let mut dst = [0; 28];
    let r = ffi::http_ws_key(input, accept, &mut dst);
    String::from(core::str::from_utf8(&dst[..r.value]).expect("Base64 is ASCII"))
}
pub fn encode_client_key(nonce: [u8; 16]) -> String {
    key(&nonce, false)
}
pub fn compute_accept_key(client_key_b64: &str) -> String {
    key(client_key_b64.as_bytes(), true)
}

fn names<'a>(
    protocols: impl IntoIterator<Item = &'a str>,
) -> Result<(Vec<usize>, Vec<u8>), WsError> {
    let mut lengths = Vec::new();
    let mut names = Vec::new();
    for p in protocols {
        crate::push(&mut lengths, p.len()).map_err(|_| WsError::Limit)?;
        crate::append(&mut names, p.as_bytes()).map_err(|_| WsError::Limit)?;
    }
    Ok((lengths, names))
}
pub fn build_upgrade_request(
    path: &str,
    authority_name: &str,
    origin: Option<&str>,
    client_key_b64: &str,
    protocols: &[&str],
    extra_headers: &[(&str, &str)],
) -> Result<Vec<u8>, WsError> {
    let (lengths, names) = names(protocols.iter().copied())?;
    let mut fields = ffi::Fields::default();
    for (k, v) in extra_headers {
        fields
            .add(k.as_bytes(), v.as_bytes())
            .map_err(|_| WsError::Limit)?;
    }
    let (r, data) = ffi::bytes(|dst| {
        ffi::http_ws_request(
            path.as_bytes(),
            authority_name.as_bytes(),
            origin.unwrap_or_default().as_bytes(),
            origin.is_some(),
            client_key_b64.as_bytes(),
            &lengths,
            &names,
            &fields.layout,
            &fields.data,
            dst,
        )
    })
    .map_err(|_| WsError::Limit)?;
    checked(r)?;
    Ok(data)
}
#[derive(Debug, PartialEq, Eq)]
pub enum UpgradeParse {
    NeedMore,
    Invalid(WsError),
    Upgraded {
        protocol: Option<String>,
        extensions: Option<String>,
        consumed: usize,
    },
}

fn protocol(data: Vec<u8>) -> Result<Option<String>, WsError> {
    if data.is_empty() {
        Ok(None)
    } else {
        String::from_utf8(data)
            .map(Some)
            .map_err(|_| WsError::InvalidHandshake)
    }
}
pub fn parse_upgrade_response(
    bytes: &[u8],
    expected_accept: &str,
    requested_protocols: &[&str],
) -> UpgradeParse {
    let parse = || {
        let (lengths, names) = names(requested_protocols.iter().copied())?;
        let (r, data) = ffi::bytes(|dst| {
            ffi::http_ws_upgrade(bytes, expected_accept.as_bytes(), &lengths, &names, dst)
        })
        .map_err(|_| WsError::Limit)?;
        checked(r)?;
        if r.kind == 0 {
            return Ok(UpgradeParse::NeedMore);
        }
        Ok(UpgradeParse::Upgraded {
            protocol: protocol(data)?,
            extensions: None,
            consumed: r.detail,
        })
    };
    parse().unwrap_or_else(UpgradeParse::Invalid)
}
#[repr(u8)]
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Opcode {
    Continuation = 0,
    Text = 1,
    Binary = 2,
    Close = 8,
    Ping = 9,
    Pong = 10,
}
pub fn encode_client_frame(
    opcode: Opcode,
    payload: &[u8],
    mask_key: [u8; 4],
    fin: bool,
) -> Result<Vec<u8>, WsError> {
    let (r, data) = ffi::bytes(|dst| {
        ffi::http_ws_frame(
            opcode as u8,
            fin,
            payload,
            u32::from_be_bytes(mask_key),
            dst,
        )
    })
    .map_err(|_| WsError::Limit)?;
    checked(r)?;
    Ok(data)
}
pub fn encode_text(text: &str, mask_key: [u8; 4]) -> Result<Vec<u8>, WsError> {
    encode_client_frame(Opcode::Text, text.as_bytes(), mask_key, true)
}
pub fn encode_binary(bytes: &[u8], mask_key: [u8; 4]) -> Result<Vec<u8>, WsError> {
    encode_client_frame(Opcode::Binary, bytes, mask_key, true)
}
pub fn encode_pong(bytes: &[u8], mask_key: [u8; 4]) -> Result<Vec<u8>, WsError> {
    encode_client_frame(Opcode::Pong, bytes, mask_key, true)
}
pub fn encode_close(code: u16, reason: &str, mask_key: [u8; 4]) -> Result<Vec<u8>, WsError> {
    encode_client_frame(Opcode::Close, &close_payload(code, reason)?, mask_key, true)
}
pub(crate) fn close_payload(code: u16, reason: &str) -> Result<Vec<u8>, WsError> {
    let mut data = Vec::new();
    crate::append(&mut data, &code.to_be_bytes()).map_err(|_| WsError::Limit)?;
    crate::append(&mut data, reason.as_bytes()).map_err(|_| WsError::Limit)?;
    Ok(data)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close { code: Option<u16>, reason: String },
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionEvent {
    Upgraded { protocol: Option<String> },
    Frame(Event),
}

pub struct Session(ffi::Handle);
impl Session {
    pub fn new(
        client_key_b64: &str,
        protocols: &[&str],
        max_message_bytes: usize,
    ) -> Result<Self, WsError> {
        if client_key_b64.is_empty() {
            return Err(WsError::InvalidHandshake);
        }
        Self::create(client_key_b64, protocols.iter().copied(), max_message_bytes)
    }

    pub(crate) fn create<'a>(
        key: &str,
        protocols: impl IntoIterator<Item = &'a str>,
        limit: usize,
    ) -> Result<Self, WsError> {
        let (lengths, names) = names(protocols)?;
        Ok(Self(ffi::Handle::new(checked(ffi::http_ws_new(
            limit,
            key.as_bytes(),
            &lengths,
            &names,
        ))?)))
    }
    pub(crate) fn id(&self) -> usize {
        self.0.id()
    }

    pub fn next(&mut self, input: &mut &[u8]) -> Result<Option<SessionEvent>, WsError> {
        self.receive(input, &[], 0)
    }
    pub(crate) fn receive(
        &mut self,
        input: &mut &[u8],
        masks: &[u32],
        now: usize,
    ) -> Result<Option<SessionEvent>, WsError> {
        let r = ffi::http_ws_next(self.id(), input, masks, now);
        *input = &input[r.value..];
        if checked(r)?.kind == 0 {
            return Ok(None);
        }
        let mut data = ffi::buffer(r.detail).map_err(|_| WsError::Limit)?;
        let payload = checked(ffi::http_ws_payload(self.id(), &mut data))?;
        let frame = match r.kind {
            101 => {
                return Ok(Some(SessionEvent::Upgraded {
                    protocol: protocol(data)?,
                }));
            }
            1 => Event::Text(String::from_utf8(data).map_err(|_| WsError::InvalidUtf8)?),
            2 => Event::Binary(data),
            8 => {
                let code = (payload.detail != 0).then_some(payload.detail as u16);
                if code.is_some() {
                    data.drain(..2);
                }
                Event::Close {
                    code,
                    reason: String::from_utf8(data).map_err(|_| WsError::InvalidUtf8)?,
                }
            }
            9 => Event::Ping(data),
            10 => Event::Pong(data),
            _ => return Err(WsError::InvalidFrame),
        };
        Ok(Some(SessionEvent::Frame(frame)))
    }
}

pub struct Decoder(Result<Session, WsError>);
impl Default for Decoder {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_MESSAGE_BYTES)
    }
}
impl Decoder {
    pub fn new(max_message_bytes: usize) -> Self {
        Self(Session::create("", [], max_message_bytes))
    }
    pub fn next(&mut self, input: &mut &[u8]) -> Result<Option<Event>, WsError> {
        match self.0.as_mut().map_err(|e| *e)?.next(input)? {
            None => Ok(None),
            Some(SessionEvent::Frame(event)) => Ok(Some(event)),
            _ => Err(WsError::InvalidFrame),
        }
    }
}
