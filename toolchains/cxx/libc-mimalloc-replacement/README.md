# Isolated libc mimalloc replacement scaffold

Opt-in preparation and compile evidence only. No production input, archive,
engine, Rust, builder or prior side-by-side prototype is modified here. Parent
owns candidate assembly, activation and guest verification. There is no public
allocator acceptance or application performance claim.

## Preparation and allocation ownership

prepare.py INPUT_ALLOCATOR_HPP OUTPUT_ALLOCATOR_HPP verifies the accepted header
SHA25609dde11f4cedc23df5228bc9f73f61f1e7da1775e69f591e491f47479f4bf1e0 and transforms
only stateless MemoryAllocator methods: allocate→mi_malloc, aligned allocate→
mi_malloc_aligned, free/sized deallocate→mi_free, reallocate→mi_realloc,
get_size→mi_usable_size. It records input/output/recipe hashes. An acquire-ready
check precedes each method. MemoryAllocator layout and getAllocator symbol stay
unchanged. Public stdlib.cpp validation, overflow checks, errno assignments,
aligned_alloc/posix_memalign behavior and debugMalloc logs stay in their original
source; optional parent three-TU source transforms compose before compilation,
with this header first in include search order. No public symbols from mimalloc
are overridden directly: ordinary libc definitions call this common facade.

Every inline-header consumer and allocator-bridge.o must rebuild consistently.
Never reuse a frg-allocated object with replacement free/realloc/usable_size or a
replacement pointer with private getMemoryPool. No global symbol-only redirection
can replace already compiled inline allocation paths. A full image starts with
one allocation family; there is no live-heap migration or fallback family.

Private MemoryDomain/MemoryPool/getMemoryPool and frg policy backing functions
remain for explicitly separate diagnostics. Read-only normal01 source inspection
found no direct production getMemoryPool/MemoryPool use outside the header facade
and allocator.cpp's pool definitions. Existing libc-working-set and libc-allocation
diagnostics directly use that private pool and must keep their pointers private.
The separate RTLD allocator branch is untouched; this native static image has no
general loader. MLIBC_DEBUG_ALLOCATOR=1 is rejected explicitly because its debug
metadata implementation is a different allocation family. Runtime debugMalloc
logging remains supported; this is distinct from MLIBC_DEBUG_ALLOCATOR.

## Exact rebuild closure

Actual normal01 compile_commands.json and ninja dependency records produce50
C++ libc consumers of allocator.hpp, retained with exact source SHA256, output
member and full CDB record in evidence/allocator-consumers.json. This includes
stdlib, environment, file I/O, locale, pthread/thread teardown, NSS/path/dirent
and malloc_usable_size consumers. The conservative135-C++-TU libc list is in
evidence/rebuild-manifest.json. Rebuilding all135 is sufficient if the parent
prefers not to rely on previous dependency records; C/assembly objects do not
instantiate this C++ inline facade. Re-examine candidate dependencies after
composition and rebuild OS allocator-bridge.o with the same header. No engine
archive changes are required by this scaffold. Earlier actual all-archive symbol
inspection found getMemoryPool/MemoryAllocator only in libc.a and the bridge,
with zero such references in the other74 archives.

## Startup and concrete dependency correction

kernel/src/browser_guest.rs publishes runtime/foreground ownership and the
validated initial TLS gate before executing preinit/init callbacks. The gate
requires valid TP, self pointer, nonzero tid, stack, canary, localKeys and DTV.
The final passing osmiviews03 ELF was inspected directly on Spark3; its SHA and
all callback addresses/names are in startup-callbacks.json: preinit count0,
init count2024, first init_libc followed by init_stdio. Actual source priorities
are50 and51; linker scripts SORT_BY_INIT_PRIORITY before ordinary constructors.
No assumption was made from historical archive callback lists.

init_libc50 imports environment using putenv, whose vector can allocate through
MemoryAllocator before constructor101. initialize.cpp therefore supplies both
an explicit OS constructor101 and a lean lazy ensure path for that earlier
allocation. State0→1 uses CAS, successful initialization publishes state2 with
release, ordinary calls use one acquire-load/branch. Reentrant or competing
startup initialization panics with a precise native log. No Yield, spin/wait,
new thread registry, loader or speculative concurrent-init mechanism is added.
This is the existing immortal sole-CPU image startup contract: initialization
must complete before worker creation. The saved errno is restored after initial
setup so bootstrap parsing does not overwrite the initiating caller's errno.
There is no process destructor; main heap/component restart is not implemented.

