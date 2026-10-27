# Native libc personality runtime (x86 integration)

`export_runtime!` now defines **84 v1 boundaries plus executable_path**, including
the accepted initial 24-symbol milestone. Instantiate it once for the parent's real
`NativeServices` implementation. This crate supplies no target backend or fallback
provider. It does not install FS/TLS, link the component or prove execution.

The private C boundary uses pinned mlibc ABI 7 data. Native calls below it are typed
Rust direct calls with owned page/file capabilities, error enums, task/component
IDs, clocks, timeouts and wake selection. No native fd, POSIX stat, errno, socket,
protocol or syscall dispatch is introduced. The crate is isolated with its own
`[workspace]`; the parent owns final workspace/link integration.

## Frozen activation API

`native.rs` declares every required backend method without defaults. The agreed
additions are `type Mask<'a> where Self:'a`, `mask(&self) -> Self::Mask<'_>`,
`is_current_context(&self) -> bool`, and
`relative_metadata(&self, directory: &OwnedFile, path: &[u8], follow_links: bool)`.
The mask restores the prior IRQ state on Drop. The context predicate must verify
the designated CPU and absence of IRQ context before accessing state. Parent
supplies the authentic predicate; sole CPU alone is insufficient.

```rust,ignore
aluminos_libc_native_runtime::export_runtime!(
    LIBC_RUNTIME, Backend, 64, 256, 32, early_fatal
);
// early_fatal: extern "C" fn() -> !, early-safe and nonpanicking.
// backend: &'static Backend; all config pointers/callbacks are authentic.
let runtime = unsafe { Runtime::new(backend, config, streams)? };
// Parent puts runtime in immortal stable storage without libc allocation.
LIBC_RUNTIME.install(runtime_static)?;
unsafe { runtime_static.register_tcb(actual_tcb, assigned_task_id)?; }
// Parent installs actual initial TCB/FS/TLS and publishes the secure canary first.
unsafe { runtime_static.initialize(actual_preinit, sorted_actual_init)?; }
```

`Runtime<B, F, M, T>` uses bounded descriptor, page-allocation and TCB tables.
`Activation::install` publishes exactly once; repeat publication returns Busy.
Before publication the wrappers invoke `early_fatal`. Wrong context or synchronous
state reentry invokes backend fatal. There is no reset, uninstall or unload API.
Runtime/backend/config/callback storage must remain alive while any C pointer,
callback or suspended frame exists. Parent must not run arbitrary libc in IRQs or
migrate this component. A second Activation slot for the same image is forbidden.

`Config` fields:

- `startup: Startup { argc, argv, envc, envp }`: real writable image-lifetime
  vectors, including accessible trailing NULL slots and bounded NUL-terminated
  strings. Construction validates once, including lengths and terminators.
  `Startup` returns the same vector storage on repeat queries; it does not parse
  an ELF process stack or fabricate strings. The parent maintains storage validity
  while libc may mutate vector/string contents. Maximum vector/string length is
  4096; overlong inputs fail before publication.
- `cwd: &'static [u8]`: nonempty absolute NUL-free native directory path, <4096
  bytes. Browser configuration and Chdir bind/replace an owned directory capability.
- `fini: &'static [unsafe extern "C" fn()]`: actual bounded retained fini slice.
  `initialize(preinit, init)` takes the parent's real priority-sorted slices,
  transitions once, releases the borrow and calls them in order. Fini executes
  the configured slice in reverse once, outside all borrows/masks. Reentrant Fini
  during finalization is a no-op. Calling Fini before successful initialization is
  fatal. Parent starts whole-image shutdown only after its task quiescence protocol;
  Fini never reclaims the immortal runtime or any live C allocation.
- `allocator: Allocator { allocate, free }`: matching nonthrowing mlibc allocator
  functions, described below. These are personality hooks, not native OS services.
- `stat: StatPolicy { storage, device, principal: Principal { uid, gid }, block_size,
  read_mode, write_mode, execute_mode, diagnostic_device }`: explicit reporting
  policy, described below. No implicit credentials or device identity is chosen.

`streams` is `[Option<(Backend::OwnedFile, Access)>; 3]`. Each Some transfers a
real native capability into fd 0, 1 or 2; None leaves that descriptor closed.
The parent's owned empty-input and diagnostic-sink capabilities are suitable.
`Descriptors::adopt` also exposes bounded owned capability adoption. Failure drops
the transferred capability; it never publishes a descriptor. File resources close
once when the last duplicate closes. There are no fake preopened descriptors.

