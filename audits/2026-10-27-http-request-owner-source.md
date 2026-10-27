# Native HTTPS request owner source review

Conditional source approval for the finite client manager and TCP release delta;
no consequential source blocker found. Reviewed by the parent, which did not
write these two implementations. The parent-authored HTTP codec is a dependency,
not independently approved by this review. No new tests or guests were run.

`services/http/src/client.rs:90–109` admits a request only after route, limits,
HTTP encoding, genuine TLS configuration and actual TCP connection creation.
IDs advance without reuse. The manager owns Network, so connection identities
cannot be mixed with another stack. Route is explicitly caller-authenticated;
matching the HTTP host to TLS DNS does not authenticate arbitrary endpoint
selection. Logical-to-transport port translation is documented, not implicit DNS.

`client.rs:49–72,173–212` retains encrypted bytes across TCP backpressure rather
than encrypting retries. Plaintext is passed to the existing authenticated TLS
client; response parsing never consumes unauthenticated transport bytes. Request
and response limits, four-session capacity, monotonic deadlines and finite poll
counts bound this layer. Actual entropy, trusted roots and live wall time remain
constructor/caller obligations. Allocation/drop calls require the native mask.

`client.rs:111–155` removes a session before emitting its sole terminal event.
Cancellation, shutdown, driver failure, backwards time and timeout share that
release path. No foreign callbacks run while manager state is borrowed. Events
own their buffers and are returned in per-request order. Earlier delivered body
chunks can precede a later failure, which the browser adapter must report rather
than relabeling as success. `shutdown()` is mandatory to obtain terminal events
before dropping live requests; Drop alone frees storage and cannot call an owner.

`services/network/src/lib.rs:259–264` removes the authentic connection and socket
buffers. Already submitted adapter/NIC frames cannot be recalled. The existing
monotonic local-port allocation prevents old traffic from becoming a later
request's connection. The release API promises neither FIN nor RST delivery.
Finite HTTP Content-Length completion does not require a TLS close_notify; an
incomplete response still fails. This is not support for close-delimited bodies.

Tests contain real rustls server exchanges over the production smoltcp stack and
a model Ethernet device, including 70 KiB requests, cancellation while encrypted
data is pending, six sequential exchanges, status/body preservation, wrong-name
verification, unsupported framing and truncation. Source inspection substantiates
what these cases exercise; it does not turn them into native NIC or browser tests.
The implementer reports eight client cases, four codec cases, four Network cases
and x86 library compilation passing. Command/output excerpts recovered from the
original tool results are retained in `services/http/evidence/client-0071/`;
they are not contemporaneous full log files. No fresh execution or independently
reproduced test result is claimed.

Read-only SHA256 comparison confirms local and Spark3 executed-tree files match:

```text
597f79c67d919945dfa9059e074b05e2e83ed2b7d381e5d3b8d69626719aa00c  services/http/src/client.rs
a338d1a56d1fe9dd483b310efdab108b464b60f573fcf0be1ee2ec3109552fbd  services/network/src/lib.rs
a7f2fa887777fdda50118652f628301f38ce5fdfdaaca371015ee7e205b8a92d  services/http/tests/client.rs
```

Both production crates forbid unsafe code. Native callback ordering, request-ID
translation, URI admission, cancellation of already queued browser events and
rendered HTTPS evidence remain binding/guest acceptance requirements. No full
browser, arbitrary DNS, general HTTP, ARM or performance acceptance follows.
