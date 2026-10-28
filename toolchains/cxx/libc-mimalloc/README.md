# Opt-in native mimalloc portability prototype

Side-by-side mi_* diagnostic only. This directory does not modify production
libc, build-trial.py, Rust, any engine source or any archive. It does not define
public malloc/free or C++ new/delete overrides. Native guest integration and
execution are pending; compile success is not allocator acceptance.

Pinned upstream: microsoft/mimalloc v2.5.2, annotated tag
02d5f7ce61f9e6a928a9d69840431838582d492e, commit
2406cc5f3ab6d6e54fe560cdd66fa46eee775312. Original archive and MIT license are
retained in tests/runtime-performance/allocator/alternatives/.
Archive SHA25672f6a8e721ff86528c74d390c0284734b306d0556527c0571d789d79ab8aa89d.
prepare.py checks this before creating a new private tree and records all
prepared file hashes. It selects prim-aluminos.c, suppresses automatic process
constructors/destructors and Linux-specific TLS-slot detection, and disables
only mimalloc.h's C++ STL convenience section on AluminOS. Its complete C API
remains available. The original source archive is never changed.

## Primitive contract and ownership

The adapter uses foreground-context GetPid validation before native memory,
clock, entropy, initialization and logging services. Aligned allocations are
exact-sized owned leases via AnonAllocateAligned; free passes the exact pointer
and original size to AnonFree. No over-allocation trimming, partial unmap or
address-space fiction. Counters record successful mapping calls, actual
successful owned release calls and outstanding mapped bytes.

Sysconf30 supplies actual page size; invalid/unavailable page size terminates
initialization rather than guessing geometry. Sysconf85 supplies physical page
count when available, with checked multiplication to KiB; zero means unknown.
The memconfig reports no large pages, no overcommit, no virtual reservation and
no partial free; VA address width48 is the existing aarch64 target. Allocation
requires committed memory and returns ENOTSUP for reservation. Successful allocation reports
is_zero=true under the native PageLease fresh-zero contract. Frames::allocate
clears every backing byte on each allocation, including reused physical frames;
the adapter adds no duplicate full-lease write. Failed allocation leaves
is_zero=false and the pointer null. Alignment is guaranteed
by the native lease API, keeping upstream's over-allocation fallback unused.

Commit/decommit/reset/reuse/protect and huge-page operations return ENOTSUP,
without reporting changes they did not perform. Reuse is not claimed because
this primitive does not establish reset/decommit provenance. One NUMA node is
reported. Fixed nonallocating option responses set EAGER_COMMIT=1,
EAGER_COMMIT_DELAY=0, ARENA_RESERVE=0, PURGE_DELAY=-1, avoiding unsupported lazy
commit/reservation/purge operations. These are limitations of this opt-in
prototype, not a general tuning recommendation. Forced collect can release
whole empty leases; decommit inside a still-live segment is unavailable.

Clock uses native ClockGet. GetEntropy is called in chunks of at most256bytes;
any backend error returns false to upstream without inventing random data.
The ABI boundary validates the entire supplied slice; the current browser
backend forwards to arch::entropy::fill with foreground checking. The256chunk
bound also respects libc getentropy's usual request limit. Process resource
statistics return zero because this prototype has no reliable per-mi-heap
resource accounting; zeros are unavailable statistics. Logging uses native
LibcLog. No fallback Linux syscall, mmap, madvise or glibc TCB access is used by
these primitives.

## Initialization, TLS and destruction

Call aluminos_libc_mimalloc_smoke exactly once in an initialized foreground
native context after existing libc/TLS setup, before exposing mi_* to other
threads. It explicitly calls _mi_auto_process_init then mi_thread_init. No
constructor invokes native services early. Do not expose mi_* allocations from
an interrupt context or before this sequence. No _mi_auto_process_done hook is
installed: the diagnostic's main heap persists until image teardown; general
component restart/shutdown requires quiescence and a separately reviewed hook.

The accepted flags include local-exec TLS and -mtp=el1. The private prim.h uses
its portable fallback thread identity (address of TLS _mi_heap_default), and
default-heap TLS load, avoiding explicit glibc tpidr_el0 layout assumptions.
Final disassembly contains TPIDR_EL1 and no TPIDR_EL0.

Actual existing mlibc pthread key semantics were inspected in
work/native-source/mlibc/options/internal/generic/threads.cpp: key creation and
setspecific store the destructor/value; thread_exit invokes key destructors
before publishing didExit and waking join. The adapter creates one key and
registers _mi_thread_done for heap teardown, rather than disabling cleanup.
The callback counter lets the diagnostic require cleanup after creator join.

native_key_ready is published during upstream
mi_process_setup_auto_thread_done's mi_atomic_do_once. Upstream's once uses
acquire-load plus lock and releases with publication; recursive initialization
on the same thread is explicitly recognized. The hook finishes initialization
before pthread_create, so child readers see key and ready state through thread
creation publication. No writer changes ready while threads run; process-level
key deletion is only valid after all workers quiesce. This proof applies to the
specified opt-in sequence, not concurrent ad hoc initialization/shutdown.

Current libc supplies pthread keys, mutexes, memcpy/memset, errno and optional
upstream convenience API dependencies. Its allocations continue to use frg;
this avoids recursion while mimalloc registers pthread cleanup and initializes.
Native map/clock/entropy/log primitives directly cross the existing ABI and do
not call mi_* or public malloc. This does not prove a public malloc replacement
would initialize without recursion: such a replacement changes that premise
and needs separate analysis. Never free/realloc an mi_* pointer through libc or
a libc/frg pointer through mi_*. No standard C errno/API behavior is replaced.

