# ADR 0058: Typed native libc personality runtime

Status: implemented 24-symbol adapter and checked activation; final parent link,
TLS/bootstrap activation and native execution remain separate integration gates.

The sectioned actual AK String + URL entry has 24 libc personality imports.
Implement these as private mlibc C boundaries in personality/libc/runtime, emitted
once by export_runtime! for an authentic parent NativeServices type. No default
backend, kernel POSIX ABI, native descriptor numbering or socket API is supplied.
Native direct calls use owned page/file capabilities, assigned task/component IDs,
typed errors and typed scheduler operations. POSIX flags, descriptors, errno and
pinned target structures stay inside the personality.

Activation publishes one immortal Runtime once. Construction validates real writable
startup vectors and explicit filesystem reporting policy, and adopts actual owned
stdio capabilities. Authenticated TCB pointers map to assigned native TaskIds.
The parent installs real TLS/FS/canary before invoking initialize with actual
priority-sorted retained callbacks. Fini runs the actual supplied slice in reverse
once outside state borrows. Finalization never authorizes unloading or reclamation
of live C pointers, task stacks or TLS.

The native synchronization contract is a mask GAT with RAII restoration plus an
authentic owning-CPU/non-IRQ-context predicate. Short mutable state borrows are
checked for reentry and IRQ-masked. No borrow or mask crosses compare-park, yield,
thread exit, mlibc allocator calls, constructors or fini callbacks. The native
backend must also release its own guards before switching and internally mask
Frames/heap allocation and lease destruction. Page frees require exact ownership
and original size; tracked futex waits pin allocations against free while parked.
Duplicates share one open description/cursor and release the file on last close.

Keep the existing image's panic=unwind for Rust component recovery. Ordinary
extern C wrappers prevent unwinds crossing into C++; explicit invariants/reentry
use early fatal. Native methods, resource destructors and callbacks must not panic;
C++ allocator bridge callbacks are noexcept. Unexpected boundary panic terminates
rather than becoming errno. There is no image-wide panic=abort requirement.

Stat uses checked pinned x86 mlibc layouts and an explicit activation policy for
principal IDs, permission mapping, logical filesystem identity and block size.
Native storage=0 does not become an invented physical device. st_blocks is labelled
logical length rounded to 512-byte units, not physical disk allocation. Native
object IDs and timestamps are preserved. fsfdt and supported AT flags resolve cwd,
owned descriptors or relative owned directory capabilities meaningfully; unknown
requests fail without output writes. The current native FS has no automount.

FdToPath snapshots a bounded path before releasing descriptor state, then calls a
small compiled C++ bridge to the real pinned mlibc getAllocator().allocate/free.
The owned C string is never an incompatible Rust allocation. Startup returns real
validated vectors, ThreadGetname requires registry membership, and diagnostics,
identity, time, entropy, futex and scheduler boundaries forward actual services.

Validation: Spark3 only, 15 host tests following five red regression mutations,
including C wrapper behavior, callback/allocator/scheduler reentry and fatal/unwind
subprocess checks. x86 no_std compile explicitly uses panic=unwind, max eight jobs.
Spark2 checks all 24 C signatures, stat/timespec/constants against generated target
headers and cross-compiles the actual mlibc allocator bridge. Input hashes and
commands are in runtime/evidence. Separately, the concrete backend owner's x86
object fixture instantiates the macro with actual Host/Frames/Scheduler and verifies
exactly 24 exported definitions. No fake target backend, local build/test, guest,
final link success or native Ladybird execution is claimed.

See runtime/README.md and activation.rs for the exact frozen parent integration API.

## Browser capability extension (ADR 0068)

The original 24-symbol milestone above is preserved as historical evidence. The
runtime now emits 81 v1 boundaries plus authentic executable_path: actual directory
snapshots/packed target dirents, Openat/Pread/access/cwd, Dup/Fcntl, configured
credentials/platform values, umask and scheduler-backed Sleep. BrowserConfig is an
additive once-only configuration before initialize; existing Config remains intact.
38 unavailable non-VM/thread services explicitly return EOPNOTSUPP with untouched
outputs. VM/thread construction/Exit exports remain undefined. See ADR0068 for the
exact capability/error surface and the measured eight remaining libc imports.
Spark-only C-export tests, all 82 pinned signature checks and an actual real-backend
x86 object check replace the old 24 count for this extension, without claiming a
browser link or guest execution. Resource/ownership/scheduling/no-unwind contracts
remain unchanged; no borrow crosses the real timed wait used by Sleep.
