# Isolated Spark3 evidence — 2026-10-26

Runner: spark-3 (spark-acb5), isolated directory
`/tmp/aluminos-virtio-shAs603C`. Only the new virtio/input crates were copied.
A temporary remote workspace includes those two crates. The repository workspace
was not edited. Every cargo build/test used `CARGO_BUILD_JOBS=8`, offline, with
`nightly-2026-10-26`. No local builds/tests, shared runner checkout, Spark1, QEMU,
commits or subagents were used.

- `red.txt`: four queue tests fail to compile against the empty virtio library.
- `first-implementation.txt`: those tests pass with the first queue implementation.
- `model-first.txt`: eight scripted PCI/input tests and four queue tests pass.
- `led-red.txt`: a targeted regression reproduces missed consumer resynchronization
  when LED submission fails after a delivered key press.
- `green.txt`: final 16 focused host integration tests pass after the fix, expanded
  ownership checks and independent keyboard/tablet fixtures.
- `targets.txt`: real library builds of BOTH crates for x86_64-unknown-none and
  aarch64-unknown-none pass. Subsequent changes only added a host test, not library
  source; the already-passing freestanding builds were not repeated.
- `environment.txt`: compiler/host identity and SHA-256 of final tested manifests,
  library sources and tests. Paths are relative to the isolated remote workspace.

Commands (from isolated remote workspace):

```sh
$HOME/.cargo/bin/cargo +nightly-2026-10-26 fmt --all
CARGO_BUILD_JOBS=8 $HOME/.cargo/bin/cargo +nightly-2026-10-26 test --offline
CARGO_BUILD_JOBS=8 $HOME/.cargo/bin/cargo +nightly-2026-10-26 build --offline --workspace --lib --target x86_64-unknown-none
CARGO_BUILD_JOBS=8 $HOME/.cargo/bin/cargo +nightly-2026-10-26 build --offline --workspace --lib --target aarch64-unknown-none
```

Formatting was performed remotely and source copied back. Models deliberately
use a simulated address space and CPU byte arrays as device memory; native code
must use authentic published DeviceBuffer ownership. These logs demonstrate core
protocol behavior, not genuine PCI/DMA/IRQ or guest typing/pointer success. Parent
owns the actual Rust backend and real QMP input execution on both guests.

## Parent workspace integration

The actual workspace now includes both input crates and the system interaction
crate, and xtask's host checks select them. On Spark3, isolated snapshot
`/home/crab/Projects/AluminOS-runs/input-workspace.mtWXVX09`, the integrated
command `cargo +nightly-2026-10-26 test --offline -p aluminos-virtio -p aluminos-input -p aluminos-interaction`
passed all 24 tests. `workspace-tests.log` retains output; the generated workspace
lockfile was copied back. This validates the changed dependency wiring, not DMA
or input execution. No already-passing freestanding build was repeated.
