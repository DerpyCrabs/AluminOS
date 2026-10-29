# Verification scope

Executed on isolated Spark2 copies with nightly-2026-10-26:

- `cargo test --offline --manifest-path services/executor/Cargo.toml`:
  14 tests passed (queue token, exact deadlines/observer, 11 owner contracts,
  phase intersection/overflow). Synthetic clocks verify contracts only.
- Focused xtask deadline-verifier rejection test passed; malformed/missing
  classes and inconsistent result evidence are rejected.
- Browser Speedometer host contracts: four passed, one explicit fixture smoke
  test ignored. These do not establish a completed browser benchmark.
- Diagnostic transform check passed: exactly two markers, removing them restores
  original source bytes, missing/duplicated boundaries rejected.
- Four-CPU native runtime guest passed after the finite bootstrap admission fix
  and spin path. `serial.log`, `result.txt` and `runtime4.log` retain its identity.

The local `scripts/arch-check.py` source policy and `git diff --check` passed.
ARM cross-compilation/link and closed-image checks passed in each retained real
microbenchmark/browser invocation. The completed 600,000-sample probes and
rendered official browser results provide outcome verification beyond compilation.
No x86 runtime acceptance or general hardware real-time guarantee is claimed.
