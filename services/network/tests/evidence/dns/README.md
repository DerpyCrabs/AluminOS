# Bounded IPv4 DNS service evidence

Spark1 only, retained workspace `/home/crab/Projects/AluminOS-dns/source`.
One adapter test and seven integration tests pass, including all four existing
TCP cases and three new DNS cases. `test-locked.log` is the final run with the
repository's exact Cargo.lock, `cargo test --locked -p aluminos-network -j8`.
No repository Cargo.lock change is required or made. The earlier `test.log` used
a fresh minimal-workspace lock; it remains separately retained. Compiler and
final source/lock hashes are alongside the logs. No local test or guest run.

DNS packet tests are **synthetic in-memory Ethernet/ARP/UDP transport tests**.
They exercise actual smoltcp DNS request encoding/response parsing through the
same Network poll and adapter as a concurrent TCP connection. The returned test
address and response are fabricated peer data, not host resolution or real
Google connectivity. NXDOMAIN is likewise an explicit synthetic peer reply.
Other cases verify query capacity, cancellation/reclamation, stale IDs,
start-relative timeout, malformed names/server and backwards-time rejection.

Production uses pinned smoltcp 0.14.0 `socket-dns`, one single-query DNS socket
per explicit server, at most four sockets, and 10,000 ms deadlines measured from
start (including busy-device time). Poll remains the existing bounded driver/
stack/TX pass; no worker/thread or host resolver was added. Terminal result or
cancellation drops the socket and permanently invalidates the opaque ID.
Callers consume/cancel queries to reclaim capacity; pending returns `Ok(None)`.
One acceptable unicast IPv4 answer is returned; empty/failed answers fail closed.
ASCII hostnames only, with optional trailing dot; callers perform IDNA conversion
before this API if needed. No DNS cache, search domains or TCP DNS fallback.

[smoltcp 0.14.0 primary DNS source](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/socket/dns.rs)
defines start/query-result/cancel and built-in UDP retries. Service deadlines
also bound queries before any packet is sent. Tests enable socket-udp only as a
dev dependency to provide the synthetic DNS peer; production does not add a UDP
application socket API. Config and existing TCP behavior are preserved.

DNS answers provide routing data, not trust. Parent TLS must verify the original
requested hostname and certificates. Parent owns QEMU DNS server selection,
HTTP-manager integration and actual external HTTPS/Google acceptance.
