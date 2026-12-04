//! One worker-owned WebSocket over the same policy-gated route as HTTP.
use super::*;
use crate::websocket::{self as ws, Opcode, SessionEvent, WsError};
use crate::worker::{Destination, WsCommand, WsEvent, WsLimits, WsOutput, WsWork};
use aluminos_tls::Entropy;

fn target(host: String, port: u16, dns_server: [u8; 4]) -> Result<QueuedTarget, WsError> {
    if port == 0 {
        return Err(WsError::InvalidHandshake);
    }
    match host.trim_end_matches('.').parse::<core::net::Ipv4Addr>() {
        Ok(ip) => Ok(QueuedTarget::Fixed(Endpoint {
            address: ip.octets(),
            port,
        })),
        Err(_) => Ok(QueuedTarget::Dns {
            server_name: host,
            dns_server,
            port,
        }),
    }
}

pub(crate) struct WsClientSession {
    setup: ConnectionSetup,
    tls: Option<Client>,
    entropy: &'static dyn Entropy,
    parser: ws::Session,
    wire: Ciphertext,
    frames: VecDeque<Vec<u8>>,
    offset: usize,
    retained: usize,
    limits: WsLimits,
    deadline: Option<u64>,
    open: bool,
    closing: bool,
    peer_close: Option<(u16, String)>,
    fin: bool,
    pub(crate) output: VecDeque<WsOutput>,
    pub(crate) done: bool,
}

impl WsClientSession {
    pub(crate) fn new(
        network: &mut Network,
        work: WsWork,
        tls_context: Option<(&'static dyn TimeSource, &'static Runtime)>,
        entropy: &'static dyn Entropy,
        now: u64,
    ) -> Result<Self, WsError> {
        let r = work.request;
        let (origin, proxy, host, authority, port) = match work.destination {
            Destination::Resolved(route) => (
                QueuedTarget::Fixed(route.endpoint),
                None,
                route.server_name,
                route.authority,
                r.port,
            ),
            Destination::Resolve {
                server_name,
                authority,
                port,
                dns_server,
            }
            | Destination::ResolvePlain {
                server_name,
                authority,
                port,
                dns_server,
            } => (
                target(server_name.clone(), port, dns_server)?,
                None,
                server_name,
                authority,
                port,
            ),
            Destination::HttpProxy {
                server_name,
                authority,
                port,
                dns_server,
                proxy_host,
                proxy_port,
            } => (
                target(server_name.clone(), port, dns_server)?,
                Some(target(proxy_host, proxy_port, dns_server)?),
                server_name,
                authority,
                port,
            ),
        };
        let authority = core::str::from_utf8(&authority).map_err(|_| WsError::InvalidHandshake)?;
        let origin_port = if r.secure { 443 } else { 80 };
        let split_authority = |a: &str| -> Result<u16, WsError> {
            let (name, port) = match a.split_once(':') {
                Some((name, port)) => (name, port.parse().map_err(|_| WsError::InvalidHandshake)?),
                None => (a, origin_port),
            };
            if !name.eq_ignore_ascii_case(&host) {
                return Err(WsError::InvalidHandshake);
            }
            Ok(port)
        };
        let (scheme, rest) = r.url.split_once("://").ok_or(WsError::InvalidHandshake)?;
        let (url_authority, resource) =
            rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        let path_matches = if resource.is_empty() || resource.starts_with('?') {
            r.path.strip_prefix('/') == Some(resource)
        } else {
            r.path == resource
        };
        if !scheme.eq_ignore_ascii_case(if r.secure { "wss" } else { "ws" })
            || !path_matches
            || !host.eq_ignore_ascii_case(&r.host)
            || split_authority(url_authority)? != port
            || split_authority(authority)? != port
            || port == 0
            || port != r.port
            || r.limits.handshake_timeout_ms == 0
        {
            return Err(WsError::InvalidHandshake);
        }
        let mut nonce = [0; 16];
        entropy.fill(&mut nonce).map_err(|_| WsError::Entropy)?;
        let key = ws::encode_client_key(nonce);
        let protocols: Vec<_> = r.protocols.iter().map(String::as_str).collect();
        let mut headers = Vec::new();
        for h in r.headers.iter().chain(&r.credentials) {
            headers.push((
                core::str::from_utf8(&h.name).map_err(|_| WsError::InvalidHandshake)?,
                core::str::from_utf8(&h.value).map_err(|_| WsError::InvalidHandshake)?,
            ));
        }
        let upgrade = ws::build_upgrade_request(
            &r.path,
            authority,
            r.origin.as_deref(),
            &key,
            &protocols,
            &headers,
        )?;
        let parser = ws::Session::new(&key, &protocols, r.limits.max_message_bytes)?;
        let tls = if r.secure {
            let (time, runtime) = tls_context.ok_or(WsError::Tls)?;
            Some(
                Client::new(
                    aluminos_tls::Config {
                        trusted_roots: work.roots,
                        server_name: host,
                        time,
                    },
                    runtime,
                )
                .map_err(|_| WsError::Tls)?,
            )
        } else {
            None
        };
        let transport = origin
            .start(network, now, true)
            .map_err(|_| WsError::Transport)?;
        Ok(Self {
            setup: ConnectionSetup {
                transport,
                needs_decision: true,
                proxy_peer: proxy,
                tunnel: None,
                endpoint: None,
                alternate_addresses: VecDeque::new(),
                setup_progress_ms: now,
            },
            tls,
            entropy,
            parser,
            wire: Ciphertext::new(),
            frames: VecDeque::from([upgrade]),
            offset: 0,
            retained: 0,
            limits: r.limits,
            deadline: Some(now.saturating_add(r.limits.handshake_timeout_ms.into())),
            open: false,
            closing: false,
            peer_close: None,
            fin: false,
            output: VecDeque::new(),
            done: false,
        })
    }

