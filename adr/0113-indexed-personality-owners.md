# ADR0113: indexed personality memory owners

Status: implemented; focused Spark2 model/boundary checks and Spark3 ARM/KVM
real-owner execution pass. Application performance remains unverified.

Both libc personality owner ledgers used capacity-linear searches: finding a
vacant slot, exact anonymous free or mmap protect/unmap, and futex range pinning.
This overhead applies to every native allocator, including the retained rpmalloc
candidate, independently of the experimental jemalloc backing adapter.

A shared allocation-free AVL index now maps disjoint address ranges to stable
owner slots. Its rotations and link-only successor removal follow the working
frame index in kernel/memory/src/frames.rs. It never copies owner payloads or
moves pin identities. An unused-slot cursor and recycled-slot list provide
constant-time admission; live count is maintained directly. Exact lookup,
intersection lookup, insertion and removal are logarithmic in live owners.
No libc allocation, random hash seed, process abstraction or new backend API is
introduced. Index metadata is numeric bookkeeping, not mapping authority.

The authentic lease remains in its original table. Free still requires the
original address/requested size and zero pins. VM operations retain exact size,
immutable-view restrictions, poison checks and backend retirement. Index removal
occurs when the table consumes the owner, preserving the existing failed-release
quarantine behavior. An index insertion that exposes an invalid native overlap
quarantines its acquired owner and calls the existing fatal boundary. Ordinary
backend allocation failures leave capacity and all existing owners untouched.

Pin lookup finds the first range whose end exceeds the requested start, then
checks its start against the requested end. Disjoint ranges make this a standard
ordered lookup; starts in gaps, crossing ranges, overflow and the previous
empty-interior-range semantics are preserved. Index links are not returned as
external capabilities. Existing pin tokens remain internal stable slot numbers.

Cost:32 bytes of index metadata per configured slot on64-bit targets, plus fixed
counters, for each of the two ledgers. An8192-slot runtime therefore adds about
512KiB. Metadata stays bounded and constructor/stack behavior must be included
in the next integrated native build. This change does not raise owner limits.

Focused evidence: tests/runtime-performance/owner-index/. Tests compare20000
mutations and range lookups against an independent slot model, verify AVL
invariants, check capacity/error atomicity and recycling, preserve pins through
owner churn, retain exact free/zeroing/alignment behavior, check VM poison/pins,
and exercise the exported C allocation boundary. No browser score is claimed.

Spark3 run.ow3OxPI6 links the full native image against unchanged rpmalloc/C++
artifacts. The setup prologue uses4519328bytes on an8MiB stack; inspectable
ELF/prologue evidence is retained compactly. Real-owner native execution now passes in the separate run below.

The explicit `owner-ledger` guest case covers real leases without running the
mapping/copy/fill benchmark matrices or entering Ladybird. Its new unsafe sites
are test-only accesses bounded by live owned allocations, exact releases after
access ends, and synchronous mismatching futex waits. The three added vm.rs
unsafe sites and three aligned_allocation.rs sites are host tests, not changes
to production unsafe operations. Independent review is recorded separately for
these exact budget changes. No architectural permission/ownership bypass is added.

Spark3 run.54J6Z4tT passes the explicit owner-ledger case on ARM virt/KVM,
1vCPU/8GiB, with normal guest-shutdown and no timeout. It exercises64 real
anonymous owners,63 slot replacements with a retained pin, zeroed reuse, exact
release,32 real VM owners, protection changes and synchronous futex mismatch
pin/unpin through both ledgers. No foreign browser entry or unrelated benchmark
matrix executes. Compact serial markers and full remote evidence hashes are in
tests/runtime-performance/owner-index/native01/result.json.

Independent review: gpt-6.1-sol, task fe45f40a-51f9-4c87-a21f-0cb8161cc234,
2026-10-28. No code/safety blockers; explicitly approved vm.rs7,
aligned_allocation.rs10 and owner_ledger_smoke.rs6 unsafe budgets. Review was
read-only and did not independently execute tests. The noted stale budget and
pending-native wording were corrected. No second review or repeated guest run.
