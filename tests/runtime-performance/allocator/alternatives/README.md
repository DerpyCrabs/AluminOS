# Bounded allocator alternatives probe

Investigation only; no production integration or allocator selection. All builds
and benchmark executions took place on Spark1 CPU5, one compiler job, using the
pinned Clang19 in provenance.txt. Source is derived from ../working-set/
working-set.cpp, the closest working example, itself based on ../mixed.cpp.

Official mimalloc v2.5.2 annotated tag 02d5f7ce61f9e6a928a9d69840431838582d492e
resolves to commit 2406cc5f3ab6d6e54fe560cdd66fa46eee775312. Retained upstream
archive SHA256: 72f6a8e721ff86528c74d390c0284734b306d0556527c0571d789d79ab8aa89d.
Source: https://github.com/microsoft/mimalloc/tree/2406cc5f3ab6d6e54fe560cdd66fa46eee775312
Archive: https://codeload.github.com/microsoft/mimalloc/tar.gz/2406cc5f3ab6d6e54fe560cdd66fa46eee775312
MIT license retained separately and inside the unmodified source archive.
Accepted frg header SHA e4d972e7ba6bd8a2b2f64b63cb74299746a2c44a6f492c37ad47045032009e8f.

All three backends use matching noinline wrappers through volatile indirect
function pointers. Mimalloc is compiled as C from upstream src/static.c with
MI_STATIC_LIB, without MI_MALLOC_OVERRIDE: nm confirms mi_malloc/mi_free are
defined but malloc/free are not. Thus host vector/thread support still uses
glibc for every backend, and the glibc control has not accidentally become
mimalloc. No allocator options or environment tuning was applied.

The existing harness semantics and checks are retained: deterministic precomputed
trace, uniform 64..32768 powers-of-two sizes, constant per-slot size, fully
initialized live data, full initial/correctness/final content verification,
unique-live-pointer checks, actual remote-thread frees, warmup, three samples,
minimum65536 free/allocation pairs. Random replaces immediately; burst64 frees
64 distinct objects before allocation. Every payload cache line is touched
outside timing before every sample. Inside additionally writes each cache line
after each timed allocation. The two modes are distinct workloads. Requested
payload1/16/128/512MiB spans the recorded8MiB CPU LLC; it does not guarantee every
allocator access misses cache. No cache counters collected. RLIMIT_AS2GiB and
frg backing cap1.5GiB unchanged. Per-process timeout25s; complete build/matrix
bound180s. All48 processes/144 samples passed. Raw samples and RSS/backing
checks are retained. No local build or benchmark execution occurred.

Median ns per free+allocate pair, glibc / accepted frg / mimalloc:

|MiB|pattern|outside|inside|
|--:|--|--:|--:|
|1|random|21.03 /11.21 /12.46|78.64 /75.53 /62.39|
|1|burst64|20.44 /9.33 /7.86|82.66 /67.32 /62.19|
|16|random|24.81 /17.43 /18.48|168.73 /162.77 /144.83|
|16|burst64|22.61 /13.12 /16.97|169.67 /148.85 /145.41|
|128|random|59.57 /36.47 /25.03|365.37 /287.46 /285.19|
|128|burst64|51.36 /24.87 /25.25|362.70 /286.16 /272.17|
|512|random|173.92 /65.71 /56.39|526.56 /370.39 /344.73|
|512|burst64|150.23 /42.72 /46.98|481.04 /304.05 /338.26|

Mimalloc is workload-sensitive: faster than frg for large random replacement,
slower for16MiB burst/outside and512MiB burst/inside in this run. No native
browser/application speed follows from these microbenchmarks. This is one host,
synthetic sizes/lifetimes and one matrix process per cell; samples within a
process are not independent process replicates. No broad allocator decision.

## Native port obligations from actual pinned source

include/mimalloc/prim.h declares the portability contract. src/prim/prim.c
selects Unix by default; this is not a native AluminOS port. src/prim/unix/prim.c
uses mmap/munmap, mprotect, madvise, sysconf, Linux syscalls (including entropy
and NUMA), clocks/resource statistics, environment/stderr and pthread TLS
cleanup. A native implementation must supply accurate page size, VA bits,
partial-free/reserve/overcommit capabilities, allocation and partial unmap,
reserve/commit/decommit/reset/reuse/protect semantics with truthful zeroing and
needs_recommit results; optional huge pages/NUMA can fail or report the actual
single-node topology. It also needs monotonic clock, entropy, diagnostics/options,
TLS default heap and stable thread identity, thread-exit/abandoned-heap handling,
startup/shutdown and required atomics. Avoid pretending to be glibc: prim.h has
platform-specific direct TLS assumptions including aarch64 tpidr_el0 paths.
The Linux implementation's allocation-recursion avoidance is also material:
low-level VM/entropy/diagnostic services must not allocate through the allocator
being initialized. Native component ownership and reclamation must remain
correct in the shared address space, including cross-thread frees.

