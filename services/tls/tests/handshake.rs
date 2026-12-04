use aluminos_tls::{
    Client, Config, EncryptedInput, Entropy, EntropyError, Plaintext, Runtime, State, TimeSource,
};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{
    io::{Cursor, Read, Write},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug)]
struct OsEntropy;
impl Entropy for OsEntropy {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        getrandom::getrandom(bytes).map_err(|_| EntropyError)
    }
}
static ENTROPY: OsEntropy = OsEntropy;
static RUNTIME: Runtime = Runtime::new(&ENTROPY);

fn fixture() -> (Vec<u8>, rustls::ServerConnection) {
    fixture_with_bad_signature(false)
}
fn fixture_with_bad_signature(bad_signature: bool) -> (Vec<u8>, rustls::ServerConnection) {
    fixture_with_fragments(bad_signature, None)
}
fn fixture_with_fragments(
    bad_signature: bool,
    fragment_size: Option<usize>,
) -> (Vec<u8>, rustls::ServerConnection) {
    fixture_with_curves(bad_signature, fragment_size, false, false)
}
fn fixture_with_curves(
    bad_signature: bool,
    fragment_size: Option<usize>,
    p384_root: bool,
    p384_leaf: bool,
) -> (Vec<u8>, rustls::ServerConnection) {
    let (root, config) = fixture_config(bad_signature, fragment_size, p384_root, p384_leaf);
    (root, rustls::ServerConnection::new(config).unwrap())
}
fn fixture_config(
    bad_signature: bool, fragment_size: Option<usize>, p384_root: bool, p384_leaf: bool,
) -> (Vec<u8>, Arc<rustls::ServerConfig>) {
    fixture_config_with_rsa(bad_signature, fragment_size, p384_root, p384_leaf, false)
}
fn fixture_config_with_rsa(
    bad_signature: bool, fragment_size: Option<usize>, p384_root: bool, p384_leaf: bool, rsa: bool,
) -> (Vec<u8>, Arc<rustls::ServerConfig>) {
    let rsa_key = || rcgen::KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(include_bytes!("fixtures/rsa-2048.pk8").to_vec()),
        &rcgen::PKCS_RSA_SHA256).unwrap();
    let root_key = if rsa { rsa_key() } else if p384_root {
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap()
    } else {
        rcgen::KeyPair::generate().unwrap()
    };
    let mut root_params = rcgen::CertificateParams::new(vec![]).unwrap();
    root_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let root = root_params.self_signed(&root_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&root_params, &root_key);
    let intermediate_key = rcgen::KeyPair::generate().unwrap();
    let mut intermediate_params = rcgen::CertificateParams::new(vec![]).unwrap();
    intermediate_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    intermediate_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Test intermediate");
    let intermediate = intermediate_params
        .signed_by(&intermediate_key, &issuer)
        .unwrap();
    let issuer = rcgen::Issuer::from_params(&intermediate_params, &intermediate_key);
    let leaf_key = if rsa { rsa_key() } else if p384_leaf {
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap()
    } else {
        rcgen::KeyPair::generate().unwrap()
    };
    let leaf = rcgen::CertificateParams::new(vec!["localhost".into()])
        .unwrap()
        .signed_by(&leaf_key, &issuer)
        .unwrap();
    let mut intermediate_der = intermediate.der().to_vec();
    if bad_signature {
        *intermediate_der.last_mut().unwrap() ^= 1;
    }
    let provider = rustls::crypto::ring::default_provider();
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![
                CertificateDer::from(leaf.der().to_vec()),
                CertificateDer::from(intermediate_der),
            ],
            PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
        )
        .unwrap();
    config.max_fragment_size = fragment_size;
    (
        root.der().to_vec(),
        Arc::new(config),
    )
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
#[test]
fn rsa_certificate_chain_and_tls13_pss_authenticate_without_bypasses() {
    let time = Box::leak(Box::new(Clock(now())));
    for (name, bad_signature, public_roots, expected) in [
        ("localhost", false, false, true),
        ("wrong.example", false, false, false),
        ("localhost", true, false, false),
        ("localhost", false, true, false),
    ] {
        let (root, config) = fixture_config_with_rsa(bad_signature, None, false, false, true);
        let roots = if public_roots { aluminos_tls::public_roots().unwrap() } else { vec![root] };
        let mut client = Client::new(Config { trusted_roots: roots, server_name: name.into(), time }, &RUNTIME).unwrap();
        let mut server = rustls::ServerConnection::new(config).unwrap();
        assert_eq!(exchange(&mut client, &mut server).is_ok(), expected, "{name} bad={bad_signature} public={public_roots}");
        assert_eq!(client.state() == State::Connected, expected);
    }
}
#[test]
fn cache_resumes_only_the_same_authenticated_configuration() {
    let (root, server_config) = fixture_config(false, None, false, false);
    let time: &'static Clock = Box::leak(Box::new(Clock(now())));
    let other_time: &'static Clock = Box::leak(Box::new(Clock(now())));
    let mut cache = aluminos_tls::ClientCache::default();
    let config = |time| Config { trusted_roots: vec![root.clone()], server_name: "localhost".into(), time };
    for (clock, expected) in [(time, rustls::HandshakeKind::Full),
        (time, rustls::HandshakeKind::Resumed), (other_time, rustls::HandshakeKind::Full)] {
        let mut client = cache.connect(config(clock), &RUNTIME).unwrap();
        let mut server = rustls::ServerConnection::new(server_config.clone()).unwrap();
        exchange(&mut client, &mut server).unwrap();
        assert_eq!(client.state(), State::Connected);
        assert_eq!(server.handshake_kind(), Some(expected));
        assert!(!server.is_handshaking());
    }
    // A valid but unrelated trust root must not inherit the prior ticket.
    let (wrong_root, _) = fixture();
    let mut client = cache.connect(Config { trusted_roots: vec![wrong_root],
        server_name: "localhost".into(), time }, &RUNTIME).unwrap();
    let mut server = rustls::ServerConnection::new(server_config.clone()).unwrap();
    assert!(exchange(&mut client, &mut server).is_err());
    cache.clear();
    let mut client = cache.connect(config(time), &RUNTIME).unwrap();
    let mut server = rustls::ServerConnection::new(server_config).unwrap();
    exchange(&mut client, &mut server).unwrap();
    assert_eq!(server.handshake_kind(), Some(rustls::HandshakeKind::Full));
}
#[derive(Debug)]
struct Clock(u64);
#[test]
fn detached_prepared_client_neither_consumes_nor_replenishes_shared_tickets() {
    let (root, mut server_config) = fixture_config(false, None, false, false);
    Arc::get_mut(&mut server_config).unwrap().send_tls13_tickets = 1;
    let time = Box::leak(Box::new(Clock(now())));
    let mut cache = aluminos_tls::ClientCache::default();
    let config = || Config { trusted_roots: vec![root.clone()], server_name: "localhost".into(), time };
    let mut first = cache.connect(config(), &RUNTIME).unwrap();
    exchange(&mut first, &mut rustls::ServerConnection::new(server_config.clone()).unwrap()).unwrap();
    let mut detached = cache.prepare(config(), &RUNTIME).unwrap();
    assert!(detached.disable_resumption_before_handshake());
    let mut server = rustls::ServerConnection::new(server_config.clone()).unwrap();
    exchange(&mut detached, &mut server).unwrap();
    assert_eq!(server.handshake_kind(), Some(rustls::HandshakeKind::Full));
    assert!(!detached.disable_resumption_before_handshake());
    let mut retry = detached.fresh_connection().unwrap();
    let mut server = rustls::ServerConnection::new(server_config.clone()).unwrap();
    exchange(&mut retry, &mut server).unwrap();
    assert_eq!(server.handshake_kind(), Some(rustls::HandshakeKind::Full));
    // Exactly the original ticket remains. Activate both before either response
    // can add another ticket, distinguishing consumption from replenishment.
    let clients = [cache.connect(config(), &RUNTIME).unwrap(), cache.connect(config(), &RUNTIME).unwrap()];
    for (mut client, expected) in clients.into_iter().zip([rustls::HandshakeKind::Resumed, rustls::HandshakeKind::Full]) {
        let mut server = rustls::ServerConnection::new(server_config.clone()).unwrap();
        exchange(&mut client, &mut server).unwrap();
        assert_eq!(server.handshake_kind(), Some(expected));
    }
}
#[test]
fn prepared_connections_use_tickets_arriving_after_request_acceptance() {
    let (root, server_config) = fixture_config(false, None, false, false);
    let time = Box::leak(Box::new(Clock(now())));
    let mut cache = aluminos_tls::ClientCache::default();
    let config = || Config { trusted_roots:vec![root.clone()],server_name:"localhost".into(),time };
    let queued: Vec<_> = (0..9).map(|_|cache.prepare(config(),&RUNTIME).unwrap()).collect();
    // A cancelled prepared request must not take a newly received ticket.
    let cancelled = cache.prepare(config(),&RUNTIME).unwrap();
    let mut first = cache.connect(config(),&RUNTIME).unwrap();
    exchange(&mut first,&mut rustls::ServerConnection::new(server_config.clone()).unwrap()).unwrap();
    drop(cancelled);
    for mut client in queued {
        let mut server = rustls::ServerConnection::new(server_config.clone()).unwrap();
        exchange(&mut client,&mut server).unwrap();
        assert_eq!(server.handshake_kind(),Some(rustls::HandshakeKind::Resumed));
    }
}
#[test]
fn cache_bounds_tickets_and_consumes_them_before_connections_run() {
    let (root, mut server_config) = fixture_config(false, None, false, false);
    Arc::get_mut(&mut server_config).unwrap().send_tls13_tickets = 32;
    let time = Box::leak(Box::new(Clock(now())));
    let mut cache = aluminos_tls::ClientCache::default();
    let config = || Config { trusted_roots: vec![root.clone()], server_name: "localhost".into(), time };
    let mut first = cache.connect(config(), &RUNTIME).unwrap();
    exchange(&mut first, &mut rustls::ServerConnection::new(server_config.clone()).unwrap()).unwrap();
    // Consume all cached tickets before any server can replenish them. The
    // ninth connection must do full authentication, despite 32 issued tickets.
    let clients: Vec<_> = (0..9).map(|_|cache.connect(config(), &RUNTIME).unwrap()).collect();
    for (index, mut client) in clients.into_iter().enumerate() {
        let mut server = rustls::ServerConnection::new(server_config.clone()).unwrap();
        exchange(&mut client, &mut server).unwrap();
        assert_eq!(server.handshake_kind(), Some(if index < 8 {
            rustls::HandshakeKind::Resumed
        } else { rustls::HandshakeKind::Full }));
    }
}

