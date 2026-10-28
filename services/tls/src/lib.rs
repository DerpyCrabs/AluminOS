#![no_std]
#![forbid(unsafe_code)]
//! Owned-buffer TLS 1.3 client. Transport, trusted roots, time and secure entropy
//! belong to the caller. See ADR0050 for the finite cryptographic scope.
extern crate alloc;
mod crypto;
use alloc::{string::String, sync::Arc, vec, vec::Vec};
use core::time::Duration;
pub use crypto::{Entropy, EntropyError, Runtime};
use rustls::{
    client::UnbufferedClientConnection,
    pki_types::{CertificateDer, ServerName, UnixTime},
    unbuffered::ConnectionState,
};

pub const MAX_INPUT: usize = 65536;
pub const MAX_PLAINTEXT: usize = 16384;
const MAX_OUTPUT: usize = 131072;
const MAX_STEPS: usize = 512;
/// Every root is a DER-encoded certificate from a caller-authenticated trust store.
/// TimeSource must return actual current Unix seconds. No system clock or
/// trust-store authority is invented here.
pub struct Config {
    pub trusted_roots: Vec<Vec<u8>>,
    pub server_name: String,
    pub time: &'static dyn TimeSource,
}
#[derive(Debug, PartialEq, Eq)]
pub struct EncryptedInput(pub Vec<u8>);
#[derive(Debug, PartialEq, Eq)]
pub struct EncryptedOutput(pub Vec<u8>);
#[derive(Debug, PartialEq, Eq)]
pub struct Plaintext(pub Vec<u8>);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Handshaking,
    Connected,
    Closing,
    PeerClosed,
    Closed,
    Failed,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    InvalidConfig,
    InvalidName,
    Capacity,
    NotConnected,
    Closed,
    Unsupported,
    Tls(rustls::Error),
    Internal,
}
/// A terminal TLS read error plus plaintext authenticated earlier in the same
/// call. The failed record contributes no bytes. This is not clean TLS EOF;
/// callers may use the prefix only under their own exact application framing.
#[derive(Debug)]
pub struct ReadError {
    pub error: Error,
    pub plaintext: Plaintext,
}
#[derive(Debug)]
pub struct WriteError {
    pub error: Error,
    pub plaintext: Plaintext,
}
#[derive(Debug)]
pub struct Progress {
    pub encrypted: EncryptedOutput,
    pub plaintext: Plaintext,
    pub state: State,
}
/// Caller-authenticated wall clock, sampled during certificate verification.
/// Return None when unavailable/untrustworthy. A monotonic counter alone is not
/// Unix time. Implementations must be synchronized and report actual current time.
pub trait TimeSource: core::fmt::Debug + Send + Sync {
    fn unix_time(&self) -> Option<u64>;
}
#[derive(Debug)]
struct Time(&'static dyn TimeSource);
impl rustls::time_provider::TimeProvider for Time {
    fn current_time(&self) -> Option<UnixTime> {
        self.0
            .unix_time()
            .map(|t| UnixTime::since_unix_epoch(Duration::from_secs(t)))
    }
}
pub struct Client {
    connection: UnbufferedClientConnection,
    config: Arc<rustls::ClientConfig>,
    name: ServerName<'static>,
    incoming: Vec<u8>,
    state: State,
}
impl Client {
    pub fn new(config: Config, runtime: &'static Runtime) -> Result<Self, Error> {
        if config.trusted_roots.is_empty()
            || config.trusted_roots.len() > 64
            || config.trusted_roots.iter().any(|r| r.len() > MAX_INPUT)
        {
            return Err(Error::InvalidConfig);
        }
        // Deliberately DNS only: a numeric TCP endpoint is not the TLS identity.
        let name = rustls::pki_types::DnsName::try_from(config.server_name)
            .map_err(|_| Error::InvalidName)?;
        let mut roots = rustls::RootCertStore::empty();
        for root in config.trusted_roots {
            roots.add(CertificateDer::from(root)).map_err(Error::Tls)?;
        }
        let mut config = rustls::ClientConfig::builder_with_details(
            Arc::new(runtime.provider()),
            Arc::new(Time(config.time)),
        )
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(Error::Tls)?
        .with_root_certificates(roots)
        .with_no_client_auth();
        config.resumption = rustls::client::Resumption::disabled();
        config.enable_early_data = false;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let config = Arc::new(config);
        let name = ServerName::DnsName(name);
        let connection =
            UnbufferedClientConnection::new(config.clone(), name.clone())
                .map_err(Error::Tls)?;
        Ok(Self {
            connection,
            config,
            name,
            incoming: Vec::new(),
            state: State::Handshaking,
        })
    }
    pub fn state(&self) -> State {
        self.state
    }
    /// A distinct handshake for a distinct owned transport, with the same
    /// authenticated name, roots, clock and entropy provider. Never revives this
    /// connection or carries plaintext/record state across a failure. Resumption
    /// and early data remain disabled; certificate/time checks run again.
    pub fn fresh_connection(&self) -> Result<Self, Error> {
        Ok(Self {
            connection: UnbufferedClientConnection::new(self.config.clone(), self.name.clone())
                .map_err(Error::Tls)?,
            config: self.config.clone(),
            name: self.name.clone(),
            incoming: Vec::new(),
            state: State::Handshaking,
        })
    }
    /// Consumes ciphertext (including partial records). On failure the connection
    /// is terminal. Success returns ciphertext to send in order and authenticated
    /// plaintext. Empty input drains initial ClientHello / pending work.
    pub fn advance(&mut self, input: EncryptedInput) -> Result<Progress, Error> {
        self.advance_preserving(input).map_err(|failure| failure.error)
    }
    /// Like advance, but preserves any already-authenticated plaintext when a
    /// later record in the same batch fails. Every error still terminates TLS;
    /// no failed-record bytes, retry or authentication bypass is exposed. The
    /// prefix is returned once and cannot be read again from this connection.
    pub fn advance_preserving(&mut self, input: EncryptedInput) -> Result<Progress, ReadError> {
        let reject = |error| ReadError { error, plaintext: Plaintext(Vec::new()) };
        if matches!(self.state, State::Failed | State::Closed) {
            return Err(reject(Error::Closed));
        }
        if self.incoming.len().saturating_add(input.0.len()) > MAX_INPUT {
            self.state = State::Failed;
            self.incoming.clear();
            return Err(reject(Error::Capacity));
        }
        self.incoming.extend(input.0);
        self.run_preserving(None, false)
    }
    /// Encrypts all bytes or returns their ownership. Caller must retain returned
    /// ciphertext through TCP backpressure; success does not mean peer delivery.
    pub fn write(&mut self, plaintext: Plaintext) -> Result<EncryptedOutput, WriteError> {
        let error = if self.state != State::Connected {
            Some(Error::NotConnected)
        } else if plaintext.0.len() > MAX_PLAINTEXT {
            Some(Error::Capacity)
        } else {
            None
        };
        if let Some(error) = error {
            return Err(WriteError { error, plaintext });
        }
        match self.run(Some(&plaintext.0), false) {
            Ok(progress) => Ok(progress.encrypted),
            Err(error) => Err(WriteError { error, plaintext }),
        }
    }
    /// Emits authenticated close_notify. No more application writes are allowed.
    pub fn close(&mut self) -> Result<EncryptedOutput, Error> {
        if !matches!(self.state, State::Connected | State::PeerClosed) {
            return Err(Error::NotConnected);
        }
        self.run(None, true).map(|p| p.encrypted)
    }
    /// Transport EOF without close_notify is a truncation failure, never clean EOF.
    pub fn transport_eof(&mut self) -> Result<(), Error> {
        if matches!(self.state, State::PeerClosed | State::Closed) {
            Ok(())
        } else {
            self.state = State::Failed;
            Err(Error::Closed)
        }
    }
    fn run(&mut self, plaintext: Option<&[u8]>, close: bool) -> Result<Progress, Error> {
        self.run_preserving(plaintext, close).map_err(|failure| failure.error)
    }
    fn run_preserving(&mut self, plaintext: Option<&[u8]>, close: bool) -> Result<Progress, ReadError> {
        let result = self.drive(plaintext, close);
        if result.is_err() {
            self.state = State::Failed;
            self.incoming.clear();
        }
        result
    }
    fn drive(&mut self, plaintext: Option<&[u8]>, close: bool) -> Result<Progress, ReadError> {
        let mut output = Vec::new();
        let mut received = Vec::new();
        let mut scratch = vec![0; MAX_INPUT];
        let result = (|| -> Result<(), Error> {
        for _ in 0..MAX_STEPS {
            // Rustls can retain offsets into incoming for a handshake message
            // fragmented across complete TLS records, even at WriteTraffic.
            // Every call, including write/close, must preserve that same buffer
            // and apply only Rustls's discard count. advance drains all available
            // plaintext before returning; write/close append no new input, so
            // revisiting its incomplete tail cannot reveal new plaintext.
            let status = self.connection.process_tls_records(&mut self.incoming);
            let mut discard = status.discard;
            let mut stop = false;
            match status.state.map_err(Error::Tls)? {
                ConnectionState::EncodeTlsData(mut encode) => {
                    let n = encode.encode(&mut scratch).map_err(|_| Error::Capacity)?;
                    output.extend_from_slice(&scratch[..n]);
                }
                ConnectionState::TransmitTlsData(transmit) => {
                    transmit.done();
                }
                ConnectionState::ReadTraffic(mut traffic) => {
                    while let Some(record) = traffic.next_record() {
                        let record = record.map_err(Error::Tls)?;
                        discard += record.discard;
                        if received.len().saturating_add(record.payload.len()) > MAX_INPUT {
                            return Err(Error::Capacity);
                        }
                        received.extend_from_slice(record.payload);
                    }
                }
                ConnectionState::WriteTraffic(mut traffic) => {
                    if close {
                        let n = traffic
                            .queue_close_notify(&mut scratch)
                            .map_err(|_| Error::Internal)?;
                        output.extend_from_slice(&scratch[..n]);
                        self.state = if self.state == State::PeerClosed {
                            State::Closed
                        } else {
                            State::Closing
                        };
                    } else if !matches!(self.state, State::PeerClosed | State::Closing) {
                        self.state = State::Connected;
                        if let Some(bytes) = plaintext {
                            let n = traffic
                                .encrypt(bytes, &mut scratch)
                                .map_err(|_| Error::Internal)?;
                            output.extend_from_slice(&scratch[..n]);
                        }
                    }
                    stop = true;
                }
                ConnectionState::BlockedHandshake => {
                    stop = true;
                }
                ConnectionState::PeerClosed => {
                    self.state = if self.state == State::Closing {
                        State::Closed
                    } else {
                        State::PeerClosed
                    };
                }
                ConnectionState::Closed => {
                    self.state = State::Closed;
                    stop = true;
                }
                _ => return Err(Error::Unsupported),
            }
            if discard != 0 {
                self.incoming.drain(..discard);
            }
            if output.len() > MAX_OUTPUT || received.len() > MAX_INPUT {
                return Err(Error::Capacity);
            }
            if stop {
                return Ok(());
            }
        }
        Err(Error::Capacity)
        })();
        match result {
            Ok(()) => Ok(Progress {
                encrypted: EncryptedOutput(output), plaintext: Plaintext(received), state: self.state,
            }),
            Err(error) => Err(ReadError { error, plaintext: Plaintext(received) }),
        }
    }
}
