# Owned board network clock

Both boards expose `Clock::new(stamp, now_ns) -> Option<Self>` and
`Clock::read(&self, now_ns) -> Option<(u64,u32)>`. Existing `wall_time` helpers
remain for callers during parent migration. No kernel caller was changed here.

ARM construction requires a fresh successful KVM PTP sample whose whole seconds
are at least the authenticated launch stamp and at most300 seconds later, as
before. It owns that actual sample and the passed monotonic counter pairing.
Every read checks subtraction from the owned counter origin and checked addition
to the owned wall sample. It requires another actual PTP sample within300 seconds
(in either direction, nanosecond precision) of that expected time. It returns the
fresh sample, never the anchor's estimate. Thus valid long-running services do
not expire merely because launch was over five minutes ago. Counter regression
before the owned origin, arithmetic overflow, failed PTP and excessive drift all
fail closed. No reset-relative counter origin, global mutable state, new unsafe
code or synthesized fallback is introduced. Host time trust remains unchanged.

The immutable pairing validates elapsed time relative to construction; `&self`
does not track the previous read. Existing monotonic-counter correctness is a
platform premise. Small host realtime corrections within the drift bound may
therefore move actual returned wall time backward; no monotonic wall-time claim
is made. Large realtime jumps/pauses fail this bounded validation.

The x86 wrapper retains the stamp and delegates to unchanged `wall_time`; its
existing finite reset-relative300-second policy and arithmetic checks remain.

Seven focused tests use a synthetic thread-local PTP provider to compile the
actual board files. They cover initial launch freshness, hour-long runtime with
an arbitrary monotonic origin, genuine sample versus estimated return, fresh
service errors, both exact drift boundaries, counter regression/overflow,
independent clocks and unchanged x86 behavior. These are host protocol tests,
not a guest or realtime-accuracy claim. No local tests/builds were run.

Spark1 retained checkout: `/home/crab/Projects/AluminOS-board-network-clock/`.
Pinned compiler `/home/crab/Projects/AluminOS-arm-entropy/toolchain/bin/rustc`
reports `1.101.0-nightly (76456a688 2026-10-25)`. Commands:

```
rustc --edition=2024 --test source/tests/board-network-clock/clock.rs -o clock-tests
./clock-tests
rustc --edition=2024 --crate-type lib --target aarch64-unknown-none --emit=obj \
  -C opt-level=2 source/tests/board-network-clock/compile.rs -o clock.o
```

The ARM compile uses the genuine KVM HVC source, not the synthetic provider.
`evidence/source-and-object.txt` retains source/object hashes and disassembly;
`tests.log` retains7/7 passing tests and `compile.log` the successful compile.
Primary KVM SMCCC provenance is retained in `tests/arm-wall-clock/`.

Goal1c x86 Browser qualification (2026-10-30): the explicit `test-browser`
owned Clock selects the existing host harness's450-second finite budget.
Network/CXX owners and the legacy `wall_time` helper remain300 seconds. The
same7 tests pass on spark-2 with and without `--cfg 'feature="test-browser"'`,
covering both exact cutoffs, expiry by1ns and checked Unix addition. ARM's clock
code is unchanged. Raw transcript: `target/goal1c/freezer/clock-tests.log`.