    fn mask(&self) -> Result<[u8; 4], WsError> {
        for _ in 0..4 {
            let mut key = [0; 4];
            self.entropy.fill(&mut key).map_err(|_| WsError::Entropy)?;
            if key != [0; 4] {
                return Ok(key);
            }
        }
        Err(WsError::Entropy)
    }

    fn enqueue(&mut self, frame: Vec<u8>) -> Result<(), WsError> {
        if frame.len() > self.limits.max_outbound_bytes.saturating_sub(self.retained) {
            return Err(WsError::Limit);
        }
        self.frames.try_reserve(1).map_err(|_| WsError::Limit)?;
        self.retained += frame.len();
        self.frames.push_back(frame);
        Ok(())
    }

    pub(crate) fn command(&mut self, command: WsCommand, now: u64) -> Result<(), WsError> {
        if self.done || !self.open || self.closing {
            return Err(WsError::Closed);
        }
        match command {
            WsCommand::Send { is_text, data } => {
                let overhead = if data.len() < 126 {
                    6
                } else if data.len() <= 65535 {
                    8
                } else {
                    14
                };
                if data.len() > self.limits.max_message_bytes
                    || data.len().saturating_add(overhead)
                        > self.limits.max_outbound_bytes.saturating_sub(self.retained)
                {
                    return Err(WsError::Limit);
                }
                self.enqueue(ws::encode_client_frame(
                    if is_text {
                        Opcode::Text
                    } else {
                        Opcode::Binary
                    },
                    &data,
                    self.mask()?,
                    true,
                )?)
            }
            WsCommand::Close { code, reason } => {
                let frame = ws::encode_close(code, &reason, self.mask()?)?;
                self.frames.try_reserve(1).map_err(|_| WsError::Limit)?;
                self.frames.push_back(frame);
                self.start_closing(now);
                Ok(())
            }
        }
    }

    // RFC 6455 permits replacing an unsent Pong with the latest Ping payload.
    // Reserve one Pong and one Close independently of application send credit.
    fn queue_pong(&mut self, data: &[u8]) -> Result<(), WsError> {
        let frame = ws::encode_pong(data, self.mask()?)?;
        let index = usize::from(self.offset != 0);
        if self.frames.get(index).is_some_and(|f| f[0] == 0x8a) {
            self.frames[index] = frame;
        } else {
            self.frames.try_reserve(1).map_err(|_| WsError::Limit)?;
            self.frames.insert(index, frame);
        }
        Ok(())
    }

