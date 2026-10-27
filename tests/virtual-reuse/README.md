# Owned virtual reservation reuse — x86 evidence

The unchanged-capacity x86 mapper now recycles verified retired reservations.
[ADR0083](../../adr/0083-owned-virtual-reservation-reuse.md) describes the authority
boundary, measured failure, guard semantics, stack accounting and limitations.

## Diagnostic failure

Spark2 checkout `/home/crab/Projects/AluminOS-runs/mapping-pressure.IJI1Szpd`,
invocation `run-1793069498072734740-3080591`, reproduced the actual failure:

```
retained-tables=512 retained-leaves=181775 table-capacity=512
```

The diagnostic QMP overlay deliberately withheld final capture acceptance to
keep the real browser alive; [exact overlay](evidence/diagnostic-overlay.patch).
It is never counted as a pass. Original serial/QMP/source manifest and other
artifacts are retained locally under
`target/remote-evidence/spark-2/mapping-pressure.IJI1Szpd/logs/` and remotely in
that checkout. The initial compile caught omitted error conversions; its log and
the corrected failed guest log are retained here separately.

## Focused checks

All checks ran on Spark2 with at most eight build jobs:

```sh
CARGO_BUILD_JOBS=8 cargo +nightly-2026-10-26 test --locked -p aluminos-memory --test virtual_reuse
```

Four tests pass. The real x86 encoder/table model exhausts an eight-page arena
with zero live leaves, then repeatedly maps/unmaps within its retained paths.
The private reservation allocator exercises split/coalesce, live-guard exclusion,
invalid sizes, metadata-full behavior and all 24 retirement orders of four owners.
Missing-API red, mechanism and final green logs are in [evidence/](evidence/).
The helper is safe bookkeeping; these models do not mint hardware authority.

The Browser readiness parser rejects missing, duplicate and altered real-cycle
records. A production guest performs 16 guarded map/unmap cycles, checks address
reuse and backing bytes, and relies on the existing hardware invalidation and
whole-tree inspection before issuing that record.

## Fresh real browser command

```sh
./scripts/remote.sh test --target x86_64 --case browser --timeout 290
```

Wrapper exit **0**, Spark2 checkout `run.G8u7N7Hl`, invocation
`run-1793070121873249279-3195701`, guest
`x86_64-browser-1793070143730477705-3195701`.

Local originals: `target/remote-evidence/spark-2/run.G8u7N7Hl/`.
The remote checkout retains the immutable complete source, actual ELF, frozen
C++ archives/resources, image/firmware and build provenance. [Exact hashes and
source comparison](evidence/runtime-identities.json): **611 code files matched**.
ELF SHA-256: `a9c3798f257e1727acaa8cfd799c2837887adda67eaff692ae417937f44bf175`.

The complete command passed release build/layout, focused host and policy checks,
16 guarded reuse cycles, authenticated HTTPS, all 38 physical input ACKs and five
scanout gates, bootstrap/tree/ACPI evidence, bounded clock verification and clean
acknowledged host quit with guest exit zero. Final clock duration was
234.217827065 seconds within the unchanged 300-second budget.

[Actual acute preedit](evidence/browser-preedit.png) and [actual final café in both
textareas](evidence/display.png) were visually inspected. PNGs are viewing
conversions; the identity file hashes the original QMP PPMs.

## Source boundary review

Only successful consuming unmap retires a reservation, after complete leaf
removal, invalidation and actual-root checks. Failed/abandoned owners retain their
Pages and reservation. A whole-reservation vacancy check precedes retirement and
another precedes reuse. No live guard enters the free list. Ordinary mapping
calls still cannot address the owned window. On bounded metadata exhaustion only
a retired vacant hole is forgotten. Private numeric spans are not public authority.
All callers must already have ended foreign references, futex loans and stack/TLS
use before unmap; address reuse does not extend those invalid references.

No unsafe operation was added; new allocator and test budgets are zero. Saved
linked prologues show the normal bootstrap path remains within its 1 MiB stack.
This is parent implementation/verification evidence, not an independent audit.
Finite simultaneous-mapping and fragmentation bounds still exist. No arbitrary
browser endurance, general recovery, performance, ARM or whole-goal completion
is claimed. No local builds/tests/VMs, ARM target builds or agents were used.
