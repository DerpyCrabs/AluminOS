# Network service TCP lifecycle review

The service owns identities, admission, polling and socket storage. The [manifest](../../Cargo.toml) selects smoltcp 0.14.0 with Reno. All smoltcp paths below are relative to that crate's `src/`. Host observations use the existing [in-memory Wire and Peer](../../tests/tcp.rs#L1), with identical config and peer for each comparison. No external traffic or Rust source changes were needed.

## Reproduced behavior

1. **A pooled outbound socket changes a subsequent listener's timeout.** [Recycling](../../src/lib.rs#L484) removes the socket, aborts it and caches up to eight instances. [Connect](../../src/lib.rs#L546) sets the configured timeout. [Listen](../../src/lib.rs#L521) takes a fresh or pooled socket and never sets that option. In smoltcp `socket/tcp.rs:904–936`, `reset` clears the timer and RTT estimator but preserves `timeout`. With a 100 ms config, complete an inbound handshake, queue 10 bytes at 30 ms, pause peer polling and continue service polling through 199 ms. The fresh listener remains Connected. First connecting and releasing a socket before listening yields Failed. See `reuse.sh` and `reuse.log`. Set the intended policy explicitly on every checkout, including the passive path.

2. **The new connection inherits Reno history.** A new socket constructs `AnyController::new()` at `socket/tcp.rs:623`. Neither `abort` nor `reset` constructs a new controller. The handshake updates MSS, and `socket/tcp/congestion/reno.rs:21–110` stores congestion window, loss state and thresholds inside that retained object. With a 65,536-byte write on a new connection, poll the sender from 450 through 459 ms, then the receiver once at 460 ms. Before the sender processes any data ACK, the fresh case delivered 2,048 bytes. Reusing the socket after a completed 65,536-byte transfer delivered 15,188 bytes. This measures the first burst, not an internal cwnd read. See `reno.sh` and `reno.log`. Reinitialize the selected congestion controller for every new connection or pool only buffers.

3. **A listening socket reports end of stream before a peer exists.** [State](../../src/lib.rs#L614) reports Connecting for Listen, SynSent and SynReceived. Both [receive paths](../../src/lib.rs#L684) special-case only the latter two before checking `may_recv`. In `socket/tcp.rs:1197`, an empty listener returns false. The host check returned Connecting, `Received::End` and `ReceiveStatus::End` on the same fresh listener. See `reno.log`. If reads during passive open are allowed, return Pending consistently. Otherwise reject reads explicitly and document that contract.

## Other integration observations

- [Admission and listener ownership](../../src/lib.rs#L507) allocate one smoltcp socket per listen. The stack changes that socket to SYN-RECEIVED on SYN and restores LISTEN on an accepted passive reset (`socket/tcp.rs:1879–1934`). A higher layer must supply additional listeners for a backlog. The DerpL table keeps the listener separate and charges each unaccepted child until accept or retirement.
- [Close and release](../../src/lib.rs#L754) have different semantics. Close leaves polling responsible for FIN and queued data. Release immediately removes the entry and spends its ID. [Tuple selection](../../src/lib.rs#L232) accounts for retained TIME_WAIT entries. An owner that needs TIME_WAIT protection must retain the tuple after application close. The smoltcp timer uses a 10 s close delay (`socket/tcp.rs:301,396`). DerpL uses 240 s for two 120 s MSLs. The [FIN transitions](https://www.rfc-editor.org/rfc/rfc9293.html#section-3.10.7.4) correspond to `socket/tcp.rs:1997–2056`, including simultaneous close and partial FIN acknowledgements.
- Modular arithmetic resides in `wire/tcp.rs:39–83`. Sequence addition wraps and comparison uses signed differences. The [service buffer sizes](../../src/lib.rs#L26) are 1 MiB. The receive path in `socket/tcp.rs:1720–1800` checks window overlap, handles zero windows and trims before reassembly. DerpL takes contiguous receive events after trimming. The half-space ambiguity is excluded by a 2^30 bound.
- `socket/tcp.rs:144–159,253–258,376–410,2469–2512` uses 1–60 s RTO, doubles on timeout and distinguishes fast retransmit from timer loss. Reno holds ssthresh across repeated RTOs until progress and uses one MSS after loss. DerpL models bounded timer loss and ACK growth. Adaptive RTT estimates and duplicate-ACK fast recovery remain outside it. See [RFC 6298](https://www.rfc-editor.org/rfc/rfc6298.html#section-5) and [RFC 5681](https://www.rfc-editor.org/rfc/rfc5681.html#section-3.1).

## Reproduction

From the AluminOS root, the existing service test binary passed all 23 tests. Scratch scripts feed Rust source to rustc on stdin using the resulting dependency artifacts. Their working directory is the repository root.

```bash
S="$PWD/target/derpl-verify/tcp_state"
cargo +nightly-2026-10-26 test --locked --offline --manifest-path services/network/Cargo.toml --test tcp --target-dir "$S/cargo"
bash "$S/reuse.sh"
bash "$S/reno.sh"
```

See `network-tests.log`, `reuse.log` and `reno.log` in that directory. The observations concern protocol and API behavior. The production service remains unchanged.
