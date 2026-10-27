# Native contract extraction verification

[ADR0084](../../adr/0084-native-service-contract.md). Executed only on Spark2,
checkout `/home/crab/Projects/AluminOS-runs/native-contract.SpLtbNwI`, nightly
2026-10-26, max eight jobs. No guest was run.

The structural regression failed on the old tree (missing native-owned crate).
After extraction it passes; the same check is integrated in xtask arch-check.
`declaration-identity.json` and `original-native.rs.txt` record the unchanged
source declarations apart from the new crate attributes. This preserves safety
contracts rather than translating them into a second interface.

```sh
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=8
python3 tests/native-contract/check.py
CARGO_TARGET_DIR="$PWD/target/runtime-contract" cargo +nightly-2026-10-26 test --offline --manifest-path personality/libc/runtime/Cargo.toml -j8
CARGO_TARGET_DIR="$PWD/target/backend-contract" cargo +nightly-2026-10-26 test --offline --manifest-path tests/personality-backend/Cargo.toml -j8
cargo +nightly-2026-10-26 check --offline -p aluminos-native-services --target x86_64-unknown-none -j8
cargo +nightly-2026-10-26 xtask arch-check --target x86_64
```

Results: runtime 4 boundary + 12 core + 1 compatibility tests; backend 14 tests.
The compatibility test compiles both trait-bound directions and passes values
between the two paths without conversion. Existing tests exercise actual C
wrappers and backend helpers, not a fake target Host.

The original test invocations omitted `CARGO_TARGET_DIR`, so generated output
landed in nested `target/` directories and source policy rejected it. Original
failure is retained; outputs were moved under root `target/focused/`, then policy
passed. Commands above use the corrected output placement from the start.

Actual browser link:

```sh
export ALUMINOS_BROWSER_INPUTS=/home/crab/Projects/AluminOS-runs/run.G8u7N7Hl/target/xtask/logs/run-1793070121873249279-3195701/browser-inputs
cargo +nightly-2026-10-26 rustc --offline --locked -Zbuild-std=core,alloc -Zbuild-std-features= -p aluminos-kernel --bin aluminos-kernel --release --target x86_64-unknown-none --features test-browser -j8
python3 scripts/test-kernel-layout.py target/x86_64-unknown-none/release/aluminos-kernel
python3 tests/native-contract/verify_symbols.py /home/crab/Projects/AluminOS-runs/run.G8u7N7Hl/target/xtask/logs/run-1793070121873249279-3195701/browser-kernel.elf target/x86_64-unknown-none/release/aluminos-kernel tests/native-contract/evidence/exports.json
```

Link/layout pass, 355 identical exported `aluminos_` names, no strong undefined
symbols. Existing compiler warnings are retained in the complete link log; this
is not a warning-free build claim. [ELF hashes and names](evidence/exports.json),
[tested source hashes](evidence/tested.sha256) and original logs are retained in
[evidence](evidence/). The test fixture's generated lockfile is retained separately
as `backend-Cargo.lock`; root/runtime lockfile changes contain only the native
contract package and dependency edges. No pinned external dependency changed.

The kernel binary still composes personalities. No complete I10, independent
review, guest execution, behavior change or whole-goal completion is claimed.
