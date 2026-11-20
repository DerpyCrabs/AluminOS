//! One native TLS 1.3 / HTTP 1.1 exchange; launch authority stays with the caller.
use alloc::{collections::VecDeque, vec::Vec};

pub const REQUEST: &[u8] = b"GET /aluminos HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n";
const PREFIX: &[u8] = b"AluminOS HTTPS nonce=";
const BODY_LEN: usize = PREFIX.len() + 32 + 1;
const HEADER_LIMIT: usize = 8192;
const CHUNK: usize = 4096;
const QUEUE_LIMIT: usize = 262144;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Http, Capacity, Network, Tls, Clock, Firmware, Timeout, Serial }

/// Bounded incremental parser for authenticated plaintext only. No chunked,
/// informational, folded, duplicate-length, or close-delimited response support.
pub struct Response {
    header: [u8; HEADER_LIMIT],
    header_len: usize,
    headers_done: bool,
    expected: [u8; BODY_LEN],
    body_len: usize,
    failed: bool,
}
impl Response {
    pub fn new(nonce: &str) -> Result<Self, Error> {
        if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(Error::Http);
        }
        let mut expected = [0; BODY_LEN];
        expected[..PREFIX.len()].copy_from_slice(PREFIX);
        expected[PREFIX.len()..BODY_LEN - 1].copy_from_slice(nonce.as_bytes());
        expected[BODY_LEN - 1] = b'\n';
        Ok(Self { header: [0; HEADER_LIMIT], header_len: 0, headers_done: false,
            expected, body_len: 0, failed: false })
    }
    pub fn complete(&self) -> bool { !self.failed && self.headers_done && self.body_len == BODY_LEN }
    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if self.failed { return Err(Error::Http); }
        let result = self.consume(bytes);
        if result.is_err() { self.failed = true; }
        result
    }
    fn consume(&mut self, bytes: &[u8]) -> Result<(), Error> {
        for &byte in bytes {
            if !self.headers_done {
                if self.header_len == HEADER_LIMIT { return Err(Error::Capacity); }
                self.header[self.header_len] = byte;
                self.header_len += 1;
                if self.header[..self.header_len].ends_with(b"\r\n\r\n") {
                    self.validate_headers()?;
                    self.headers_done = true;
                }
            } else {
                if self.expected.get(self.body_len) != Some(&byte) { return Err(Error::Http); }
                self.body_len += 1;
            }
        }
        Ok(())
    }
    fn validate_headers(&self) -> Result<(), Error> {
        let text = core::str::from_utf8(&self.header[..self.header_len - 4]).map_err(|_| Error::Http)?;
        let mut lines = text.split("\r\n");
        let status = lines.next().ok_or(Error::Http)?;
        if !status.starts_with("HTTP/1.1 200 ") || !status.bytes().all(|b| (32..=126).contains(&b)) {
            return Err(Error::Http);
        }
        let mut length = None;
        for line in lines {
            let (name, value) = line.split_once(':').ok_or(Error::Http)?;
            if name.is_empty() || !name.bytes().all(token) || !value.bytes().all(|b| b == b'\t' || (32..=126).contains(&b)) {
                return Err(Error::Http);
            }
            if name.eq_ignore_ascii_case("transfer-encoding") { return Err(Error::Http); }
            if name.eq_ignore_ascii_case("content-length") {
                if length.is_some() { return Err(Error::Http); }
                let value = value.trim_matches([' ', '\t']);
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) { return Err(Error::Http); }
                length = Some(value.parse::<usize>().map_err(|_| Error::Http)?);
            }
        }
        if length != Some(BODY_LEN) { return Err(Error::Http); }
        Ok(())
    }
}
fn token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// Own ciphertext until TCP accepts it. A retry moves the identical allocation
/// back to the head; TLS encryption is never invoked by this queue.
pub struct Ciphertext { chunks: VecDeque<Vec<u8>>, bytes: usize }
pub enum SendFailure<E> { Blocked(Vec<u8>), Fatal(E) }
impl Ciphertext {
    pub fn new() -> Self { Self { chunks: VecDeque::new(), bytes: 0 } }
    pub fn is_empty(&self) -> bool { self.chunks.is_empty() }
    pub fn append(&mut self, bytes: Vec<u8>) -> Result<(), Error> {
        if bytes.len() > QUEUE_LIMIT - self.bytes { return Err(Error::Capacity); }
        for part in bytes.chunks(CHUNK) { self.chunks.push_back(part.to_vec()); }
        self.bytes += bytes.len();
        Ok(())
    }
    pub fn send_one<E>(&mut self, send: impl FnOnce(Vec<u8>) -> Result<(), SendFailure<E>>) -> Result<(), E> {
        let Some(chunk) = self.chunks.pop_front() else { return Ok(()); };
        let len = chunk.len();
        match send(chunk) {
            Ok(()) => { self.bytes -= len; Ok(()) }
            Err(SendFailure::Blocked(chunk)) => { self.chunks.push_front(chunk); Ok(()) }
            Err(SendFailure::Fatal(error)) => { self.bytes -= len; Err(error) }
        }
    }
}