#[test]
fn cache_evicts_old_configuration_and_expired_ticket_falls_back_to_full() {
    use std::sync::atomic::{AtomicU64, Ordering};
    #[derive(Debug)] struct MovingClock(AtomicU64);
    impl TimeSource for MovingClock { fn unix_time(&self)->Option<u64> {Some(self.0.load(Ordering::Relaxed))} }
    let (root, server_config) = fixture_config(false, None, false, false);
    let mut cache = aluminos_tls::ClientCache::default();
    let clock: &'static MovingClock = Box::leak(Box::new(MovingClock(AtomicU64::new(now()))));
    let connect = |cache: &mut aluminos_tls::ClientCache, time| {
        let mut client = cache.connect(Config {trusted_roots:vec![root.clone()],server_name:"localhost".into(),time},&RUNTIME).unwrap();
        let mut server = rustls::ServerConnection::new(server_config.clone()).unwrap();
        exchange(&mut client,&mut server).unwrap();
        server.handshake_kind().unwrap()
    };
    assert_eq!(connect(&mut cache, clock),rustls::HandshakeKind::Full);
    clock.0.fetch_add(8*24*60*60,Ordering::Relaxed); // beyond TLS 1.3 maximum ticket lifetime
    assert_eq!(connect(&mut cache, clock),rustls::HandshakeKind::Full);
    for _ in 0..8 { assert_eq!(connect(&mut cache,Box::leak(Box::new(Clock(now())))),rustls::HandshakeKind::Full); }
    assert_eq!(connect(&mut cache, clock),rustls::HandshakeKind::Full);
}
impl TimeSource for Clock {
    fn unix_time(&self) -> Option<u64> {
        Some(self.0)
    }
}
fn client(root: Vec<u8>, name: &str, time: u64) -> Client {
    Client::new(
        Config {
            trusted_roots: vec![root],
            server_name: name.into(),
            time: Box::leak(Box::new(Clock(time))),
        },
        &RUNTIME,
    )
    .unwrap()
}
fn exchange(
    client: &mut Client,
    server: &mut rustls::ServerConnection,
) -> Result<Vec<u8>, aluminos_tls::Error> {
    let mut plaintext = Vec::new();
    for _ in 0..100 {
        let mut wire = Vec::new();
        while server.wants_write() {
            server.write_tls(&mut wire).unwrap();
        }
        let mut outputs = Vec::new();
        // Deliberately split TLS records across arbitrary TCP chunk boundaries.
        if wire.is_empty() {
            outputs.push(client.advance(EncryptedInput(vec![]))?);
        }
        for chunk in wire.chunks(37) {
            outputs.push(client.advance(EncryptedInput(chunk.to_vec()))?);
        }
        let mut sent = false;
        for progress in outputs {
            plaintext.extend(progress.plaintext.0);
            if !progress.encrypted.0.is_empty() {
                sent = true;
                server
                    .read_tls(&mut Cursor::new(progress.encrypted.0))
                    .unwrap();
                server.process_new_packets().unwrap();
            }
        }
        if !sent && !server.wants_write() {
            return Ok(plaintext);
        }
    }
    panic!("handshake did not converge")
}
#[test]
fn authenticated_get_response() {
    let (root, mut server) = fixture();
    let mut client = client(root, "localhost", now());
    exchange(&mut client, &mut server).unwrap();
    assert_eq!(client.state(), State::Connected);
    assert!(!server.is_handshaking());
    let request = b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    let encrypted = client.write(Plaintext(request.to_vec())).unwrap();
    assert!(!encrypted.0.windows(request.len()).any(|w| w == request));
    server.read_tls(&mut Cursor::new(encrypted.0)).unwrap();
    server.process_new_packets().unwrap();
    let mut received = vec![0; request.len()];
    server.reader().read_exact(&mut received).unwrap();
    assert_eq!(received, request);
    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
    server.writer().write_all(response).unwrap();
    assert_eq!(exchange(&mut client, &mut server).unwrap(), response);
    server.send_close_notify();
    exchange(&mut client, &mut server).unwrap();
    assert_eq!(client.state(), State::PeerClosed);
}
#[test]
fn rejects_wrong_name() {
    let (root, mut server) = fixture();
    let mut client = client(root, "wrong.localhost", now());
    let error = exchange(&mut client, &mut server).unwrap_err();
    assert!(
        matches!(
            error,
            aluminos_tls::Error::Tls(rustls::Error::InvalidCertificate(_))
        ),
        "{error:?}"
    );
    assert_eq!(client.state(), State::Failed);
    assert!(client.write(Plaintext(b"secret".to_vec())).is_err());
}
#[test]
fn rejects_untrusted_root() {
    let (_, mut server) = fixture();
    let (other_root, _) = fixture();
    let error = exchange(&mut client(other_root, "localhost", now()), &mut server).unwrap_err();
    assert!(
        matches!(
            error,
            aluminos_tls::Error::Tls(rustls::Error::InvalidCertificate(_))
        ),
        "{error:?}"
    );
}
#[test]
fn rejects_invalid_time() {
    for time in [0, 100_000_000_000] {
        let (root, mut server) = fixture();
        let error = exchange(&mut client(root, "localhost", time), &mut server).unwrap_err();
        assert!(
            matches!(
                error,
                aluminos_tls::Error::Tls(rustls::Error::InvalidCertificate(_))
            ),
            "{error:?}"
        );
    }
}

