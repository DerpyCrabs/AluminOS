//! Client-side WebSocket handshake and framing over an ordered byte stream.
//! Supply a fresh unpredictable nonce per connection and mask per outgoing frame.
use alloc::{string::String, vec::Vec};
use core::{mem, str};

pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_HANDSHAKE: usize = 64 * 1024;
const GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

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

fn sha_block(state: &mut [u32; 5], block: &[u8; 64]) {
    let mut words = [0u32; 80];
    for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
        *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    }
    for i in 16..80 {
        words[i] = (words[i - 3] ^ words[i - 8] ^ words[i - 14] ^ words[i - 16]).rotate_left(1);
    }
    let [mut a, mut b, mut c, mut d, mut e] = *state;
    for (i, word) in words.into_iter().enumerate() {
        let (f, k) = match i {
            0..20 => ((b & c) | (!b & d), 0x5a827999),
            20..40 => (b ^ c ^ d, 0x6ed9eba1),
            40..60 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
            _ => (b ^ c ^ d, 0xca62c1d6),
        };
        let next = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(word);
        [a, b, c, d, e] = [next, a, b.rotate_left(30), c, d];
    }
    for (s, w) in state.iter_mut().zip([a, b, c, d, e]) {
        *s = s.wrapping_add(w);
    }
}

fn base64(bytes: &[u8], output: &mut [u8]) {
    for (chunk, group) in bytes.chunks(3).zip(output.chunks_exact_mut(4)) {
        let bits = u32::from_be_bytes([
            0,
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ]);
        for (i, dst) in group.iter_mut().enumerate() {
            *dst = if i <= chunk.len() {
                ALPHABET[((bits >> (18 - 6 * i)) & 63) as usize]
            } else {
                b'='
            };
        }
    }
}

pub fn encode_client_key(nonce: [u8; 16]) -> String {
    let mut key = [0; 24];
    base64(&nonce, &mut key);
    String::from(str::from_utf8(&key).expect("Base64 is ASCII"))
}

pub fn compute_accept_key(client_key_b64: &str) -> String {
    String::from(str::from_utf8(&accept_key(client_key_b64)).expect("Base64 is ASCII"))
}

fn accept_key(client_key_b64: &str) -> [u8; 28] {
    let mut state = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    let mut block = [0; 64];
    let mut used = 0;
    for byte in client_key_b64.bytes().chain(GUID.iter().copied()) {
        block[used] = byte;
        used += 1;
        if used == 64 {
            sha_block(&mut state, &block);
            used = 0;
        }
    }
    block[used..].fill(0);
    block[used] = 128;
    if used >= 56 {
        sha_block(&mut state, &block);
        block.fill(0);
    }
    let bits = (client_key_b64.len() as u64)
        .wrapping_add(GUID.len() as u64)
        .wrapping_mul(8);
    block[56..].copy_from_slice(&bits.to_be_bytes());
    sha_block(&mut state, &block);
    let mut digest = [0; 20];
    for (bytes, word) in digest.chunks_exact_mut(4).zip(state) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
    let mut key = [0; 28];
    base64(&digest, &mut key);
    key
}

