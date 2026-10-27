# Native TLS, entropy and boot HTTPS source review — 2026-10-26

Disposition: **changes required: one high-priority correctness blocker (TLS-1)**.
The blocker was reported to the parent before this report was completed. This is
an independent, bounded source review, not a full cryptographic audit or approval
of kernel HTTPS, browser, performance, guest execution, v3 launch minting, or any
future clock authority. Only this audit file was written. No builds, tests, VMs,
or additional agents were run. Runtime/harness/xtask changes are excluded.

Reviewed: `services/tls/src/`, its manifests, lockfile, target config, tests,
provenance and saved evidence; ADR0050; `arch/x86_64/entropy.rs`, its seven collector
tests and ADR0051; `kernel/src/boot_https.rs`, its three host tests and retained
Spark 3 logs. Relevant pinned dependency source was read to resolve API contracts.
The adjacent network service ownership pattern and x86 `boot_state.rs` CPUID
pattern were consulted. This review applies to the source hashes below.

## TLS-1 — empty replacement input can panic after a fragmented handshake record

**High; blocks source approval of the TLS wrapper.** Locations:
`services/tls/src/lib.rs:184–191`, called by `write` at line 150 and `close` at
line 160. These paths substitute an empty slice for `self.incoming` when invoking
`process_tls_records`. Rustls's unbuffered deframer can retain offsets into that
incoming buffer even after the wrapper has drained all complete TLS records.
A complete TLS record is not necessarily a complete handshake message.

Source-derived trigger (not executed in this review):

1. Complete an authenticated TLS 1.3 handshake.
2. Receive a valid encrypted handshake record containing the first fragment of
   a NewSessionTicket, with its remainder in a subsequent TLS record. Feed only
   the first record to `advance`. TLS handshake-message fragmentation is legal;
   disabled resumption does not disable parsing incoming ticket messages.
3. Rustls retains the fragment and its nonzero `outer_discard`, then yields
   `WriteTraffic` because application writes are allowed. The wrapper returns
   `Connected`, retaining the fragment in `self.incoming`.
4. Call `write` (even with empty plaintext) or `close` before the remaining record
   arrives. `HandshakeDeframer::progress()` initializes `BufferProgress` from
   that retained offset, but the wrapper supplies a zero-length slice.
   `ConnectionCore::process_more_input` slices
   `buffer[buffer_progress.processed()..]`, which panics.

Pinned Rustls 0.23.46 source chain:
`src/msgs/deframer/handshake.rs:77` (`progress`),
`src/conn/unbuffered.rs:52` (`process_tls_records_common`),
`src/conn.rs:1019` (`process_more_input`). The post-handshake state accepts
NewSessionTicket in `src/client/tls13.rs` (`ExpectTraffic::handle`). This is not
an unauthenticated certificate bypass; an authenticated peer can trigger a panic,
and normal legal fragmentation plus caller scheduling can expose it. A panic
also bypasses the wrapper's Result-based transition to `Failed` and its promised
return of rejected plaintext ownership. Its wider impact depends on the eventual
kernel panic/unwind boundary, which is not approved here.

Required correction: preserve the input-buffer/deframer invariant on **every**
parser invocation, including both write and close paths. Do not simply catch the
panic or discard retained input. Any redesign must retain authenticated received
plaintext and keep output serialization and original rejected-write ownership.
Required subsequent regression coverage: complete TLS records carrying incomplete
post-handshake messages, then interleaved write and close; verify no panic, no
plaintext loss, and either valid continued traffic or an explicit terminal error.
Include a partial ordinary application record to distinguish record fragmentation
from handshake-message fragmentation. Existing 37-byte TCP fragmentation tests do
not exercise this interleaving: their exchange helper drains received wire chunks
before making application writes.

## Cryptographic glue and authentication findings

No additional consequential defect was found in the finite provider glue examined.
This is not a recursive review of the underlying cryptographic primitives.