## Diagnostic contract

The hook first calls the actual allocation primitive at page and upstream
256KiB alignment, scanning every byte of 256KiB leases before dirtying
and freeing them for three allocation rounds. It requires is_zero=true on
success and reset outputs for reservation, zero-size and invalid-alignment
failures. It logs FRESH-ZERO PASS with the actual geometry. Repeated dirty
malloc/free followed by calloc checks the entire payload at three sizes. These
checks exercise reallocation after dirty release; they do not require a specific
physical frame or virtual address to be reused. The primitive directly calls
AnonAllocateAligned, bypassing the separate frg policy lease cache, whose
retained leases may contain dirty bytes.

The hook also checks malloc, zeroed calloc, realloc prefix preservation, alignments
16..65536, unique simultaneously live pointers and full payload contents.
It checks a remote free while the creator remains alive, then creates a worker
that allocates and exits, requires the pthread cleanup callback, and frees its
surviving allocation on another worker. It exercises a private heap plus a
128MiB direct allocation, full payload verification, mi_free/heap_collect/
heap_delete/mi_collect, and requires an increase in successful native AnonFree
calls. It does not require all outstanding bytes become zero: the main heap
can remain allocated. Timed4096 bounded allocation/content/free pairs report
elapsed ns and map/release/cleanup counters; this is diagnostic timing, not an
application benchmark. All guest assertions remain unexecuted until integration.

## Reproduce compile-only on Spark2

From a fresh directory on Spark2, copy this directory and the retained archive.
Use Python3 there:

    python3 prepare.py mimalloc-v2.5.2.tar.gz prepared
    export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-closure15-normal01/work/host/usr/lib/aarch64-linux-gnu
    python3 compile-spark.py /home/crab/Projects/AluminOS-closure15-normal01 prepared compile

The recipe takes actual accepted allocator.cpp CDB flags, verifies Clang SHA
4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1, compiles upstream
static.c as C11 (removing C++-only options), and compiles native-smoke.cpp with
accepted C++ flags. It records exact commands, object hashes and compiler/CDB
provenance. Serial compilation, no local compilation or execution.

Final successful remote artifacts:
/home/crab/Projects/AluminOS-closure15-normal01/libc-mimalloc/compile07/
Prepared source: sibling prepared06/. Both object compilations pass without
warnings. Evidence retained under evidence/compile06; symbols define mi_malloc
and mi_free but no malloc/free override. Native link and guest test remain
parent integration work. Compile01/02 failures are retained separately below.

## First guest failure and next diagnostic

The first integrated guest failed status1 at the initial257-byte mi_malloc;
all successful mapping/cleanup counters were zero. This does not show whether
the primitive was attempted. Earlier frozen recipe/artifacts remain untouched.
The next diagnostic source adds OPTIONS, HEAP and failure RAW rows, with no
allocation-semantic change. Compile09 passes; objects are in sibling compile09/
on Spark2 and source in prepared09/. Parent guest integration remains pending.

RAW fields: attempts, size, alignment and commit describe primitive calls before
validation, error is its last returned error, backend_attempts/backend_error
isolate native AnonAllocateAligned from adapter refusals, mem_init counts the
configuration callback, unsupported counts all unsupported operations. Bitmask
bits0..6 denote reserve, commit, decommit, reset, reuse, protect, huge allocation.
HEAP reports TLS/default and main heap identities plus initialized flags.
Snapshot values are diagnostic, not a concurrent transaction.

Pinned source investigation: page.c:_mi_malloc_generic returns before mapping if
mi_heap_get_default still yields an uninitialized heap. Otherwise its page search
reaches segment.c:mi_segment_alloc, whose commit choice is eager unless delayed
for additional threads. arena.c can return before the primitive if disallow_os
is set or a nondefault arena is required; default heap uses the default arena.
The fixed arena_reserve0 prevents its large speculative arena reservation.
os.c's normal aligned path calls the primitive directly for a nonzero segment,
then checks alignment. Thus zero RAW attempts plus heap_init0 indicates the early
heap-init branch; attempts with commit0 isolates policy/initialization; nonzero
backend_error isolates native lease rejection. No concrete root cause is claimed
before these actual guest observations. Silent first-allocation failure is not
proof of alignment failure or unsupported native reserve.

## Optional next-free-block experiment

`prepare.py ARCHIVE OUTPUT --prefetch-next` adds an owner-only read-prefetch
of the next non-null free block after allocation. `build-trial.py
--mimalloc-replacement --mimalloc-prefetch` selects this independently; it is
off by default. It changes neither list ordering nor object sizes, lifetime,
zeroing, cross-thread frees, page ownership or the public ABI. The next pointer
is decoded by the existing allocator before the hint; no speculative pointer
chase or payload load is introduced. The page is owned and remains mapped.

Motivation: current guest PC samples cluster after the next-free-pointer load.
This is a hypothesis, not a hardware stall measurement. Retain broad allocation
matrix regressions and do not adopt solely on a Speedometer score. The previous
private frg prefetch experiment had mixed results and was not adopted.

Alternative researched: TCMalloc's front end keeps pointer arrays per CPU, with
bounded capacities and batch refill/drain. That would avoid payload-linked
free-list accesses, but requires a coherent new ownership/cache lifecycle rather
than adding an unbounded cache above the current allocator. No such redesign is
selected by the current evidence. Primary source:
https://github.com/google/tcmalloc/blob/master/docs/design.md
