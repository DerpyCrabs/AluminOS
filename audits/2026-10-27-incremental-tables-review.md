# Incremental trusted tables independent source review — 2026-10-27

Scope: ADR0099, HACKS, new `tables/owned.rs`, manifest refactor, shared
tables changes, ARM memory/mapping-owner integration, concrete boot store and
encoder, owned-table tests and unsafe budgets. Source review only: no builds,
tests, implementation edits, subagents or commits. Other dirty work preserved.
Parent retains integration decisions and Spark3 verification. The working tree
was changing during review; line references describe the source inspected here.

## Blockers

None outstanding in the final source spot-check. B1 below was corrected by
concurrent parent work during this review; the reviewer made no implementation
change.

**B1 — resolved during review: private module paths prevent integration from compiling.**
`kernel/memory/src/tables.rs:12` declares `mod owned;`, with public type
re-exports at line 13. Nevertheless `arch/aarch64/memory.rs:62` names
`aluminos_memory::tables::owned::OwnedTables`, and
`kernel/memory/tests/owned_tables.rs:11` imports `tables::{owned::*, *}`.
Both consumers are outside the memory library and cannot access its private
module (Rust E0603). Use the existing public type re-exports or deliberately
make the module public. This is direct visibility evidence, not a compiler-run
result; no build was run. Final source spot-check finds ARM using
`tables::OwnedTables` and the test using `tables::*`, resolving both private
module paths. No implementation fix made by this review.

No additional correctness blocker found under the documented unsafe contract.
That assessment is conditional on faithful store/encoder semantics and the
concrete sole-PE, masked, immutable-control integration, not on generic safe
verification alone.

## Trusted invariant and incremental preservation

- `owned.rs:23-31` requires genuine fixed faithful store/encoder, permanent
  exclusive backing, no escaping references, disabled hardware mutation and
  callback-only reachable descriptor mutation. Read together with the detailed
  TableStore/TableEncoder contracts in `tables.rs:34-37,70-79`, this supplies
  stable identities, exact reads/writes, canonical injective geometry and full
  effective ancestor semantics. Merely stable but dishonest implementations do
  not satisfy admission. The private Publication capability is the narrowly
  authorized callback writer, not general external mutation authority.
- Admission (`owned.rs:35-43`) performs a fresh complete retained-tree audit,
  then validates physical identity and contiguity of every usable arena slot,
  including unused slots. The full walker rejects duplicate/cyclic table use
  (`tables.rs:789-795`) and unreachable allocations (`tables.rs:638-640`).
  Capacity and checked base/offset arithmetic bound subsequent resolution.
- Preparation borrows the owner mutably, creates only a W-sized write array and
  scalar metadata, and does not write the store (`owned.rs:98-110,114-124`).
  Rejection or dropping a plan therefore preserves bytes and owner health.
  Every request page gets a checked canonical location, exact old leaf or invalid
  slot, and a decode of its proposed descriptor under the actual path context
  (`owned.rs:132-163`). `check_leaf` compares PA, kind and all effective access
  fields, including readability and supervisor-only status (`126-130`).
- New children use distinct monotonically allocated suffix IDs only at invalid
  edges (`153-159`). Each creation is immediately followed down its unique path;
  later pages reuse the staged edge. Existing edges cannot be repointed by an
  extension and change/removal touches leaves only. Given the admitted acyclic
  unshared old tree and injective geometry, every new node becomes reachable
  exactly once and cannot introduce a cycle or second parent. No P-sized seen
  bitmap or full prospective-tree traversal is needed for this induction.
- Alias validation scans the current intentions before writes (`owned.rs:101`;
  `manifest.rs:171-197`). Exact NX Normal changes exclude precisely the original
  intention and retain cache/W-X checks; owned RO/RW aliases retain their prior
  explicit policy. Ordinary insertion still enforces W/RO compatibility.
  Replacement commit cannot acquire a new capacity failure: it removes an exact
  checked entry first, with no intervening manifest mutation. Removal cannot
  strand an allocated table: empty ancestors remain reachable and retained.

## Publication, failure and architecture integration

- Sorted `(table,slot)` writes place all old-table writes before fresh-suffix
  writes. Expected old values are checked before any attempted store
  (`owned.rs:177-179`). Health is cleared before initialization, callback or any
  later fallible operation (`182`); only completed readback and intention commit
  restore it (`193-198`). Initialization failure, callback error/panic and any
  post-store readback failure leave poison. Failure in the initial read-only
  checks need not poison because this transaction has attempted no writes.
