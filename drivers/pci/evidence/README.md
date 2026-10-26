# Isolated Spark3 evidence — 2026-10-26

All compilation/testing ran on `spark-3`, isolated at
`/tmp/aluminos-pci-ltsvQC0y`; only this dependency-free crate was copied there.
No shared runner checkout, local builds, guests or emulators were used.

- `red.txt`: original eight tests compiled against the empty no_std library;
  expected unresolved API failures establish test-first order.
- `first-implementation.txt`: seven tests pass, one fails because a malformed
  capability fixture accidentally used reserved virtio cfg_type=0 (which must
  be ignored). The fixture was corrected to common-configuration cfg_type=1.
- `green.txt`: all 12 focused integration tests pass (0.00s test execution).
- `targets.txt`: real library builds pass for both freestanding targets.
- `environment.txt`: runner, compiler version and SHA-256 of final tested source.

Commands inside the isolated directory (Cargo was not on noninteractive PATH):

```sh
$HOME/.cargo/bin/cargo +nightly-2026-10-26 fmt
$HOME/.cargo/bin/cargo +nightly-2026-10-26 test --offline
$HOME/.cargo/bin/cargo +nightly-2026-10-26 build --offline --lib --target x86_64-unknown-none
$HOME/.cargo/bin/cargo +nightly-2026-10-26 build --offline --lib --target aarch64-unknown-none
sha256sum Cargo.toml src/lib.rs tests/discovery.rs
```

Formatting was performed in the isolated crate and the two formatted Rust files
copied back. The new crate is not added to the parent workspace in this task.
Tests exercise a mock reader, not native hardware. Real namespace/MCFG-backed
inventory must be produced by parent integration before claiming live discovery.
No BAR sizing, driver, interrupt, DMA or input success is demonstrated here.
