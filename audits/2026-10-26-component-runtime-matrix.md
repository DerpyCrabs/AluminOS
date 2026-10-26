# Component runtime guest evidence

Status: **both targets pass component recovery and destructor-fatal checks;
all eighteen guest outcomes verified and independently accepted**.

## Corrected runtime evidence

- ARM/KVM, spark-3:
  `/home/crab/Projects/AluminOS-runs/run.Ix5hW6vY/target/xtask/logs/run-1793019234689774778-2341575/`
  source manifest SHA-256 `35cd331fbe3dc018246e064299a6c0dce1fba94bf1ed15a109e8695c2431738d`.
- x86/TCG, spark-2:
  `/home/crab/Projects/AluminOS-runs/run.900UTFMg/target/xtask/logs/run-1793019373260779864-1751698/`
  source manifest SHA-256 `2a93764fb98cd22f98d01a23b0107ba21c6ac80d112dbbd907a22d113623f747`.

Each normal and deliberate-FAIL image completes two actual panic/catch cycles,
each with three destructor calls and `heap-before=592 heap-after=592`, followed
by fresh filesystem CRUD and a surviving independent sentinel. The restart
marker follows both cycles. Both fatal images report `recursive-panic` and
TEST FAIL, with the required board termination. All include prior actual-root,
ACPI reread and heap-backed filesystem evidence. No timeout or host quit is
accepted as recovery evidence.

All nine images per architecture passed their expected verdicts, including
the six memory cases per architecture. The
aggregate run returned failure because its frozen M1 BOOT-ABORT ledger entry
was not yet retired; that failure is retained separately from valid guest outcomes.
The subsequent [acceptance audit](2026-10-26-component-unwind-acceptance.md)
approves retirement. Only policy verification is needed after the ledger edit;
the runtime sources have not changed.
Policy-only verification then passed on Spark2 in
`/home/crab/Projects/AluminOS-runs/run.xYj9msXZ`, using
`scripts/remote.sh arch-check --target x86_64`. The frozen diagnostic matrix
retains its original nonzero status; no logs were rewritten to imply otherwise.
Documentation changed between the two runner snapshots; acceptance must compare
runtime source entries rather than equating these different manifest hashes.

## First experiment and regression evidence

The actual `scripts/remote.sh test --target all` invocation retained these
immutable sources, builds, serial and lifecycle evidence:

- ARM/KVM, spark-3:
  `/home/crab/Projects/AluminOS-runs/run.zcMII4pb/target/xtask/logs/run-1793018941996449859-2287637/`
- x86/TCG, spark-2:
  `/home/crab/Projects/AluminOS-runs/run.W96JWsWR/target/xtask/logs/run-1793018965688785871-1674603/`

Both first normal images reach owned-memory verification, ACPI reread and RAMFS
CRUD, then emit `COMPONENT begin`, `COMPONENT FATAL unwind-returned`, and
`TEST FAIL`. The expected normal PASS is rejected. No timeout was accepted as
proof. Later cases were not run after this normal-case failure.

The linked x86 catch function at `0xffffffff80002080` contains only a push,
call to the closure and trap padding; no catch landing pad. No personality
symbol survives. This is evidence that linking frame tables and a panic=unwind
profile alone did not establish exception cleanup for these targets. The
implementation follow-up owns diagnosis and correction; runtime proof remains
required on both targets.

The implementation follow-up confirmed Cargo did not emit a panic flag for
the default `unwind` profile, leaving the freestanding targets' abort default
in effect. Explicit `-Cpanic=unwind` in each target configuration and a kernel
compile-time panic-strategy guard fix that build contract. Both rebuilt normal
ELFs contain the personality and catch landing pads; the corrected guest matrix
is in progress. No additional vendor patch or unsafe-budget increase is needed.

Host harness checks on isolated Spark2
`/home/crab/Projects/AluminOS-runs/component-harness.42wMvVhT` pass: 18 Rust tests
(one unrelated QEMU smoke ignored), three focused Python evidence tests and
four feature-selection tests. The new evidence verifier rejects the retained
old filesystem-only Fail log for missing component markers. The policy checker
reports only the deliberately unretired BOOT-ABORT expiry at M1.

The harness retains host-check failure in `host-result.txt`, may collect guest
diagnostics, and returns failure even if all guest cases pass. This is not a
policy bypass. BOOT-ABORT is unchanged.