#[derive(Debug)]
struct FailedEntropy;
impl Entropy for FailedEntropy {
    fn fill(&self, _: &mut [u8]) -> Result<(), EntropyError> {
        Err(EntropyError)
    }
}
static FAILED_ENTROPY: FailedEntropy = FailedEntropy;
static FAILED_RUNTIME: Runtime = Runtime::new(&FAILED_ENTROPY);
#[test]
fn prepared_entropy_failure_is_terminal_and_does_not_emit_client_hello() {
    let (root, _) = fixture();
    let mut cache = aluminos_tls::ClientCache::default();
    let mut client = cache.prepare(Config {trusted_roots:vec![root],server_name:"localhost".into(),
        time:Box::leak(Box::new(Clock(now())))}, &FAILED_RUNTIME).unwrap();
    let failure = client.advance_preserving(EncryptedInput(vec![])).unwrap_err();
    assert!(matches!(failure.error,aluminos_tls::Error::Tls(rustls::Error::FailedToGetRandomBytes)));
    assert!(failure.plaintext.0.is_empty());
    assert_eq!(client.state(),State::Failed);
    assert_eq!(client.advance(EncryptedInput(vec![])).unwrap_err(),aluminos_tls::Error::Closed);
}
#[test]
fn entropy_failure_is_terminal() {
    let (root, _) = fixture();
    let result = Client::new(
        Config {
            trusted_roots: vec![root],
            server_name: "localhost".into(),
            time: Box::leak(Box::new(Clock(now()))),
        },
        &FAILED_RUNTIME,
    );
    assert!(matches!(
        result,
        Err(aluminos_tls::Error::Tls(
            rustls::Error::FailedToGetRandomBytes
        ))
    ));
}
#[derive(Debug)]
struct UnavailableClock;
impl TimeSource for UnavailableClock {
    fn unix_time(&self) -> Option<u64> {
        None
    }
}
static UNAVAILABLE_CLOCK: UnavailableClock = UnavailableClock;
#[test]
fn unavailable_clock_fails_verification() {
    let (root, mut server) = fixture();
    let mut client = Client::new(
        Config {
            trusted_roots: vec![root],
            server_name: "localhost".into(),
            time: &UNAVAILABLE_CLOCK,
        },
        &RUNTIME,
    )
    .unwrap();
    assert_eq!(
        exchange(&mut client, &mut server).unwrap_err(),
        aluminos_tls::Error::Tls(rustls::Error::FailedToGetCurrentTime)
    );
}
#[test]
fn rejects_tampered_application_record() {
    let (root, mut server) = fixture();
    let mut client = client(root, "localhost", now());
    exchange(&mut client, &mut server).unwrap();
    server.writer().write_all(b"authenticated only").unwrap();
    let mut wire = Vec::new();
    server.write_tls(&mut wire).unwrap();
    *wire.last_mut().unwrap() ^= 1;
    assert_eq!(
        client.advance(EncryptedInput(wire)).unwrap_err(),
        aluminos_tls::Error::Tls(rustls::Error::DecryptError)
    );
    assert_eq!(client.state(), State::Failed);
}
#[test]
fn rejected_writes_preserve_ownership_and_bounds_fail_closed() {
    let (root, mut server) = fixture();
    let mut client = client(root, "localhost", now());
    let bytes = vec![42; 32];
    let pointer = bytes.as_ptr();
    let rejected = client.write(Plaintext(bytes)).unwrap_err();
    assert_eq!(rejected.plaintext.0.as_ptr(), pointer);
    exchange(&mut client, &mut server).unwrap();
    let bytes = vec![43; aluminos_tls::MAX_PLAINTEXT + 1];
    let pointer = bytes.as_ptr();
    assert_eq!(
        client
            .write(Plaintext(bytes))
            .unwrap_err()
            .plaintext
            .0
            .as_ptr(),
        pointer
    );
    assert_eq!(client.state(), State::Connected);
    assert_eq!(
        client
            .advance(EncryptedInput(vec![0; aluminos_tls::MAX_INPUT + 1]))
            .unwrap_err(),
        aluminos_tls::Error::Capacity
    );
    assert_eq!(client.state(), State::Failed);
}
#[test]
fn local_close_does_not_hide_truncation() {
    let (root, mut server) = fixture();
    let mut client = client(root, "localhost", now());
    exchange(&mut client, &mut server).unwrap();
    let close = client.close().unwrap();
    assert_eq!(client.state(), State::Closing);
    server.read_tls(&mut Cursor::new(close.0)).unwrap();
    assert!(server.process_new_packets().unwrap().peer_has_closed());
    assert!(client.transport_eof().is_err());
    assert_eq!(client.state(), State::Failed);
}
#[test]
fn peer_key_update_and_bidirectional_close() {
    let (root, mut server) = fixture();
    let mut client = client(root, "localhost", now());
    exchange(&mut client, &mut server).unwrap();
    server.refresh_traffic_keys().unwrap();
    server.writer().write_all(b"new keys").unwrap();
    assert_eq!(exchange(&mut client, &mut server).unwrap(), b"new keys");
    let encrypted = client.write(Plaintext(b"reply".to_vec())).unwrap();
    server.read_tls(&mut Cursor::new(encrypted.0)).unwrap();
    server.process_new_packets().unwrap();
    let mut received = [0; 5];
    server.reader().read_exact(&mut received).unwrap();
    assert_eq!(&received, b"reply");
    let close = client.close().unwrap();
    server.read_tls(&mut Cursor::new(close.0)).unwrap();
    server.process_new_packets().unwrap();
    server.send_close_notify();
    exchange(&mut client, &mut server).unwrap();
    assert_eq!(client.state(), State::Closed);
    assert!(client.transport_eof().is_ok());
}

