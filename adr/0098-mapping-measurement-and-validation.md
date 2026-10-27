# ADR0098 — Mapping measurements and transaction-local validation work

Status: implemented; focused memory tests and ARM mapping matrix pass.
Independent source review passes; real Google search/scrolling passes manual
guest review in run.JGYd5VMe. No new Speedometer result.

The ARM browser's accumulated mapping time is substantial, but existing totals
combine ownership, validation, zeroing and translation publication. They do not
measure TLBI alone. Compare real native service operations with Linux anonymous
mapping reservation plus materialization, using 4KiB–16MiB targets and 0/63/511
live materialized background allocations. Both use the existing 1CPU/8GiB ARM
KVM environments and fixed 3 warmups/21 measured trials. Retain all raw samples,
configuration and distinct failed/corrected runs. No browser semantics change.

Linux lazily allocates anonymous pages; native mappings eagerly allocate and
zero backing. End-to-end allocate/materialize/release is the useful comparison;
reservation alone is not. Linux backgrounds have both packed and guard-separated
profiles with actual VMA counts. A second full-buffer write/read variant exposes
bandwidth cost. Permission transitions verify readable contents and lease state,
not hardware write-fault enforcement; existing architectural fault probes remain
separate. The benchmark has five bounded volatile-access unsafe blocks, no new
memory authority, and executes before foreign startup on the authentic registered
owner stack under the existing IRQ mask. Periodic serial diagnostics are disabled inside
its timing regions only; raw records are emitted outside those regions. Failure
diagnostics abort the run before successful timing samples are emitted.

Pending descriptor writes are indexed by exact (table, slot), making prospective
reads logarithmic instead of scanning every write. Sequential leaves append;
non-monotonic insertion shifts a suffix. This does not claim worst-case linear
planning. Publication still groups reachable/unreachable writes separately and
builds a sorted prospective index for its independent inspection. All generic
preflight, whole-tree validation, expected-value and actual readback checks remain.

ARM's concrete private table arena has one masked PE, disabled hardware AF/dirty
updates and no mutable aliases exposed to components. After publish() completes
its full actual-tree readback, the architecture now checks actual control/root
registers and numeric root identities without immediately walking that identical
tree again. Reservation/retirement consult immutable intentions under the same
exclusive owner. Mutation preflight and publication still inspect actual entries;
retirement still completes break-before-make/TLBI and full publication readback
before returning VA or physical pages. No generic safe trait is promoted to an
ownership proof. New numeric queries explicitly do not claim descriptor validity;
the old defensive inspect_roots/vacant APIs keep their full checks. x86 callers
retain their original validation sequence. No TLBI scope/barrier changes here.

This uses the existing exclusive arena contract rather than introducing a trusted
store cache. A future incremental owner could avoid whole-tree work entirely,
but needs a separate invariant-preserving API with checked touched paths, owned
identities, transitions and readback; safe generic encoders/stores may change
answers and cannot silently receive that shortcut. SMP would require revisiting
the exclusive interval and translation-shootdown contract first.

Linux6.8 sources and hashes are retained under tests/mapping-performance/linux/.
Its global kernel invalidation path differs from ASID-scoped user mappings; the
user fault handler's no-op update hook is not authority to skip EL1 publication.
