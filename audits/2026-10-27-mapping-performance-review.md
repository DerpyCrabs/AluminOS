# Mapping performance independent source review — 2026-10-27

Scope: current diff in ADR0098, memory tables/extensions tests, ARM memory and
mapping owner, native benchmark/browser wiring, and unsafe-budget additions.
Read-only source review except this requested record. No builds, tests, agents,
or commits. Parent owns focused verification and comparative runs on Spark3.

## Blockers

None found in the reviewed implementation.

## Reviewed invariants

- `kernel/memory/src/tables.rs`: overlay insertion maintains unique sorted
  `(table ID, slot)` keys; expected values are read before insertion, capacity
  and duplicate rejection retain their former precedence, and untouched old/new
  entries still read backing/invalid respectively. Publication grouping changes
  only the publication plan: `publish` independently sorts a copy for binary
  lookup, leaving initialization/publication slices intact. Change plans already
  use the sorted overlay. Whole-tree old/prospective validation, identity and
  expected-value checks, and full actual post-publication inspection remain.
- Existing `inspect_roots` and `vacant` retain their defensive inspections.
  New root/intention queries explicitly promise no fresh descriptor validation;
  the added externally mutable-store test distinguishes these contracts.
- ARM shortcuts are supported by actual concrete contracts: one-shot private
  non-cloneable `boot_store::Store`, architecture-private publication token,
  Runtime's retained sole-PE vector/mask boundary, control/root comparisons,
  and `paging::Format::new`'s exact TCR check excluding HA/HD (AF is preset).
  No intervening arena writer or foreign callback occurs between publication
  readback and numeric root comparison. Generic safe traits are not treated as
  ownership evidence. Reservation queries precede full mutation preflight.
- Retirement still authenticates the affine healthy owner, removes exact chunks,
  performs break-before-make and completed TLBI/barriers, reads back the whole
  resulting tree, checks controls/roots, checks the complete reservation including
  guards, then releases VA metadata and returns physical pages. Error paths
  retain quarantine rather than releasing backing.
- The benchmark has exactly five volatile-access unsafe blocks, matching its
  budget entry. Bounds derive from live whole-allocation leases; RW accesses end
  before protection/release, and the RO check only reads. Browser setup registers
  and admits the initial owner stack before this branch; the outer mask persists
  throughout execution, which precedes foreign startup. Successful timed paths
  suppress periodic map/time/phase/VA diagnostics; samples and final reports are
  emitted outside timers.

## Nonblocking limitations

- The unconditional “no serial I/O” wording at
  `kernel/src/mapping_benchmark.rs:97` and in ADR0098 is stronger than the code:
  timed backend allocation failures still log at
  `kernel/src/personality_backend.rs:589-593`; failed mapping diagnostics remain
  in `kernel/src/browser_guest.rs:515-517`, ARM preflight, and Host error paths.
  These abort the run before a successful timing sample is emitted, so successful
  samples are not contaminated. Qualify the claim as successful measured paths
  if retaining these useful failure diagnostics.
- Source review does not establish hardware execution, stack headroom, benchmark
  completion at 511 background owners, or performance improvement. Focused host
  checks and Spark3 execution remain pending; no timing results were reviewed.
- Scrambled overlay coverage exercises insertion and lookup directly; existing
  extension tests exercise publication. There is no new explicit adversarial
  end-to-end test targeting a publication grouping that scrambles slot order.
- RO enforcement/fault behavior is intentionally not measured; reads verify
  contents/lease state only. Full-buffer volatile byte loops include loop and
  assertion cost. Generic planning remains potentially quadratic on insertion,
  and whole-tree inspection costs remain; the ADR states these limits.