#[derive(Debug)]
struct MovingClock(std::sync::atomic::AtomicU64);
impl TimeSource for MovingClock {
    fn unix_time(&self) -> Option<u64> {
        Some(self.0.load(std::sync::atomic::Ordering::SeqCst))
    }
}
#[test]
fn verification_reads_current_clock_not_construction_time() {
    let (root, mut server) = fixture();
    let clock = Box::leak(Box::new(MovingClock(std::sync::atomic::AtomicU64::new(
        now(),
    ))));
    let mut client = Client::new(
        Config {
            trusted_roots: vec![root],
            server_name: "localhost".into(),
            time: clock,
        },
        &RUNTIME,
    )
    .unwrap();
    clock.0.store(0, std::sync::atomic::Ordering::SeqCst);
    let error = exchange(&mut client, &mut server).unwrap_err();
    assert!(
        matches!(
            error,
            aluminos_tls::Error::Tls(rustls::Error::InvalidCertificate(_))
        ),
        "{error:?}"
    );
}
#[test]
fn independent_clients_use_fresh_entropy() {
    let (root, _) = fixture();
    let a = client(root.clone(), "localhost", now())
        .advance(EncryptedInput(vec![]))
        .unwrap()
        .encrypted;
    let b = client(root, "localhost", now())
        .advance(EncryptedInput(vec![]))
        .unwrap()
        .encrypted;
    assert_ne!(a, b);
}

