# ARM libc TLS owner — focused verification

This ports the real owned TLS construction boundary, not ARM browser activation.
See [ADR0093](../../adr/0093-arm-personality-tls.md).

Executed on Spark3 in `/home/crab/Projects/AluminOS-runs/arm-owned-port`:

```
CARGO_BUILD_JOBS=8 cargo +nightly-2026-10-26 test --manifest-path tests/arm-personality-tls/Cargo.toml
CARGO_BUILD_JOBS=8 cargo +nightly-2026-10-26 rustc -p aluminos-kernel --release --target aarch64-unknown-none -Zbuild-std=core,alloc -Zbuild-std-features= -- --emit=obj -Zno-link
```

Two tests pass: variant-I layout across 1..8192-byte alignments and multiple TLS
sizes, plus wrong ABI/geometry/overflow rejection. The compile-only fixture
`compile-fixture.rs.txt` was appended to the disposable kernel main for object
emission only. Its retained `arm_tls_owner_compile` uses production Frames and
Owner and has an actual `R_AARCH64_CALL26 aluminos_libc_construct_tcb_v1` relocation.
That helper remains unresolved in this object: no linked/runtime execution claim.
An earlier command misplaced `--emit`; correcting the cargo argument separator
resolved it. It was a command error, not a source regression or red test.

`compiled-descriptor.json` records fresh read-only extraction from the genuine
ARM libc object on Spark2, including its SHA256 and all 18 uint64 descriptor
fields. The prior linker fixture is retained in
`toolchains/cxx/evidence/runtime/aarch64/tls-layout-disassembly.txt`.

Shared caller compatibility was compiled on Spark2 in
`/home/crab/Projects/AluminOS-runs/tcb-domain-port`, using the retained genuine
browser/Cxx inputs, `cargo check --release --target x86_64-unknown-none` with
`-Zbuild-std=core,alloc -Zbuild-std-features=` and the respective feature.
These are compile checks, not a new x86 link or guest acceptance.

No local builds/tests or guest reruns. The new ARM source proposes seven unsafe
tokens; no existing unsafe count is increased. Policy/source review is pending.