- Every new page is initialized and every slot read back before parent
  publication, then checked again afterward (`183-189`). Changed descriptors and
  every affected path are read back (`188-191`). Untouched old subtrees rely on
  lifetime exclusivity, not on a stale cached verification claim. A callback
  that alters another old entry violates `169-174`; incremental readback does
  not promise detection of arbitrary such violations. BBM intermediate invalid
  stores are the architecture-required implementation of the listed changes.
- ARM's Store is a one-shot permanent contiguous aligned static arena with
  bounded volatile accesses (`kernel/src/boot_store.rs:87-177`); dropping tokens
  never reclaims it. Format has private immutable state and an exact TCR check
  excluding HA/HD (`arch/aarch64/paging.rs:63-74`); AF is preset. Admission is
  after actual switch/control/root inspection (`memory.rs:691-712`).
- ARM checks current controls, roots and DAIF before mutation
  (`memory.rs:168-172`, `mapping_owner.rs:215-219`); `State::same_controls`
  includes both roots, TCR/SCTLR/MAIR, VBAR and DAIF (`memory.rs:259-271`).
  Extension orders staged contents, publishes and completes TLBI/barriers even
  on publication error (`187-192`). Changes break all listed old leaves, complete
  TLBI, then make replacements and complete TLBI again
  (`mapping_owner.rs:226-253`). Postchecks compare actual controls/roots and
  admitted numeric root identities; failures discard the active table owner
  (`memory.rs:195-207`, `mapping_owner.rs:254-264`). No backing is reclaimed.
- Retirement authenticates the affine healthy owner, removes every exact chunk
  with actual leaf/path readback and completed invalidation, then checks the
  complete reservation including guards against intentions before returning VA
  metadata and physical Pages (`mapping_owner.rs:175-205`). Under preserved
  exclusivity, intention vacancy follows actual absence inductively; an extra
  full tree walk is unnecessary. Partial failure leaves the ManuallyDrop lease
  and reservation quarantined. Guard absence follows initial reservation
  vacancy and the fact that all subsequent writes stay within exact chunks.

## Runtime bounds, generic API and budgets

- Runtime owner stays borrowed; no P-sized identity cache or N-sized manifest
  clone is created by the owned path. Existing-path descriptor work depends on
  requested pages and W, not untouched arena size/live leaves. New-page work is
  bounded by fresh nodes (at most W) times 512 slots. Sorted insertion can move
  O(W) writes per insert. Manifest validation/coverage remain O(N), and exact
  removal shifts surviving entries in place (`manifest.rs:141`): this is not a
  claim of O(1) metadata work or zero N-dependent memory movement.
- Safe generic preparation/publication still performs full defensive audits;
  `VerifiedTables::vacant` still audits before its newly factored intention
  query (`tables.rs:1264-1275`). Numeric root/intention queries explicitly do
  not claim fresh descriptor evidence. Overlay lookup now uses a sorted copy
  for prospective inspection while retaining publication grouping. No x86
  runtime switch to the trusted owner was found; generic alias policy retains
  prior behavior. The refactor adds no safe bypass of generic verification.
- Source keyword inspection matches the requested new ceilings: two unsafe
  declarations in owned.rs, two test helper blocks, and one added ARM admission
  block (memory.rs ceiling 14 to 15). The ARM publication unsafe blocks replace
  previous blocks; mapping_owner.rs remains eight. Budgets were read, not run.

## Test evidence and remaining verification

The new tests source covers contiguous admission on both formats, add/change/
remove/reuse with fresh full audits, prepare-failure byte preservation, four
publication/initialization failures with poison, and equal descriptor-read
counts for one existing-path mutation with different untouched sizes
(`owned_tables.rs:140-312`). The tests' Rc alias and deliberate omitted/wrong
writes are explicitly numerical simulation/fault injection, not production
admission examples. A dishonest encoder, mutated identity, arbitrary extra old
entry writes, concurrent writer or enabled hardware A/D would violate the
formal caller contract; inability to catch every such event is not by itself a
bug in this trusted specialization.

Coverage gaps for the parent's focused verification: no explicit restrictive
ancestor/effective-permission rejection test in this new suite; no failure
injection at each partial initialization/readback position; no callback that
applies all writes and then reports failure; no direct new-node W-boundary
stress or varied-manifest-count check. The bounded test counts store reads and
identity queries, not stack copies, manifest scans or total runtime. The two
faults that omit/change descriptors violate the callback contract, whereas a
reported store/callback error is an allowed fallible outcome that must poison.
Source review establishes the corresponding error paths, not executed results.
Spark3 tests, guest behavior, stack headroom and performance remain the parent's
responsibility. No timing or hardware success is asserted here.