- `crypto/aead.rs` appends the inner content type before encryption, uses a
  16-byte Poly1305 tag and authenticates the TLS ciphertext length including
  overhead. It uses Rustls's 12-byte `Nonce::new(iv, seq)` and TLS 1.3 AAD helper;
  these encode the padded big-endian sequence XOR IV and the application-data /
  legacy-0x0303 / length header. Decryption returns only after tag verification,
  then invokes Rustls's authenticated inner-type/padding removal. A tag error
  propagates rather than exposing the modified scratch buffer. These choices
  agree with [RFC8446 §§5.2–5.5](https://www.rfc-editor.org/rfc/rfc8446.html#section-5.2).
- Rustls owns independent read/write sequence numbers, resets them on key changes,
  and limits writes before exhaustion. The provider's `u64::MAX` confidentiality
  limit for ChaCha does not disable Rustls's soft/hard send limits. Local glue
  does not invent sequence numbers or reuse an IV with a locally reset counter.
  Receive accounting, key updates and protocol ordering remain trusted Rustls
  behavior; this review does not certify boundary behavior after 2^64 records.
- `hash.rs` preserves SHA-256 transcript state when cloning/forking. `hmac.rs`
  clones the keyed HMAC state and concatenates first/middle/last in order, with
  32-byte output. Rustls `HkdfUsingHmac` supplies extract/expand, the zero-salt
  handling and 255-block limit; TLS labels/key scheduling remain Rustls-owned.
- `crypto/mod.rs` obtains fresh 32-byte X25519 seeds through the caller entropy
  callback for each exchange; scratch is zeroized on both success and failure.
  The Dalek zeroize feature is enabled. Peer keys must be exactly 32 bytes and
  a noncontributory shared secret is rejected before HKDF. `StaticSecret` is
  used as the owning secret type, not as a reused static key. ClientHello randoms
  also use the callback. No fallback PRNG or timestamp seed was found.
- `verify.rs` binds the P-256 public-key and ECDSA/SHA-256 algorithm identifiers,
  parses SEC1 keys and DER signatures, and calls P-256's message verifier. The
  pinned ECDSA implementation hashes the message using the curve digest before
  verification; it is not treating the input as an already-hashed digest or
  accepting unverified signature bytes.
- `Client::new` uses explicit provider/time and standard root verification,
  not a dangerous verifier. Rustls/webpki verifies the chain to caller roots,
  CA/path/name constraints and server-auth usage, validity and DNS identity;
  CertificateVerify and Finished remain in Rustls's handshake state machine.
  Root certificates are trust anchors, not evidence of their own authority;
  trust-anchor treatment is not a promise to check root self-signatures or root
  validity. OCSP/revocation policy is not implemented, as disclosed by ADR0050.
- Only TLS 1.3, ChaCha20-Poly1305/SHA-256, X25519 and P-256 signatures are admitted.
  Resumption and early data are explicitly disabled. DNS identity is supplied
  independently of TCP routing; HTTP/1.1 is the only offered ALPN. No insecure
  fallback was found. This can serve a matching host HTTPS endpoint, not arbitrary
  public-Web algorithm compatibility.

## Ownership, terminal state and transport obligations

Outside TLS-1, the wrapper copies authenticated borrowed records into owned output
before applying Rustls's discard count, including the per-record addition. Parser
errors discard the entire call's accumulated plaintext/output and set `Failed`.
Capacity/unsupported-state failures also prevent reuse. Preflight write rejections
return the same owned allocation; write capacity rejection does not poison an
otherwise connected client. Partial ciphertext stays owned by the client.

`TransmitTlsData::done` is acknowledged internally after bytes are encoded into
owned output, before actual TCP delivery. This is sound only under the documented
caller contract: retain and send all returned ciphertext exactly once, in order,
before later output; abort on loss/cancellation rather than re-encrypting plaintext.
`Connected` is local handshake completion, not peer receipt of the client Finished.
A network WouldBlock requires retaining the ciphertext and its send offset. The
wrapper itself has no TCP backpressure queue. Guest integration remains unreviewed.

Local close prevents application writes but does not make raw TCP EOF clean.
`transport_eof` requires authenticated peer close; errors never become clean EOF.
`PeerClosed` cannot return to `Connected`, and `Failed`/`Closed` reject advances.
After an error the wrapper does not expose Rustls's queued fatal-alert ciphertext;
the adapter must terminate transport and cannot retry that Client. This sacrifices
alert delivery, not authentication. Input, output and loop limits are explicit
fail-closed limits, not universal bounds on allocator use or certificate work.

## Entropy and boot/time boundary

`arch/x86_64/entropy.rs` matches the declared CPUID leaf-1 ECX-bit-30 gate, with a
maximum-leaf check and empty-request fast path. One asm block captures RDRAND and
SETC with separate output operands; no `pure`/`preserves_flags` promise appears.
The collector grants exactly ten total attempts per word, accepts a successful
zero, handles a short final chunk and clears the **entire** output on unsupported
or exhausted-source errors. Callers must propagate those errors; zeroed output is
not a seed. This matches the carry/availability semantics of the
[Intel DRNG guide §§3.3.1, 5.1–5.2.3](https://www.intel.com/content/www/us/en/developer/articles/guide/intel-digital-random-number-generator-drng-software-implementation-guide.html).
Ten total attempts is the explicitly chosen bound, not a claim of ten retries
in addition to the first attempt. The bound is on instruction attempts, not VMM
or host-system-call latency.

The reviewed QEMU 8.2.2 source routes RDRAND through `qemu_guest_getrandom` and
maps success/failure to CF. The nondeterministic path reaches the crypto provider;
explicit seeding instead chooses GLib deterministic randomness, and replay can
return previously recorded bytes. The platform provider uses configured host
getrandom or device randomness. Thus CPU/VMM/host/build/launch trust is essential;
CPUID and CF do not attest entropy quality. Source comparison does not identify
which provider was linked into an actual admitted VMM binary. ADR0051's future v3
requirements to enable RDRAND and exclude seed/replay and configuration injection
remain parent integration gates; neither v3 minting nor guest entropy is approved.

`kernel/src/boot_https.rs` owns all copied boot data: an exact little-endian u64
in 1..=253402300799, nonempty root bytes up to 16384, and exactly 32 lowercase hex
nonce characters. It checks length before copying, returns borrowed views only
into its own storage, and bounds time addition. The nonce is 32 hex characters,
not 32 random bytes; parsing proves neither randomness nor freshness. Root bytes
are not DER-validated by this parser (the host test intentionally uses dummy
bytes). DER/trust-anchor parsing belongs to TLS and root authority to the caller.

The parser's `unix_seconds(elapsed_ns)` is arithmetic only. It cannot establish
freshness, rollback resistance, monotonicity, calibration, the anchor epoch or
trust in supplied elapsed time. A frozen or replayed boot timestamp can remain
format-valid. **Actual trusted current time is a caller precondition.** Rustls
samples the callback during verification and rejects unavailable time; that does
not authenticate the callback. Host time plus a trusted CPU epoch remains under
investigation and receives no approval here. The existing HostBootstrap's lack
of Send/Sync is not a reason for an unsafe implementation: planned TLS callbacks
must use separately synchronized atomics/architecture entropy, as specified by
the parent. No unsafe Host Send/Sync exemption is granted.

## Dependency configuration and provenance

Direct runtime pins are rustls 0.23.46 (`custom-provider`), chacha20poly1305 0.10.1
(`alloc`), sha2 0.10.9 (`force-soft`), hmac 0.12.1, x25519-dalek 2.0.1
(`static_secrets`, `zeroize`), p256 0.13.2 (`ecdsa`), and zeroize 1.8.2; all disable
default features. Host-only additions are rustls `std`/`ring`, rcgen 0.14.5 and
getrandom 0.2.16. The lockfile also includes rustls-webpki 0.103.16,
rustls-pki-types 1.15.1, curve25519-dalek 4.1.3, chacha20 0.9.1, poly1305 0.8.0
and ecdsa 0.16.9. Lockfile presence of ring does not itself mean production enables
ring; feature unification in the eventual parent build must preserve this split.

The three required x86 cfgs are exactly `poly1305_force_soft`,
`chacha20_force_soft`, and `curve25519_dalek_backend="serial"`; SHA-256 also requires
its software feature. Their selection branches were inspected in pinned sources.
They are in `services/tls/.cargo/config.toml`, **not** the root `.cargo/config.toml`.
Cargo dependency-local configuration is not inherited. Before kernel consumption,
the parent must propagate them without dropping the kernel's existing target
flags. Standalone x86 compilation is not evidence that root integration does so.
This is a known integration prerequisite, not a second defect in the standalone
library scope.

The original [Rustls provider-example v/0.23.35 sources](https://github.com/rustls/rustls/tree/v/0.23.35/provider-example/src)
were fetched into memory and SHA-256 compared with `UPSTREAM.md`; all match:

- aead.rs: `10135c794615e5bc878b63f660bf069309602180299ff6ee806b32f14418eaf6`
- hash.rs: `c75f6ee4184a97b4371c0c1cb5cca2a4ced5e5bc74e84b4ced706f18c35fa1cc`
- hmac.rs: `5fd2c1709a9339021ecd8167d7a6d7f13ec22cbe310d809fd9b6adf5f5ae7cb4`

The local hash/HMAC files are identical; AEAD differences remove TLS 1.2 code and
its imports. The retained MIT license matches upstream. The example is provenance,
not a cryptographic endorsement.

Published `.crate` archives from `static.crates.io` were hashed in memory for the
13 runtime/crypto packages named above (seven direct plus the six listed
transitives); **all matched Cargo.lock**. Cached `src/` files for rustls, webpki,
pki-types, ecdsa, p256, x25519-dalek and chacha20poly1305 were also compared byte for
byte against those archives: 107/30/25/8/17/2/2 files respectively, no mismatches.
This is a selected provenance check, not an advisory scan or whole-graph audit.

Local retained `/tmp/qemu-8.2.2` files were compared against the
[upstream v8.2.2 source](https://github.com/qemu/qemu/tree/v8.2.2), all identical:

- target/i386/tcg/int_helper.c: `e61aa421c33fc3495cb84ca6d2c1a5ad2511c74946fca47aa744b08c542cfc3b`
- util/guest-random.c: `4f0598bfe3d49932c7f2ec561f59831d404be7f6220b46055b0287d2ec0b9e50`
- crypto/random-platform.c: `76477ff2cfe38d93ae2ef095f8b17457739539eb91a3e2ee5801b2eaa7c0d669`

This confirms the source explanation, not equivalence to the remote patched QEMU
binary or its launch. Those require the parent's retained artifact/launch chain.

## Retained evidence and exact unsafe ceilings

TLS `green.log` reports 13 passing host tests; `behavioral-red.log` reports the
valid-handshake failure with BadSignature under the rejecting mutation;
`restored.log` reports that test passing. `x86-simd-failure.log` records the
rejected default backend compilation, and `x86.log` records release compilation
finishing. The x86 success log itself does not print the complete command/flags;
those are supplied by ADR0050 and config. None of these logs is a kernel link or
host-network HTTPS run: the TLS tests use owned in-memory transport and a separate
Rustls/ring server. They are meaningful interoperability and negative-authentication
evidence, but have no retained source-hash manifest binding the current TLS files
to the run, and do not cover TLS-1.

ADR0051's source/test hashes match current bytes exactly:
`1e7f4fb4c05a4d8aeb7bf14ab594bcba590bdccfa3d3120ce2fd9ae65be2a22e` and
`74db798703834e26495d3f6a00d43190f603d32513a73be6ce6758509654a7c4`.
Its seven-test and freestanding link/disassembly claims refer to remote
`/tmp/aluminos-entropy-MGxRSn`; those remote logs were not independently read in
this review. Do not upgrade the ADR's reported results into reviewer-run evidence.

`target/remote-evidence/spark-3/boot-https.Bue9k5/green.log` reports three passing
host parser tests; `red.log` is a missing-source compile failure, not an executed
negative assertion. Test source checks owned copying, format rejection and upper
time overflow. These logs also lack a source-hash manifest. They establish no boot
trust, current-time authority, kernel execution or host HTTPS request.

Exact first-party unsafe ceilings for this scope, counted from source (blocks /
unsafe functions / unsafe impls / asm invocations):

- `services/tls/src/lib.rs`: **0 / 0 / 0 / 0**, with crate-wide `forbid(unsafe_code)`.
- `services/tls/src/crypto/mod.rs`, `aead.rs`, `hash.rs`, `hmac.rs`, `verify.rs`:
  **0 / 0 / 0 / 0 each**.
- `arch/x86_64/entropy.rs`: **1 / 0 / 0 / 1**. The sole block is CPUID-gated RDRAND/SETC.
- `kernel/src/boot_https.rs`: **0 / 0 / 0 / 0**.
- `services/tls/tests/handshake.rs`, `tests/architecture/src/entropy_tests.rs`,
  `tests/boot-https/src/lib.rs`: **0 / 0 / 0 / 0 each**.

These ceilings do not include or exempt dependency unsafe code, architecture
exports elsewhere, or future integration. No policy file was changed.

## Reviewed source fingerprint

SHA-256 at review time (changes require reassessment of affected findings):

```text
98a088399d101670f64abe402cf0727983c33cdcd66d634bcb245e13fd085048  services/tls/src/lib.rs
e532bf108758a5081d4b302f3e45389d517580a965a67bc768f8dbf5ea60285e  services/tls/src/crypto/aead.rs
c75f6ee4184a97b4371c0c1cb5cca2a4ced5e5bc74e84b4ced706f18c35fa1cc  services/tls/src/crypto/hash.rs
5fd2c1709a9339021ecd8167d7a6d7f13ec22cbe310d809fd9b6adf5f5ae7cb4  services/tls/src/crypto/hmac.rs
7a8493f776f4123b0d79d3cdc92d677095a492c27d5871ae79087862b4e4a12c  services/tls/src/crypto/mod.rs
2d2ba65292c474f3341b0c76f4270b6d12abdc0152c97c082a1857da32db8aec  services/tls/src/crypto/verify.rs
bb55ce24c892964a0c5958b17722e8bc4b0db427b223e22a8e75784cfa91cb07  services/tls/Cargo.toml
c08142de52faa9b18d1aafa8eea668cfc105c53e22fc6597f37aa49570f9ea0f  services/tls/Cargo.lock
0449a994792349649f21dd35427be602e1cbc5cfcf03f374257d44b8f2a7644f  services/tls/.cargo/config.toml
3e11317102fd3c6e46b43771869609b2deb4ec623bcb05b653ad124c36cb7b84  kernel/src/boot_https.rs
484c1cc249c7c2849d6cbb4acd69829202d699eb95f9a5150d1ba9575924ee28  tests/boot-https/src/lib.rs
```
