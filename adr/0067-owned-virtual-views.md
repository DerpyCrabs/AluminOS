# ADR0067: native owned virtual views and guarded backing

Status: implemented for x86, focused host and freestanding evidence; independent
review and parent-owned guest permission/guard acceptance pending. No ARM source
change or target build. This follows the owner's current x86-only direction.

## Decision

`arch::memory::owned::OwnedMapping` is an affine native capability, constructed
only by consuming authentic `Pages<'static>` through the same-owner Runtime
vector/mask boundary. `Layout::{Plain,Guarded}` selects an absent guard page at
each end. `Access::{ReadOnly,ReadWrite}` describes an NX virtual view. No numeric
virtual-address input, POSIX flags, file handles, executable permission or native
POSIX interface is added. File snapshot population and anonymous initialization
belong to the personality before ownership transfer. This is real page-table
backing, not heap storage returned as an alleged virtual mapping.

The owner reserves monotonically within [4 TiB,5 TiB). Whole reservation vacancy,
including guards, is independently inspected before the first publication. The
ordinary additive entry rejects that entire window, so it cannot later fill a
guard or overwrite a retired reservation. Mapping chunks contain at most 56
pages, leaving room for new ancestors within the existing 64-write plan. Maximum
allocation is 7168 pages (28 MiB); manifest/table capacity may reject earlier.
No physical address is accepted as an ownership assertion.

The capability retains `ManuallyDrop<Pages>` with private metadata and no direct
map accessor. Rust borrow checking prevents transferring Pages with a live slice
borrow. Pointers obtained before transfer confer no ongoing right to access the
allocation; dereferencing them requires unsafe code and violates the exclusive
ownership contract. The mapped owner exposes only numeric foreign-call address,
length and last successful access metadata. Foreign accesses require the
personality's unsafe boundary and must stop before protect/release.

RO means the owned virtual view is RO/NX. The internal HHDM remains RW/NX to
preserve FrameOwner's permanent coverage contract. Thus RO is neither physical
immutability nor an isolation boundary against arbitrary CPL0 code. A separate
numeric `Manifest::insert_owned_alias` admits this view while ordinary `insert`
continues rejecting writable/read-only aliases. Both paths reject physical W/X
aliases; owned insertion rejects execute outright. There is no JIT claim.

## Protection, release and failure

`Runtime::protect_owned` changes the whole capability. `unmap_owned` consumes it
and returns the original Pages only after all leaves have been removed, a real
same-root CR3 reload has invalidated non-global TLB/paging caches, controls and
fatal resources have been rechecked, and the actual CR3 tree has passed readback.
Dropping returned Pages releases frames normally. Existing bytes are untouched.
There is no successful no-op for protection/removal, and no native numeric API
that can protect or remove a kernel mapping.

`VerifiedTables::try_prepare_change` builds a bounded exact-intention plan. It
never splits an intention or changes its physical identity. Independent old and
prospective whole-tree inspection, exact old descriptor values, same-arena store
identity checks and post-publication inspection remain mandatory. Empty ancestor
tables remain reachable and owned, allowing later extensions to reuse them.
Initial strict builder/public `inspect` still reject unnecessary empty subtrees;
live inspection admits retained empty subtrees while checking all slots, unique
reachability, exact allocation identities and all remaining leaves. No whole new
page-table tree is built per operation.

The private Store checks the entire replacement list before aligned volatile
writes. Architecture code supplies the x86 A/D mask (0x60); shared storage owns
no x86 descriptor policy. Protection preserves A/D updates and removal writes
zero. Runtime uses the original fatal/IRQ vector guard and restores it afterward;
PCIDE/PGE remain disabled and all original control/cache/root checks remain.

After publication starts, errors are not rollback. The wrapper is poisoned on
publication/readback failure; a partially changed allocation is marked unhealthy,
and Runtime/Host fail closed. ManuallyDrop retains the actual lease even when an
error consumes or drops the handle. No partially unmapped Pages return to Frames.
Prepublication map failures can drop Pages normally because no alias was exposed.
No callbacks, allocation or page reclamation occur inside publication.