fn token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(crate::token)
}
fn client_key(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 24
        && b[22..] == *b"=="
        && b[..21].iter().all(|c| ALPHABET.contains(c))
        && b"AQgw".contains(&b[21])
}
fn origin_form(path: &str) -> bool {
    if !path.starts_with('/') {
        return false;
    }
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            if !(0..2).all(|_| bytes.next().is_some_and(|c| c.is_ascii_hexdigit())) {
                return false;
            }
        } else if !b.is_ascii_alphanumeric() && !b"-._~!$&'()*+,;=:@/?".contains(&b) {
            return false;
        }
    }
    true
}
fn authority(s: &str) -> bool {
    let port = if let Some(ip) = s.strip_prefix('[') {
        let Some((ip, tail)) = ip.split_once(']') else {
            return false;
        };
        if ip.parse::<core::net::Ipv6Addr>().is_err() {
            return false;
        }
        if tail.is_empty() {
            return true;
        }
        let Some(port) = tail.strip_prefix(':') else {
            return false;
        };
        Some(port)
    } else {
        let (host, port) = s.split_once(':').map_or((s, None), |(h, p)| (h, Some(p)));
        if host.len() > 254
            || !host
                .strip_suffix('.')
                .unwrap_or(host)
                .split('.')
                .all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
        {
            return false;
        }
        port
    };
    port.is_none_or(|p| {
        p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n != 0)
    })
}
fn append(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), WsError> {
    crate::append(out, bytes).map_err(|_| WsError::Limit)
}
fn owned(s: &str) -> Result<String, WsError> {
    let mut out = String::new();
    out.try_reserve(s.len()).map_err(|_| WsError::Limit)?;
    out.push_str(s);
    Ok(out)
}

fn validate_protocols(protocols: &[&str]) -> Result<(), WsError> {
    let mut remaining = MAX_HANDSHAKE;
    for (i, protocol) in protocols.iter().enumerate() {
        remaining = remaining
            .checked_sub(protocol.len())
            .and_then(|n| n.checked_sub(if i == 0 { 0 } else { 2 }))
            .ok_or(WsError::Limit)?;
        if !token(protocol) || protocols[..i].contains(protocol) {
            return Err(WsError::InvalidHandshake);
        }
    }
    Ok(())
}

pub fn build_upgrade_request(
    path: &str,
    authority_name: &str,
    origin: Option<&str>,
    client_key_b64: &str,
    protocols: &[&str],
    extra_headers: &[(&str, &str)],
) -> Result<Vec<u8>, WsError> {
    if !origin_form(path)
        || !authority(authority_name)
        || !client_key(client_key_b64)
        || origin.is_some_and(|s| s.is_empty() || !s.bytes().all(|b| (33..=126).contains(&b)))
    {
        return Err(WsError::InvalidHandshake);
    }
    validate_protocols(protocols)?;
    let mut out = Vec::new();
    let mut write = |s: &str| {
        if s.len() > MAX_HANDSHAKE - out.len() {
            return Err(WsError::Limit);
        }
        append(&mut out, s.as_bytes())
    };
    for s in [
        "GET ",
        path,
        " HTTP/1.1\r\nHost: ",
        authority_name,
        "\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: ",
        client_key_b64,
        "\r\n",
    ] {
        write(s)?;
    }
    if let Some(origin) = origin {
        for s in ["Origin: ", origin, "\r\n"] {
            write(s)?;
        }
    }
    if !protocols.is_empty() {
        write("Sec-WebSocket-Protocol: ")?;
        for (i, p) in protocols.iter().enumerate() {
            if i > 0 {
                write(", ")?;
            }
            write(p)?;
        }
        write("\r\n")?;
    }
    for &(name, val) in extra_headers {
        if !token(name)
            || !crate::value(val.as_bytes())
            || name
                .get(..14)
                .is_some_and(|s| s.eq_ignore_ascii_case("sec-websocket-"))
            || [
                "Host",
                "Upgrade",
                "Connection",
                "Origin",
                "Content-Length",
                "Transfer-Encoding",
            ]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s))
        {
            return Err(WsError::InvalidHandshake);
        }
        for s in [name, ": ", val, "\r\n"] {
            write(s)?;
        }
    }
    write("\r\n")?;
    Ok(out)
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

