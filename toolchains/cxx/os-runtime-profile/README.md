# OS allocation boundary sampler

This optional utility measures scopes placed around the six libc allocation
interfaces: malloc, free, calloc, realloc, aligned_alloc and posix_memalign.
It does not instrument allocator internals. Wrapper integration must pass the
requested byte count (zero for free); this is requested traffic, not successful
allocation bytes, retained bytes, actual allocator work, or freed bytes. For
calloc, the wrapper must explicitly choose its treatment of multiplication
overflow; the sampler accepts an already computed uint64_t.

Use `os_runtime_profile::Scope(Category::Malloc, requested_bytes)` around the
underlying interface call. Objects cannot be copied. Snapshots contain
`calls`, `requested_bytes`, `samples`, `elapsed_ns`, `max_ns`, and `clock_errors`.
All global fields are lock-free uint64_t atomics. A snapshot reads them
individually with relaxed ordering, so concurrent publishing can produce a
mixed-time view; no TLS state is read by another thread. No heap allocation,
locks, formatting or logging occurs inside scopes.

Each thread/category divides its accepted calls into consecutive strata of
256. A deterministic xorshift32 generator chooses one position per stratum,
including the first. The generator seed differs by category, but is identical
across threads, so sampling can correlate across threads and with periodic
workloads. Positions change over strata; this is bounded systematic sampling,
not an independent unbiased random experiment. Unsampled calls read no clock
and touch no global atomics except the final destructor of each stratum, which
publishes accumulated counters. Sampled calls read CLOCK_MONOTONIC twice;
clock overhead and scheduling/preemption are included in measured wall time.
Clock queries preserve errno. A failed/invalid or regressed clock increments
`clock_errors` and produces no duration sample; zero valid elapsed time is a
sample. Raw sample sums/counts/maxima are reported without scaling or invented
percentiles. In particular, the sample maximum is not the maximum of all calls.

Different categories can nest. Timings are inclusive and overlap, so category
durations must not be added as disjoint work. Recursion within the same category
is suppressed until the outer scope ends: those inner calls and their bytes
are excluded, while their time remains inside a sampled outer duration. All
scopes entered during clock reading are suppressed to prevent clock-backend
recursion. Scopes must be destroyed on their constructing thread, in normal
lexical nesting order.

Completed strata publish every 256 accepted calls/category/thread. A partial
stratum normally remains invisible, even when its sampled call has finished;
thread exit does not flush it. `flush_current_thread()` explicitly publishes
completed tails for inactive categories while keeping the stratum position.
It skips categories with an active outer scope. It neither flushes other
threads nor resets globals. Thus callers must arrange a flush on each worker
at a quiescent reporting boundary for complete call coverage. A final partial
stratum can have zero or one sample, and early shutdown has positional bias.
All summed uint64_t counters wrap modulo 2^64; elapsed sums and requested-byte
counts are not saturating. Maximum values do not wrap.

`test.cpp` is a small deterministic accounting test. Both source files must
be compiled with `-DALUMINOS_ALLOCATION_PROFILE_TEST`, which exposes injectable
clock and reset hooks only in the test build. Hooks require quiescent access;
production has no mutable clock/reset API. The test checks stratum counts,
varying positions, tails and explicit flush, nesting, clock recursion, errno,
failed/regressed clocks and all categories. No build or test was run as part
of authoring these sources; target/compiler provenance and execution evidence
must be recorded by the integration runner.

## Isolated OS runtime trials

`build-trial.py` also constructs opt-in, content-addressed OS-only candidates
from the pinned normal01 parent. All74 engine/dependency archives are checked
byte-for-byte; only explicitly listed libc/entry/bridge changes are allowed.
The descriptors retain `accepted=false`; generating a candidate is not default
activation. The script records actual compilation-database commands, source and
object hashes, and requires the pinned compiler before modifying a private copy.

`--constant-allocator` constant-initializes only the stateless public allocator
facade, preserving thread-local pool initialization and debug behavior.
`--boundary-lto --allocation-fastpath` combines the three changed libc TUs
(allocator, ANSI stdlib, global-config) with pinned LLVM19 full LTO, verifies
the public symbol union, and materializes ordinary ELF before archive insertion.
It does not apply LTO to Ladybird. See ../libc-lto/README.md for exact scope
and native smoke evidence. `--working-set-smoke` adds an entry diagnostic from
../libc-working-set; it is never included in production benchmark candidates.


`--memory-latency-smoke` adds the shared volatile pointer-chase diagnostic from
`../libc-memory-latency/native-latency.cpp` using the real allocator CDB flags,
with a strong OS entry reference and diagnostic descriptor. Only libc and OS
entry archives change; all74 engine/dependency archives must still match.
It is separate from production benchmark candidates and does not subtract timer
cost or infer a browser score from memory latency.
