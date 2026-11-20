# ADR0050: Native TLS 1.3 client with caller-owned trust inputs

Status: implemented as a library; TLS-1 fragmentation correction verified; isolated host handshake tests and
x86 freestanding release library build passed. Guest TCP/HTTPS, browser C++ calls,
boot trust and production security review remain integration work.
Date: 2026-10-26.

## Decision and compile evidence

`services/tls` follows ADR0048's direct typed-call `no_std` + `alloc` service
pattern and forbids unsafe code in its own source. The parent has since added it
and network to the root workspace and propagated the software-backend flags.
The crate-local lockfile is retained for isolated verification snapshots. This
TLS correction does not modify the parent manifests, network, kernel or policy.

Use pinned Rustls **=0.23.46**, defaults disabled, its unbuffered client API, and
webpki's real root/chain, DNS-name, validity-time and handshake-signature checks.
No dangerous custom certificate verifier is installed. A small local RustCrypto
provider supplies one deliberately finite set of cryptographic algorithms:

- TLS 1.3 only; TLS_CHACHA20_POLY1305_SHA256.
- X25519MLKEM768 using RustCrypto ML-KEM and Dalek X25519. The client also offers the classical X25519 share for peers that select it. Both paths reject non-contributory X25519 peer keys.
- ECDSA P-256/SHA-256 certificate and CertificateVerify signatures.
- SHA-256/HMAC/HKDF and ChaCha20-Poly1305 via pinned RustCrypto crates.

This supports appropriately configured real HTTPS peers, including the parent's
host reference server. It does not claim broad public-Web compatibility. RSA,
P-384, Ed25519, AES suites, TLS 1.2, client certificates, PSK/resumption, 0-RTT,
QUIC and post-quantum exchange are not provided by the original scope (see the
2026-10-29 TLS 1.3 resumption extension below). Incompatible peers fail protocol
negotiation/verification; no fallback bypass exists. ALPN offers only `http/1.1`.
An absent ALPN selection permits ordinary HTTP/1.1; HTTP parsing belongs above TLS.
There is no DNS resolver, TCP adapter, socket/POSIX API or native protocol bus.

Primary sources checked (and actual downloaded source inspected):

