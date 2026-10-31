# ADR0102 — Indexed bounded frame accounting

Status: implemented; focused model, numerical and ARM guest verification complete.

The 2026-10-31 production update replaces the profile extent quotas with
`NumericFramePool::memory_backed`. Stable numeric indices, the free-extent AVL
index, alignment, reservation exclusion and allocation-free lease release are
unchanged. Metadata grows fallibly from the initialized heap; that heap must not
reenter the frame pool. `new` retains its allocation-free fixed capacity for
bootstrap or explicit bounded controls. Boot-input classification also admits
the actual number of entries rather than rejecting entry 257. The profile sizes
and measurements below describe the earlier fixed-storage implementation.

Run `cargo test -p aluminos-memory -p aluminos-platform-tests` for the numerical
and ownership controls, including 1,500 live leases, fragmented reuse, 700 boot
islands and concurrent metadata growth. These host controls do not establish
guest execution of the production update.

A general host measurement of the existing safe NumericFramePool shows cost
scaling nearly linearly with live extent count: allocate/drop at4096live leases
costs about11.5µs with one free tail and27.9µs with fragmented holes for larger
requests. This is numerical bookkeeping, not a physical-memory or browser
measurement. The old sorted array scans occupied extents, shifts entries on
split, searches again on release and compacts the whole partition to coalesce.

Keep the exact bounded partition/lease API and lowest-address first feasible
allocation policy. Store extents in stable preallocated slots; maintain address
neighbors independently from an AVL index containing only free extents. The
index caches subtree maximum free length, permitting pruning without inspecting
live allocations. A lease retains its private slot identity; release examines
only immediate physically adjacent free neighbors and returns their metadata
slots to the unused chain. All metadata required for splits is preflighted.
Release remains allocation-free and infallible; retained leases stay occupied.
No physical-access authority, heap dependency, unsafe code, scheduler, VM or
benchmark special case is added. Arbitrary alignment or metadata pressure can
require tree-search backtracking; worst-case logarithmic allocation is not claimed.

u32 slot indices keep nodes48bytes. N must fit their sentinel representation;
8192slots require about384KiB of state, twice the prior metadata footprint.
Actual profiles are512slots/24KiB ordinary,8704slots/408KiB Speedometer, and
16896slots/792KiB Google; requested bootstrap stacks are1/4/8MiB respectively.
The actual guest stack/constructor path and image must be verified rather than
assuming source-level return-value elision. No capacity reduction is permitted.
Independent page-owner model histories check allocation choices/error atomicity,
reservations, alignment, releases and retention. Internal invariants cover AVL
balance/augmentation, partition linkage, unused slots and identity disjointness.
Existing ownership/capacity tests remain applicable. Full guest mapping and
browser verification follow host numerical measurements; no browser gain is
inferred from the host result.

Focused memory tests and independent review found no allocator defect. The
initial new model test had an inference-only compile error, retained separately;
explicit lease typing corrected it. Extended2500-operation histories per seed
and capacity pass, with retention delayed until the end to avoid starving the
main churn coverage. Host rerun shows4096live one-tail pairs~34–35ns and fragmented
large requests~681ns, versus~11.5µs/~27.9µs. Single-live pairs increase~18→34ns;
this is a measured small fixed-cost tradeoff, not a universal speedup claim.

Target evidence: run.HLOSvoYV passes the largest16896-slot mapping/copy/fill
matrices with the existing8MiB boot stack; run.lBaPQRcH passes ordinary512-slot
frame acquisition/display on the existing1MiB stack. Linked prologues retained
in frame-pool/indexed-final/guest-stack-prologues.txt show kernel_main plus
FrameOwner::acquire frames of approximately3.95+1.55MiB for the largest profile,
2.04+0.80MiB for Speedometer, and0.12MiB for ordinary kernel_main (acquisition
inlined). These are observed principal frames, not a formal complete call-graph
high-water bound. Guest acquisition and the full current browser run supply
separate execution evidence. No stack or metadata capacity was reduced/raised.

Full browser integration: run.VEuzaij5 completed official Speedometer 2.0 at
24.30 with the recurring30Inferno errors; run.hMadtWk0 passed manual real Google
HTTPS/search and scrolling. Retained raw diagnostic outcomes remain unverified.
These establish execution of the allocator in the browser, not a browser speedup
or complete browser compatibility. No VM/workload-conditioned allocator path exists.
