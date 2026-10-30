# Native TLS client

`no_std` + `alloc` service (now a member of the parent workspace); see [ADR0050](../../adr/0050-native-tls.md)
for scope, security contracts, build flags and evidence. No TCP, POSIX or protocol
bus dependency. The library is not a production-audited crypto provider.

The platform implements `Entropy` and `TimeSource` using actual secure entropy and
trusted current Unix seconds. Both must be `Debug + Send + Sync` and boot-lived.
`Runtime::new(&ENTROPY)` is const and can be stored in a static. The service installs
no global provider, retains no public seed, and contains no unsafe code.

```rust,ignore
static TLS_RUNTIME: aluminos_tls::Runtime = aluminos_tls::Runtime::new(&ENTROPY);
let mut tls = aluminos_tls::Client::new(aluminos_tls::Config {
    trusted_roots: root_der_certificates,
    server_name: "localhost".into(),
    time: &WALL_CLOCK,
}, &TLS_RUNTIME)?;
let hello = tls.advance(aluminos_tls::EncryptedInput(Vec::new()))?;
// Retain hello.encrypted.0 and send all bytes through Network in order.
// Feed received TCP bytes to advance; handle its encrypted output before later
// output, and deliver plaintext. Only State::Connected permits write.
```

Each `advance` consumes its input. Errors are terminal, including oversized input.
`advance_preserving` additionally returns a `ReadError { error, plaintext }` on
failure: plaintext is only the authenticated prefix produced before the failed
record in that call. The TLS connection remains Failed; failed-record bytes are
never returned, no retry is permitted, and the prefix transfers exactly once.
Applications may use that prefix only under their own exact framing. The HTTP
manager accepts only a fully authenticated complete body and retains a separate
terminal-TLS diagnostic; incomplete or tampered responses still fail. This does
not establish clean TLS EOF or authorize certificate/name/time bypass. Existing
`advance` retains its original Error-only behavior. See
[focused evidence](tests/evidence/authenticated-prefix/README.md).
`write` returns the original plaintext allocation on rejection. Keep ciphertext
until TCP accepts it; split it into writes of at most the network service's 4096
bytes. Do not rerun `write` to recover from transport backpressure. TLS chunks and
TCP chunks are not HTTP message boundaries. Continue receiving after `close`;
`Closing` is not authenticated peer EOF. Call `transport_eof` on TCP EOF.

For isolated verification, copy this crate to the authorized Spark runner and
append `[workspace]` only to that disposable copy's manifest. From the copy:

```
cargo +nightly-2026-10-26 test --locked -j8
cargo +nightly-2026-10-26 build --locked --release --target x86_64-unknown-none -j8
```

When consumed from another workspace, carry the target-specific flags from
`.cargo/config.toml` into that build. Cargo does not inherit dependency-local
configuration. Keep runtime dependencies' default features disabled; host-only
ring/rcgen/getrandom are dev dependencies.

The browser explicitly supplies the versioned [Mozilla public root store](../../resources/tls/README.md).
The provider also verifies RSA PKCS#1 v1.5 and RSA-PSS with SHA-256/384/512,
using pinned RustCrypto `rsa =0.9.10` without std or private RSA operations.
RSA keys are bounded to 2048–8192 bits. TLS 1.3 RSA CertificateVerify uses PSS;
PKCS#1 v1.5 is available for certificate signatures. Full-chain tests retain
hostname/root/signature rejection, and independent OpenSSL vectors cover all
six algorithms. This adds neither RSA key exchange nor a verification bypass.