`unsafe register_tcb(pointer, TaskId)` accepts only authenticated, aligned, live
upstream TCBs associated with genuinely assigned native tasks. It rejects duplicate
pointers/IDs and capacity exhaustion. ThreadGetname checks this registry before
calling `task_name`; arbitrary pointers are never dereferenced. Unknown TCBs return
ESRCH and too-small name buffers ERANGE with outputs unchanged. Unregistration is
unsafe and requires off-task quiescence; it does not reclaim TCB/TLS storage.

## Scheduling, IRQ masking and unwinding

Only short non-scheduling operations borrow `State` through `UnsafeCell`, protected
by the context predicate, an IRQ mask and checked busy flag. No global `&mut`, state
borrow or mask crosses `compare_park`, `yield_now`, `exit_task`, C++ allocation,
constructors or fini callbacks. Those paths receive only the shared backend or
copied callback/data values. The backend must release all its own locks/borrows
before switching. Non-scheduling methods must not reenter the personality.

Page allocation and every native lease/capability Drop must internally mask IRQs
around heap/Frames mutation, restore the prior state, never schedule and never
allocate via libc. This also applies on rollback/destruction before activation.
Backend allocator safety is not implied by the personality's short state mask.

The **surrounding image may and should retain panic=unwind** for component recovery.
There is no panic=abort profile requirement. The emitted wrappers are ordinary
`extern "C"`, not `C-unwind`: Rust's ABI boundary terminates an unexpected unwind
instead of allowing it into C++. Explicit context/reentry/lifecycle invariants use
early-safe fatal directly. Backend operations, destructors, bridge functions and
image callbacks have a nonpanic/nonthrowing contract. This is not a catch-unwind
adapter, and a panic from a broken backend does not become an errno or recoverable
C++ exception. Host subprocess tests verify unexpected Rust panic cannot return
or unwind through a C wrapper. Parent fatal/panic infrastructure must honor Rust's
non-unwinding boundaries; normal Rust component-recovery paths remain unaffected.

## Memory, descriptor and C pointer behavior

- Anonymous allocation is zeroed, page-aligned and tracked by original requested
  length plus exact owned native lease. Zero-size/overflow, interior pointer,
  wrong-size and duplicate frees fail. Dropping a ledger intentionally retains
  outstanding leases. Exact free requires all C/Rust users to be finished.
- FutexWait validates alignment and relative timespec, pins tracked backing
  allocations, releases state, then calls the scheduler's atomic compare/park.
  Exact free of a pinned allocation returns EBUSY; the pin is released on return.
  Futexes in image/stack storage retain the trusted caller lifetime obligation.
  Wake forwards One/All, not a bool reinterpreted as a count. Mismatch, timeout,
  interruption and native errors propagate without fabricated success.
- Duplicate descriptors share one cursor/access/append state and owned file.
  Replacement closes the displaced resource only at its last reference. Open
  reserves table capacity before native create/truncate. Append is one native
  atomic write operation. Read/write publish actual partial counts; zero read is
  native EOF. Table exhaustion maps to EMFILE, memory exhaustion to ENOMEM.
- Unknown flags/clock/seek/stat requests fail without writing result pointers.
  C scalars are published only after success. Backend errors must leave mutable
  buffers unchanged; successful counts must fit their buffers. Native entropy
  must stage partial hardware failure before publishing bytes.
- Null, misalignment and size/address overflow are rejected with EINVAL before
  references are formed. Null buffer with zero length is allowed for I/O/entropy;
  scalar result pointers remain mandatory. Arbitrary invalid nonnull pointers
  cannot be safely probed in the native flat-address model. The unsafe C caller
  contract requires accessible live ranges, nonoverlapping output/input ranges,
  no concurrent mutation of borrowed data, and authentic atomic futex words.
  Log strings are bounded to 65536 bytes; invalid diagnostics and Startup outputs
  are fatal because those APIs cannot return an error.

The supported open subset is read/write/read-write, create/exclusive/truncate,
append, directory, no-follow and close-on-exec. Creation mode currently supports
owner rwx only; group/other/special creation bits fail EOPNOTSUPP rather than being
silently discarded. Exec does not exist; close-on-exec is retained descriptor
state. Other native capabilities fail honestly through typed backend errors.

## Stat and relative paths

