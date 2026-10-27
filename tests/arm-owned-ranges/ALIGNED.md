# Exact aligned ARM owned VA reservations

`Arena::reserve_aligned(bytes, alignment)` returns exactly `bytes` of exclusive
numeric VA, aligned to a power of two >=4096. `reserve(bytes)` delegates with
4096, retaining existing first-fit behavior. Byte counts and arena bounds must
remain page-aligned; rounding, end arithmetic and the window are checked.
There is no physical alignment requirement or rounded/overallocated backing.

An existing free hole can produce zero, one or two residual holes. Both are
retained sorted; if a two-fragment split needs an unavailable entry, the search
tries later holes. Tail padding is explicitly retained as a reusable free span.
If neither a fitting hole nor tail can be represented, allocation fails without
changing the arena. No aligned allocation forgets padding. Exact retirement uses
the unchanged neighbor/tail coalescing path, after existing verified unmap.

ARM `owned::Layout::Aligned(u64)` chooses this path with no guards. Plain and
Guarded retain their former behavior. The owned mapping still consumes the same
exact physical Pages lease and executes every vacancy, preflight, publication,
actual-root and retirement check. Existing diagnostics remain unchanged.
There is no new unsafe block or new persistent metadata field.

Spark1 pinned nightly-2026-10-26 ran one standalone rustc at a time; coordinated
with the genuine libc derivative compiler. Six focused tests passed:

* Exact, prefix-only, suffix-only and two-fragment hole fits, full reuse and
  exact retirement/coalescing.
* Full metadata skips a splitting candidate and can select a later fitting
  hole; exhausted tail padding fails without consuming the original hole.
* Tail alignment padding remains reusable, including zero-entry failure.
* Invalid sizes, alignments, bounds and overflowing rounding fail unchanged.
* 2000 mixed-size/alignment churn steps, up to32 live spans, check exact lengths,
  alignments, nonoverlap, successful retirement and final collapse.

All three prior ARM/x86 numeric churn tests also pass unchanged. New test file
formatting followed execution; no behavior changed. Commands:

```
rustc --edition=2024 --test tests/arm-owned-ranges/aligned.rs -o aligned-tests
./aligned-tests --nocapture
rustc --edition=2024 --test tests/arm-owned-ranges/churn.rs -o churn-tests
./churn-tests --nocapture
```

Evidence is separate in evidence/aligned/, preserving the earlier investigation.
These tests exercise production numeric source, not actual mapping activation.
Parent owns the ABI/backend integration, genuine allocator derivative, kernel
build/stack audit and guest verification. A full free ledger can still prevent
an otherwise geometrically possible aligned request, safely and unchanged.
