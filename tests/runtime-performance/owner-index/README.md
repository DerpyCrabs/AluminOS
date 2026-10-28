# Personality owner index: focused checks

Spark2 root: `/home/crab/Projects/AluminOS-owner-index01`.
Pinned Rust: nightly-2026-10-26, CARGO_BUILD_JOBS=4. No local builds/tests.

- `cargo test --manifest-path personality/libc/runtime/Cargo.toml --lib range_index`:
  2 pass, including20000 model mutations with full AVL invariant and range-query checks.
- `cargo test --manifest-path personality/libc/runtime/Cargo.toml --test aligned_allocation`:
  5 pass, including pinned-owner stability through127 retirements/replacements.
- `cargo test --manifest-path personality/libc/runtime/Cargo.toml --lib vm::tests`:
  1 pass: exactness, pins, partial intersection, overflow and poisoned owner.
- `cargo test --manifest-path personality/libc/runtime/Cargo.toml --test boundary c_boundary_semantics`:
  1 pass: actual exported runtime boundary against its synthetic backend.

The first check failed because the isolated source upload omitted the architecture
stat-layout file; corrected before testing. `check01.log` retains that setup
failure remotely; successful checks are in check02.log/check03.log. Logs and
objects stay remote; compact source hashes/result are retained here.

These are host model/boundary checks, not native guest acceptance or a measured
speedup. Next integrated native build must verify runtime construction/stack
usage and real allocation/pin/release operations. Combine that check with other
accepted OS/interface changes before another full browser benchmark. The Linux
30.49 target is still unmet; do not promote any allocator based on this evidence.

Freestanding release checks pass for aarch64-unknown-none and x86_64-unknown-none.
Spark3 native image build run.ow3OxPI6 also passes final ELF layout/LOAD checks,
using the unchanged retained osrpmallocruntime01 archive. The linked setup frame
is4519328bytes within its8MiB owner stack; this is prologue inspection, not a
whole call-chain/guest proof. Exact ELF hash is in native-build.json. No QEMU or
Speedometer rerun was started. The previous experimental jemalloc pool-index
change is not in this rpmalloc image; its native acceptance remains separate.

## Native execution

`run.54J6Z4tT` passes on Spark3 KVM with normal guest shutdown and no timeout:

```
scripts/remote.sh run --target aarch64 --case owner-ledger --timeout 60 \
  --browser-candidate osrpmallocruntime01@6919699127db6a27f4a432e5156a342668d1a96b05895f8b043c297200cee350
```

The explicit case runs only the new owner checks after real native runtime
construction. It covers64 anonymous owners,63 replacements with a stable pin,
zero reuse, exact retirement,32 VM owners/protection changes and futex mismatch
unpinning. It does not enter Ladybird. `native01/result.json` retains compact
markers, source/artifact hashes and the full remote evidence location.
The earlier pending-execution notes describe the preceding build checkpoint.

Two focused xtask verifier/option tests pass. Their first compile failed because
the new option test omitted its local parse closure; fixed without changing the
guest implementation. Failed owner-ledger-parser.log and successful
owner-ledger-parser02.log remain remote. Source policy passes after updating the
reviewed test-only budgets and relocating generated evidence headers outside the
source tree; generated-header-locations.json preserves their hashes/locations.
Independent gpt-6.1-sol review found no blockers; details in ADR0113.