fn response(
    head: &[u8],
    expected: &str,
    requested: &[impl AsRef<str>],
) -> Result<(Option<String>, Option<String>), WsError> {
    let invalid = WsError::InvalidHandshake;
    let mut lines = str::from_utf8(head).map_err(|_| invalid)?.split("\r\n");
    let reason = lines
        .next()
        .and_then(|s| s.strip_prefix("HTTP/1.1 101 "))
        .ok_or(invalid)?;
    if !crate::value(reason.as_bytes()) {
        return Err(invalid);
    }
    let (mut upgrade, mut connection, mut accept) = (false, false, false);
    let mut protocol = None;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(invalid)?;
        if !token(name) || !crate::value(value.as_bytes()) {
            return Err(invalid);
        }
        let value = value.trim_matches([' ', '\t']);
        if name.eq_ignore_ascii_case("Connection") || name.eq_ignore_ascii_case("Upgrade") {
            for part in value.split(',').map(|s| s.trim_matches([' ', '\t'])) {
                if !token(part) {
                    return Err(invalid);
                }
                if name.eq_ignore_ascii_case("Upgrade") {
                    upgrade |= part.eq_ignore_ascii_case("websocket");
                } else {
                    connection |= part.eq_ignore_ascii_case("upgrade");
                }
            }
        } else if name.eq_ignore_ascii_case("Sec-WebSocket-Accept") {
            if accept || expected.is_empty() || value != expected {
                return Err(invalid);
            }
            accept = true;
        } else if name.eq_ignore_ascii_case("Sec-WebSocket-Protocol") {
            if protocol.is_some() || !token(value) || !requested.iter().any(|s| s.as_ref() == value)
            {
                return Err(invalid);
            }
            protocol = Some(owned(value)?);
        } else if name.eq_ignore_ascii_case("Sec-WebSocket-Extensions") {
            // The request builder offers no extensions and the decoder requires zero RSV bits.
            return Err(WsError::UnsupportedExtension);
        }
    }
    if !upgrade || !connection || !accept {
        return Err(invalid);
    }
    Ok((protocol, None))
}

pub fn parse_upgrade_response(
    bytes: &[u8],
    expected_accept: &str,
    requested_protocols: &[&str],
) -> UpgradeParse {
    let prefix = &bytes[..bytes.len().min(MAX_HANDSHAKE)];
    let Some(end) = prefix.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if prefix.len() == MAX_HANDSHAKE {
            UpgradeParse::Invalid(WsError::Limit)
        } else {
            UpgradeParse::NeedMore
        };
    };
    match response(&prefix[..end], expected_accept, requested_protocols) {
        Ok((protocol, extensions)) => UpgradeParse::Upgraded {
            protocol,
            extensions,
            consumed: end + 4,
        },
        Err(e) => UpgradeParse::Invalid(e),
    }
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
impl Opcode {
    fn parse(value: u8) -> Result<Self, WsError> {
        match value {
            0 => Ok(Self::Continuation),
            1 => Ok(Self::Text),
            2 => Ok(Self::Binary),
            8 => Ok(Self::Close),
            9 => Ok(Self::Ping),
            10 => Ok(Self::Pong),
            _ => Err(WsError::InvalidFrame),
        }
    }
    fn control(self) -> bool {
        self as u8 >= 8
    }
}

fn close_payload(bytes: &[u8]) -> Result<(Option<u16>, &str), WsError> {
    if bytes.is_empty() {
        return Ok((None, ""));
    }
    if bytes.len() < 2 {
        return Err(WsError::InvalidFrame);
    }
    let code = u16::from_be_bytes([bytes[0], bytes[1]]);
    if !matches!(code,1000..=1003|1007..=1014|3000..=4999) {
        return Err(WsError::InvalidFrame);
    }
    Ok((
        Some(code),
        str::from_utf8(&bytes[2..]).map_err(|_| WsError::InvalidUtf8)?,
    ))
}