Upstream's locality rationale concerns page-local free lists (the design paper
uses64KiB pages); this does not prove lower cache misses for this matrix or a
browser. Source: https://www.microsoft.com/en-us/research/publication/mimalloc-free-list-sharding-in-action/

Existing engine archives can remain byte-identical for an OS/libc public
malloc/free/calloc/realloc/aligned-allocation replacement, provided the whole
public ABI and allocation-family ownership are preserved and symbol resolution
is checked at final link. That changes public libc allocation only. It does not
replace compiled frg template uses or mlibc internal getAllocator paths; the
existing OS allocator bridge calls getAllocator().allocate/free directly.
Replacing those needs an explicit OS/interface change and potentially rebuilding
its consumers, not simply linking mimalloc. No engine rebuild is proposed and
none was performed. This host probe uses the explicit mi_* API and verifies
neither a complete native libc replacement nor final native link compatibility.

## Reproduce

On Spark1 create a fresh directory, copy alternatives.cpp, run-spark.sh and the
retained archive there. Unpack mimalloc-v2.5.2.tar.gz. Create include/ and unpack
../evidence/accepted-frg-headers.tgz into it. Execute ./run-spark.sh on Spark1;
it verifies compiler/header SHA before serial compilation. All benchmark commands
are taskset CPU5. BACKEND0=glibc,1=frg,2=mimalloc. Preserve generated evidence.

No build/run failures occurred. An initial postprocessing attempt produced no
summary because it omitted the CSV header; corrected parsing retains the first
header and skips repeated headers. Raw samples were unchanged.

## Read-only native ABI feasibility follow-up

Actual retained inputs14 were inspected on Spark1, using pinned llvm-nm with its
required host library path. native-allocator-symbols.txt contains all matching
getAllocator/getMemoryPool/MemoryAllocator/frg::sharded_slab symbols across
`*.a allocator-bridge.o`:459 lines in libc.a,16 in allocator-bridge.o, zero in
all other74 archives. native-symbol-errors.txt is empty. Source inspected:
derivative13/source/include/mlibc/allocator.hpp. Its MemoryAllocator methods
are inline and call getMemoryPool's concrete frg type, so replacing only the
out-of-line getAllocator symbol cannot redirect compiled consumers. A complete
libc rebuild against a consistent adapter header, plus rebuilt OS bridge, can
replace internal and public allocation while retaining those74 archives
byte-identical. The scan supports that boundary; it is not a completed native
link/run proof. Preserve function semantics (including usable-size, alignment,
realloc failure/zero-size behavior, errno and null free), startup order and
family ownership. Do not route public free into mimalloc for a pointer still
created by internal frg or vice versa. All libc objects using the inline header
must be rebuilt together. Separate existing rtld allocator types are visible
under MLIBC_BUILDING_RTLD and require an explicit policy if that path is used.

There is no existing AluminOS branch or generic customOS selector in this pinned
src/prim/prim.c: a port must add/select a private OS primitive implementation
or deliberately satisfy Unix semantics. prim.h is the complete portability
interface; unknown platform's fallback thread id is the address of the TLS
_mi_heap_default, and default heap access is a TLS load. This avoids inventing a
glibc TCB layout, provided native TLS exists before the first allocation and
access itself never allocates. init.c initializes heaps lazily in
_mi_thread_heap_init and registers auto-thread completion; the Unix primitive
uses pthread keys/destructor callbacks. Native thread teardown must call the
corresponding cleanup so live blocks become abandoned/reclaimable safely,
including remote frees after creator-thread exit; the existing small handoff
probe is not sufficient native lifecycle validation. Process constructor and
destructor hooks call _mi_auto_process_init/done; a native image must sequence
these explicitly or support equivalent constructors. Component restart must
quiesce users before teardown, with all owned VM leases tracked.

In particular, current frg aligned-map policy requests an exact aligned owned
lease and later unmaps that exact extent. Mimalloc's reserve/commit machinery
and Unix alignment fallback can split mappings/partially free tails. Native
owned-map services must either support those operations with correct lease
updates or implement the prim layer around exact aligned leases and report
has_partial_free/has_virtual_reserve/has_overcommit truthfully. A raw Unix
mmap shim that silently turns reserve into physical allocation is not enough
without capacity/lifetime analysis. No such port was implemented here.

Reverse-order confirmation ran nine additional fresh processes, all passed.
For512random/outside median glibc/frg/mi177.25/67.40/53.24ns;
512burst/inside475.78/302.96/319.66ns;
16burst/outside22.44/13.21/17.02ns. These repeat the direction of the selected
large random advantage and burst regressions. They still make no application
prediction; browser locality and lifetime distributions can differ.

Inspection correction: initial remote symbol command found no rg; the next
attempt omitted llvm-nm's LD_LIBRARY_PATH and suppressed stderr. Neither empty
output was treated as evidence. The successful command supplied the recorded
host library path, used grep, retained stderr and the475 actual matches.
