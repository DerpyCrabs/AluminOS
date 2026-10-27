# Authenticated prefix retained independently of terminal TLS error

The native Google run JP2PaAzL reported DecryptError on two large JavaScript
streams. Investigation reproduced the error on Spark1 over actual Linux TCP
using the unchanged custom TLS client, then using rustls's buffered client with
the same custom provider, then with independent ring forced to the same TLS1.3
ChaCha20-Poly1305/X25519/signature policy. Thus native TCP/virtio, the unbuffered
wrapper's ordinary fragment handling and our AEAD primitives are not required
for the observed authentication failure.

The failing later encrypted record has payload length19 (alert-shaped), after
many successfully authenticated records. Its inner type cannot be authenticated;
we do not assert the remote failure's origin or accept that record. Both crypto
providers reject it. Pure ring-server fixtures authenticate10MiB total across
irregular fragment boundaries, 1400-byte/full-size records, peer KeyUpdates and
interleaved sends; a mutated tag remains terminal. Diagnostics never retry or
substitute a verifier. No cryptographic algorithm was changed.

Buffered ring retains successfully authenticated plaintext queued before the
terminal error. Inspecting that prefix established **complete exact HTTP framing**
before the failing later record: gstatic body261429B and Google body1212699B,
matching each declared Content-Length exactly. Our old `Client::advance` discarded
its entire locally accumulated plaintext Vec when a later record failed. A
synthetic deterministic ring fixture reproduces that loss with one43B final HTTP
response plus a deliberately corrupted close_notify in the same advance call.
The body record authenticates; the later close does not; old advance returns only
DecryptError and drops the43B valid prefix. Original diagnostic failures are
retained separately from corrected results.

## API and strictness

`advance_preserving(input) -> Result<Progress, ReadError>` adds
`ReadError { error, plaintext }`. `plaintext` contains only bytes already
successfully authenticated earlier in that call. A failed record contributes no
bytes. Error still sets Client.state=Failed, clears retained ciphertext and ends
all TLS use; the prefix transfers once and cannot be fetched again. Subsequent
advance/write rejects. Existing `advance` maps back to the original Error-only
terminal behavior for API compatibility. Plaintext bounds remain enforced.

This is not clean TLS EOF or TLS success. Application protocols independently
choose whether an already authenticated prefix is useful. The HTTP integration
uses the unchanged strict parser and succeeds only when the complete authenticated
Content-Length body or complete zero-chunk/trailer termination is present, with
no extra authenticated bytes. A later TLS error remains an explicit diagnostic,
and the failed connection is released, never reused. Missing body bytes, missing
zero chunk, modified body record, bad identity/time/chain or malformed framing
cannot become successful completion.

## Tests and actual-host corrected comparison

Spark1 retained runs:
`/home/crab/Projects/AluminOS-tls-sustained/` (original diagnostics and raw captured
public authenticated HTTP) and `/home/crab/Projects/AluminOS-tls-prefix/`
(corrected tests/checks/actual-host reads). Exact public request paths are retained
in requests.txt; diagnostic-handshake.rs.txt records the original remote harness.
This source includes explicit host-only DNS/TCP diagnostics, not native networking.
The diagnostic-lib/aead/crypto-mod text snapshots retain remote-only std tracing
and provider visibility needed for those controls; they are not production
changes. corrected-host-handshake.rs.txt retains the new API's host control.
Raw public HTTP captures remain remotely; local evidence records framing and hashes.

Corrected actual-host reads return both the exact complete authenticated body and
Some(Tls(DecryptError)), with stateFailed. Their bodies match independently
buffered ring byte-for-byte:

- www.gstatic.com:261429B, SHA256
  09c8f009d2caae088ac2c230187c3829dfbc656f1b8c6286edb3e545d772427b.
- www.google.com:1212699B, SHA256
  3e2a51614263f5ba033824cca7d1749f1dd1db71da3359dc8a67dd866ade2622.

`tls-tests.log`: one unit and24 TLS handshake tests pass, including prefix-once,
no bad-record bytes, terminal state and old advance error behavior; all previous
certificate/name/time/entropy/fragmentation tests remain passing. TLS ARM no_std
check passes. HTTP tests/checks are retained in services/http/tests/evidence/
authenticated-prefix/. All builds/tests ran on Spark1 with at most8 jobs per
command; no local build/test or guest acceptance is claimed.

Primary pinned rustls0.23.46 sources:
[unbuffered API and discard contract](https://github.com/rustls/rustls/blob/v/0.23.46/rustls/src/conn/unbuffered.rs),
[record-layer authenticated sequence progression](https://github.com/rustls/rustls/blob/v/0.23.46/rustls/src/record_layer.rs).
The new API preserves authenticated plaintext ownership while keeping their
record verification and failure behavior intact.
