# Integrating tcp_state

This standalone package implements the [RFC 9293 state graph](https://www.rfc-editor.org/rfc/rfc9293.html#section-3.3.2) over normalized events. It has no packet buffers, allocator, clock source or transport callbacks. [AUDIT.md](AUDIT.md) describes the current service and its socket reuse behavior.

## Coordinator steps

1. Add `("tcp_state", "services/network/derpl/tcp_state")` to [DERPL_CRATES](../../../../kernel/build.rs#L276). The shared build emits both the archive and `OUT_DIR/tcp_state_ffi.rs`. Use the existing [bridge](../../../../kernel/src/derpl_bridge.rs#L12) pattern.

   ```rust
   mod tcp_state_ffi {
       include!(concat!(env!("OUT_DIR"), "/tcp_state_ffi.rs"));
   }
   ```

2. Expose typed owner-only wrappers for the six [exports](c_abi.derp) and alias Input and Report in the bridge. The generated module marks the value-only exports safe. Keep callbacks, timer delivery, tuple maps and payload ownership on the network owner. There is one global 64-slot registry under a rank-1 IRQ-save mutex. No foreign call runs while held. The unbounded Network constructor and multiple independent owners need an explicit capacity and isolation decision.
3. Map each service connection to the original generation tag. Carry that tag through delayed work. Remove application access on close and retain the transport tag and tuple through TIME_WAIT. Clear unaccepted child maps on listener retirement. Drive deadlines from monotone milliseconds. Deliver due timers before later traffic and execute returned actions after unlocking. Do not equate an application buffer enqueue with an on-wire transmission.
4. Today smoltcp privately owns sequence state, packet reassembly, ACK processing, RTT, congestion and wire transmission. A production handoff requires an event adapter at that boundary. Keep one authority for each sequence and timer. A Rust API observer alone cannot drive this state machine. Validate the integrated path on Mind and an available Spark from the same revision, including host validation and ordinary shutdown. No kernel changes or VM runs are part of this standalone package.

## Owner protocol

All tags and times are u64. Sequence numbers, scaled byte windows, event fields and durations are u32. A zero tag indicates failure. Global generations advance monotonically and refuse wrap. Slots return to the free pool only after consuming their linear lease and clearing the control block.

- `tcp_open(iss, capacity, backlog, keep_ms, now)` starts an active open for backlog zero, reserving one SYN sequence number. Backlogs 1–63 open listeners. Capacity is 1 through 2^30. Zero keepalive interval disables idle probes.
- `tcp_syn(listener, iss, seq, wnd, now)` reserves a pending child in SYN_RECEIVED. Provide the peer SYN sequence and window. Demultiplex the tuple first and route retransmitted SYN to the existing child. The listener remains in LISTEN on child reset. `tcp_accept(listener, child)` transfers an established or half-closed child exactly once. Listener close retires all pending children.
- `tcp_inspect(tag)` returns a snapshot for a live non-TIME_WAIT handle. `tcp_step(tag, Input)` applies one event atomically. Invalid input leaves the entry unchanged. `tcp_tick(tag, now)` performs at most one action. A zero deadline is disarmed. Keep polling a retained TIME_WAIT tag until retirement. Its only accepted segment is a duplicate FIN, which restarts the deadline. Its reports expose only status, state and due time.
- The owner validates checksums, tuple identity, ACK flags, options, MSS and window scaling, trims overlap, queues out-of-order bytes, and handles wire responses to unacceptable segments. Supply SYN and SYN_ACK without payload. For ACK and FIN supply the exact contiguous sequence, cumulative ACK and scaled advertisement. FIN follows the bytes. A SYN_SENT reset requires the ACK flag from the adapter. Other synchronized resets require the exact receive cursor. Split combined events as needed before delivery.
- SEND commits exactly the requested positive byte count when both flow and congestion credit allow it. CLOSE commits a FIN when it fits. Retry blocked operations after progress. DRAIN releases consumed receive capacity. Maintain byte storage independently for retransmission. All clocks saturate at u64 maximum. The owner must use a clock with headroom.

| Input kind | Meaning |
| --- | --- |
| 1, 2 | SYN, SYN_ACK |
| 3, 4, 5 | ACK with optional data, FIN with ACK and optional data, RESET |
| 6, 7, 8 | SEND bytes, CLOSE, ABORT |
| 9, 10 | DRAIN bytes, convert an empty listener to active open with ISS in seq |

| Report status | Meaning |
| --- | --- |
| 0, 1, 2 | Invalid or stale, success, blocked |
| 3 | Retransmit from UNA, including outstanding control flags as appropriate |
| 4, 5 | Persist or keepalive probe using probe_seq and probe_len |
| 6, 7 | Retired and cleared, timer idle |

State values 0–10 are CLOSED, LISTEN, SYN_SENT, SYN_RECEIVED, ESTABLISHED, FIN_WAIT_1, FIN_WAIT_2, CLOSE_WAIT, CLOSING, LAST_ACK and TIME_WAIT. See [machine.derp](machine.derp). A combined FIN and final ACK processes ACK first. Fixed policy uses MSS 1,460 bytes, initial cwnd two MSS, one MSS on timeout, 1,000–60,000 ms backoff, eight retries and 240,000 ms TIME_WAIT. Keepalive uses the configured interval for both idle and subsequent probes. Persist backs off separately from the retry count and never advances NXT. It retransmits one outstanding byte or uses an empty probe at UNA−1. This profile assumes a matching path MSS. It does not implement RTT sampling, fast recovery, packet parsing, reassembly or a byte queue.

## Proof scope and results

DerpL 0.26.0 and Z3 4.16.0 proved **558 verification conditions across 34 functions** from the package entry. Standalone registry verification proved **579 across 39 functions** including registry closures. These runs overlap. Contracts cover the event graph, sequence distances and ACK range, exact credit and probe bounds, deadlines and retry decisions, growth and threshold bounds, generation exhaustion, linear slot consumption and cleared control fields. The SDK mutex, indirect callback dispatch and functions without generated conditions are outside parts of this proof. No claim is made about arbitrary interleavings, the adapter, delivery or complete TCP wire compliance. The package has zero production trust blocks.

All ten tests passed under sanitizers and on Miri schedules 1, 7 and 42. The property test uses each of those three seeds in every suite. Four negative fixtures rejected with DL3101, DL3102, DL2001 and DL4005. The generated no_std module compiled under Rust 2024 with warnings denied. The linked hosted model exercised all six exports, a passive accept, 256 active lifetimes and 32,768 send/ACK rounds.

| Freestanding release, bytes | .text | .data | .bss | Largest static frame | Largest export |
| --- | ---: | ---: | ---: | ---: | ---: |
| x86_64 no SSE | 9,369 | 0 | 6,672 | 232 | 232 |
| aarch64 | 8,676 | 0 | 6,672 | 256 | 240 |

Clang 23.1.7 emitted 94 additional read-only bytes on each target. Stack records exclude callees. The only undefined symbols are the existing kernel derp_trap and, on aarch64, memcpy and memset.

Artifacts live in `target/derpl-verify/tcp_state/`. See `results.log`, `coverage.jsonl`, `registry2.log`, `sanitize-final.log`, `miri-*.log`, `smoke.log` and the target-specific sections and stack logs. From this directory use the retained verification scripts or run the core commands directly.

```bash
export S="$(git rev-parse --show-toplevel)/target/derpl-verify/tcp_state"
export D=/home/crab/Projects/DerpL/bin/derp
mkdir -p "$S"
"$D" fmt --check *.derp compile_fail/*.derp
"$D" check . --target-dir "$S"
"$D" verify . --freestanding --no-alloc --target-dir "$S"
"$D" verify registry.derp --freestanding --no-alloc --target-dir "$S"
"$D" test . --sanitize --target-dir "$S" -o "$S/suite"
for seed in 1 7 42; do "$D" miri --test . --schedule-seed "$seed" --target-dir "$S"; done
bash "$S/build.sh"
bash "$S/abi.sh"
```

## DerpL issues

- DerpL 0.26 uses `miri --test`. It rejects `test --miri`, and `--schedule-seed` is Miri-only. Freestanding targets require the `-elf` suffix used by kernel/build.rs.
- Pure calls nested inside postconditions did not preserve the distance relation. Explicit modular subtraction in the contracts gives Z3 the bit-vector expression directly.
- Package verification skips uncontracted imported bodies. Verifying registry.derp as the root also checked its mutex closures. The permanent SDK disposer is restricted to a never-used registry and intentionally omits the stack annotation because clang 18 can spill the by-value payload. Every callable function and export has the 4 KiB annotation.