pub fn encode_client_frame(
    opcode: Opcode,
    payload: &[u8],
    mask_key: [u8; 4],
    fin: bool,
) -> Result<Vec<u8>, WsError> {
    if opcode.control() && (!fin || payload.len() > 125) {
        return Err(WsError::InvalidFrame);
    }
    if payload.len() > DEFAULT_MAX_MESSAGE_BYTES {
        return Err(WsError::Limit);
    }
    if opcode == Opcode::Close {
        close_payload(payload)?;
    }
    if opcode == Opcode::Text && fin {
        str::from_utf8(payload).map_err(|_| WsError::InvalidUtf8)?;
    }
    let mut out = Vec::new();
    out.try_reserve_exact(payload.len() + 14)
        .map_err(|_| WsError::Limit)?;
    out.push((if fin { 128 } else { 0 }) | opcode as u8);
    match payload.len() {
        n @ 0..=125 => out.push(128 | n as u8),
        n @ 126..=65535 => {
            out.push(254);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(255);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&mask_key);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask_key[i % 4]));
    Ok(out)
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
    if reason.len() > 123 {
        return Err(WsError::InvalidFrame);
    }
    let mut payload = [0; 125];
    payload[..2].copy_from_slice(&code.to_be_bytes());
    payload[2..2 + reason.len()].copy_from_slice(reason.as_bytes());
    encode_client_frame(Opcode::Close, &payload[..2 + reason.len()], mask_key, true)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close { code: Option<u16>, reason: String },
}

struct Frame {
    opcode: Opcode,
    fin: bool,
    remaining: usize,
}

pub struct Decoder {
    limit: usize,
    header: [u8; 10],
    used: usize,
    frame: Option<Frame>,
    message: Vec<u8>,
    control: Vec<u8>,
    fragmented: Option<Opcode>,
    terminal: Option<WsError>,
}
impl Default for Decoder {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_MESSAGE_BYTES)
    }
}
impl Decoder {
    pub fn new(max_message_bytes: usize) -> Self {
        Self {
            limit: max_message_bytes,
            header: [0; 10],
            used: 0,
            frame: None,
            message: Vec::new(),
            control: Vec::new(),
            fragmented: None,
            terminal: None,
        }
    }

