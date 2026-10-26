# Additive mapping runtime evidence — 2026-10-26

Both focused display guests passed their case classifier, including new real
low-VA writes, duplicate rejection followed by successful recovery, actual-root
readback, filesystem/component recovery, retained-page coexistence and final
screenshot. This does not establish general VM reclamation or interrupt support.

| Target | Runner checkout | Invocation / display case |
| --- | --- | --- |
| aarch64 virt/KVM | spark-3 `/home/crab/Projects/AluminOS-runs/mapping.oOfxgqoq` | `run-1793026758950071540-3708733` / `aarch64-display-1793026769767612594-3708733` |
| x86-64 q35/TCG | spark-2 `/home/crab/Projects/AluminOS-runs/mapping.ZKM0jUh6` | `run-1793026760155524804-3175777` / `x86_64-display-1793026770872873624-3175777` |

Local evidence is under `target/remote-evidence/<runner>/<checkout>/logs/`.
Exact source/image manifests, commands, serial, QMP and screenshot outcomes are
retained there; full build outputs and frozen sources remain on the runners.
Both captures have SHA-256
`e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`,
identical to the previously visually inspected and accepted panel image.

The snapshot explicitly excludes unintegrated IRQ/platform files and the
C++ personality/toolchain; `PROJECTION.txt` records that scope. No consumed
kernel source was modified in this projection. Both guests emit
`AluminOS: MAPPINGS add/reject/recover/readback=ok`. ARM additionally reports
four MADT records and retained GTDT/IORT; x86 reports eight records and neither
optional table. All retained ACPI checksums pass after takeover.

Original aggregate commands returned failure because the existing host
`owned_store` test wrapper did not import `boot_memory`, now required by the
production store. Preserve those failures: they are not aggregate passes.
The correction adds only the real production module path import to
`kernel/memory/tests/owned_store.rs`; no guest source changed. After copying
only that test wrapper, Spark3 `cargo +nightly-2026-10-26 xtask host-test`
passed all host checks and policy. Evidence: checkout `host-corrected.log`,
copied locally beside `session.log`. The compiler error in both original logs
provides the regression's red evidence. No passing guests were repeated for
this host-only fix. New marker verifier red evidence was separately retained
on Spark3 at `/tmp/aluminos-mapping-marker-red.log` against the old guest log.

Source/stack approval: `2026-10-26-additive-integration.md`. Both MAPPING
contracts now reflect the approved 512 KiB bootstrap stack rather than the
superseded 256 KiB/refactor proposal. Actual guest success is evidence for this
bounded call path, not a formal whole-program stack bound. Independent runtime
acceptance is recorded in `2026-10-26-additive-acceptance.md`.
