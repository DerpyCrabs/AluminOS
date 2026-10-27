# Native network service

Bounded direct-call ARP/IPv4/TCP over `aluminos_net::NetworkDevice`.
See [ADR0048](../../adr/0048-native-network-stack.md) for the exact public API,
ownership, limits, trusted dependencies, integration requirements and evidence.

This is a standalone workspace. In an isolated Spark2/3 source snapshot:

```sh
cd services/network
cargo +nightly-2026-10-26 test --locked -j8
cargo +nightly-2026-10-26 build --locked --release --target x86_64-unknown-none -j8
```

Tests use a separate actual smoltcp peer and simulated Ethernet, never host OS
sockets. No guest or HTTPS result is claimed. Production callers must supply
actual entropy, monotonic time, static routing and the same real owned NIC.
