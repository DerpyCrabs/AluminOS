# Exact HTTP framing before terminal TLS failure

The manager uses Client.advance_preserving and feeds only its authenticated prefix
through the unchanged HTTP parser. Only an exact complete Content-Length body or
valid complete chunked body can succeed. If a later record fails TLS authentication
in that same batch, a separate Event::TlsFailure{id,error} is emitted **before**
the sole successful Finish. It is a diagnostic, not another completion or C++
callback. The TLS client staysFailed and the connection is released, never reused.
Parent logs/skips the diagnostic before terminal IdMap removal. Incomplete-body
errors remain in the failed Finish rather than producing a second diagnostic.

Spark1 focused tests:17 manager/client tests and7 codec tests pass. New cases use
the existing actual rustls TLS fixture over synthetic in-memory TCP:

- Complete Content-Length and complete zero-chunk responses, then deliberately
  corrupted close record: exact authenticated hello body, one TLS diagnostic and
  one successful Finish, followed by clean new-request ownership.
- Incomplete Content-Length or missing zero chunk plus corrupt close: failed
  Finish with original TLS error, no synthesized completion.
- Corrupt body record: no Headers/Body from unauthenticated bytes.
- Authenticated extra bytes after declared body: strict HTTP error.

All existing DNS, admission-queue, timeout, cancellation, name, backpressure and
codec tests remain passing. ARM no_std library check passes. Final logs are here;
source hashes and original/corrected actual Google-host evidence are in
services/tls/tests/evidence/authenticated-prefix/. These fixtures establish no
native guest Google or clean TLS shutdown claim.
