# Asynchronous DNS HTTP ownership

`Manager::start_resolving(server_name, authority, port, dns_server, request,
trusted_roots, time, runtime, limits, now_ms) -> Result<RequestId, Error>` uses the
same Network-owned DNS and subsequent TCP connection, existing TLS client and
HTTP parser. Existing `start(Route, ...)` behavior/API is preserved. No ID or
Finish is accepted until authority/request/TLS setup and DNS start all succeed.

A Session owns either a DNS query or TCP connection. Both phases count toward the
same MAX_SESSIONS, deadline and max_polls budget, with one unchanged RequestId.
A terminal DNS result consumes its network query before TCP creation; the
intermediate Unbound state ensures failures cannot cancel a consumed query or
leak ownership. Finish drops whichever live transport is owned. Cancel/shutdown,
network errors, backward/stalled time, DNS error/timeout and HTTP/TLS completion
all retain the existing one-Finish behavior. DNS addresses never replace the
original TLS server_name or HTTP authority. Caller authorizes hostname, authority,
port and selected DNS server; DNS gives no certificate trust or name authority.

Verification on Spark1 only, retained workspace
`/home/crab/Projects/AluminOS-http-dns/source/services/http`:

```sh
cargo test --locked --offline -p aluminos-http -j8
cargo check --locked --offline -p aluminos-http --lib --target aarch64-unknown-none -j8
```

All 11 Manager tests (3 new DNS cases) and 4 existing codec tests pass. ARM no_std
library check passes. The positive test intercepts an actual smoltcp DNS UDP query
and supplies a **synthetic DNS packet**, then drives the existing in-memory TCP
peer and real ring-backed rustls TLS server to a parsed HTTP response. It checks
Host header, authenticated TLS identity, same-ID Headers/Body and exactly one
Finish. It is no external resolution, real Google request or guest acceptance.

Negative tests cover NXDOMAIN, DNS timeout, overall timeout, stalled poll budget,
backward time, device failure, shared DNS/TCP capacity, cancellation, repeated
slot reclamation, shutdown and preacceptance authority/request/TLS/server failure.
All prior direct-route TCP/TLS/backpressure tests remain passing.

The first `--locked` invocation used the root workspace lock, which excludes the
independent HTTP workspace package, and rejected before compilation. That failure
is retained separately. An offline service-specific lock was generated remotely,
then final locked tests/check passed. No local Cargo.lock or unrelated source was
edited, and no local tests/builds or guest run were performed.
