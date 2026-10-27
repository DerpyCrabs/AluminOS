# Candidate11: Google ARM numeric partition extent8704

The actual Speedometer run9 `run.ypGlVXYJ` failed allocating19 pages at256KiB
virtual alignment: `Allocation(Capacity)`, pool availability4096 partition
entries/224153 free pages/206151 largest free run. Over875MiB remained free;
this is numeric partition metadata exhaustion, not physical OOM. Last sampled
live owned mappings3744. Exact serial hash and failure tail remain separately
in `previous-failure.txt`; no failed run is overwritten or represented as passing.

Only production edit is `kernel/src/frame_owner.rs` EXTENT_LIMIT/comment, after
explicit parent ownership confirmation. The ARM-only Google launch feature now
selects `2 * MAP_CAPACITY + 2 * MAP_LIMIT` =2*4096+2*256=8704. Other profiles retain
512. MAP4096, TABLE2048, RAM2GiB, ownership and numeric allocation algorithms are
unchanged; no new dispatch/unsafe or relaxed alignment/alias/retirement rule.

## Partition basis and finite headroom

`kernel/memory/src/frames.rs` stores a complete sorted partition of usable
memory. Both occupied and free extents count; allocation can replace one free
extent with occupied plus before/after, preflighting both insertions. Release
marks the retained occupied entry free and coalesces adjacent free entries.
It is not a ledger of only live mappings. Permanently retained/unpublished
leases also occupy entries. Thus matching4096 mapping intentions with4096
partition entries was insufficient even with abundant genuine backing.

For O occupied intervals across U usable islands, separating free runs may
number O+U, hence a partition can approach2*O+U. Twice MAP provides finite space
for owned leases plus separating fragments;512 additional entries accommodate
permanent/unpublished allocations and initial islands beyond that simple view.
This is an explicit bounded diagnostic allowance, not proof every future
allocation/fragmentation pattern fits. MAP bounds virtual intentions, not every
physical pool lease; future excess still fails Capacity atomically. No hole is
silently lost and no occupied lease becomes reusable through this change.

## Single integrated build and actual stack evidence

Spark3 browser-speedometer build-only `run.fBkQZJbU`, invocation
`run-1793103842313758986-906283`, passes max8 jobs. Same immutable snapshot's
arch-check ran once and passes. No guest/server/port or other build by this task.
Exact source/ELF identities, complete build output, selected actual prologs/calls,
source-policy result and frame comparison are retained here.

Only selected actual frames differ from corrected candidate10:

| Function | Old bytes | New bytes |
|---|---:|---:|
| kernel_main |1503408|1724592|
| FrameOwner::acquire |98496|209088|

The full compiled main increase221184 includes multiple pool copies; acquire
increases110592. Actual sizes, rather than one estimated storage array, enter
the audit. Other major frames remain takeover1082624, change1328432,
inspect133376, setup3558496, enter7344 and smoke704. Existing conservative
inspection constructor/sort bound176448 remains valid.

Bootstrap = main1724592 + smoke704 + runtime176 + change1328432 + inspect176448
=3230352 bytes (~3.08MiB), leaving963952 under4MiB. Main+takeover+inspection
=2983664 is smaller; main+pool acquisition1933680 is also smaller.

Browser metadata1506528 remains below2MiB remaining guard with590624 margin.
Startup3565936 plus metadata5072464 remains below8MiB owner with3316144 margin.
Workers remain4MiB. Dispatcher/main frames do not remain across the real owner
stack switch. These are finite changed-path bounds, not arbitrary recursion or
panic-path guarantees. Guard pages and actual stack admission remain required.
Parent owns subsequent actual guest/workload acceptance.
