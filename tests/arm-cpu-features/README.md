# ARM feature admission and pinned LSE image experiment

ADR0111 records the contract. All builds/tests run on Sparks. No default
artifact activation or browser performance acceptance yet.

- policy_test.py: legacy/explicit baseline, explicit LSE, missing/mismatched or
  unknown feature/schema rejection. Three tests pass on Spark2.
- audit_test.py: actual recorded C/C++ command coverage, LSE flag substitution,
  conflicting ISA/target/TLS and opaque-response rejection. Two tests pass on
  Spark2. Existing PCH and -mrelax-all forwarding remain valid.
- Positive run.kX1zLcEx on Spark3 KVM: actual LSE-required foundation ELF passes
  native runtime/memory/timer/ACPI checks and guest shutdown without timeout.
  Requirement was supplied explicitly by diagnostic target rustflags, preserving
  normal panic/unwind/relocation flags; this is not artifact-freezer acceptance.
  The ELF requirement symbol is1; retained entry disassembly contains register
  admission and the LDADDAL stack probe before kernel_main.
- reject-guest.py: same ELF on Cortex-A53 TCG, fresh writable firmware vars and
  retained command/ELF/QEMU hashes. QMP observes PCffffffff800019f8 in the intended
  rejection loop and X0=0 (Atomic field absent). No kernel entry. Host QMP quits
  normally; an arbitrary timeout is not counted as successful rejection.

Full source preparation: Spark2 AluminOS-closure15-lse01. All19,393 prepared
Ladybird files are identical to AluminOS-closure15-normal01; comparison retained.
The isolated full rebuild uses four jobs, normal-RAM policy and armv8-a+lse.
Its original recipe snapshot remains immutable. A later audit-only correction
allows existing PCH/-mrelax-all forwarding. The completed audit used the external
AluminOS-os-recipes29 auditor (SHA256 recorded in build01), without modifying the
build snapshot. The package records explicit ISA and source-comparison provenance.
The same accepted rpmalloc derivative is applied independently of allocator
algorithm changes.

Full closure and both corrected interface bundles are complete. build01/ retains
parent provenance, interface-failed01/ preserves the stale dependency-record
failure, and interface02/ retains the corrected actual-parent consumer records.
Google run.lq4m3ohW passes public allocation checks and real consent/search/scroll
interaction; guest screenshots and input evidence are in evidence/google02/.
The non-diagnostic LSE run.OTcOEKe5 completes29.39, all480steps/10iterations/16suites.
Final guest render inspected; normal QMP quit, timeout=false. Raw diagnostic
classification remains unverified and is preserved separately from manual review.
No demonstrated gain over baseline29.60; Linux30.49 remains unmet. No default
promotion. Linux comparison affinity, HTTPS fixture and browser restored after
the trial. Next: native allocator integration, based on retained small-object
cost evidence, with exact ownership/reclamation and bootstrap-safe services.