The side-by-side primitive's public pthread calls would introduce a concrete
new initialization hazard here: ScopeTrace in pthread_key_create/setspecific
and mutex operations calls lazy globalConfig. During startup50's first putenv,
this could cache debug environment flags before import finishes. Existing
malloc logs globalConfig after getAllocator allocation, while putenv directly
uses the facade vector; thus this is a new dependency, not an existing malloc
logging order that can be assumed safe.

bootstrap-services.cpp fixes that dependency only for mimalloc's private calls.
Compile the mimalloc C object with the seven renames in bootstrap-defines.json;
compile bootstrap-services.cpp normally against actual internal mlibc headers.
It delegates to the SAME mlibc key registry, key values/destructors, thread mutex
implementation and ownership checks, bypassing only public ScopeTrace lookup.
Public pthread behavior is untouched. Four mutex operations are included because
upstream mi_atomic_do_once uses pthread mutexes as well as the three key calls.
Final object evidence has no public pthread/globalConfig references from these
private wrappers. Missing this compile define set is an integration error.

Dependencies checked in their actual source (hashes retained): key_globals is
constinit fixed array; key_mutex has constexpr zero state; key creation/set/
delete allocate nothing. Native localKeys storage is created and validated before
publication. Mutex/key locks use existing TCB tid/futex operations; no successful
path allocates. globalConfig/getenv is avoided in the private initialization
path; environ itself begins as a static empty array. Upstream fixed-option
responses, parsing, native clock/entropy/map/log and TLS operations allocate no
public-libc memory. Native primitive foreground guards remain enabled. Thread
exit still executes the original mlibc key destructor machinery before join,
which invokes upstream _mi_thread_done and abandonment handling.

## Compile handoff

Reuse the pinned original mimalloc2.5.2 archive and private AluminOS preparation
from ../libc-mimalloc (archive hash/provenance retained there). Do NOT modify
that prior recipe or accepted files. Add this header overlay ahead of original
mlibc include directories for all consumers. Use bootstrap-defines.json only
when compiling mimalloc src/static.c; add initialize.cpp.o and
bootstrap-services.cpp.o as direct final-link objects so constructor101 is not
lost through archive extraction. Retain all previous no-public-override flags,
local-exec TLS, -mtp=el1, eager exact-owned lease policy and native primitives.
Never call _mi_auto_process_init unconditionally again from the old smoke hook
after constructor initialization; the replacement hook must use ensure_ready.

On Spark2 only, from a copied scaffold directory:

    python3 inspect-inputs.py /home/crab/Projects/AluminOS-closure15-normal01 rebuild-manifest.json
    python3 prepare.py ../work/accepted-allocator-overlay/include/mlibc/allocator.hpp prepared/include/mlibc/allocator.hpp
    export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-closure15-normal01/work/host/usr/lib/aarch64-linux-gnu
    python3 compile-probe.py .. ../libc-mimalloc/prepared09 compile01

The serial compile probe verifies Clang SHA4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1,
uses actual allocator CDB flags and representative affected libc TUs. Eight
objects pass without warnings, including ordinary stdlib variants, allocator,
thread teardown, initializer, bootstrap services and mimalloc C amalgamation.
Exact commands/object hashes/logs are retained; initializer emits .init_array.101.
This is compile-only, no archive mutation and no local compilation/execution.
Remote artifacts: Spark2 /home/crab/Projects/AluminOS-closure15-normal01/libc-mimalloc-replacement/compile01/.

Parent acceptance must exercise actual constructor startup, public API boundaries,
calloc overflow, realloc failure/preservation, alignment and usable size,
public/internal cross-free in both directions, runtime debug flags, thread-exit
remote frees, owned lease release, genuine Google and pinned Speedometer. No
success is inferred from earlier side-by-side mi_* diagnostics or this compile.

Inspection corrections: ninja was not on Spark2 PATH; the actual pinned host
Python package ninja executable was then used successfully. An initial broad
source search assumed malloc.cpp; actual public APIs are in ansi/generic/stdlib.cpp.
No compile failures occurred for this scaffold.

## Opt-in first-constructor diagnostic