#[cfg(all(not(test), feature = "test-network"))]
mod native {
    use super::*;
    use alloc::{string::String, vec};
    use aluminos_acpi::host::{Host, InterruptState};
    use aluminos_network::{Network, Received, State as TcpState};
    use aluminos_tls::{Client, EncryptedInput, Plaintext, State as TlsState, TimeSource};
    use core::sync::atomic::{AtomicU64, Ordering};
    use crate::{acpi_host::BootstrapHost, boot_https, net_device::NativeNet};

    struct Mask<'a> { host: &'a BootstrapHost, token: Option<InterruptState> }
    impl<'a> Mask<'a> {
        fn new(host: &'a BootstrapHost) -> Self { Self { host, token: Some(host.disable_interrupts()) } }
    }
    impl Drop for Mask<'_> {
        fn drop(&mut self) { self.host.restore_interrupts(self.token.take().expect("owned mask")); }
    }
    #[derive(Debug)]
    struct Clock(AtomicU64);
    static CLOCK: Clock = Clock(AtomicU64::new(0));
    impl TimeSource for Clock {
        fn unix_time(&self) -> Option<u64> {
            match self.0.load(Ordering::Acquire) { 0 => None, seconds => Some(seconds) }
        }
    }
    #[derive(Debug)]
    struct Entropy;
    impl aluminos_tls::Entropy for Entropy {
        fn fill(&self, bytes: &mut [u8]) -> Result<(), aluminos_tls::EntropyError> {
            crate::arch::entropy::fill(bytes).map_err(|_| aluminos_tls::EntropyError)
        }
    }
    static ENTROPY: Entropy = Entropy;
    static RUNTIME: aluminos_tls::Runtime = aluminos_tls::Runtime::new(&ENTROPY);

    struct Session {
        network: Network, connection: aluminos_network::Connection, tls: Client,
        pending: Ciphertext, response: Response, requested: bool,
    }
    // In particular, drops on timeout, dispatch failure and success must not run
    // the bootstrap allocator with interrupts enabled. No Host Send/Sync shim.
    struct Owned<'a> { host: &'a BootstrapHost, session: Option<Session> }
    impl Drop for Owned<'_> {
        fn drop(&mut self) {
            let _mask = Mask::new(self.host);
            drop(self.session.take());
            CLOCK.0.store(0, Ordering::Release);
        }
    }
    fn update_time(time: Option<(u64, u32)>) -> Result<(), Error> {
        CLOCK.0.store(0, Ordering::Release);
        let (seconds, _) = time.ok_or(Error::Clock)?;
        CLOCK.0.store(seconds, Ordering::Release);
        Ok(())
    }

    fn network_error(serial: &mut impl core::fmt::Write, stage: &str, error: aluminos_network::Error) -> Error {
        let _ = writeln!(serial, "AluminOS: NET stage={stage} error={error:?}");
        Error::Network
    }

    trait ObservedDevice: aluminos_net::NetworkDevice {
        fn diagnostic(&self) -> [u64; 3];
    }
    impl ObservedDevice for NativeNet {
        fn diagnostic(&self) -> [u64; 3] { NativeNet::diagnostic(self) }
    }
    impl ObservedDevice for crate::net_device::FixedNet {
        fn diagnostic(&self) -> [u64; 3] { crate::net_device::FixedNet::diagnostic(self) }
    }
    #[cfg(feature="test-smp-foreign")]
    pub(crate) fn run_fixed(
        host: &BootstrapHost, device: &mut crate::net_device::FixedNet, boot: &boot_https::Config,
        route: aluminos_network::Config, endpoint: aluminos_network::Endpoint,
        wall_time: impl Fn(u64, u64) -> Option<(u64, u32)>, serial: &mut impl core::fmt::Write,
    ) -> Result<(), Error> {
        run_device(host, device, boot, route, endpoint, wall_time, serial, false)
    }
    /// Sole boot-thread caller. Routing, endpoint, entropy-derived route seed,
    /// trusted modules and qualified wall-clock anchor are caller authorities.
    pub fn run(
        host: &BootstrapHost, device: &mut NativeNet, boot: &boot_https::Config,
        route: aluminos_network::Config, endpoint: aluminos_network::Endpoint,
        wall_time: impl Fn(u64, u64) -> Option<(u64, u32)>, serial: &mut impl core::fmt::Write,
    ) -> Result<(), Error> {
        run_device(host, device, boot, route, endpoint, wall_time, serial, true)
    }
    // The focused SMP path is the only caller that omits primary Host dispatch;
    // CPU0 services it concurrently. This is not a recoverable TLS panic scope.
    fn run_device(
        host: &BootstrapHost, device: &mut impl ObservedDevice, boot: &boot_https::Config,
        route: aluminos_network::Config, endpoint: aluminos_network::Endpoint,
        wall_time: impl Fn(u64, u64) -> Option<(u64, u32)>, serial: &mut impl core::fmt::Write,
        primary: bool,
    ) -> Result<(), Error> {
        let start = host.now_ns();
        let stamp = boot.unix_seconds(0).map_err(|_| Error::Clock)?;
        // Owned is constructed first so every failure also invalidates the clock.
        let mut owned = Owned { host, session: None };
        {
            let _mask = Mask::new(host);
            update_time(wall_time(stamp, start))?;
            let mut network = Network::new(route, device, start / 1_000_000).map_err(|e| network_error(serial, "new", e))?;
            crate::remote_control::attach(&mut network);
            let connection = network.connect(endpoint, start / 1_000_000).map_err(|e| network_error(serial, "connect", e))?;
            let tls = Client::new(aluminos_tls::Config {
                trusted_roots: vec![boot.root_der().to_vec()], server_name: String::from("aluminos.test"), time: &CLOCK,
            }, &RUNTIME).map_err(|_| Error::Tls)?;
            owned.session = Some(Session { network, connection, tls, pending: Ciphertext::new(),
                response: Response::new(boot.nonce())?, requested: false });
        }
        writeln!(serial, "AluminOS: NET guest connecting").map_err(|_| Error::Serial)?;
        let mut connected = false;
        // The poll cap also bounds failure when the monotonic clock stops.
        for _ in 0..1_200_000 {
            let now = host.now_ns();
            if now.checked_sub(start).ok_or(Error::Clock)? >= 60_000_000_000 { return Err(Error::Timeout); }
            let complete;
            let requested;
            {
                let _mask = Mask::new(host);
                let s = owned.session.as_mut().expect("live session");
                s.network.poll(device, now / 1_000_000).map_err(|e| {
                    let _ = writeln!(serial, "AluminOS: NET driver diagnostic={:?}", device.diagnostic());
                    network_error(serial, "poll", e)
                })?;
                s.pending.send_one(|bytes| s.network.write(s.connection, bytes).map_err(|e| {
                    if e.error == aluminos_network::Error::WouldBlock { SendFailure::Blocked(e.bytes) }
                    else { SendFailure::Fatal(network_error(serial, "write", e.error)) }
                }))?;
                let tcp = s.network.state(s.connection).map_err(|e| network_error(serial, "state", e))?;
                if matches!(tcp, TcpState::Failed | TcpState::Closed) {
                    let _ = writeln!(serial, "AluminOS: NET stage=state state={tcp:?} elapsed-ns={}", now - start);
                    return Err(Error::Network);
                }
                if tcp != TcpState::Connecting && s.pending.is_empty() {
                    let bytes = match s.network.receive(s.connection).map_err(|e| network_error(serial, "receive", e))? {
                        Received::Bytes(bytes) => bytes,
                        Received::Pending => Vec::new(),
                        Received::End => { s.tls.transport_eof().map_err(|_| Error::Tls)?; return Err(Error::Http); }
                    };
                    // Sample the qualified time immediately before rustls can
                    // authenticate a certificate, never from a raw host counter.
                    update_time(wall_time(stamp, now))?;
                    let progress = s.tls.advance(EncryptedInput(bytes)).map_err(|e| {
                        let _ = writeln!(serial, "AluminOS: NET stage=tls-advance error={e:?}");
                        Error::Tls
                    })?;
                    s.pending.append(progress.encrypted.0)?;
                    if !progress.plaintext.0.is_empty() && !s.requested { return Err(Error::Http); }
                    s.response.feed(&progress.plaintext.0)?;
                    if progress.state == TlsState::Connected && !s.requested {
                        let encrypted = s.tls.write(Plaintext(REQUEST.to_vec())).map_err(|_| Error::Tls)?;
                        s.pending.append(encrypted.0)?;
                        s.requested = true;
                    }
                    if matches!(progress.state, TlsState::PeerClosed | TlsState::Closed | TlsState::Failed) && !s.response.complete() {
                        return Err(Error::Http);
                    }
                }
                complete = s.requested && s.response.complete();
                requested = s.requested;
            }
            if requested && !connected {
                writeln!(serial, "AluminOS: NET guest authenticated request queued").map_err(|_| Error::Serial)?;
                connected = true;
            }
            if complete {
                drop(owned);
                writeln!(serial, "AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce={}", boot.nonce())
                    .map_err(|_| Error::Serial)?;
                return Ok(());
            }
            if primary { host.dispatch().map_err(|_| Error::Firmware)?; }
            host.stall_us(50);
        }
        Err(Error::Timeout)
    }
}
#[cfg(all(not(test), feature = "test-network"))]
pub use native::run;

#[cfg(all(not(test), feature="test-smp-foreign"))]
pub(crate) use native::run_fixed;