#[test]
fn rejects_forged_intermediate_signature() {
    let (root, mut server) = fixture_with_bad_signature(true);
    let error = exchange(&mut client(root, "localhost", now()), &mut server).unwrap_err();
    assert!(
        matches!(
            error,
            aluminos_tls::Error::Tls(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadSignature
            ))
        ),
        "{error:?}"
    );
}

// Stop before consuming server post-handshake tickets, unlike exchange().
fn connected_with_pending_tickets() -> (Client, rustls::ServerConnection) {
    let (root, mut server) = fixture_with_fragments(false, Some(32));
    let mut client = client(root, "localhost", now());
    let mut input = Vec::new();
    for _ in 0..20 {
        let progress = client.advance(EncryptedInput(input)).unwrap();
        assert!(progress.plaintext.0.is_empty());
        server
            .read_tls(&mut Cursor::new(progress.encrypted.0))
            .unwrap();
        server.process_new_packets().unwrap();
        if client.state() == State::Connected && !server.is_handshaking() {
            assert!(
                server.wants_write(),
                "real NewSessionTickets must be pending"
            );
            return (client, server);
        }
        input = Vec::new();
        while server.wants_write() {
            server.write_tls(&mut input).unwrap();
        }
    }
    panic!("handshake did not converge");
}

