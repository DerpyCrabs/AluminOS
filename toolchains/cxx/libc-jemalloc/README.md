# Private jemalloc 5.3.0 native compile port

The opt-in native allocator now has build-trial integration and actual guest
API/backing/lifecycle acceptance. Production Google consent/search/scroll passes
in run.Cn5Bi208. Speedometer measurement is pending; no default promotion.
The original compile01 artifacts remain separate, unpooled compile-only evidence.
Upstream commit `54eaed1d8b56b1aa528be3bdd1877e59c56fa90c`, official release
archive SHA256 `2db82d1e7119df3e71b7640219b6dfe84789bc0537983c3b7ac4f7189aecfeaa`.
The archive retains upstream COPYING (BSD license). All global definitions,
including public allocation APIs, use the `aluminos_je_` prefix. The constructor
is disabled; the first explicit prefixed API call initializes upstream state.

## Implemented boundary

`native-pages.c` replaces upstream pages.c. ADR0112 pools small extents inside
exact2MiB AnonAllocateAligned leases; large/high-alignment extents use exact
standalone leases. Fresh backing is zero, and reused pooled extents are cleared
before exposure. extent_alloc_mmap reports that zero/commit contract. A request with commit=false can receive eager backing
and has commit set true, as allowed by upstream's hook contract. There is no
reservation implementation. Address placement fails. Commit transitions,
decommit, purge, huge-page advice and dump advice return failure; unexpected
guard or THP state transitions panic. Exact AnonFree failure panics.

Upstream ehooks.c is unchanged: maps_coalesce=false plus retain=false rejects
both split and merge. Each allocator extent stays whole. Its native pool retains
backing until the last live extent returns; then exact AnonFree releases it. The fixed private
configuration sets dirty/muzzy decay to zero, one arena and no background thread.
These are conservative initial-port capabilities, not benchmark tuning.
Metadata and live tcaches still follow upstream lifetimes; no zero-leak claim.
The runtime's finite lease/alignment capacities remain binding.

Generated native capability headers use an explicit allowlist, not Linux
configure results: AArch64 LP64, 4KiB pages (checked at bootstrap), 48-bit virtual
address geometry, ARMv8 yield, C11 atomics, local-exec TLS, mlibc normal mutexes,
monotonic/realtime clocks. No DSS, map coalescing, retain, madvise/mprotect,
background threads, profiler, statistics, cache-oblivious over-allocation,
C++ new/delete override, lazy locking, syscall, atfork or process support.
Upstream host configure runs on Spark2 only to generate version and namespace
plumbing; both capability headers and the assembled public header are replaced
before any target compilation. Original generation logs are retained separately.

Bootstrap wrappers use the same mlibc private key/mutex operations as existing
adapters, including actual mutex init and key get. Set-key/lock/unlock/destroy
errors panic; trylock accepts only success or EBUSY. Creation/init failures
propagate upstream. pthread_self is mlibc's direct TCB lookup. sysconf (including
CPU count), clock, yield and writes call runtime-v1 directly. Configuration
parsing consumes only the built-in string: application malloc_conf globals,
environment and /etc sources are deliberately ignored. This prevents early
GlobalConfig access and re-enabling unsupported retain. No fake mmap, partial
free, reserve, purge or atfork success is supplied.

## Reproduce (Spark2 only, one compiler job)

Copy this directory to a **fresh** Spark2 root, then run there:

```sh
python3 compile-probe.py attempt01
```

The pinned baseline is `/home/crab/Projects/AluminOS-closure15-normal01/work`.
The script verifies Clang 19.1.1 SHA256
`4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1`,
extracts the actual allocator.cpp compilation record, preserves native ABI/ISA
flags, and adapts only language flags for C. It uses armv8-a and no outlined
atomics. Debug/file paths are normalized for reproducibility. Each source is
compiled first without private renaming to discover its symbols (upstream's
normal namespace method), then compiled with generated private renaming.
The artifact is `libaluminos-jemalloc-private.a`; `jemalloc-private.rel.o`
exposes the combined dependency set. No executable is run.

Evidence includes exact commands/cwd, baseline record and hashes, preparation
diff and full prepared-file hashes, explicit capability headers, namespace
symbols, compiler diagnostics, dependency files, final archive/object hashes,
undefined symbols, and separate whole-archive final-link failure diagnostics.
`verify-evidence.py` checks target flags, every global prefix, dependency paths,
and absence of mmap/munmap and public bootstrap-service dependencies.

## Still unverified / integration next steps

The historical compile01 artifact alone did not establish native ownership or
TLS lifecycle correctness. New native acceptance is recorded separately.
The final closure attempt intentionally supplies only this archive and accepted
libc.a, without runtime service definitions, compiler-rt or the native linker
recipe; it fails. No symbols are stubbed. Exact dependencies and missing closure
symbols are under `tests/runtime-performance/allocator/jemalloc-native-compile01/`.
Unused upstream profiler helpers remain compiled and account for creat/getpid
references despite profiling being disabled; atexit is present for optional
stats-print paths, disabled by fixed configuration. They are not evidence of
bootstrap calls or supported profiling.

Guest probes now cover public malloc/calloc/realloc/posix_memalign error and
content semantics, early startup through the public facade, repeated worker
exit/late frees, direct large release, and9000 simultaneous pooled extents with
zero reuse/live-data validation and exact backing recovery. These tests use the
real native mapping service. Concurrent/SMP initialization is not accepted by
this sole-CPU runtime. The diagnostic run reached its deadline after the probes;
production Google interaction passed separately before its deadline. The production benchmark completed at28.78 and did not improve performance;
no default promotion. Subsequent address-index/list changes have focused host
model and native compilation coverage, with guest validation pending.

## Native integration after compile01

The original exact-per-extent adapter passed API probes but exhausted the native
mapping manifest during Google loading (run.5TCzNj69). ADR0112 describes the
replacement small-extent backing pool; no native split/unmap contract changes.
The OS derivative builder pins the original allocator archive and generated
headers, replaces only pages.o, and rebuilds all libc facade consumers/bridge for
public trials. interface.h preserves errno on success/free, normalizes failure,
checks representability/alignment and keeps a single allocation family.
Production candidates omit backing counters and guest diagnostic hooks.
Compile01 evidence continues describing its original unpooled artifact.

Downloaded upstream archives are ignored build inputs, retained locally rather
than committed. `prepare.py` enforces the exact archive SHA256 and source root;
provide that pinned input beside `compile-probe.py` before building on Spark2.
Existing remote artifacts remain under `/home/crab/Projects/AluminOS-jemalloc-native-compile01`.
