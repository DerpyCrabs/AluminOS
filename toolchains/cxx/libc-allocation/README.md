# Native allocator boundary smoke

Native diagnostic and source-specific libc candidates. Baseline native matrix
passed in run.rPavN8DX. Optimized run.JovwpFe1 passes468samples, four
cross-thread checks and real debug/API preflight. osruntime02 completes24.74
with identical engine archives. Subsequent osruntime03 adds the separate
large-backing cache; see tests/runtime-performance/large-cache/.

Compile native-hooks.cpp using the actual mlibc allocator.cpp compile command
(internal allocator.hpp, generated configuration, native TLS and sysdep flags).
Compile entry-smoke.cpp using Engine.cpp flags, as thread-smoke.cpp is compiled,
with this directory, work/entry and the accepted retention-log.h on the include
path. Put hooks in libc.a or another archive linked with libc; put entry-smoke.o
in the OS entry archive. No Ladybird object needs recompilation.
At the start of aluminos_browser_entry_v1_start, after owner assertion, invoke:

    if (aluminos_libc_allocation_smoke()) return ALUMINOS_BROWSER_ENTRY_STATE;

Entry returns zero only after the PASS marker. Nonzero codes: clock1,
correctness2, warmup allocation3, start clock4, end clock5, timed allocation6,
contents7, elapsed-budget8. Failures are diagnosable through returned status;
absence of PASS must be considered failure. The entry runs once per invocation;
parent must arrange exactly one diagnostic invocation, then stop the guest.

Mode 0 = actual exported malloc/free through matching noinline adapters.
Mode 1 = actual getAllocator()->MemoryAllocator operations.
Mode 2 = actual getMemoryPool() each call, then frg operations.
Mode 3 = actual pool reference captured once outside timing, then frg operations.
All use the same native pool and unchanged native map/aligned-map/ownership code.
Each timed operation uses volatile indirect function calls. Pool context is
passed uniformly; all modes include identical index/ring bookkeeping.

13 sizes, rings1/64/1024, three raw samples per cell,32768pairs/sample,
4096warmup pairs outside timing. Backend order rotates by repetition.
SAMPLE fields mode/size/live/repeat/pairs/ns allow median(ns/pairs) computation.
No payload writes occur during timing. Post-timing patterns/content and allocation
success are checked. Four actual cross-thread checks (one per mode, size4096,
ring1024) check distinct ownership/content and free on the remote thread's own
pool. Only four threads are created, respecting the native256lifetime quarantine.
Other cells use no extra thread. A30s total-budget check occurs between cells,
so a single stalled call requires an external guest timeout. This budget includes
logging/setup and can produce incomplete results: require all468SAMPLEs+PASS.

Host compilation of entry-smoke.cpp succeeded on Spark1 with pinned Clang19,
-O2 -std=c++23, actual retention-log/runtime-v1 headers. This is a syntax check;
parent must compile native hooks with the real mlibc configuration and verify
guest behavior. No host shim substitutes for native getMemoryPool in these hooks.

## Original disassembly evidence and candidate motivation

The accepted final ARM libc.a, SHA256
89a968eeaa44e724aa29a02161faeaddb801ccf95f9b71d049fe840e7c67fb1a,
was inspected on Spark2 at closure15-normal01/trial-bundle/libc.a with
llvm-objdump -dr --demangle. Relevant disassembly/relocations are retained in
../../../tests/runtime-performance/allocator/evidence/native-wrapper-disassembly.txt. These are final archive instructions before closure
relocation; no cycle costs are inferred from static instruction counts.

malloc reserves0x280bytes total stack (0x40+0x240), free0x290 (0x50+0x240),
even on the debugMalloc=false path. Both perform four external calls: allocator
getter, pool getter, pool operation and config getter. Every lazy getter has a
0x30byte stack frame/prologue ahead of its acquire ldar. getMemoryPool additionally
reads TPIDR_EL1 and computes its TLS address. Config getter runs even with debug
disabled. Mode differences will isolate these native costs; host frg timing
alone cannot establish them.

The smallest proposed patch after native evidence: move malloc/free debug log
construction into separate noinline cold helpers in stdlib.cpp. Retain the
current globalConfig().debugMalloc test and its order (after allocate for malloc,
before deallocate for free), including all current messages and odd-pointer
return-address diagnostic. Capture free's caller return address in free itself
and pass it into its helper; taking it inside helper would change semantics.
Keep getAllocator, TLS pool, frg ownership, aligned/realloc/calloc, lazy startup
and config initialization unchanged. This can remove large debug-only stack
frames and callee-saved spills from the common path without introducing a cache
or changing the allocation domain. Do not replace config with a compile-time
false or bypass debug logging. Reinspect generated ARM instructions and run this
boundary smoke plus debug-enabled logging checks before browser measurement.
The cold-debug and private getter transformations are now implemented below;
production acceptance remains separate from source-derived tests.

## Reviewable cold-debug candidate (not integrated)

