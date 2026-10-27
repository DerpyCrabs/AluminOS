# 0060: Native capabilities behind the initial C++ personality

Date: 2026-10-26

Status: implemented; Spark3 host helper tests and production x86 compilation.
Actual C++ image activation and guest execution remain parent integration work.

## Decision

`kernel/src/personality_backend.rs` implements every method of
`aluminos_libc_native_runtime::native::NativeServices`, including the frozen IRQ
mask GAT, authentic-context callback and directory-capability metadata hook.
It owns native resources; it does not implement descriptors, errno, POSIX flag
interpretation, credentials, C stat layouts or C exports. The personality owns
that translation. No existing parent source is edited by this component.

The unsafe constructor consumes `AssignedComponentId` and requires permanent
references to the authentic `BootstrapHost`, `Frames`, and
`Scheduler<'static, ClockIrq<'static>>`. The parent may leak its owned, pinned
scheduler after setup. There is no saved ephemeral `&dyn Thread`, lifetime cast,
raw physical-address constructor, mock platform or constant task-ID fallback.

`Hooks` retains safe function pointers for an authentic CPU/interrupt-context
check, hardware entropy, qualified wall time, console output, diagnostics and
fatal termination. Their native implementation and ownership are constructor
obligations, not claimed by passing arbitrary functions. The context query must
reject wrong CPUs, hardware IRQs, deferred SCI callbacks and Host reentry without
panicking or borrowing Host's private busy state. It has no always-true default.
The parent owns the console; no UART is acquired here. Output consumes the whole
buffer or terminates; it cannot silently turn a console failure into success.
Callbacks never call libc/C++, schedule, unwind or reenter this component.

The sole-CPU restriction is substantive: neither backend nor resource owners
implement Send/Sync. Published backend/runtime lifetime is immortal. Non-scheduling
calls and heap/Frames mutation use actual Host mask/restore. Resource Drop masks
its own release, including Rc/store destruction and allocator metadata. Allocation
failure follows the kernel's terminating allocator policy; recovery by unwinding
through native or foreign frames is prohibited.

## Pages and files

`NativePages` owns real zeroed `Pages`. A short initial slice establishes its
stable base pointer; no slice is retained or reconstructed while C owns bytes.
The lease cannot clone and Drop releases it under IRQ exclusion. No address is
invented and no ephemeral stack slice becomes a C allocation.

A private `FileStore` contains `RamFilesystem` and bounded object metadata. Calls
use the backend-neutral `Filesystem` trait. `OwnedFile` retains the same private
store via an owned Rc, plus a private object index and granted access. The store
has **no external mutation, unlink, rename or replacement API**. Consequently a
path continues to designate its original object for this initial API. This does
not assert that path identity would survive a future unlink/recreate operation:
such an API requires a native inode/retained-node design before being added.
There are at most 128 objects including root, with a constructor-specified
maximum file length. Reads, zero-filled extension, writes, atomic append, truncate,
metadata and capability-relative lookup operate on actual stored contents.

`PermissionPolicy` explicitly supplies root grants, maximum creation grants and
permission to create. Each file records its granted permissions and authentic
creation/access/modification/change times from the supplied qualified wall clock.
Construction fails if that clock cannot provide a valid timestamp; there is no
synthetic epoch fallback. Canonical absolute UTF-8 paths are bounded to 4096 bytes;
empty/dot/dot-dot/NUL/repeated-slash paths are rejected. There are no symlinks, so
follow/no-follow have the same actual resolution. This initial API creates files
under root; it exposes no directory-creation operation. Relative metadata resolves
inside the same masked private-store borrow and cannot race unlink or replacement.

Native metadata `storage = 0` means **no physical block-device storage allocated**:
this volatile filesystem consumes heap RAM, not invented disk sectors. Object IDs
are private to this store. uid/gid, device numbering, native-grant-to-mode mapping,
block size and any logical `ceil(length/512)` statistic are personality activation
policy. Logical-length accounting must not be described as physical disk use.