    fn start_closing(&mut self, now: u64) {
        self.closing = true;
        self.deadline = Some(now.saturating_add(self.limits.handshake_timeout_ms.into()));
    }

    pub(crate) fn decide(&mut self, network: &mut Network, allowed: bool) -> Result<(), WsError> {
        if !matches!(self.setup.transport, Transport::AwaitingDecision) {
            return Err(WsError::InvalidHandshake);
        }
        if allowed {
            self.setup.needs_decision = false;
            self.setup.transport = Transport::Approved;
        } else {
            self.fail(network, WsError::DestinationDenied);
        }
        Ok(())
    }

    fn release(&mut self, network: &mut Network) {
        match core::mem::replace(&mut self.setup.transport, Transport::Unbound) {
            Transport::Connected(c) => {
                let _ = network.release(c);
            }
            Transport::Resolving { query, .. } => {
                let _ = network.cancel_resolve(query);
            }
            _ => {}
        }
        self.tls = None;
        self.frames.clear();
        self.wire = Ciphertext::new();
        self.done = true;
    }

    pub(crate) fn fail(&mut self, network: &mut Network, error: WsError) {
        if self.done {
            return;
        }
        self.release(network);
        self.emit(WsEvent::Error(error));
        self.emit(WsEvent::Closed {
            code: 1006,
            reason: String::new(),
            clean: false,
        });
    }

    fn emit(&mut self, event: WsEvent) {
        self.output.push_back(WsOutput::Event(event));
    }