osmireplace01@89ea7037da6552bb7b211c2d4cddb49b46276b426bd6df42faffbe5ac25cfc4f
failed during constructors, before entry; the missing raise/Kill and abort/
Sigaction paths are downstream termination diagnostics, not an established
allocator cause. Frozen candidate artifacts remain unchanged.

Define ALUMINOS_MIMALLOC_DIAGNOSTIC only for initialize.cpp and
bootstrap-services.cpp to obtain allocation-free INIT stages around claim,
errno save, foreground validation, _mi_auto_process_init, mi_thread_init, ready
publication and constructor101. Private key/mutex entry/exit/status logs use the
stack retention logger and are bounded to64 total events. With the macro absent
all these diagnostic calls compile out. No allocator checks or semantics change.
Use compile-probe.py's optional final --diagnostic argument for compile-only.
compile-diag02 passes on Spark2; exact commands/hashes/logs retained separately.

Actual failing ELF inspection: preinit0, init2025; callback0 init_libc50,
callback1 init_stdio51, callback2 initialize_native_allocator101, then normal C++
callbacks. Its SHA and full callback array are retained in
 evidence/failed-replacement-startup.json. Thus constructor extraction/order is
correct in the failed image. Actual builder commands supply all seven matching
private pthread renames to the C amalgamation; no mismatched names were found.
Stage logs are needed to distinguish a failure within startup50 lazy allocation,
stdio51, initializer101 or a later genuine constructor. No semantic workaround
or root-cause claim is made before that observation.

## Parent integration status

The opt-in builder now supports --mimalloc-replacement and compiles all50
recorded consumers, the OS bridge, initialized facade and private bootstrap
wrappers consistently. Initializer/wrapper objects are archive members, but
strong ensure_ready and private-bootstrap references force extraction; the
actual failed ELF confirms constructor101 is present after startup50/stdio51.
--mimalloc-diagnostics adds bounded initialization logs only to diagnostic
candidates. The first native replacement run.oHzsrIaZ aborts duringconstructors
before entry; it is not accepted. Side-by-side primitive/large-view acceptance
does not establish replacement startup compatibility.

## Constructor101 fixed-option parsing dependency

The diagnostic run.IqFHtl3c enters _mi_auto_process_init, records one successful
mutex lock/unlock pair and aborts before any key creation. Pinned mi_heap_main_init
initializes its two mutexes by memcpy of PTHREAD_MUTEX_INITIALIZER; it never calls
pthread_mutex_init/attributes. The observed pair fits _mi_options_init's output
buffer flush. Actual commands already provide all seven private renames.

After that flush, _mi_options_init iterates descriptors. Three fixed values0/1
use its boolean parser, but PURGE_DELAY="-1" invokes public strtol. Actual mlibc
stdlib.cpp calls stringToInteger; that defaults to getActiveLocale and invokes
isspace_l/current_charcode, then charset ctype tables. current_global_locale
points to startingLocale in locale.cpp, whose ordinary C++ constructors have not
run at priority101. This is a concrete invalid early initialization dependency;
the observed abort has not been independently backtraced to its final instruction.
Do not attribute it to missing signal services: raise/Sigaction failures are
secondary termination failures.

The replacement initializer now sets the SAME four fixed policies via official
mi_option_set before _mi_auto_process_init: eager_commit1,eager_commit_delay0,
arena_reserve0,purge_delay-1. In pinned options.c, mi_option_set only validates
the enum, assigns a static descriptor value and marks it INITIALIZED; special
cross-option handling is confined to guarded_min/max, which are not used here.
It does not call get/initialize, parse text, allocate, access locale or enter the
facade, so this is safe before process initialization and cannot recurse through
lazyensure. _mi_options_init then skips parsing these initialized descriptors.
Prototype primitives/getenv remain unchanged. No locale constructors are forced,
no allocator check is disabled and no policy value changes.

Focused compile-fix04 uses the actual failed candidate initialize.cpp CDB command,
pinned Clang and existing prepared candidate headers, with diagnostic enabled.
It passes warning-free. Source SHA25643a72b7dbccc96547dd4acb6242d205ffd27ed233f2c725b69e37e8e318c38f2;
object SHA256ecd188595d13f11ccf65255df2c2731c745c80a439b33506323cf901b54cf469.
Initial compile-fix03 could not load libLLVM because the host library environment
was omitted; it performed no compilation. That failure is retained separately;
compile-fix04 sets the required library path. Fresh native guest verification
is still required before attributing the original failure conclusively or
accepting the replacement.
