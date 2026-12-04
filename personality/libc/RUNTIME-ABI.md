# Libc personality C FFI v1 — parent adapter contract

Status: frozen for the pinned mlibc ABI 7 runtime compilation milestone.
`runtime-v1.h` is **the C FFI of an adapter implemented inside personality/libc**
(Rust or C++), not the native OS service ABI. Despite the historical symbol
prefix `aluminos_libc_v1_`, these are not kernel entry points or renamed POSIX
syscalls. `startup-v1.h` exposes the companion upstream-TCB construction and
startup gates implemented by this port.

The adapter owns C descriptor tables, errno translation, POSIX structures,
thread handles and flags. Its backend uses typed native memory/file/thread
objects and owned transfers. No fd, errno, Clone/Ioctl request, POSIX struct or
serialized LibIPC queue crosses a kernel/UI interface. All calls are ordinary
function calls in the native component environment; no traps, Linux loader,
user address spaces or process emulation are introduced.

## Frozen essentials for parent implementation

Implement these C symbols in the personality adapter before the initial real
AK component: AnonAllocate/AnonFree, LibcLog/LibcPanic, FutexTid/FutexWait/
FutexWake, TcbSet, Startup, AllocateTcb, PrepareStack/Clone/ThreadExit and Fini
as selected by the component. Provide real stack bounds, secure entropy and
component resource path when retained. The complete whole-AK/CoreMinimal link
also needs the remaining symbols in `evidence/runtime/*/native-imports.txt`.
A later real boot component may link a smaller closure with section GC;
this milestone's inventory deliberately retains every AK/CoreMinimal object.

The signatures in [runtime-v1.h](include/aluminos/runtime-v1.h) are normative.
They mirror the pinned mlibc sysdep signatures, with C linkage and normal target
C calling convention. Do not independently redefine the structs: use generated
mlibc headers or checked Rust layouts against the existing ABI probes. LP64,
64-bit time/off_t, little-endian ELF64, mlibc ABI 7 are required. The `abis/linux`
layouts/constants are private personality data definitions, not Linux syscalls
or host headers. Unknown/unsupported requests never produce invented results.