The private `Stat` and `Timespec` layouts, constants and all 85 C signatures are
compile-checked against the existing generated **x86** mlibc sysroot, source pin
`18b69d3716ae68e56c6868abbed8abde9040b14b`. No host libc layout is used.

Policy matches `Metadata.storage` against `StatPolicy.storage`, then maps to the
configured logical filesystem `device`. A native storage value of zero therefore
means no physical block-device allocation; it is **not** used as a device ID.
`inode`, links, kind, length and three timestamps come from actual native metadata;
configured principal IDs and masks map native read/write/execute grants. Invalid
nanoseconds/overflow fail. Block size is explicit policy. `st_blocks` is explicitly
**logical length rounded up in 512-byte units**, not a physical disk allocation
claim; `diagnostic_device` is explicit character-stream reporting policy. Required
padding is zero. Metadata from a different storage domain fails EOPNOTSUPP.

`fsfdt=0` identifies no object and returns EINVAL. `1` resolves a path from the
configured cwd; `2` uses an owned descriptor and requires zero flags; `3` resolves
relative to an owned directory capability (AT_FDCWD uses cwd). Absolute paths
ignore fd. AT_EMPTY_PATH supports empty paths (and NULL for fd_path) by inspecting
fd/cwd. AT_SYMLINK_NOFOLLOW forwards `follow_links=false`; AT_NO_AUTOMOUNT is honored
by the finite native contract, which has no automount capability. Other bits fail
EINVAL. Relative descriptor lookup uses `relative_metadata`, never a path-string
snapshot vulnerable to replacement. Directory type is checked first. The current
parent RamFS has persistent object/path identities, no rename/remove and no
symlinks; unsupported path syntax/capabilities return native errors. Relative Open
concatenates cwd without inventing symlink-sensitive normalization.

## mlibc allocation bridge

Compile `bridge/allocator.cpp` with the pinned libc's internal header/config recipe
and link the resulting object into the final component. It defines:

```text
aluminos_personality_path_allocate(size_t) -> void*
aluminos_personality_path_free(void*)
```

