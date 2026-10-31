# Native HTTP message boundary

`request(method, origin_path, authority, headers, body)` returns an owned HTTP/1.1
request. `Response::feed(authenticated_plaintext)` returns ordered owned
`Headers`, `Body`, and `Complete` events. EOF before completion is an error.
Parser errors are terminal; never deliver events from a failed feed operation.
Earlier body chunks may already have been delivered, so the caller must signal
request failure rather than converting a truncated response to success.

The codec accepts HTTP/1.1 final responses with Content-Length, chunked framing,
HEAD and 204/304 no-body semantics, ASCII fields and identity content encoding.
Unsupported transfer/content coding, informational responses and close-delimited
body framing fail explicitly. Status codes and exact framing remain intact.
Request and response metadata grow through fallible owned allocation, without
fixed method/path/header/field/body ceilings. Streamed body totals use checked
usize arithmetic; `Response::new(max_body, ...)` retains an explicit caller policy.
`BODY_LIMIT` is the compatibility default of `usize::MAX`, not a fixed byte quota.
`Limits::unbounded()` represents absent application deadlines/poll quotas internally
as `None`; its public zero/zero fields select that policy. Explicit finite limits
remain available. All normal browser requests select the unbounded policy and
`Network` timeout `None`, so idle chunked/SSE responses continue until explicit
cancellation or actual transport/protocol failure. Explicit service/probe callers retain their own finite limits.

Ordinary `client::Manager::new`, `worker::Supervisor::new` and `engine::Engine::new`
use actual memory for accepted ownership. The Supervisor's initial request count
reserves storage; it does not cap acceptance. It reserves a terminal before every
admission and returns exact unaccepted Work on allocation failure. Cancellation
still retains ownership until worker acknowledgment and terminal delivery.
`new_bounded` explicitly selects the legacy fixed-resource policy for callers
that require it and for negative regression controls.

Output data targets and preallocated delivery leases provide backpressure.
One already-owned record exceeding the byte target is delivered alone, preserving
its buffer and avoiding permanent rejection. Delivery leases remain bounded by
the actual preallocated native producer reservation; the worker waits for owner
acknowledgments instead of failing requests. An Engine retains one poll batch and
must drain it before polling again. No callback executes under service mutation.
Supervisor admission may allocate under caller exclusion: the heap lock must be
innermost, with no heap-lock-to-supervisor path, reentry, yield or foreign call.
Terminal publication, normal data publication and delivery use reserved storage.

Run in an isolated Spark deployment with pinned nightly and at most two jobs:

```sh
cargo +nightly-2026-10-26 test --locked --offline --manifest-path services/http/Cargo.toml -j2
```

Regressions exercise actual TCP/TLS peers, more than 128 accepted requests and
transports, large owned requests/response metadata and streamed bodies beyond
the former ceilings, cancellation/delivery ownership, native lease backpressure,
and actual allocator rejection at every admission-growth allocation. Raw logs
are preserved in Spark1 `AluminOS-click-regression-s1/artifacts/desktop-click-fix/http-dynamic*.log`.