`empty_input()` produces an owned finite zero-byte startup stream: a read really
reaches EOF. `diagnostic_sink()` produces an owned output capability routing bytes
to the retained console callback. Both are diagnostic-kind streams, not terminals
or seekable regular files. The personality rejects Seek based on that kind;
stream writes use its cursor only for returned accounting, never to reposition
console output. Streams have no filesystem pathname. Startup can adopt these
owned capabilities as `[Option<(OwnedFile, Access)>; 3]`.

Entropy fills temporary native Rust storage under the IRQ mask, invokes the
parent's actual x86 RDRAND service, and copies only after success. Partial entropy
failure leaves the caller's output unchanged. The monotonic clock uses
`BootstrapHost::now_ns()` directly; wall time uses the qualified callback.

## Tasks and waits

`register_task` requires an actual live Scheduler `ThreadId`, converts it with
checked positive pid_t-range validation, and stores its supplied name in a bounded
64-entry registry. It must be called after successful `spawn_prepared` and before
`run`. `prepare_thread` can assign the actual ID before TLS construction; failed
spawn must not leave a backend registration. The parent separately registers the
authentic TCB in the personality. `task_id` looks up `Scheduler::current_id` and
fatally rejects an unregistered context. Names resolve registered actual IDs;
there is no guessed main-thread ID. Removal is unsafe and permitted only after
off-stack join and TCB deregistration.

Each of 64 futex registry slots maps one address to an owned Scheduler WaitToken.
Wait calls count as users until they **return**, not merely until wake marks them
runnable. An owned Rc pins the token across the switch; all RefCell borrows and
backend IRQ guards have ended before `Scheduler::wait`. The production Scheduler
performs acquire comparison and publication of Waiting under its own transferred
mask. IRQ callbacks cannot enter this backend, and cooperative execution cannot
switch between registry lookup and scheduler entry. Wake uses release ordering
and Scheduler's real one/all selection. Registry entries are reclaimed only after
the last waiter returns, preventing reuse while a woken-but-not-resumed waiter
still exists. The caller must keep the AtomicI32 mapping pinned until every wait
and wake call ends. The personality cannot free a mapping with live waiters.

Timeouts become checked absolute Host monotonic deadlines. Compare mismatch and
actual timeout remain distinct errors. No simulated interruption is fabricated;
this scheduler has no cancellation/interruption facility. The parent dispatch
loop drives `Scheduler::run`, clock expiry and `BootstrapHost::dispatch`.

`exit_task` permits only a registered task explicitly marked as `Task::foreign`.
The upstream caller must already have run TLS/foreign cleanup and released all
owned Rust stack resources and borrows. The backend releases its registry borrow
and mask before the unsafe scheduler exit. Scheduler owns the foreign context,
stack and TLS and later drops them off-stack at join. Ordinary Rust closure tasks
must return their Exit value, never use this operation.

## Verification and limits

`tests/personality-backend/verify-spark.py` runs only in an isolated Spark2/3 copy,
with at most eight jobs. Seven host tests exercise the actual private filesystem,
permission checks, relative metadata, stable identities, append and sparse data,
error output preservation, entropy staging, token lifetime and bounded capacity.
A mutation that removes registration at the first returning waiter fails an
assertion, then the restored source passes. No test-only Host/Frames authority is
compiled into production.

The isolated x86 fixture adds module/dependency wiring only to its disposable
copy. It compiles real BootstrapHost/Frames/ClockIrq/Scheduler and the backend,
instantiates the adapter author's `export_runtime!` with that real backend, and
checks an emitted x86 object with llvm-nm for exactly the 24 expected C symbols.
The early-fatal fixture calls the real native component fatal function. It does
not construct fake physical resources or execute the fixture. Retained logs,
fixture text, command records and source hashes live under the test evidence
folder. Initial fixture workspace exclusion and object-output path issues were
verification recipe issues, corrected without altering parent source.

This evidence does not prove a strict actual C++ link, correct parent context
hook, installed TLS, runtime startup, dynamic futex switching or guest execution.
Those remain the parent-owned integration and acceptance boundary. No local
build/test, VM, guest run or delegated agent was used for this backend work.

## Addendum: pre-publication browser resource import (2026-10-27)