    fn feed(&mut self, mut input: &[u8], now: u64) -> Result<(), WsError> {
        while let Some(event) = self.parser.next(&mut input)? {
            match event {
                SessionEvent::Upgraded { protocol } => {
                    self.open = true;
                    self.deadline = None;
                    self.emit(WsEvent::Connected {
                        protocol,
                        extensions: String::new(),
                    });
                }
                SessionEvent::Frame(ws::Event::Text(s)) => self.emit(WsEvent::Message {
                    is_text: true,
                    data: s.into_bytes(),
                }),
                SessionEvent::Frame(ws::Event::Binary(data)) => self.emit(WsEvent::Message {
                    is_text: false,
                    data,
                }),
                SessionEvent::Frame(ws::Event::Ping(data)) => self.queue_pong(&data)?,
                SessionEvent::Frame(ws::Event::Pong(_)) => {}
                SessionEvent::Frame(ws::Event::Close { code, reason }) => {
                    if !self.closing {
                        let reply = match code {
                            Some(c) => ws::encode_close(c, &reason, self.mask()?)?,
                            None => {
                                ws::encode_client_frame(Opcode::Close, &[], self.mask()?, true)?
                            }
                        };
                        // Finish any partially written frame before the close response.
                        self.frames.truncate(usize::from(self.offset != 0));
                        self.frames.push_back(reply);
                        self.start_closing(now);
                    }
                    self.peer_close = Some((code.unwrap_or(1005), reason));
                    break;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn poll(&mut self, network: &mut Network, now: u64) {
        if self.done {
            return;
        }
        let result = if self.deadline.is_some_and(|d| now >= d) {
            Err(WsError::Timeout)
        } else if self.output.is_empty() {
            self.step(network, now)
        } else {
            Ok(())
        };
        if let Err(e) = result {
            self.fail(network, e);
        }
    }

    pub(crate) fn wake(&self, network: &Network, now: u64) -> Option<u64> {
        if self.done {
            return None;
        }
        if self.output.is_empty() {
            match self.setup.transport {
                Transport::FixedDestination(_) | Transport::Approved => return Some(now),
                Transport::Connected(c) => {
                    let writable = self
                        .wire
                        .chunks
                        .front()
                        .map(Vec::len)
                        .or_else(|| {
                            self.setup
                                .tunnel
                                .as_ref()
                                .filter(|t| !t.sent)
                                .map(|t| t.request.len())
                        })
                        .or_else(|| {
                            (!self.frames.is_empty()
                                && self.setup.tunnel.as_ref().is_none_or(|t| t.established)
                                && self
                                    .tls
                                    .as_ref()
                                    .is_none_or(|t| t.state() == TlsState::Connected))
                            .then_some(1)
                        });
                    if matches!(network.state(c), Ok(TcpState::Failed | TcpState::Closed))
                        || network.read_ready(c).unwrap_or(true)
                            && !self.fin
                            && self.wire.chunks.is_empty()
                        || writable.is_some_and(|n| network.write_ready(c, n).unwrap_or(true))
                        || self.peer_close.is_some()
                            && self.frames.is_empty()
                            && self.wire.chunks.is_empty()
                            && !self.fin
                    {
                        return Some(now);
                    }
                }
                _ => {}
            }
        }
        self.deadline
    }

    fn step(&mut self, network: &mut Network, now: u64) -> Result<(), WsError> {
        let c = match self
            .setup
            .advance(network, now)
            .map_err(|_| WsError::Transport)?
        {
            SetupProgress::Pending => return Ok(()),
            SetupProgress::Decision(a) => {
                self.output.push_back(WsOutput::Destination(a));
                return Ok(());
            }
            SetupProgress::Connected(c) => c,
        };
        let state = network.state(c).map_err(|_| WsError::Transport)?;
        if state == TcpState::Connecting {
            return Ok(());
        }
        if self.fin {
            if state == TcpState::Failed {
                return Err(WsError::Transport);
            }
            if state == TcpState::Closed {
                let (code, reason) = self.peer_close.take().ok_or(WsError::InvalidFrame)?;
                self.release(network);
                self.emit(WsEvent::Closed {
                    code,
                    reason,
                    clean: true,
                });
            }
            return Ok(());
        }
        if let Some(t) = &mut self.setup.tunnel
            && !t.advance(network, c).map_err(|_| WsError::Transport)?
        {
            return Ok(());
        }
        self.wire
            .send_one(network, c)
            .map_err(|_| WsError::Transport)?;
        if !self.wire.chunks.is_empty() {
            return Ok(());
        }
        if self.peer_close.is_none() {
            let credit = self
                .tls
                .as_ref()
                .map_or(aluminos_network::BUFFER_BYTES, Client::input_capacity);
            let bytes = match network
                .receive_up_to(c, credit)
                .map_err(|_| WsError::Transport)?
            {
                Received::Bytes(b) => b,
                Received::Pending => Vec::new(),
                Received::End => return Err(WsError::Closed),
            };
            let bytes = if let Some(tls) = &mut self.tls {
                let progress = tls
                    .advance(EncryptedInput(bytes))
                    .map_err(|_| WsError::Tls)?;
                self.wire
                    .append(progress.encrypted.0)
                    .map_err(|_| WsError::Limit)?;
                if progress.state == TlsState::Handshaking {
                    return Ok(());
                }
                if progress.state != TlsState::Connected && progress.plaintext.0.is_empty() {
                    return Err(WsError::Tls);
                }
                progress.plaintext.0
            } else {
                bytes
            };
            if !bytes.is_empty() {
                if !self.open && !self.frames.is_empty() {
                    return Err(WsError::InvalidHandshake);
                }
                self.feed(&bytes, now)?;
            }
        }
        if let Some(frame) = self.frames.front() {
            let data = &frame[self.offset..];
            let sent = if let Some(tls) = &mut self.tls {
                let n = data.len().min(aluminos_tls::MAX_PLAINTEXT);
                let out = tls
                    .write(Plaintext(data[..n].to_vec()))
                    .map_err(|_| WsError::Tls)?;
                self.wire.append(out.0).map_err(|_| WsError::Limit)?;
                n
            } else {
                network
                    .write_some(c, data)
                    .map_err(|_| WsError::Transport)?
            };
            self.offset += sent;
            if self.offset == frame.len() {
                if self.open && frame[0] & 8 == 0 {
                    self.retained -= frame.len();
                }
                self.frames.pop_front();
                self.offset = 0;
            }
        } else if self.peer_close.is_some() && self.wire.chunks.is_empty() {
            if let Some(mut tls) = self.tls.take() {
                self.wire
                    .append(tls.close().map_err(|_| WsError::Tls)?.0)
                    .map_err(|_| WsError::Limit)?;
            } else {
                network.close(c).map_err(|_| WsError::Transport)?;
                self.fin = true;
            }
        }
        Ok(())
    }
}
