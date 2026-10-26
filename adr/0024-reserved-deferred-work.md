# ADR0024 · Reserved native deferred work

Status: accepted as owned deferred-work plumbing in the booted native Host;
sustained asynchronous workloads and actual SCI event delivery remain separate.

Use a bounded, safe `WorkQueue<W, N>` in kernel/platform for owned deferred work.
Reserve one slot before registration; scheduling moves W into that existing
slot without allocating. Duplicate-pending and invalid-ID errors return the
unconsumed work. Dequeue removes the callback and all FIFO links before the
caller releases its lock and invokes foreign code, so callbacks may free their
own reservation or reschedule without a later access to freed item metadata.

IDs are local to one queue, monotonic and never reused within that queue. The
Host translates its opaque firmware handles through `resolve`; these IDs are
not cross-queue or physical-memory capabilities. Full queues and ID exhaustion
fail honestly. A pending item cannot be released. Mutable access serializes the
safe queue; the native Host remains responsible for real interrupt masking,
synchronization, callback quiescence and draining transitive work. Nothing is
serialized or sent through a protocol. No callback is executed by this module.

The fixed bound trades a small preallocated metadata array for allocation-free
IRQ scheduling. Capacity is supplied by the consumer and reserved before it
promises scheduling success. There is no silent overwrite or dropped callback.

Spark3 `/home/crab/Projects/AluminOS-runs/work.HmhZk12K`: missing-module RED,
five host tests GREEN, both freestanding library checks GREEN. Tests cover
FIFO, capacity, duplicate ownership return, release/reuse after dequeue,
transitive rescheduling and invalid handles. Exact unsafe count is zero in
source and tests. No guest or actual firmware dispatcher was exercised here.
Independent source review: `audits/2026-10-26-runtime-guard-source.md`.

Scoped acceptance: [native ACPI review](../audits/2026-10-26-native-acpi-acceptance.md).
Earlier pending statements describe the recorded implementation stages; the audit
and runtime record delimit the accepted final scope.