    fn header_bytes(&mut self, input: &mut &[u8], need: usize) -> bool {
        let n = (need - self.used).min(input.len());
        self.header[self.used..self.used + n].copy_from_slice(&input[..n]);
        self.used += n;
        *input = &input[n..];
        self.used == need
    }
    fn start(&mut self, input: &mut &[u8]) -> Result<bool, WsError> {
        if self.used < 2 && !self.header_bytes(input, 2) {
            return Ok(false);
        }
        let fin = self.header[0] & 128 != 0;
        let opcode = Opcode::parse(self.header[0] & 15)?;
        let marker = self.header[1];
        if self.header[0] & 112 != 0
            || marker >= 128
            || (opcode.control() && (!fin || marker > 125))
            || (!opcode.control() && (opcode == Opcode::Continuation) != self.fragmented.is_some())
        {
            return Err(WsError::InvalidFrame);
        }
        let need = match marker {
            126 => 4,
            127 => 10,
            _ => 2,
        };
        if !self.header_bytes(input, need) {
            return Ok(false);
        }
        let len = match marker {
            126 => u16::from_be_bytes([self.header[2], self.header[3]]) as u64,
            127 => u64::from_be_bytes(self.header[2..10].try_into().unwrap()),
            n => n as u64,
        };
        if (marker == 126 && len < 126) || (marker == 127 && (len < 65536 || len >> 63 != 0)) {
            return Err(WsError::InvalidFrame);
        }
        let remaining = usize::try_from(len).map_err(|_| WsError::Limit)?;
        if !opcode.control() && remaining > self.limit - self.message.len() {
            return Err(WsError::Limit);
        }
        self.used = 0;
        self.frame = Some(Frame {
            opcode,
            fin,
            remaining,
        });
        Ok(true)
    }
    /// Consume through one event, leaving subsequent frames in the caller's slice.
    /// Ok(None) requests more input. Any error permanently ends this decoder.
    pub fn next(&mut self, input: &mut &[u8]) -> Result<Option<Event>, WsError> {
        if let Some(e) = self.terminal {
            return Err(e);
        }
        let result = self.read(input);
        if let Err(e) = result {
            self.terminal = Some(e);
        }
        result
    }
    fn read(&mut self, input: &mut &[u8]) -> Result<Option<Event>, WsError> {
        loop {
            if self.frame.is_none() && !self.start(input)? {
                return Ok(None);
            }
            let frame = self.frame.as_mut().unwrap();
            let buf = if frame.opcode.control() {
                &mut self.control
            } else {
                &mut self.message
            };
            let n = frame.remaining.min(input.len());
            append(buf, &input[..n])?;
            *input = &input[n..];
            frame.remaining -= n;
            if frame.remaining != 0 {
                return Ok(None);
            }
            let frame = self.frame.take().unwrap();
            let event = match frame.opcode {
                Opcode::Ping => Event::Ping(mem::take(&mut self.control)),
                Opcode::Pong => Event::Pong(mem::take(&mut self.control)),
                Opcode::Close => {
                    let (code, reason) = close_payload(&self.control)?;
                    let event = Event::Close {
                        code,
                        reason: owned(reason)?,
                    };
                    self.message = Vec::new();
                    self.terminal = Some(WsError::Closed);
                    event
                }
                op => {
                    let kind = self.fragmented.unwrap_or(op);
                    if !frame.fin {
                        self.fragmented = Some(kind);
                        continue;
                    }
                    self.fragmented = None;
                    let data = mem::take(&mut self.message);
                    if kind == Opcode::Text {
                        Event::Text(String::from_utf8(data).map_err(|_| WsError::InvalidUtf8)?)
                    } else {
                        Event::Binary(data)
                    }
                }
            };
            return Ok(Some(event));
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionEvent {
    Upgraded { protocol: Option<String> },
    Frame(Event),
}

/// Receive state for one client transport. Pass plaintext chunks to next,
/// draining each slice before the next read. On Ping, send a masked Pong with
/// the same payload. On Close, finish the closing handshake on the transport.
pub struct Session {
    handshake: Option<Vec<u8>>,
    expected: [u8; 28],
    protocols: Vec<String>,
    decoder: Decoder,
    failure: Option<WsError>,
}
impl Session {
    pub fn new(
        client_key_b64: &str,
        protocols: &[&str],
        max_message_bytes: usize,
    ) -> Result<Self, WsError> {
        if !client_key(client_key_b64) {
            return Err(WsError::InvalidHandshake);
        }
        validate_protocols(protocols)?;
        let mut requested = Vec::new();
        for p in protocols {
            crate::push(&mut requested, owned(p)?).map_err(|_| WsError::Limit)?;
        }
        Ok(Self {
            handshake: Some(Vec::new()),
            expected: accept_key(client_key_b64),
            protocols: requested,
            decoder: Decoder::new(max_message_bytes),
            failure: None,
        })
    }
    pub fn next(&mut self, input: &mut &[u8]) -> Result<Option<SessionEvent>, WsError> {
        if let Some(e) = self.failure {
            return Err(e);
        }
        let result = self.read(input);
        if let Err(e) = result {
            self.failure = Some(e)
        }
        result
    }
    fn read(&mut self, input: &mut &[u8]) -> Result<Option<SessionEvent>, WsError> {
        let Some(head) = self.handshake.as_mut() else {
            return self
                .decoder
                .next(input)
                .map(|event| event.map(SessionEvent::Frame));
        };
        while let Some((&byte, rest)) = input.split_first() {
            crate::push(head, byte).map_err(|_| WsError::Limit)?;
            *input = rest;
            if head.ends_with(b"\r\n\r\n") {
                let (protocol, _) = response(
                    &head[..head.len() - 4],
                    str::from_utf8(&self.expected).expect("Base64 is ASCII"),
                    &self.protocols,
                )?;
                self.handshake = None;
                return Ok(Some(SessionEvent::Upgraded { protocol }));
            }
            if head.len() >= MAX_HANDSHAKE {
                return Err(WsError::Limit);
            }
        }
        Ok(None)
    }
}