Configure `Allocator` with those exact functions. Both call the real pinned
`getAllocator().allocate/free` (the pin declares getAllocator in global namespace,
although it is mlibc's allocator). C++ exceptions are disabled in that recipe and
bridge functions are noexcept. No malloc alias, Rust Vec or page lease is passed
as a supposedly mlibc-compatible allocation. FdToPath snapshots a bounded native
path under the descriptor borrow, releases it, then allocates/copies/NUL-terminates
and publishes the result. No fallible step remains after allocation. The upstream
consumer frees the result with the same mlibc allocator; tests exercise bridge
reentry through AnonAllocate/AnonFree. The real bridge is cross-compiled, not
executed on the host.

## Evidence and reproduction

No local builds/tests, VMs, guests or existing kernel/workspace/architecture edits
were performed by this runtime task. Spark3 runs native aarch64 host tests of the
portable core/C wrappers; only x86_64-unknown-none is compiled as a freestanding
target. Builds use at most 8 jobs and the explicit freestanding check uses
`-C panic=unwind`.

`verify-spark.py` runs five assertion-failing regression mutations first (exact
free, duplicate cursor, fini repeat, stat principal, activation context), restores
source, then runs all 15 host tests and the x86 compile. Fatal subprocess checks
cover unactivated calls, wrong context, synchronous reentry, LibcPanic, ThreadExit
and unexpected Rust unwind. The private model exists only under tests and is
never a target backend.

`abi/verify-spark2.py` compiles layout/constants/signature assertions using
-nostdinc, the pinned target headers and Clang builtin headers. `bridge/verify-spark2.py`
uses the original pinned mlibc C++ compile recipe for the actual allocator bridge.
Commands, logs and transitive header/source hashes are retained under evidence/.
The parent backend owner's `tests/personality-backend/evidence/export-check.txt`
and x86-symbols.log preserve the ADR0068 milestone of 82 definitions from the **real**
Host/Frames/production-Scheduler Backend macro instantiation. That is an object
check, not a final link, activation or native Ladybird execution claim.

```sh
ssh spark-3 'python3 /home/crab/Projects/AluminOS-libc-runtime-0058/verify-spark.py'
ssh spark-2 'python3 /home/crab/Projects/AluminOS-libc-runtime-0058/abi/verify-spark2.py'
ssh spark-2 'python3 /home/crab/Projects/AluminOS-libc-runtime-0058/bridge/verify-spark2.py'
```

The parent owns final genuine linking, authentic backend construction, scheduler
assignment/publication, immortal runtime placement, initial TCB/FS/TLS/canary,
actual retained callback slices and execution acceptance. These obligations remain
real integration gates; none is replaced by a successful placeholder here.

## Browser filesystem extension — ADR0068

The earlier 24-export description is the accepted initial milestone. ADR0068
froze **81 v1 functions plus aluminos_libc_executable_path**; ADR0070 below adds
three VM exports.
See [ADR0068](../../../adr/0068-browser-libc-capabilities.md) for the full supported
and unavailable surface. The original Config ABI and resource-import API are
preserved. The additive parent call, once before initialize, is:

```rust,ignore
runtime.configure_browser(aluminos_libc_native_runtime::browser::BrowserConfig {
    executable_path: actual_component_resource_path,
    hostname: actual_node_name,
    clock_ticks_per_second: declared_tick_units,
    physical_pages: boot_physical_page_count,
})?;
```

There are no default executable/hostname/memory values. Real/effective credentials
come from Config.stat.principal. Cwd is now an owned directory capability; Chdir
changes it after full validation. The native trait gains owned DirectorySnapshot,
relative_open and snapshot_directory; no fd or POSIX records cross that boundary.
OpenDir/ReadEntries use owned immutable snapshots and shared enumeration cursors,
encode target dirents and support rewind. Openat resolves against an authentic
owned directory, Pread preserves cursor, Access/Faccessat check native grants,
and Dup/Fcntl preserve shared open-description ownership. Parent imported resources
remain read-only. Creation group/other modes are still not silently accepted.

Sysconf reports page/table/affine-CPU constants and explicitly configured platform
values; it does not invent available memory or mandatory VM/thread capabilities.
Umask starts at 000 and affects subsequent creates. Sleep forwards actual scheduler
timeouts outside all state borrows. InetConfigured reports the absent libc socket
service, not the separate native network stack. The 38 names in
unsupported-exports.txt return EOPNOTSUPP with untouched outputs. They expose no
fake success; namespace/grant mutation, libc sockets/polling/pipes, durable flushing,
terminal/ioctl, usage/limits and live task renaming capabilities are not supplied.

AllocateTcb/PrepareStack/Clone/TcbSet/GetCurrentStackInfo/Exit remain undefined by
this crate. Exactly five are retained by the measured browser closure (TcbSet is
not retained). VM exports are implemented below; the separate thread owner must
provide the remaining genuine services.

Historical ADR0068 evidence: Spark3 `tests/personality-backend/verify-browser.py` runs four red
mutations and 13 host tests, invoking real C exports over production FileStore
helpers. It then checks 82 symbols from the real native Backend x86 object and
records eight pending imports. All 38 unavailable exports are called with sentinel
outputs and verified unchanged. That Spark2 ABI fixture checked dirent layout and
all 82 milestone signatures; `abi/generate-export-check.py` derives the C comparisons directly
from the Rust export declarations. The previous 15 runtime tests also remain green.
No browser guest or final browser link is claimed by this task.

## Owned VM and optional low-address malloc (ADR0070)

VmMap/VmProtect/VmUnmap use an authentic NativeServices::Mapping owner and a
private M-entry ledger. The real backend's unsafe configure_vm(VmAdmission)
is additive: current_stack authenticates a >=1 MiB stack on every owned call;
anonymous=true additionally selects owned low-VA AnonAllocate leases. The default
Cxx allocator is unchanged. Parent Config and Hooks field signatures are unchanged.
See [ADR0070](../../../adr/0070-browser-owned-virtual-memory.md) for exact activation,
nested masking, immutable MAP_SHARED RO, file EOF, quarantine and quiescence rules.

Supported views are anonymous private zeroed RO/RW, private file copies, and
immutable resource snapshots RO. Protect/unmap require the whole page-rounded
range. No executable, PROT_NONE, fixed, partial, mutable shared or writeback support.
A native Host owner failure is terminal through the real nonpanicking fatal hook;
it must work without borrowing poisoned Host or unwinding across C.

Spark evidence is isolated under tests/personality-backend/evidence/vm-0070 and
runtime/evidence/vm-0070-abi. 85 real Backend object definitions and ABI assertions
are compile evidence, not activation, GC execution or hardware fault proof.