fn fragmented_interleave(ticket: bool, key_update: bool, close: bool) {
    let (mut client, mut server) = connected_with_pending_tickets();
    if !ticket {
        exchange(&mut client, &mut server).unwrap();
    }
    if key_update {
        server.refresh_traffic_keys().unwrap();
    }
    let response = b"response must survive interleaved send";
    server.writer().write_all(response).unwrap();
    let mut wire = Vec::new();
    while server.wants_write() {
        server.write_tls(&mut wire).unwrap();
    }
    let first_record_len = 5 + u16::from_be_bytes([wire[3], wire[4]]) as usize;
    // A complete encrypted record contains only the first fragment of a real
    // NewSessionTicket. The 32-byte server limit fragments the handshake message
    // across records. Other cases split an ordinary application/KeyUpdate record.
    let split = if ticket {
        first_record_len
    } else {
        first_record_len - 1
    };
    assert!(wire.len() > split);
    let remaining = wire.split_off(split);
    let progress = client.advance(EncryptedInput(wire)).unwrap();
    assert_eq!(progress.state, State::Connected);
    assert!(progress.plaintext.0.is_empty());
    assert!(progress.encrypted.0.is_empty());

    // This is the audited scheduling gap: write/close before the next input.
    let outgoing = if close {
        client.close().unwrap()
    } else {
        let rejected = vec![9; aluminos_tls::MAX_PLAINTEXT + 1];
        let pointer = rejected.as_ptr();
        assert_eq!(
            client
                .write(Plaintext(rejected))
                .unwrap_err()
                .plaintext
                .0
                .as_ptr(),
            pointer
        );
        // Even an empty write used to invoke the parser with the wrong buffer.
        let empty = client.write(Plaintext(vec![])).unwrap();
        server.read_tls(&mut Cursor::new(empty.0)).unwrap();
        server.process_new_packets().unwrap();
        client
            .write(Plaintext(b"interleaved request".to_vec()))
            .unwrap()
    };
    server.read_tls(&mut Cursor::new(outgoing.0)).unwrap();
    let status = server.process_new_packets().unwrap();
    if close {
        assert!(status.peer_has_closed());
    } else {
        let mut request = [0; 19];
        server.reader().read_exact(&mut request).unwrap();
        assert_eq!(&request, b"interleaved request");
    }
    let progress = client.advance(EncryptedInput(remaining)).unwrap();
    assert_eq!(progress.plaintext.0, response);
    server
        .read_tls(&mut Cursor::new(progress.encrypted.0))
        .unwrap();
    server.process_new_packets().unwrap();
    if !close {
        let reply = client.write(Plaintext(b"after fragment".to_vec())).unwrap();
        server.read_tls(&mut Cursor::new(reply.0)).unwrap();
        server.process_new_packets().unwrap();
        let mut received = [0; 14];
        server.reader().read_exact(&mut received).unwrap();
        assert_eq!(&received, b"after fragment");
        let alert = client.close().unwrap();
        server.read_tls(&mut Cursor::new(alert.0)).unwrap();
        assert!(server.process_new_packets().unwrap().peer_has_closed());
    }
    server.send_close_notify();
    exchange(&mut client, &mut server).unwrap();
    assert_eq!(client.state(), State::Closed);
    assert!(client.transport_eof().is_ok());
}
#[test]
fn partial_record_and_full_tcp_window_share_the_tls_input_budget() {
    let (root, mut server) = fixture();
    let time = Box::leak(Box::new(Clock(now())));
    let mut client = Client::new(Config { trusted_roots: vec![root], server_name: "localhost".into(), time }, &RUNTIME).unwrap();
    exchange(&mut client, &mut server).unwrap();
    let expected = vec![0x9d; aluminos_tls::MAX_INPUT + 4096];
    let mut wire = Vec::new();
    for record in expected.chunks(aluminos_tls::MAX_PLAINTEXT) {
        server.writer().write_all(record).unwrap();
        while server.wants_write() {server.write_tls(&mut wire).unwrap();}
    }
    assert!(client.advance(EncryptedInput(wire[..3].to_vec())).unwrap().plaintext.0.is_empty());
    assert_eq!(client.input_capacity(), aluminos_tls::MAX_INPUT - 3);
    let mut remaining = &wire[3..];
    let mut received = Vec::new();
    while !remaining.is_empty() {
        let n = remaining.len().min(client.input_capacity());
        assert!(n > 0);
        received.extend(client.advance(EncryptedInput(remaining[..n].to_vec())).unwrap().plaintext.0);
        remaining = &remaining[n..];
    }
    assert_eq!(received, expected);
    assert_eq!(client.input_capacity(), aluminos_tls::MAX_INPUT);
}