The existing Backend and NativeServices APIs remain intact. The additive API is
`ResourceFile<'a> { path: &'a [u8], data: &'a [u8] }` and safe
`Backend::install_resources(&mut self, &[ResourceFile<'_>]) -> native::Result<()>`.
This is trusted bootstrap population before static publication, stdio adoption
or file capability creation. Borrowed inputs are copied into owned RAM; no input
reference remains in the filesystem. Parent code authenticates and decodes its
bundle. There is no kernel tar/JSON parser or native POSIX dispatch.

The actual Rc unique-owner check rejects live file or stream capabilities with
Busy. The store must contain only its initial root and must not have successfully
imported before; an empty successful import also consumes this one-shot state.
An unsuccessful import leaves that state retryable. Exclusive mutable Backend
access prevents safe calls after its immutable static publication. No identity
replacement is allowed while a published capability exists.

The whole batch is planned before filesystem creation: canonical UTF-8 absolute
paths, bounded lengths, duplicate file paths, file/directory prefix conflicts in
either input order, per-file size, checked aggregate byte arithmetic, and object
capacity including distinct synthesized ancestor directories. Root cannot be a
file. A separate fresh FileStore is populated in ancestor-first order through
RamFilesystem's real create/write methods and installed only on complete success.
Failure drops the candidate and leaves the original tree and root metadata intact.
All planning/copying, failed candidate drops and replacement destruction remain
inside the real IRQ mask. Normal terminating allocator-failure policy still
applies; no recoverable OOM guarantee is invented for infallible map allocations.

Imported files grant read only; synthesized directories grant read and search,
never write. Their timestamps come from the supplied authentic clock. Bootstrap
population does not rely on application create/write grants, so a read-only root
policy is supported. Root's original grants and metadata are preserved. Normal
open/create checks are retained, file writes also enforce native metadata grants,
and traversal checks every existing directory ancestor. A constructor-authorized
ordinary root creation still works; application creation inside imported readonly
directories, writable opens, truncation and writes to imported files fail. A root
without search permission stays non-searchable: import does not override it.

The locked browser manifest measures 77 files, 16 directories including root,
93 total objects, 6,562,808 payload bytes and a largest file of 1,997,612 bytes.
The existing 128-object limit is unchanged. Parent must supply a constructor
max_file_len of at least that largest-file size and sufficient real heap RAM.
The measurement includes `/licenses` as well as `/res`. This task verifies the
manifest's layout and import mechanics, not authenticity/readback of the real
font bundle; that remains the parent's bundle loader and activation work.

Spark3 evidence under tests/personality-backend records missing-API red first,
then assertion-failing writable-resource, missing-copy, capacity and premature
mutation regressions. Eleven restored-source host tests pass, covering owned
readback after source mutation, directory-relative metadata, duplicate and prefix
conflicts, traversal, immutable imported files, pristine/unique ownership gates,
size/capacity rejection and unchanged-tree retry after failure. The production
x86 fixture calls the additive API with authentic Backend parameter types and
still passes object compilation and exact 24-symbol checking. Resource API/source
hashes and the manifest measurement are retained separately. No VM, local test,
ARM build or delegated agent was used.

## Directory capabilities for browser libc (ADR 0068)

Preserve ResourceFile/install_resources and the completed import baseline
10507b22d720f40d466bb66ea8ba1756dd06d0c5bf1be3c2424f117375e0790f. Add typed
relative_open and owned DirectorySnapshot: copied native names/object IDs/kinds
from actual RamFilesystem listing, including genuine dot/parent identities. Drop
of snapshot Vec/String storage is IRQ-masked. The personality alone owns cursors
and C dirent encoding. Lookup resolves . and .. component by component with real
search/type checks; import validation remains strictly canonical. No removal,
rename or replacement authority is introduced; stable object indices and read-only
import grants remain valid for all live file/directory/cwd capabilities.

The actual C-export host test uses the production FileStore helpers under a private
host-only model. Four red browser regressions precede 13 passing tests, including
all prior import/permission/token tests. The existing isolated x86 fixture now
instantiates 82 libc symbols using real Host/Frames/Scheduler/Backend; no fake
hardware authority is constructed. Exact pending VM/thread/Exit imports and hashes
are recorded separately in browser evidence. Parent still owns final browser
linking, authentic BrowserConfig values and activation.
