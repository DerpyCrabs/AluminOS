# Native working-set entry diagnostic

This diagnostic has run with the original and mimalloc public allocation
families; retained evidence is under tests/runtime-performance/allocator/working-set/.
No production allocator changes or prefetch are included by this hook. Each new
allocator candidate needs its own evidence; prior results do not accept it.

Export: `extern "C" uint32_t aluminos_libc_working_set_smoke()`; zero means all
32 cells, 96 timed samples, content/ownership checks and exact checksum passed.
Expected final checksum:14311496671761433851 (0xc69ca665bc8684fb).

Compile native-smoke.cpp as another TU using the **actual allocator.cpp**
compile_commands.json command, replacing only its source/output arguments.
Retain its compiler, target, internal includes/defines, accepted frg header
selection and retention-log.h include directory. Link object into the native
entry diagnostic and call hook once on the entry thread before browser/workers.
Do not replace allocator APIs with syscall stubs or host shims for acceptance.
Parent owns compiling on Spark2, build integration and 8GiB native guest runs.

Mode0 invokes exported malloc/free through matching noinline adapters; mode1
uses one captured &getMemoryPool() and calls that actual MemoryPool's allocate
and deallocate through matching noinline adapters. Both call sites use volatile
indirect function pointers. All work stays on the owner thread, and the pool
identity/accepted allocator is unchanged. No new remote-free mechanism or
worker threads are introduced; native cross-thread correctness remains covered
by the separate existing allocator diagnostics.

Cells loop1/16/128/512MiB, random/burst64, outside/inside payload touch, mode0/1.
Sizes are uniform powers of two64..32768; the seed and shuffle match
`tests/runtime-performance/allocator/working-set/working-set.cpp`. Sizes remain
fixed per slot. Traces are precomputed; burst blocks have64distinct slots.
Each cell warms1024pairs explicitly, then times3samples of1024pairs. This bounds
sample duration, but at512MiB each sample visits only a subset of the live set;
it cannot be directly equated to host65536+-pair steady-state throughput.

The entire physical payload is initialized before use and touched at every
cache line immediately before each sample, outside timing. Inside variant also
writes every cache line after each allocation. All metadata arrays are heap
allocated and cleaned up, with live payload allocated through the selected
mode. Setup, clocks, ownership sorting, checksums and logging are outside the
timed pair loop except for the two clock calls defining its boundaries.
Full retained payload verification is performed for untouched objects. Replaced
objects have no allocator content contract; inside variant verifies each
explicitly written cache-line byte, and outside variant does not invent one.
Replaced objects are fully initialized outside timing between samples, followed
by final full verification. Every verification contributes deterministic size
and tag entries to the checksum; final mismatch fails. Allocation/clock/content/
alignment/duplicate ownership failures report FAIL and nonzero return, with
cleanup. No cell silently skips. Sample allocation failure can occur after
freeing a burst; null slots are safely skipped by cleanup.

The maximum live payload is512MiB; allocator retained backing and arrays require
additional guest memory (host observed about752MiB frg backing for this case).
The allocator can retain slabs across cells; the hook does not introduce a
reclaim or retention-policy change. Use the authorized8GiB guest. Full payload
verification adds several GiB of memory traffic; the intended bounded native
runtime is about30s, but no runtime result is claimed until parent measures it.
Native first-fit physical cache coloring may differ from Linux; this diagnostic
measures sensitivity without assuming the explanation. Mode differences alone
also do not establish browser improvement.

Sample prefix: `AluminOS-libc-working-set SAMPLE`, fields mode,mib,live,bytes,
burst,inside,repeat,pairs,ns. PASS includes cells=32 and exact checksum. Preserve
all rows, including regressions, plus actual build/header/image hashes.
