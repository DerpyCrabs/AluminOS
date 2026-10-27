# Native aligned allocation addition

`NativeServices::allocate_aligned_pages(count, alignment_pages)` is additive:
nonzero power-of-two alignment is required; the default delegates alignment1 to
existing allocate_pages and returns Unsupported for larger alignments. Existing
native implementers compile without adopting a stronger capability.

`Ledger::allocate_aligned(backend,size,alignment_bytes)` requires a power of two
at least4096, validates existing nonzero/isize size and checked rounding, then
requests exactly the rounded page count at the requested page alignment. It
validates exact returned bytes and base alignment before publishing a pointer.
It retains original requested size, pin count and exact AnonFree behavior.
Legacy allocate delegates4096, so its ownership/sizing semantics are unchanged.
A failed backend/validation leaves no ledger entry; malformed synthetic leases
are destroyed exactly once as in the prior ledger contract.

The new C ABI is `aluminos_libc_v1_AnonAllocateAligned(size,alignment,out)` with
byte alignment. Its boundary has the same context/state/output validation as
AnonAllocate; output is written only on success. No mmap alignment flags,
interior-pointer free, raw backing escape or POSIX policy is introduced. Header
runtime-v1.h and target.c type assertions declare the same signature. Parent owns
actual kernel mapping integration and real guest acceptance.

Spark1 retained root `/home/crab/Projects/AluminOS-aligned-runtime/`, source paths
under `source/`. Pinned rustc reports1.101.0-nightly76456a688; max4 compiler jobs
were coordinated alongside the derivative's at-most4 (aggregate<=8).

```
CARGO_HOME=/home/crab/Projects/AluminOS-dns/cargo \
PATH=/home/crab/Projects/AluminOS-arm-entropy/toolchain/bin:$PATH \
cargo test --offline --manifest-path personality/libc/runtime/Cargo.toml -j4 \
  --test aligned_allocation --test core --test boundary --test native_contract
```

21 tests pass:4 new aligned ledger cases,4 actual exported-boundary cases
(including the extended C semantics test),12 existing core cases and1 trait
identity case. New synthetic backend owns actual aligned host allocations and
can deliberately misreport sizing/base alignment for rejection coverage. These
are synthetic ownership/ABI tests, not native aligned mapping or guest claims.
They cover262144-byte alignment of4097 requested/8192 owned bytes, zero filling,
original-size exactfree, stale/double/interior rejection, pin lifetime, invalid
alignment/zero/overflow, backend failure, full ledger and malformed leases.

LLVM19.1.1 from existing browser-base/host compiles target.c for both
`aarch64-unknown-none` and `x86_64-unknown-none`, using -ffreestanding -nostdinc,
its resource headers, the corresponding pinned browser-base/sysroots target
headers and copied personality include declarations. First attempt omitted the
packaged LLVM shared-library directory; that failure remains separately retained.
Setting LD_LIBRARY_PATH to browser-base/host/usr/lib/aarch64-linux-gnu resolves
it without changing compiler/source. Corrected log contains compiler identities,
object/source SHA256s. No local tests/builds were run.

Production unsafe budget delta: boundary+1 unsafe fn/+1 unsafe block;
exports+1 unsafe extern fn/+1 unsafe block/+1 no_mangle attribute. No new unsafe
trait/impl. Test-only delta: aligned_allocation.rs7 unsafe blocks; boundary test
additions reuse its existing unsafe block; support changes add0 unsafe blocks or
impls. Parent owns exact budget-table updates.