Unless the return type/signature specifies otherwise, an `int` sysdep returns
0 for success or a **positive mlibc errno** for failure, not -1/-errno. It does
not set libc errno; upstream wrappers do that. Result pointers are borrowed
for the duration of the call, not retained. Outputs must be valid on success;
error paths must not publish new owned resources. Partial I/O reports the
actual count through its output and returns 0; successful zero read means EOF.
Exceptions (e.g. interrupted Sleep's remaining time) follow the pinned
upstream caller. No Rust panic/C++ exception may unwind across this C boundary.

| Contract | Required behavior |
| --- | --- |
| AnonAllocate(size, &p) | Real zero-filled, page-backed allocation usable by mlibc's allocator, suitably page aligned, with the entire requested range accessible. Return ENOMEM on exhaustion, never a fabricated pointer. Track rounded allocation ownership in the adapter. Must work before libc constructors and must not recurse through malloc. |
| AnonFree(p, size) | Release exactly the matching allocation through typed memory ownership; validate bounds/ownership. No success without releasing the allocation. |
| AnonReserve(size, alignment, &p) | Additive allocator-port extension: page-sized, aligned inaccessible VA backed by an affine reservation capability. Existing eager AnonAllocate semantics remain unchanged. Unsupported backends return ENOTSUP. |
| AnonCommit(p, size) | Commit a vacant page range within a retained reservation. Prepare zeroed owned backing outside the memory ledger lock; publication preserves existing committed bytes and pins. Overlaps and holes used as futex words are rejected. Preparation errors leave the reservation retryable; publication failure quarantines it. |
| AnonDecommit(p, size) | Revoke a fully committed page range while retaining its VA reservation; reject active pins/preparation, preserve neighboring backing, and release physical pages only after all-CPU invalidation. Failure quarantines the reservation; successful recommit is fresh-zero. Currently implemented by the x86 backend. |
| AnonRelease(p, size) | Exact whole-reservation retirement after all foreign accesses end. Reject active pins and preparation; revoke all committed extents before returning VA/backing for reuse. |
| VmMap/Unmap/Protect | Implement mapping/protection semantics for actual supported memory/file objects. Translate C flags inside the adapter; mandatory VM support is not an ENOSYS placeholder. |
| FutexTid/GetTid | Real stable positive scheduler identity representable as pid_t. FutexTid must work before libc TLS readiness; never use upstream's fallback constant 1. |
| FutexWait(p, expected, timeout) | Atomic compare-and-block on the shared int; no lost wakeup between comparison and sleep. Relative timespec timeout; null means unbounded. EAGAIN on mismatch, EINTR/ETIMEDOUT as applicable. |
| FutexWake(p, all) | Wake one or all waiters on this address; do not reinterpret bool as a count. Synchronization ordering must preserve upstream acquire/release operations. |
| FutexWakeCount(p, all) | Returns the number of waiters woken or a negative errno. Wake-one returns zero when no thread was parked. |
| TcbSet(tcb) | Install this upstream TCB for the current thread, converting its address into the architecture's TP register value below. Input is **TCB address**, not raw TP. |
| Startup(&argc, &argv, &envp) | Supply real component startup vectors: argc >= 0, argv has argc entries plus null, envp is null terminated; strings/vectors have image lifetime and are writable where libc requires. A legitimate empty environment is allowed. No ELF process stack parsing. No allocation through uninitialized libc; fatal failure because this API has no error result. |
| AllocateTcb() | Return a fully constructed TCB, keys, DTV and copied static TLS image for a new thread, or fail fatally. The upstream caller does not accept null. Use the construction helper below. No thread is started here. |
| aluminos_thread_v1_release_joined(tcb) | Additive native join handoff after libc copies the return value and relinquishes every TCB access. The backend waits for off-stack scheduler retirement and unregisters the task before reclaiming TLS. `didExit` alone never authorizes reclamation. Unreleased joinable handles remain quarantined until component quiescence. |
| aluminos_thread_v1_release_detached(tcb) | Additive non-blocking native detach handoff after libc transitions `isJoinable` to 0 (or after `FutexWake` on a `PTHREAD_CREATE_DETACHED` thread). Marks the record releasable so the thread's home reclaims TLS and its record slot once off-stack scheduler retirement completes, without blocking the detacher. |
| PrepareStack | Preserve entry, argument and TCB in an adapter-owned trampoline record, honor caller-supplied stack or allocate a real guarded stack, and return stack pointer/base/size/guard outputs. No fake stack and no synchronous execution. |
| Clone | Create an independently schedulable native thread using that prepared state, entering aluminos_libc_thread_enter_v1(entry, argument, tcb). Publish real positive pid_out only on success. Roll back adapter-owned state on failure; leave caller-owned stacks alone. The port now propagates Clone errors instead of discarding them. |
| ThreadExit | Terminate the calling component thread, never return; do not shut down the kernel. Upstream mlibc performs exit bookkeeping first. Reclamation must wait until no running stack/reference needs the storage. |
| LibcLog/LibcPanic | Real early-safe diagnostic sink; Panic never returns. No recursion through stdio/malloc/TLS before readiness. |
| Exit/Fini | Component image lifecycle, not machine termination. Fini runs retained fini_array callbacks in reverse exactly once at explicit whole-image shutdown; no callbacks into unloaded memory. |

The complete API includes FS, polling, sockets and identity queries because
upstream Core retains them. Their adapter implementations must use actual
services and capability checks. Pipe/Socketpair declarations do not authorize
using serialized POSIX transport for native component/UI communication. Fork
and Execve are not enabled sysdeps; upstream optional wrappers return ENOSYS.
That is an explicit unsupported process feature, not a promise to add a POSIX
kernel. Required thread/VM/FS operations have direct unresolved imports, not
always-success or ENOSYS implementations.

`Stat`'s fsfdt is 0=none, 1=path, 2=fd, 3=fd_path; flags/path rules are the
pinned mlibc contract. `Fcntl` normalizes its varargs inside C++: GETFD/GETFL/
GETOWN use zero; DUPFD/DUPFD_CLOEXEC/SETFD/SETFL/SETOWN carry an int converted
to uintptr_t; GETLK/SETLK/SETLKW carry a borrowed flock pointer. Other commands
return EINVAL without reading a missing vararg. `Ioctl` remains inside this
adapter, never an untyped kernel dispatch. `FdToPath` transfers a NUL-terminated
allocation compatible with **mlibc::getAllocator().free**, not an arbitrary Rust
allocation. `ReadEntries` writes pinned mlibc dirent records with valid lengths.
Sysconf, credentials, hostname and network configuration must report actual
component/service state; zero is not a generic success value for direct-return
pid_t/uid_t/gid_t functions. Entropy fills the entire requested buffer securely
or returns an error; stack/path contracts also retain `native.h` requirements.

## Initial static TLS image and TCB

These layouts were extracted from target objects, not computed by a host ABI.
Consume the exported `aluminos_libc_tcb_layout_v1` descriptor and retain a version
check. Both use 8-byte TCB alignment, 1024 LocalKey entries of 16 bytes each,
and a two-pointer DTV for one fused static TLS module.

| Field | AArch64 | x86-64 |
| --- | ---: | ---: |
| sizeof(Tcb) | 144 | 152 |
| upstream TP_TCB_OFFSET | 16 | 0 |
| selfPointer / dtvSize / dtvPointers | 0 / 8 / 16 | 0 / 8 / 16 |
| tid / didExit | 24 / 28 | 24 / 28 |
| stackCanary / cancelBits | 32 / 40 | 40 / 48 |
| localKeys | 104 | 112 |
| stackSize / stackAddr / guardSize | 112 / 120 / 128 | 120 / 128 / 136 |
| cxaThreadExitHandlers | 136 | 144 |

AArch64 upstream accessor is patched to read **TPIDR_EL1** and computes
`TCB = TP + 16 - sizeof(Tcb)`; hence TP = TCB + 128 for this pin. The TCB ends
at TP+16. Static TLS data follows with padding required by the final PT_TLS
alignment: it is not universally TP+16. x86-64 uses FS base = TCB and FS:0
selfPointer; variant-II static TLS precedes TP. Allocate one correctly aligned
layout from the final ELF PT_TLS p_filesz/p_memsz/p_align and resolved TLS
relocations, copy .tdata and zero .tbss separately for each thread. DTV[1]
points to the real module data, not necessarily TP or the end of TCB.

The linked 64-byte-aligned fixture proves initialized TLS at TP+64 on ARM and
TP-64 on x86 for that fixture. Its ELF/assembly checks do not initialize registers
or execute code. Existing compiles select local-exec TLS; any future initial-exec
relocations must be resolved against the same static layout. Dynamic TLS, dlopen,
multiple independently loaded modules and a runtime TLS loader are not supplied.

Use `aluminos_libc_construct_tcb_v1` on fresh caller-owned aligned storage with
TCB bytes, 16 KiB keys, at least 16 bytes DTV storage, real TLS image and nonzero
secure canary. It placement-constructs the **upstream** Tcb/LocalKey objects,
including intrusive-list invariants; zeroing a guessed struct is insufficient.
It performs no allocation, TLS copy, TP installation or readiness publication.
Fill the initial thread's real positive tid, stack bounds and guard size using
the descriptor. Native architecture code must preserve TP across scheduling and
nested entry; interrupt code cannot run arbitrary libc on an incompatible TP.
No architecture code is added by this runtime milestone.

Before protected C++ frames or constructors, install TP and call
`aluminos_libc_publish_initial_tls_v1(expected_tcb, secure_nonzero_canary)` in a
single-threaded early-startup context. Invalid TP itself cannot be safely probed:
the caller must establish it first. The gate checks required TCB fields,
initializes upstream global __stack_chk_guard and TCB canary, then publishes
mlibc::tcb_available_flag. It rejects zero canary/repeated publication; it never
uses the upstream predictable fallback canary. It does not run constructors.
The seed must come from real secure entropy, not an invented boot constant.

Child entry sets TP through TcbSet, waits for the parent's TID publication using
the upstream futex protocol, calls Tcb::invokeThreadFunc and then upstream
thread_exit. Current packaging replaces upstream join's TCB-free FIXME with
the explicit joined-TCB handoff above. The native owner keeps the registry slot
visible while reclaiming backing and wakes the joiner after publishing removal.
Detached threads and failed construction still require component quiescence;
this handoff does not establish their reclamation or failure rollback.

## Constructors, shutdown and executable boundary

The parent image linker/startup must retain and delimit .preinit_array,
.init_array (sorted by priority) and .fini_array, and preserve TLS metadata.
Run constructors once after memory, synchronization, TP/canary, early logging
and native adapter readiness. Upstream libc startup priority is 50; stdio is
51; normal application constructors follow. The patched startup constructor
obtains vectors from Startup and retains upstream environment initialization,
which can allocate. Do not run it before heap/TLS readiness. __dso_handle is
linker-provided image identity, not a missing libc service. Upstream C++ guards,
atexit and stack-failure code now compile but still depend on this ordering and
real synchronization. No guard/canary/TLS runtime execution has been verified.

The current unit is one fused static component image with shared libc globals.
It is not independent per-component libc state, unload safety or recovery through
arbitrary C++ frames. The no-loader config enables secure environment filtering;
unused dlfcn wrappers still reference __dlapi_* and are not functional. Whole
archive nm also exposes unwinder dependencies and an ARM SME helper, outside
the selected closure. No trap/syscall instructions were found in the compiled
libc/builtins archives. Static link inspection is not a runtime safety proof.

The next executable step is a real parent entry and typed native backend behind
this personality adapter, then allocation/TLS/constructors and a small real AK
operation. Keep missing imports as link errors. No stub provider or ignored
undefined-symbol option is provided here.
