# Native network service

Memory-backed direct-call ARP/IPv4/TCP over `aluminos_net::NetworkDevice`.
See [ADR0048](../../adr/0048-native-network-stack.md) for the exact public API,
ownership, limits, trusted dependencies, integration requirements and evidence.

In an isolated Spark source deployment:

```sh
cd services/network
cargo +nightly-2026-10-26 test --locked -p aluminos-network -j2
cargo +nightly-2026-10-26 build --locked -p aluminos-network --release --target x86_64-unknown-none -j2
```

Tests use a separate actual smoltcp peer and simulated Ethernet, never host OS
sockets. No guest or HTTPS result is claimed. Production callers must supply
actual entropy, monotonic time, static routing and the same real owned NIC.

Ordinary `Network::new` grows TCP and DNS ownership from actual memory.
`new_bounded` explicitly selects the old four-connection/four-query policy for
fixed-resource callers and regression controls. DNS queries share growable
smoltcp query storage per resolver; DNS hostnames (253 bytes) and labels
(63 bytes) remain protocol validation. TCP source ports traverse the complete nonzero 16-bit namespace. Different
remote endpoints may reuse a source port; live/TIME_WAIT exact four-tuples and
local listener endpoints remain occupied. Closed/explicitly aborted sockets
release their ports; connection identities remain monotonic and never repeat.
A temporarily full exact-tuple port namespace yields `WouldBlock`, not lifetime exhaustion.
Config `connect_timeout_ms=0` selects no service connection/inactivity timeout;
smoltcp receives `None`. Finite explicit configurations retain their deadlines.
All normal browser requests select the absent-timeout policy.
Owned metadata and TCP buffers use fallible reservation; smoltcp's owned socket
and query storage itself uses its allocator contract and can still fail on real
memory exhaustion.

ARM-native regressions include 129 concurrent TCP and DNS operations, exhaustive
nonzero port traversal, and two complete namespace crossings with actual peer
traffic proving same-port/different-remote demultiplexing. Raw output is in
Spark1 `AluminOS-click-regression-s1/artifacts/desktop-click-fix/network-port-tuples01.log`.
