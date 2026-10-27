# Native net/shared transport focused verification

Read ADR0046 for boundaries. Production native code is compiled against genuine
Device/Domain/BAR APIs; host models do not claim successful hardware admission.

On an isolated Spark2 source copy at
`/home/crab/Projects/AluminOS-runs/net-adapter-0046/source`, run
`python3 tests/net-device/compile-fixture.py` once. It adds only remote compile
hooks and test/dependency declarations; it never runs native initialization.

Commands used, all with at most eight jobs:

```sh
cargo +nightly-2026-10-26 test -p aluminos-platform-tests --test net_handoff --test input_adapter --test input_admission --test pci_transaction -j 8
cargo +nightly-2026-10-26 test -p aluminos-platform-tests --test net_packet_adapter -j 8
cargo +nightly-2026-10-26 rustc -Zbuild-std=core,alloc -Zbuild-std-features= --offline -p aluminos-kernel --bin aluminos-kernel --release --target x86_64-unknown-none --features test-input -j 8
python3 tests/net-device/negative-controls.py
```

`handoff.rs` retains six existing input reset models plus two network-kind models.
`packet_adapter.rs` composes production shared scalar access with the real queue.
`negative-controls.py` changes only the disposable copy and restores exact bytes;
it requires a behavioral failure for wrong network kind and a compiler rejection
for substituting an input proof. These are source/compile models, no guest runs.
The initial missing-API red log predates implementation. See evidence for the
passing tests, compile fixture patch, retained native symbols and negative controls.
