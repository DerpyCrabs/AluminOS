# ADR0083 — Reuse verified retired x86 virtual reservations

Status: implemented; focused Spark tests, actual guarded guest cycles and the
complete fresh x86 browser command pass. No ARM edits or runs.

## Measured problem

The earlier browser failure reported only `TableError::Capacity`. X86 errors now
retain the previous verified `InspectionReport`; all error conversions preserve
it. A diagnostic derivative deliberately withheld final acceptance while leaving
the real browser running. It reproduced:

```
OwnedMemory(x86 extension preflight: Capacity (retained-tables=512 retained-leaves=181775 table-capacity=512))
```

The live-leaf bound was not exhausted (512*512 = 262144). The fixed table arena
was full. Original metadata, physical-memory and publication limits are unchanged.
Spark2 run `mapping-pressure.IJI1Szpd`, invocation
`run-1793069498072734740-3080591`, retains this failed guest. Its QMP overlay only
withheld final scanout acceptance; it is diagnostic evidence, never an accepted
browser run. The initial diagnostic compile failure and corrected derivative
are retained separately.

A safe numeric host test reproduces the mechanism using the real x86 encoder:
map/unmap at successive virtual prefixes retains empty tables until an eight-page
arena is full despite zero live leaves. Mapping an already verified vacant
reservation then succeeds without allocating another table page.

## Decision and authority

`Active` privately owns a bounded virtual reservation allocator. New reservations
come from verified retired holes first, otherwise from the existing [4 TiB,5 TiB)
window. Free holes are sorted, split and coalesced; retiring the high end rewinds
the cursor. There are 128 reusable-hole records. If those records are full, a
successfully retired hole may be forgotten; this loses reusable address space,
never a live allocation. No table pages or physical ownership are manufactured.

`OwnedMapping` stores its exact reservation, including both guard holes. It stays
affine. Only consuming successful unmap can retire that reservation, after every
chunk's real CR3 invalidation, control/fault checks and actual-root inspection.
The entire reservation is independently checked vacant again before retirement.
Only then can its original Pages return to the frame owner. Publication/change
failure, an abandoned handle or an unhealthy owner never returns a reservation.
The existing Host/Runtime mask and poison boundaries remain unchanged.

Before reuse, the complete reservation is checked vacant again. Live guard pages
remain absent and excluded from the ordinary additive mapper. After successful
unmap, old guard addresses may belong to a later owner: this supersedes ADR0067's
permanent virtual-retirement rule. It does not relax the existing caller duty to
end all foreign pointers, task execution, TLS use and futex loans before unmap.
Those stale accesses were already invalid after physical Pages reclamation.
Numeric Span copies inside the private allocator are bookkeeping, not authority;
only the root-bound affine native owner may request retirement.

No live table is freed, no root/geometry/cache protocol changes, no general unmap
or fixed-address interface is added, and no capacity is enlarged. Reusing the
empty retained translation path prevents table consumption from cumulative
allocations with a bounded reusable working set. Actual simultaneous mappings,
fragmentation and finite metadata/arena capacity can still reject workloads.
This is not arbitrary-duration browser or throughput acceptance.

## Verification and costs

`kernel/memory/tests/virtual_reuse.rs` is x86-only and safe. Four focused tests
cover the real table exhaustion/reuse path (including guards and root walks),
splitting/coalescing and invalid sizes, bounded metadata exhaustion, and all 24
retirement orders of four owners. Missing-helper red and passing logs are retained.
No ARM backend is imported by these tests.

The production Browser case now performs 16 real guarded map/unmap cycles on the
authenticated boot stack, verifies the same virtual address and backing bytes,
and emits a checked record before startup. The host rejects a missing, duplicate
or altered record. Existing HTTPS, physical input, scanout, clock and teardown
checks still run.

The current linked `kernel_main` frame is `0x65a08` (406.51 KiB), browser setup is
`0x1c18` (7.02 KiB), and change path frame remains `0x35548` (213.32 KiB).
Publication/extension frames remain `0x1ba48`/`0x13f98`. With the previously
inspected unchanged walker/publication helpers, the normal bootstrap change chain
is approximately 655 KiB before small call overhead, inside the real 1 MiB stack.
No stack limit was reduced. These measurements do not bound arbitrary foreign
callbacks or exception paths. See retained prologues in `tests/virtual-reuse/evidence/`.

No unsafe operation was added. New allocator and test ceilings are zero; existing
memory/mapping/runtime/IRQ/browser ceilings are unchanged. This is parent source
and runtime verification, not an independent review of the new retirement rule.


## Fresh complete command

Spark2 `run.G8u7N7Hl`, invocation `run-1793070121873249279-3195701`, passed
`./scripts/remote.sh test --target x86_64 --case browser --timeout 290` with wrapper
exit 0. Actual reuse records, all prior HTTPS/input/scanout/bootstrap checks and
final clock verification passed (234.218 seconds within 300). Preedit and final
QMP captures were visually inspected; all 611 checked source/code files match
the frozen manifest. See [evidence](../tests/virtual-reuse/README.md).
The old 512/512 failure is preserved and does not become a success retrospectively.