#[test]
fn fragmented_ticket_then_write() {
    fragmented_interleave(true, false, false);
}
#[test]
fn fragmented_ticket_then_close() {
    fragmented_interleave(true, false, true);
}
#[test]
fn fragmented_application_then_write() {
    fragmented_interleave(false, false, false);
}
#[test]
fn fragmented_application_then_close() {
    fragmented_interleave(false, false, true);
}
#[test]
fn fragmented_key_update_then_write() {
    fragmented_interleave(false, true, false);
}
#[test]
fn fragmented_key_update_then_close() {
    fragmented_interleave(false, true, true);
}

// Synthetic certificate chains, signed independently by ring through rcgen.
// Google-like shape: P384 root -> P256 intermediate -> P256 leaf; also exercise
// a P384 leaf's TLS CertificateVerify signature, without changing cipher suites.
#[test]
fn p384_root_chain_and_p384_certificate_verify_are_authenticated() {
    for p384_leaf in [false, true] {
        let (root, mut server) = fixture_with_curves(false, None, true, p384_leaf);
        let mut client = client(root, "localhost", now());
        exchange(&mut client, &mut server).unwrap();
        assert_eq!(client.state(), State::Connected);
        assert!(!server.is_handshaking());
    }
}

#[test]
fn p384_root_rejects_forged_intermediate_signature() {
    let (root, mut server) = fixture_with_curves(true, None, true, false);
    let error = exchange(&mut client(root, "localhost", now()), &mut server).unwrap_err();
    assert!(
        matches!(
            error,
            aluminos_tls::Error::Tls(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadSignature
            ))
        ),
        "{error:?}"
    );
}

#[test]
fn p384_chain_preserves_name_time_and_root_checks() {
    for (name, time, untrusted) in [
        ("wrong.localhost", now(), false),
        ("localhost", 0, false),
        ("localhost", 100_000_000_000, false),
        ("localhost", now(), true),
    ] {
        let (mut root, mut server) = fixture_with_curves(false, None, true, false);
        if untrusted {
            root = fixture_with_curves(false, None, true, false).0;
        }
        let error = exchange(&mut client(root, name, time), &mut server).unwrap_err();
        assert!(
            matches!(
                error,
                aluminos_tls::Error::Tls(rustls::Error::InvalidCertificate(_))
            ),
            "{error:?}"
        );
    }
}

