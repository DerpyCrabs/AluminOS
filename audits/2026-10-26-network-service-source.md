# Native TCP service source review — 2026-10-26

Disposition: scoped source approval for later x86 integration; no consequential
blocker found. This reviewer did not implement the service. No new builds/tests
or guests were run. Saved four-test and x86-library logs were inspected; they
establish the simulated Ethernet experiment, not real guest networking or HTTPS.

- `services/network/src/lib.rs:24` requires caller routing, entropy seed and
  timeout; no QEMU addresses or native POSIX ABI occur in the implementation.
  The seed is explicitly not a TLS RNG. Real entropy and monotonic time remain
  integration requirements.
- `lib.rs:139` rejects backwards time. Connections retain socket buffers and
  monotonic identities; at most four active slots and 16,384 distinct local ports
  are admitted. Reclaimed closed slots do not reuse handles. Handles are scoped
  to the issuing Network by API contract, not an authorization capability.
- `lib.rs:213` retains an owned failed write and checks entire enqueue capacity.
  Received data is copied into a new owned vector; no smoltcp borrow crosses the
  service call. `lib.rs:262` bounds actual driver work, retains unsent frames on
  Busy, and surfaces hard device errors. Deadline expiry aborts the connection.
- `services/network/src/adapter.rs:8` bounds RX/TX queues to eight frames and
  stack tokens to sixteen. RX overload deliberately drops Ethernet frames;
  transport retransmission remains smoltcp's job. Tokens borrow the private
  adapter, and transmitted length relies on the trusted configured Ethernet MTU.
  There is no DMA pointer, mutable shared service escape, unsafe code or
  architecture conditional in the first-party service.

The real two-interface tests in `services/network/tests/tcp.rs` exercise ARP,
TCP handshake, exact request/response bytes, backpressure, FIN, actual peer RST,
capacity, timeout and stale handles. Saved behavioral corruption fails the
handshake; restored source passes. This is useful protocol evidence without
claiming NIC or firmware admission.

Trusted dependency admission is the exact smoltcp 0.14.0 and transitive lockfile
closure recorded by ADR0048. It is not an unsafe-code exemption for future
first-party files. Exact first-party unsafe ceilings: lib.rs **0**, adapter.rs
**0**, tests/tcp.rs **0**. Root lock/workspace integration remains separate.

Before guest use, caller must retain the real NativeNet owner, provide masked
allocation/polling consistent with the current heap contract, supply real seed
and clock, and pass the reviewed firmware/launch handoff. TLS certificate/name/
time validation and browser integration are entirely outside this approval.