- [Rustls 0.23.46](https://docs.rs/rustls/0.23.46/rustls/): no_std and explicit providers.
- [Unbuffered state API](https://docs.rs/rustls/0.23.46/rustls/unbuffered/index.html):
  discard counts, encoding, transmission ownership and authenticated traffic.
- [ClientConfig](https://docs.rs/rustls/0.23.46/rustls/client/struct.ClientConfig.html):
  `builder_with_details`, explicit provider/time, root store and TLS versions.
- [Rustls provider example](https://github.com/rustls/rustls/tree/v/0.23.35/provider-example):
  AEAD/hash/HMAC glue adapted under MIT. Original file hashes and license are in
  `services/tls/src/crypto/UPSTREAM.md` and `LICENSE-MIT`.
- [rustls-rustcrypto](https://github.com/RustCrypto/rustls-rustcrypto) and its
  [published 0.0.2-alpha docs](https://docs.rs/rustls-rustcrypto/0.0.2-alpha/rustls_rustcrypto/)
  still document a std requirement and experimental status. It was not accepted
  as an assumed turnkey freestanding provider. We use Rustls itself and a smaller
  local provider surface built on RustCrypto primitives instead.

The local provider is not an audited or certified crypto implementation. The
upstream example is an example, not a security endorsement. TLS/webpki and crypto
crates are trusted dependencies, not recursively covered by `forbid(unsafe_code)`.
Dependency/policy admission and review of the provider glue belong to integration.
Cargo.toml pins direct versions; Cargo.lock pins the complete graph and registry
checksums. Build with `--locked`. No unchecked git dependency is used.

The first Spark2 x86 release build failed in LLVM's default Poly1305 and Dalek
SIMD backends: “Do not know how to split the result of this operator!” The actual
library then compiled with supported software backend configuration. This was
established before settling this decision, not inferred from host compilation.
The initial current-CPU scope uses scalar crypto, not guest SIMD/FPU state:

```
--cfg poly1305_force_soft
--cfg chacha20_force_soft
--cfg 'curve25519_dalek_backend="serial"'
```

These x86 target flags live in `services/tls/.cargo/config.toml`. SHA-256 also has
its `force-soft` Cargo feature enabled. **Dependency-local Cargo config is not
inherited by a root/kernel build**: the parent must propagate these flags into
its integration build. Enabling a different backend requires new evidence.

## Public API and ownership

```rust
pub trait Entropy: Debug + Send + Sync {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), EntropyError>;
}
pub trait TimeSource: Debug + Send + Sync {
    fn unix_time(&self) -> Option<u64>;
}
Runtime::new(&'static dyn Entropy) -> Runtime // const
Config { trusted_roots: Vec<Vec<u8>>, server_name: String,
         time: &'static dyn TimeSource }
Client::new(Config, &'static Runtime) -> Result<Client, Error>
Client::advance(&mut self, EncryptedInput) -> Result<Progress, Error>
Client::write(&mut self, Plaintext) -> Result<EncryptedOutput, WriteError>
Client::state(&self) -> State
Client::close(&mut self) -> Result<EncryptedOutput, Error>
Client::transport_eof(&mut self) -> Result<(), Error>
```

EncryptedInput, EncryptedOutput and Plaintext wrap owned `Vec<u8>` values.
Progress returns `encrypted`, `plaintext` and `state`. Error retains Rustls error
detail via `Error::Tls`; that detail is version-specific. Start by advancing an
empty input to obtain ClientHello. Feed TCP stream chunks (including partial TLS
records) to advance and transmit its returned ciphertext in order. Only verified
application plaintext is returned. Connected means peer authentication and TLS
handshake completed locally; local Finished ciphertext may still need transport.

Writes consume the complete plaintext or return the exact original allocation in
WriteError. Maximum plaintext write is 16384 bytes. On success, retain ciphertext
until TCP accepts all bytes; split it into ADR0048's at-most-4096-byte writes.
Never re-encrypt plaintext merely because the transport reports WouldBlock.
Success means encrypted/owned locally, not delivered to the peer. The caller
must serialize output from advance/write/close. Dropping a Client cancels it.

States are Handshaking, Connected, Closing, PeerClosed, Closed and Failed.
close returns close_notify and prohibits more application writes; keep receiving
until the peer closes. A local close alone is not clean peer EOF. transport_eof
rejects EOF without authenticated peer close_notify as truncation. No timeout,
EOF or unsupported feature is silently treated as success. Rustls handles peer
key updates; the host tests exercise continued traffic after a key update.

advance consumes input. A parsing, authentication, storage-limit or unsupported
state error makes the connection terminal and returns no plaintext from that
call. Do not retry consumed input on that Client. Pending received ciphertext is
bounded at 65536 bytes; output per call at 131072 bytes; at most 512 state steps
per call. Oversized input fails closed. Root count is at most 64 and each DER
root at most 65536 bytes. These are wrapper limits, not a claim that all Rustls
internal allocation or certificate processing has an identical hard memory/CPU
bound. Ordinary allocator failure behavior applies, as in adjacent services.
The caller must bound handshake duration, connection count and retained outputs.

## Entropy, time and trust contracts

The caller supplies trusted root DER from its authenticated trust store and a
DNS server name independent of the TCP endpoint. The library does not fetch roots
or invent authority for them. Invalid roots and DNS syntax fail construction.
The DNS name is used for SNI and webpki authentication; numeric endpoint routing
is external. Unsupported root/chain signature algorithms fail verification.
Revocation/OCSP policy, trust-store refresh and public-Web policy are not supplied.

Runtime borrows one boot-lived caller entropy provider, used both for ClientHello
randoms, ephemeral X25519 secrets and ML-KEM seeds. It installs no global default provider,
uses no ambient OS RNG in the library, and holds no public persisted seed. Each
successful callback must fill every byte with fresh cryptographically secure
randomness; failures propagate. Key seed scratch is zeroized, and Dalek secret
zeroization is enabled. This does not claim that every compiler temporary or
allocator copy of application plaintext is erased.

The parent can implement Entropy by mapping its bounded `arch::entropy::fill`
result into EntropyError. Its proposed CPUID/RDRAND launch contract, host-backed
nondeterministic QEMU entropy, and exclusion of fixed-seed/replay modes are parent
responsibilities; this crate neither establishes nor certifies that provenance.
There is no deterministic fallback. Tests use host getrandom for client entropy
and rcgen/ring for independently generated server keys.

TimeSource is sampled by Rustls during verification, not captured at connection
construction. It must return actual trusted Unix seconds, or None when the clock
is unavailable/untrustworthy. The parent's authenticated boot timestamp plus
actual monotonic elapsed time can implement this contract. A monotonic counter
by itself or a fabricated constant cannot. The caller must establish timestamp
freshness and avoid rollback; this library cannot infer clock trust. Tests prove
that changing the callback after construction affects certificate verification.
Static lifetimes keep providers valid without unsafe global state or per-client
leaks. Test-only fixed clocks cover validity boundaries; they are not platform
clock implementations.

## Verification evidence

All compilation and tests ran on Spark2 in isolated
`/tmp/aluminos-tls-H76MncAi/crate`, nightly-2026-10-26, maximum eight jobs.
Only native host tests (aarch64 Linux runner) and x86_64-unknown-none library
builds were run. No local build/test, ARM freestanding target, VM, additional
agent or commit was used. Logs are under `services/tls/evidence/`:

- `red.log`: tests preceded implementation; missing public API, exit 101.
- `green.log`: 13 passing tests. An independent Rustls/ring server exchanges real
  TLS records with the unbuffered RustCrypto client, through owned in-memory byte
  exchange with 37-byte transport fragments. Real root/intermediate/leaf chain,
  authenticated GET bytes, exact HTTP response bytes, close_notify and key update.
  Rejection of wrong DNS name, unrelated root, not-yet-valid and expired time,
  forged intermediate signature and corrupted application ciphertext. Callback
  entropy failure, fresh independent ClientHellos, unavailable and changing clock,
  original rejected-write allocation, capacity failure and truncation semantics.
- `behavioral-red.log`: disposable signature-verifier mutation forces rejection;
  the valid handshake test fails with BadSignature, exit 101. No accept-all
  verifier was introduced. The mutation was removed from the runner.
- `restored.log`: that same handshake test passes after restoration, exit 0.
- `x86-simd-failure.log`: compiler evidence for the rejected default backend.
- `x86.log`: `cargo +nightly-2026-10-26 build --locked --release
  --target x86_64-unknown-none -j8`, exit 0, with software backends.

This proves the native TLS library and independent host interoperability, not a
kernel link, guest HTTPS request, launch authority or Ladybird integration. The
parent owns actual TCP transport, trust/entropy/time provenance, target build
configuration, connection deadlines, HTTP parsing, browser bindings and guest
acceptance. No security authority is fabricated by this ADR.


## TLS-1 correction: retained input across write/close (2026-10-26)

The independent [native TLS source audit](../audits/2026-10-26-native-tls-source.md)
identified a high-priority panic: Rustls can retain offsets into the input buffer
for a handshake message fragmented across complete TLS records. The old write
and close paths replaced that buffer with an empty slice. An authenticated peer's
legal fragmented NewSessionTicket therefore caused an out-of-range slice panic.
Disabled resumption does not exempt a client from parsing incoming tickets.

`services/tls/src/lib.rs`, in `Client::drive`, now passes `self.incoming` to every
`process_tls_records` invocation, including write and close. It retains fragments
and applies Rustls's discard count unchanged. There is no panic catcher, buffer
reset, extra copy, new plaintext queue, API change or error-semantics change.
advance already drains available plaintext before yielding WriteTraffic; write
and close append no new input, so revisiting the retained incomplete tail cannot
produce additional plaintext. All ciphertext serialization and original rejected
write ownership contracts remain unchanged.

Exact review scope for the correction: that call site and comment in
`services/tls/src/lib.rs`; fixture configuration and six regression tests in
`services/tls/tests/handshake.rs`; workspace clarification in `services/tls/README.md`;
this ADR; and `services/tls/evidence/tls-1/`. Crypto files, dependency versions,
Cargo manifests/locks, target flags and public API are unchanged by this fix.

Primary executed evidence is in `services/tls/evidence/tls-1/`, from Spark2's
isolated `/tmp/aluminos-tls-fix-NtGa9kpZ`, nightly-2026-10-26, at most eight Cargo
jobs. Only the remote snapshot appends `[workspace]` to its manifest; the parent's
local workspace membership is preserved. `commands.txt` records commands and
exit statuses, `runner-source.sha256` binds the fixed sources/configuration to
these runs, and `local-source.sha256` records the matching local sources and the
unmodified local manifest. `red-source.sha256` records pre-fix library and test
source fingerprints. The red test source differs from the final tests only by
rustfmt formatting. `fix.patch` records the entire production source correction.

- `red-fragmented.log`: regression tests ran before the implementation fix.
  Both complete-record/incomplete-NewSessionTicket cases (then write, then close)
  panic in Rustls with `range start index 49 out of range for slice of length 0`.
  Four partial-record application/KeyUpdate cases pass. Exit 101.
- `green-fragmented.log`: all six cases pass after the fix. The independent
  Rustls/ring server uses `max_fragment_size = Some(32)` to emit actual encrypted
  NewSessionTicket messages across multiple records. The tests deliver one whole
  first record, interleave write (including an empty write) or close, then deliver
  the remainder and real application data. They verify exact request/response
  bytes, original rejected-write allocation, continued traffic and authenticated
  close. Separate ordinary application and real peer KeyUpdate cases split a TLS
  record before interleaving; they do not claim a KeyUpdate handshake message
  fragmented across multiple records. No synthetic record encryption is used.
- `green-existing.log`: the original 13 tests pass (`--skip fragmented_`), including
  certificate/time/name rejection and tampered ciphertext. The six passing new
  cases were not redundantly rerun in this check.
- `x86-fragmented.log`: locked x86_64-unknown-none release library build passes
  with the software crypto configuration. No root build, local build/test, ARM
  freestanding target, VM, agent, policy change or commit was performed.

This closes the reproduced wrapper panic with executed regression evidence; it
is not a new independent review or approval of guest HTTPS/boot trust integration.

## 2026-10-29: bounded TLS 1.3 resumption for owned HTTP managers

The original standalone `Client::new` behavior remains non-resuming. HTTP now
uses an owner-held `ClientCache`: at most eight configurations, each with eight
single-use TLS 1.3 tickets. Keys compare exact DNS name and root bytes plus
time-source and Runtime pointer identity. Sharing the actual Rustls ClientConfig
retains verifier/client-auth identity. Tickets are not persisted across managers
or boots, and shutdown releases cached references. Active sessions retain their
own configs until ordinary retirement. TLS 1.2 and early data remain disabled.

A short `spin::Mutex::try_lock` transaction protects ticket ownership required
by Rustls's Send+Sync store trait. It never waits, calls foreign code, schedules
or allocates; busy storage gives an optional cache miss. The deployed Manager
and all its TLS operations remain on its fixed owner/service CPU after owned
handoff; this introduces no second CPU consumer of Manager state. Evicted secret
destruction occurs after the guard is released. No unsafe source was added.

The extension follows actual Linux fixture negotiation evidence, not merely an
assumption about OpenSSL. Spark-3 real handshake tests cover resumption, changed
trust rejection, clock identity, expiry, eviction and eight-ticket single-use
bounds; existing TLS and HTTP tests pass. A freestanding native4 pilot confirms
server-observed resumption. A follow-up separates `ClientCache::prepare` from
activation: fixed/DNS requests validate configuration before acceptance and
instantiate the handshake on first advance after TCP connects. This allows queued
requests to use newly received tickets. Entropy failure at that later boundary
is an exactly-once terminal error for the accepted request. Prepared cancellation
does not consume a ticket; queue deadlines and FIFO promotion remain unchanged.
See `/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/investigation/tls-resumption01/`.
This extension is not final performance acceptance or a claim of completed
production security review.

## 2026-10-30: public browser origins and RSA verification

Browser origin admission no longer contains a Google/gstatic allowlist or a
build-profile permission bit. Every parsed HTTPS DNS origin uses its requested
port, exact TLS identity and HTTP authority. The sole special route is the
existing exact `aluminos.test` fixture authority, whose authenticated endpoint
and private root remain isolated. The Google diagnostic profile chooses a
workload; it grants no networking permission.

The browser explicitly supplies the versioned Mozilla public CA store described
in `resources/tls/README.md`. This replaces the single GTS R4 public-site root.
TLS's bounded root count grows from64 to256 to fit the complete118-root
snapshot. Roots still enter through `Config::trusted_roots`; unrelated TLS
clients acquire no implicit trust store.

The no_std provider now verifies RSA certificate signatures with PKCS#1 v1.5
SHA-256/384/512 and TLS 1.3 RSA-PSS signatures with digest-sized salt and the
same hashes. It uses checksum-pinned RustCrypto rsa0.9.10 public verification,
strict PKCS#1 DER key decoding and 2048–8192-bit bounds. No RSA private operation,
RSA key exchange, SHA-1 fallback or certificate/name/time exception is added.
Independent OpenSSL fixtures exercise all six algorithms and reject altered,
truncated and mismatched inputs. An in-memory rustls TLS 1.3 server exercises
an RSA-signed chain and RSA-PSS handshake; wrong hostname, forged chain and a
private certificate under public-only roots fail.

These changes remove artificial site restrictions. Remaining protocol scope
(TLS 1.3, X25519MLKEM768 or X25519, ChaCha20-Poly1305 and HTTP/1.1), browser-engine compatibility
and external network availability still determine whether a particular site
loads. Supporting those protocols and engine features is normal compatibility
work, never a reason to reinstate an origin allowlist.
