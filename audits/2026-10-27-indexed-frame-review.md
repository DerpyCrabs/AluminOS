# Focused indexed frame accounting review — 2026-10-27

## Scope and evidence

Independent source review of `kernel/memory/src/frames.rs`, ADR0102,
`kernel/memory/tests/frames.rs`, and `kernel/memory/tests/frame_model.rs`.
Compared the previous allocator at HEAD. Read only the relevant FrameOwner
construction/capacity and bootstrap stack declarations to assess downstream
uniqueness and storage consequences. No builds, tests, benchmarks, guest runs,
browser checks, delegation, or implementation edits were performed. Test
descriptions below are observations about source, not passing-test evidence.

## Finding: actual production capacity needs stack evidence before integration

**Integration gate; no demonstrated stack overflow.** ADR0102:24–27 correctly
calls out increased inline metadata and pending constructor/stack verification,
but its 8192-slot example understates the largest configured FrameOwner pool.
`kernel/src/frame_owner.rs:16–18` uses `2 * MAP_CAPACITY + 512` for the Google
profile. With `kernel/src/boot_memory.rs:5–7`, this is **16896 slots**, or
**811008 bytes (792 KiB)** of node storage. The Speedometer variant uses 8704
slots, or 408 KiB; ordinary images use 512 slots, or 24 KiB.

The 48-byte node figure is consistent with the field sizes and usual 64-bit
target alignment (three u64s, four u32s, two byte fields, trailing padding).
It is a source-layout calculation, not a measured `size_of` result or a stable
Rust representation guarantee. State and RefCell headers add a small overhead.

`NumericFramePool::new` constructs the full inline array at frames.rs:249–253
and returns it through RefCell/Result; FrameOwner acquisition constructs and
returns another enclosing owner at frame_owner.rs:179–183. Source cannot prove
how many large stack temporaries survive optimization or how their lifetimes
overlap other boot locals. The requested stacks are 8 MiB, 4 MiB, and 1 MiB
respectively (main.rs:126–128); those budgets alone do not establish peak usage.
Parent should keep the ADR's verification gate open, document the actual
capacities, and obtain target/profile-specific generated-code or stack-usage
evidence plus guest acquisition smoke evidence before declaring integration
complete. Do not reduce capacity merely to make the enlarged state fit.

## Allocator correctness assessment

No concrete algorithmic blocker found in the inspected implementation.

- **First feasible and errors:** `find_fit` traverses free extents in address
  order. Subtrees whose maximum raw extent length is below the request cannot
  contain an aligned fit. Metadata-expensive candidates set Capacity and allow
  later candidates; absent such candidates the result remains OutOfMemory.
  Alignment/size validation and range construction precede mutation. Successful
  preflight reserves exactly the prefix/suffix slot count. This preserves the
  previous first-feasible policy, error precedence, and partition-capacity
  meaning; alignment and metadata pressure can still cause linear backtracking.
- **Stable AVL deletion:** `extract_min` moves links rather than copying extent
  payloads. Removal installs the extracted successor's existing index with the
  old left subtree and the residual right subtree, then refreshes/balances it.
  Both immediate-successor and deeper-successor cases preserve index identity.
  Keys change only after removal from the free tree; augmentation is refreshed
  on reinsertion and affected ancestor paths.
- **Lease identity and release:** allocation keeps the chosen free node as the
  occupied lease node and obtains separate slots for its free fragments. Only
  free neighbors are returned to the unused chain. Release keeps its own node,
  removes at most two physically touching free neighbors, repairs outer links,
  and inserts the merged free extent. No live or retained lease slot is recycled.
  Private, non-cloneable leases and unexposed RefCell guards support infallible
  release without allocation or externally induced borrow reentrancy. AVL work
  remains necessary even though coalescing examines only immediate neighbors.
- **Constructor and retention:** sorted usable-range selection, reservation
  union subtraction, and adjacent-free append merging preserve final-capacity
  semantics, including fully reserved N=0 pools. Repeated coverage scans handle
  chained overlapping reservations. Construction failure discards local state.
  `retain` forgets the lease while leaving its occupied node unavailable; copied
  numeric ranges cannot release or manufacture leases.
- **Authority:** the safe crate still accounts for numbers only. Its constructors
  do not authenticate physical RAM. Nevertheless, FrameOwner's zeroing and safe
  slice access rely on this allocator never issuing overlapping live leases;
  numeric-only documentation would not excuse a uniqueness regression. None
  was identified in this review. No broader mapping/copy assessment is implied.

## Test evidence limits

The existing tests explicitly cover reservation union, adjacent usable ranges,
N=0, overlap, alignment/overflow failures, full-capacity drop permutations,
retention, and skipping an earlier metadata-expensive fit. The new page-owner
model independently tracks owners and compares chosen ranges, error classes,
and availability after operations across three capacities and three seeds.
Its unique owner labels correctly keep adjacent distinct leases separate.

The internal invariant checker checks AVL ordering/balance/augmentation,
partition links, free-index membership, and occupied/unused disjointness. Its
deterministic history exercises allocation, deletion, release, and reuse, but
the randomized integration model does not invoke that private checker. The
model's retention branch is conditional on a live randomly selected slot in
the final 99 steps; source alone does not establish that it executes for the
chosen seeds. The existing explicit retention test provides direct coverage.
These are limits of the available test evidence, not demonstrated correctness
failures or requests to expand this review into implementation work.

## Disposition

Source review supports the design and preserved observable semantics. Keep
production stack/image validation pending, with the actual 16896-slot maximum
included. Compilation, test success, performance improvement, and guest safety
have not been established by this review; parent owns those integration checks
and consequential choices.