## Limits and costs

Only whole-allocation operations are supported. No partial POSIX unmap/protect,
fixed placement, remap, shared-file coherence, demand faults, copy-on-write,
PROT_NONE transitions, executable mappings, SMP or user-mode isolation. Guard
holes are permanently absent. Virtual reservations are never recycled, and
retained empty table pages are never reclaimed: the finite arena can exhaust
across repeated allocations even when physical backing was released. Metadata
capacity may fail after earlier chunks published; this quarantines backing and
poisons Runtime rather than pretending to roll back. Generic errors currently
fail closed even for recoverable native admission errors.

Each chunk performs bounded whole-tree verification; this favors auditable
correctness over browser allocation throughput. No performance claim is made.
The compile-probe change path alone uses approximately 193 KiB of stack; callers
must measure the complete nested path when moving calls onto personality thread
stacks. The integrated Cxx image already requests a 1 MiB boot stack. Its linked
`kernel_main`, `cxx_guest::run`, and `change_owned` frames are respectively
`0x438d8`, `0x17248`, and `0x30378` bytes, before smaller nested frames. Thus the
older 512 KiB publication budget is insufficient for this integrated call chain.
The Cxx task's separate 1 MiB guarded stack is installed only afterward.

## Evidence and unsafe budget

See `audits/owned-vm/README.md` and `audits/2026-10-27-owned-virtual-views.md`.
Exact proposed ceilings, owned by parent policy integration: memory.rs 16,
runtime.rs 19, new mapping_owner.rs 8, boot_store.rs 12, new removal.rs tests 4.
Generic tables.rs and manifest.rs remain zero. Every new unsafe block is either
the existing vector-guard delegation, private same-owner publication/CR3 reload,
or aligned store access. This ADR does not mark independent review complete.

### Browser-driven manifest lookup cost (2026-10-27)

Eight read-only QMP samples during a real x86 browser startup landed in mapping
validation; five specifically hit the per-leaf linear manifest lookup. The
walker now retains the previous matching entry for its immutable manifest.
Every leaf is still decoded and checked; misses search normally, and each
inspection starts with an empty cache. No descriptor authority, unsafe budget,
public API, failure semantics or active-root validation is relaxed.

Spark2: focused lookup test plus 15 table and 2 production x86 store tests pass.
Exact diagnostic scope and logs: `tests/browser-build/evidence/profile/`.
A subsequent guest is required to establish actual startup improvement.

The cache-only guest then exposed the analogous per-entry write-plan search in
`ExtensionOverlay::read`. Private exact touched-table membership now skips that
search only when the plan has no write for the table. Every write updates it;
reconstructed overlays derive it from all saved records. It is not a page-content
or validity cache. All whole-tree checks and publication readbacks remain.
The same focused checks pass, and removing membership publication fails the
production x86 store regression. No unsafe/public API changes.

## Measured browser manifest pressure, 2026-10-27

Actual HTML delivery reached rendering but 56-page chunks exhausted the 512-entry
manifest. Owned x86 map/change now uses bounded 256-write plans and 248-page
chunks; public legacy extension/storage stays at 64. Maximum whole allocation
stays 7168 pages. Authority, aliases, readback, invalidation and failure quarantine
are unchanged. The synthetic 128 MiB pressure example needs 133 manifest entries
with the new chunks; this is not a single admitted 128 MiB allocation.

Focused tests, actual linked layout, source/stack review and exact budgets are
recorded in `tests/browser-build/evidence/owned-burst/README.md` and
`audits/2026-10-27-browser-render-capacity.md`. Guest acceptance remains pending.


### Verified virtual retirement reuse (2026-10-27)

[ADR0083](0083-owned-virtual-reservation-reuse.md) supersedes the monotonic-only
reservation rule for x86 after a measured 512/512 retained-table exhaustion.
Live guards remain absent. A successfully consumed, fully unmapped and
invalidated reservation may be reused; failed/abandoned mappings remain
quarantined. Physical ownership, actual-root inspection and caller quiescence
requirements remain unchanged. The later 248-page publication chunks remain as
reviewed in the browser render-capacity audit.
