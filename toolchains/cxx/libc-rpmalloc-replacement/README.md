# Consistent public allocator candidate

This OS/interface-only derivative replaces the stateless mlibc allocation facade,
rebuilds all 50 header consumers and the OS bridge, and retains all 74 engine and
dependency archives byte-for-byte. The public allocator and internal libc users
must never select different families. The default remains the accepted mimalloc
candidate until workload evidence justifies changing it.

prepare.py verifies the exact accepted header before replacing its six methods.
Allocation failures report ENOMEM, invalid alignment reports EINVAL, and oversized
realloc rejects before calling upstream so the old allocation remains valid.
Public posix_memalign preserves its caller's output/errno on failure through the
existing libc wrapper. Initialization follows the existing lazy-before-constructor
contract, with one sole initial owner before workers start.

Ordinary allocations and direct aligned allocations have a nonzero offset within
the first 256 MiB span. For alignment at least that span size, aligned.c returns a
span-boundary pointer with its base/capacity prefix inside the live same-family
allocation. This distinguishes the wrapper without a registry or foreign free.
All size additions are checked before allocation. Realloc allocates/copies first,
then frees the old base only on success. The underlying huge metadata mask is
corrected in the port preparation; see its retained failed/corrected reproduction.

public-smoke.cpp is optional diagnostic code, not part of performance candidates.
Corrected ARM acceptance and Google/search evidence: tests/runtime-performance/
allocator/rpmalloc/public-native03. No new authority or browser source changes.
