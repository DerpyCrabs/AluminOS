# ADR0071: Persistent bounded native HTTPS requests

Current admission correction (2026-10-31): ordinary constructors now use actual
memory-backed ownership rather than the historical fixed TCP/DNS/session/request
quotas below. Explicit `new_bounded` constructors preserve fixed-resource policy
and regression controls. TCP local ports are reused only after Closed/explicit
abort, with monotonic connection identities. All nonzero 16-bit source ports are
available; distinct remotes may share a port, while live/TIME_WAIT exact tuples
and listener endpoints stay occupied.
HTTP metadata/body defaults have no fixed byte ceiling, and output backpressure
preserves owned buffers and terminal reservations. See the service READMEs and
executable growth/allocation/lifecycle regressions for the current contract.
All normal browser applications select absent HTTP deadline/poll policies and
absent TCP connect/inactivity timeouts; service/probe finite policies remain explicit.

Status: accepted implementation boundary, 2026-10-27.

## Context

ADR0054's accepted guest exchange demonstrates native NetworkDevice → Network
TCP → TLS → authenticated HTTP. ADR0069 supplies the independently tested HTTP
message codec. A browser needs a persistent owner with request identity,
cancellation, bounded work, and owned results; repeating the boot-only exchange
or inventing a successful fetch cannot satisfy that dependency.

## Decision

`services/http::client::Manager` owns the real Network, at most four sessions,
and monotonically increasing, opaque request IDs scoped to that manager. IDs
are never recycled. Network's existing finite local-port budget still applies
(16,384 connections per Network lifetime); exhaustion is explicit. The service
has no POSIX, file descriptor, socket ABI, IPC, architecture configuration, unsafe
code, foreign callbacks, scheduler or platform imports.

`start` consumes method, origin-form path, headers and body, validates/encodes them
with the unchanged HTTP codec, constructs the actual TLS client, and opens actual
TCP. An error rejects before acceptance, without an ID or completion event.
Successful acceptance yields one `Finish` via `poll`, `cancel`, or `shutdown`.
Every terminal path removes the session, drops TLS/request/ciphertext/parser
storage and releases its TCP slot. Repeated cancellation produces no event.
Before dropping an owner with live requests, the caller must invoke `shutdown`
and deliver its terminal events. Drop frees storage but cannot deliver events
without a caller. Completed owners remain usable for subsequent requests.

A `Route` is an explicit caller-authenticated association of DNS server name,
HTTP authority, and IPv4 TCP endpoint. The service checks that the authority host
matches the TLS name and that any logical authority port is nonzero u16 decimal.
It performs no DNS lookup and invents no routing authority. The caller must
approve the entire URL-to-route mapping; arbitrary endpoints from untrusted URLs
must never be promoted to reviewed routes. Logical port and transport port may
differ: the fixture's `https://aluminos.test/aluminos`, Host `aluminos.test`, maps
to the authenticated launch endpoint `10.0.2.2:8443`. This is explicit port
translation, not an assumption that an arbitrary endpoint authenticates a URL.
TLS validates the named peer with caller-supplied DER roots, the exact existing
`&'static dyn TimeSource` and `&'static Runtime` APIs, and fresh secure entropy.
No fixed production clock, entropy, root, endpoint or successful response exists.

One poll executes one bounded NetworkDevice pass and at most one send, receive,
TLS advance and application-record encryption per live request. A deadline in
real caller monotonic milliseconds and a finite poll allowance bound each
request, including when the caller's clock stops. Backward time and driver errors
terminate affected live work. Request/response codec limits, four sessions,
262,144 pending ciphertext bytes per session, Network's fixed queues and TLS's
existing input/output/step limits bound retained work. Results are drained on
every poll rather than accumulated in an unbounded service event queue.

Ciphertext is split into Network-sized buffers and retained unchanged through
WouldBlock. Retrying TCP never encrypts plaintext again. TLS advancement waits
for pending ciphertext to drain. Large encoded requests are encrypted one TLS
application record at a time. Headers and body chunks come only from actual
TLS-authenticated plaintext parsed by the existing codec. `Finish(Ok)` reports
complete HTTP framing, not successful HTTP status (404 is still a 404 response).
A completed finite response ends locally immediately, without waiting for peer
TCP FIN or TLS close_notify; incomplete TLS EOF or HTTP framing is failure.

`Network::release` is a narrow explicit abort/removal of a connection and its TCP
buffers, preserving the spent ID/local port. It makes no FIN/RST delivery promise.
Already queued adapter/NIC frames cannot be recalled; port nonreuse isolates them
from later sessions. Completion and cancellation do not wait for peer teardown.

## Ownership and integration contract

Caller serializes access and holds the platform allocator/IRQ-mask contract
across construction, all calls, every allocation and drop, rejected owned inputs,
and returned events. This safe generic layer cannot acquire an architecture IRQ
mask. Results are owned `Headers`, `Body`, `Finish` values returned after service
mutation; no foreign callbacks run inside this layer. The browser adapter later
queues these on the existing engine owner. It must preserve per-request order,
deliver the terminal once, and obey its own bounded queue/teardown rules.

## Finite scope

Content-Length response framing only, with the codec's existing HEAD/204/304
semantics. Chunked transfer, close-delimited bodies, compressed content,
informational responses, HTTP/2/3, upgrades, redirects-as-policy, cookies,
automatic retries, connection pooling, arbitrary DNS and client certificates
are unsupported or remain caller policy. No new codec behavior or TLS policy is
introduced. This is the native request dependency, not a claim of complete
browser networking or a replacement for browser host integration.

## Verification

Spark3 only, at most eight Cargo jobs. Red-first missing-client-module test;
real production Network/TLS/codec linked into host tests with model Ethernet and
an actual certificate-authenticated rustls server. Cases cover real status and
body, a multi-record owned request under NIC/TCP backpressure, cancellation,
capacity, ID/slot reuse, time and poll deadlines, device error, wrong certificate
name, unsupported framing/compression and truncated body. Existing codec tests
remain unchanged. A narrow Network release test verifies stale handles and
slot reclamation. x86_64-unknown-none library build checks the production service
and its actual dependencies; no local builds/tests, VMs or ARM guest builds.

Observed on Spark3 in `/home/crab/Projects/AluminOS-runs/http-client-0071`:
eight client cases passed (six initial suite cases plus targeted sequential and
mid-transfer cancellation additions), all four unchanged codec tests passed,
and all four Network tests passed. The x86_64-unknown-none `cargo build --lib`
completed with the actual Network and TLS dependencies and the existing x86
software-crypto cfg settings. These are service/model-device results, not a
new native guest or browser end-to-end run.