fn authenticated_then_corrupt_wire(server: &mut rustls::ServerConnection, prefix: &[u8], corrupt_body: bool) -> Vec<u8> {
    server.writer().write_all(prefix).unwrap();
    let mut wire=Vec::new();server.write_tls(&mut wire).unwrap();
    if corrupt_body { *wire.last_mut().unwrap()^=1;return wire; }
    server.send_close_notify();
    let mut close=Vec::new();server.write_tls(&mut close).unwrap();
    *close.last_mut().unwrap()^=1;wire.extend(close);wire
}
#[test]
fn terminal_read_error_retains_only_previously_authenticated_prefix_once() {
    let (root,mut server)=fixture();let mut client=client(root,"localhost",now());exchange(&mut client,&mut server).unwrap();
    let response=b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
    let wire=authenticated_then_corrupt_wire(&mut server,response,false);
    let failure=client.advance_preserving(EncryptedInput(wire)).unwrap_err();
    assert_eq!(failure.error,aluminos_tls::Error::Tls(rustls::Error::DecryptError));
    assert_eq!(failure.plaintext.0,response);
    assert_eq!(client.state(),State::Failed);
    let again=client.advance_preserving(EncryptedInput(vec![])).unwrap_err();
    assert_eq!(again.error,aluminos_tls::Error::Closed);assert!(again.plaintext.0.is_empty());
    assert!(client.write(Plaintext(b"no reuse".to_vec())).is_err());
}
#[test]
fn corrupt_record_produces_no_prefix_and_old_advance_still_returns_terminal_error() {
    for preserving in [false,true] {
        let(root,mut server)=fixture();let mut client=client(root,"localhost",now());exchange(&mut client,&mut server).unwrap();
        let wire=authenticated_then_corrupt_wire(&mut server,b"must not authenticate",true);
        if preserving { let failure=client.advance_preserving(EncryptedInput(wire)).unwrap_err();
            assert_eq!(failure.error,aluminos_tls::Error::Tls(rustls::Error::DecryptError));assert!(failure.plaintext.0.is_empty());
        } else { assert_eq!(client.advance(EncryptedInput(wire)).unwrap_err(),aluminos_tls::Error::Tls(rustls::Error::DecryptError)); }
        assert_eq!(client.state(),State::Failed);
    }
}

#[test]
fn tls12_ecdhe_aead_handshake_and_roundtrip() {
    for suite in [
        rustls::CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
        rustls::CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
        rustls::CipherSuite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
    ] {
        let root_key = rcgen::KeyPair::generate().unwrap();
        let mut root_params = rcgen::CertificateParams::new(vec![]).unwrap();
        root_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let root = root_params.self_signed(&root_key).unwrap();
        let issuer = rcgen::Issuer::from_params(&root_params, &root_key);
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["localhost".into()])
            .unwrap()
            .signed_by(&leaf_key, &issuer)
            .unwrap();
        let mut provider = rustls::crypto::ring::default_provider();
        provider.cipher_suites.retain(|s| s.suite() == suite);
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS12])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(leaf.der().to_vec())],
                PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
            )
            .unwrap();
        let mut server = rustls::ServerConnection::new(Arc::new(config)).unwrap();
        let mut client = client(root.der().to_vec(), "localhost", now());
        exchange(&mut client, &mut server).unwrap();
        assert_eq!(client.state(), State::Connected);
        assert_eq!(server.protocol_version(), Some(rustls::ProtocolVersion::TLSv1_2));
        assert_eq!(server.negotiated_cipher_suite().unwrap().suite(), suite);

        let req = b"POST /v7/cpu/upload.json HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let out = client.write(Plaintext(req.to_vec())).unwrap();
        let mut cursor = std::io::Cursor::new(out.0);
        server.read_tls(&mut cursor).unwrap();
        server.process_new_packets().unwrap();
        let mut got = vec![0u8; req.len()];
        std::io::Read::read_exact(&mut server.reader(), &mut got).unwrap();
        assert_eq!(got, req);

        let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
        server.writer().write_all(resp).unwrap();
        let mut wire = Vec::new();
        server.write_tls(&mut wire).unwrap();
        let prog = client.advance(EncryptedInput(wire)).unwrap();
        assert_eq!(prog.plaintext.0, resp);
    }
}