`prepare-cold-debug.py ACCEPTED_STDLIB OUTPUT` pins the accepted full stdlib.cpp
SHA256 and exact function bodies, refuses overwrite, then changes only malloc/free
and two local logging helpers. `cold-debug.patch` is the resulting diff. Allocation
and config checks retain their original order and run dynamically each call.
Zero/null/failure returns, allocator calls and errno handling are unchanged;
helpers use the same logging expressions. free captures its own caller address
before invoking the cold helper. aligned/realloc/calloc paths are untouched.

`make-cold-debug-test.py ACCEPTED_STDLIB TEST.cpp` derives both source versions for
a recording host correctness test. Spark1 pinned Clang19 -O2 test passed;
`evidence/cold-debug-test.txt` records scope/limitations. This is a stubbed boundary
test, not a claim of real mlibc logger or native TLS validation. Parent decides
integration after native baseline results, then must inspect native frames and
run normal/debug-enabled guest checks.

Further getter opportunity, inspected only: lazy_eternal::get combines acquire
check, lock/initialization and manual_box access in one outlined function. Every
initialized path consequently saves registers/allocates0x30 stack before ldar,
then tests manual_box's initialized byte. A small always-inline acquire fast
check plus separate noinline initialization slow path could permit the lock
prologue to leave the initialized path. Keep acquire/release synchronization,
second checked load under lock, manual_box lifetime/assertions and exact returned
object. GlobalConfig constructor is explicitly forced during startup, but that
alone does not authorize replacing its initialization checks across all callers.
Thread-local getMemoryPool must continue first-use domain/pool construction and
use the same per-thread pool; do not introduce a different ownership domain.
The native mode deltas subsequently established enough overhead to implement
the candidate below.

## Native-evidence lazy getter candidate

Native01 mode medians justified isolating getter overhead. Run
`prepare-lazy-getters.py ACTUAL_MLIBC_ROOT NEW_OUTPUT_DIRECTORY`; it pins full
allocator.hpp, allocator.cpp and global-config.cpp sources and writes two changed
translation units plus boundary-lazy.hpp. Compile changed allocator.cpp and
global-config.cpp with their original flags and `-I NEW_OUTPUT_DIRECTORY`.
Only those libc archive members need replacing; retain all engine headers and
objects. cold-debug transformation independently applies to stdlib.cpp.

The new type is derived verbatim from actual mlibc::lazy_eternal, with only get's
control flow split into always-inline acquire fast check and noinline locked
initialization helper. Its initialized uint32, FutexLock and manual_box remain in
the same declared order and types, all mutable. Constructor remains constexpr
default; no destructor or TLS finalizer is introduced. The release publish and
relaxed recheck under the same lock are retained, as is manual_box.get's lifetime
assertion. Fast get calls initialization only after the acquire load sees zero;
initialization retains the original mutex across the constructor. Same-object
recursive initialization therefore retains existing nonrecursive-lock behavior.
Different-object dependency (pool->domain) still works as before.

Only thread_memory_pool_package, global_allocator and globalConfigInstance use
this type. Domain and debug allocator lazy storage retain the original type.
The new type sits in an anonymous namespace; pool/allocator globals become
static, and config remains inside its existing anonymous namespace. Thus no new
type or storage is exposed through the ABI; exported getters still return the
original MemoryPool/MemoryAllocator/GlobalConfig references. No storage is cast
or reused as another type, no pool reference cache is introduced, and all
constinit/TLS object construction and absent object destruction remain unchanged.
Dynamic debug config reads and startup GlobalConfigGuard are unchanged.

`make-lazy-getters-test.py ALLOCATOR_HPP TEST.cpp` generates a focused comparison
from actual source. Latest pinned-Clang19 host test passed with actual frg
manual_box/unique_lock headers; details and limits in evidence/lazy-getters-test.txt.
Parent subsequently verified native fast-path instructions and the full4mode
guest matrix, cross-thread checks, startup and debug logging in run.JovwpFe1.

## Candidate acceptance preflight

Before timed samples or workers, entry emits DEBUG BEGIN, calls
aluminos_libc_allocation_debug_check(), then emits DEBUG PASS/FAIL. Hook temporarily
sets the actual dynamically read debugMalloc field true, invokes exported malloc
for64bytes, writes/checks its payload, invokes free on the allocation and nullptr,
then restores the original field via a local restoration guard on every return.
All libc calls go through volatile indirect pointers. The const_cast applies to
the originally non-const lazy-constructed GlobalConfig object, whose getter only
provides a const API view. This diagnostic requires the sole owner entry phase,
without concurrent config readers/workers. No invalid odd pointer is freed.

The API preflight then checks aligned_alloc(4096,8192),
posix_memalign(alignment262144,size256), calloc zero contents, and realloc64->8192
->32 preserving the required prefix, with matching frees. It creates no threads.
API PASS/FAIL is emitted; entry status9 indicates debug-check failure and10 API
failure. These checks precede the existing30s matrix budget. The latest entry
source compiled on Spark1 pinnedClang19; actual hook/config/native execution
must pass in the parent-built closure. The diagnostic intentionally causes the
real malloc/free debug messages to appear between DEBUG BEGIN and DEBUG PASS.
