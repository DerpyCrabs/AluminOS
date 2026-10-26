# Finite timer integration acceptance — 2026-10-26

**Disposition: APPROVED for the finite timer/controller-initialization/display tranche on both recorded targets. No remaining acceptance blocker in this scope.**

Fresh review of [timer integration source](2026-10-26-timer-integration-source.md),
[interrupt source](2026-10-26-interrupt-source.md), [B1 resolution](2026-10-26-interrupt-source-r2.md),
[runtime candidate review](2026-10-26-timer-runtime-review.md), and the appended
corrected run in [the runtime matrix](2026-10-26-timer-runtime.md).
The matrix's opening “not accepted on both targets” and pending-investigation
language describe the initial attempt; its corrected-run section and this
acceptance resolve that historical status without erasing the failure.

Only this audit was written. No builds, tests, guests, agents, commits or source
edits were performed. Verification consisted of reading retained artifacts and
comparing hashes locally and over read-only SSH on Spark2/Spark3. Prior source
approvals and their ownership, permanent-backing, sole-CPU and stable-counter
contracts remain the basis of acceptance; this is not a new broad source audit.

## Exact retained identities

Runner roots are `/home/crab/Projects/AluminOS-runs/`; copied records are under
`target/remote-evidence/<runner>/<snapshot>/logs/`.

| Outcome | Runner/snapshot | Invocation | Case |
| --- | --- | --- | --- |
| ARM accepted | spark-3 / timer.2AosPjkG | run-1793028354450853306-3997328 | aarch64-display-1793028365204760388-3997328 |
| Initial x86 rejected | spark-2 / timer.OmzA4qKj | run-1793028355899894803-3536334 | x86_64-display-1793028366593998327-3536334 |
| Corrected x86 accepted | spark-2 / timer.54sRKuyn | run-1793028893329583604-3664792 | x86_64-display-1793028904156548244-3664792 |

For each invocation, its case manifest is byte-identical to the invocation
manifest. Independently hashed every retained source entry on the runner:
377 entries for ARM, 377 for initial x86, 410 for corrected x86; zero mismatches.
The manifest SHA-256 is
`adc99f617ce444d4575888776db9a7573fa5f7ad4bdbb8fd451e810da6aad9a1`
for both initial runs and
`176cf97aead4891193a1dd1fdd1033dcb4c0bf975e739a5005c30711513e6a4e`
for corrected x86. All copied evidence files match their retained runner bytes
(17 ARM, 19 initial x86, 22 corrected x86).

Across all three snapshots, the shared platform, both interrupt/time/IRQ-boot
modules, main, timer verifier, architecture module/contracts, relocated host
tests and shared test wiring match current scoped bytes. Production identities
retain the earlier approvals, including main's explicit diagnostic/failure
branch and the unchanged x86 timer predicate. The rerun manifest changes include
the reviewed emulator package/evidence and harness selection, not a replacement
kernel timer. This does not assert identity of the entire concurrent checkout.

All 78 manifest entries under `firmware/acpi/` match `git show fc2dc8e:<path>`.
Each retained `PROJECTION.txt` explicitly freezes that accepted firmware and
excludes ongoing full-interpreter and unintegrated C++ personality/toolchain
work. Current firmware runtime edits and CXX remain separate and unaccepted.

Independently hashed the actual FAT image files selected by the saved commands;
all kernel, Limine configuration and EFI loader entries match `image.sha256`.
Kernel SHA-256 identities are:

```text
ARM          d2a92c88660462769dc7745a9ceb047f72e18e4b961e14f5dc62fe95dbc33352
initial x86  c5d1b4f3ba50e3c723b4c7c6ee7cd7cd3e0371f82f380e2b62ab3d319a097279
rerun x86    1c323191ac9c216bee6afdddf8c4a7d25b8c2a51c544fd43a2eee9cc253ab5e6
```

The two x86 kernel artifacts have distinct hashes; acceptance is attached to
each exact recorded image, not a claim of reproducible or identical builds.
All retained firmware checksum entries also match the runner files.

The executed, case-local corrected x86 QEMU binary hashes to
`f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`,
the source-approved invariant-TSC candidate. The retained initial binary still
hashes to `655a63746d92c64a1881969bdcc0ad87e59e8018af6310fda091664ab339389f`.
Both ROM manifests hash to the unchanged pin
`ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4`;
all 170 actual case-local ROM entries in each run match. The corrected command
uses that copied binary and `-L` directory, pc-q35-8.2, TCG, Nehalem-v1,
one CPU and the enforced 1 GHz opt-in deadline configuration. No default-TCG
or general emulator acceptance is implied.

## Accepted observations and preserved failure

Both passing serial logs contain exactly one complete TIMER line, ordered
after MAPPINGS and before DISPLAY and TEST PASS:

```text
ARM: frequency=1000000000 first=1 cancelled=1 second=2 cancel-ticks=20000000
x86: frequency=1000000000 first=1 cancelled=1 second=2 cancel-ticks=20000040
```

Together with the unchanged, previously reviewed conditional marker path,
these establish actual first delivery, cancellation with count held at one,
and rearm delivery to two. The reported cancellation intervals are 20 ms and
20.00004 ms, respectively. Acceptance uses these observations and the reviewed
20 ms source exercise; it does not mistake the verifier's weaker 10 ms minimum
for independent certification of 20 ms.

Both QMP transcripts record a successful screendump response, host quit request,
matching quit acknowledgement and `host-qmp-quit` shutdown. Both saved display
checks verify seven exact RGB samples at 1024×768; both results record exit 0,
no timeout, checked screenshot and `Ok(Pass)`. Both invocation host results
are `Ok(())`. Independently hashing both actual copied PPMs gives
`e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`.
This accepts display completion after the timer/controller handoff in these
fixtures. The already passing ARM guest needed no repetition for the x86-only
emulator correction.

The initial x86 evidence remains a real failure: `IRQ failure=Timer(Unsupported)`,
TEST FAIL, exit 35, no TIMER marker, no checked screenshot, no requested or
acknowledged display quit, and an error result. Its passing host checks did not
turn it into guest success. The prior runtime review ties the rejection to the
missing invariant-TSC advertisement; the corrected candidate resolves it through
the real AluminOS rerun without weakening the kernel capability predicate.

Read the retained `timer-policy.MjIJEkkW` logs: the initial policy RED rejects
architecture dispatch in shared tests; the corrected policy is GREEN and the
focused host record reports all eleven tests passing. Test-crate imports now
point to `arch/aarch64/interrupt_host.rs` and `arch/x86_64/interrupt_host.rs`;
architecture dispatch resides there. This relocation introduces no production
change or policy exemption and supplies no additional hardware-execution claim.

## Acceptance boundary

Accept only discovery/mapping and controller initialization needed by the
reviewed finite timer exercise, actual timer delivery/cancel/rearm, and subsequent
display completion on these exact ARM and x86 fixtures. Existing source-contract
conditions remain in force. SCI delivery, MSI-X/ITS/LPI delivery, input, full
uACPI runtime, CXX integration, general callbacks, scheduling, browser behavior,
production readiness and whole-goal/whole-M1 completion are explicitly excluded.
