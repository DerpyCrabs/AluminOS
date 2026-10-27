# Fixed-route queued HTTPS admission

`Manager::start_queued(route, request, trusted_roots, time, runtime, limits,
now_ms) -> Result<RequestId, Error>` has the same parameters as immediate start.
It accepts a fully validated owned fixed Route into the existing bounded FIFO.
There are at most four live transports and32 total accepted requests, shared with
queued DNS requests. Immediate start retains its four-request capacity semantics.
No DNS lookup is made for a fixed route. The authenticated server name, authority
and endpoint (including reviewed logical/transport port translation) are retained.

Only the queued target changes: fixed endpoints promote with Network.connect;
DNS targets use the existing Network.start_resolve_ipv4 path. Both use the same
FIFO, acceptance-relative deadline/poll budget, ID ownership, cancellation,
shutdown and promotion failure behavior. TLS and request validation occur before
ID acceptance, including while all four transport slots are full. Invalid fixed
endpoint/time likewise reject before acceptance. Promotion does not reset limits.

Focused Spark1-only verification, retained workspace:
`/home/crab/Projects/AluminOS-fixed-route-queue/source/services/http`.

```sh
cargo test --locked --offline --test client queued -j8
cargo test --locked --offline --test client cancellation_capacity -j8
cargo test --locked --offline --test client rejects_unbound_authority_and_accepts_attested_port_translation -j8
```

All five queue tests pass (two new fixed-route cases and three existing DNS queue
cases), plus immediate capacity/cancel and authenticated route/port translation
regressions. Eight fixed-route requests promote in FIFO waves through four real
rustls TLS peer connections on synthetic in-memory TCP, completing exactly once.
The test checks that no DNS UDP packet is emitted. Negative cases cover full-pool
request/TLS/endpoint/time/authority validation, shared DNS/fixed capacity, timeout
while queued, stalled poll budget, cancellation, capacity rejection and unique
shutdown completion. Existing queued DNS promotion tests also remain passing.

These are synthetic transport/TLS fixtures, not native guest Speedometer runtime
or a benchmark result. No local tests/builds or full kernel build were performed.
No DNS, TLS, kernel, fixture-authority or launch-profile implementation was changed.
Parent integrates the fixed-route queued API for the reviewed fixture branch.
