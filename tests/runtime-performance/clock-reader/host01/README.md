# Clock admission focused checks

Spark2, Rust nightly2026-10-26, four build jobs. First attempted aggregate
architecture-lib test compilation fails on existing crate-root imports in
mapping_owner.rs and boot_store.rs. No test result is inferred from that failure.
The relevant admission checks were moved into the existing standalone
foreign-context harness; no unrelated aggregate harness repair was attempted.

The standalone harness has no checked-in Cargo.lock. Attempts with --locked
(first without a lock, then with the root lock) reject lock creation/reconciliation;
those failures remain separate. The corrected command seeds the root lock and
allows offline reconciliation, retaining the resulting focused-Cargo.lock:

    cargo +nightly-2026-10-26 test --offline --manifest-path tests/foreign-context/Cargo.toml --target-dir /home/crab/Projects/AluminOS-clock-reader01/target-focused

All4 tests pass: existing foreign CPU/IRQ/callback/poison predicates, actual Host
admission reentry, sticky poisoning and unwind release. These tests use the
production gate implementation but do not construct hardware Host/Runtime.
Native compilation and real clock/browser checks remain separate requirements.
