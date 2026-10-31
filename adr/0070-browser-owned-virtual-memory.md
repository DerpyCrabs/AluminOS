# ADR 0070: finite browser owned virtual memory

Status: implemented; Spark host/ABI/x86 object evidence, **not browser activation,
execution, or hardware fault evidence**. Native owner remains ADR0067. The parent
owns final link, authentic stack admission and guest integration.

The 2026-10-31 metadata update preserves the pre-heap boot manifest and table
storage, then explicitly promotes live mapping intentions and vacant-VA metadata
after the authentic heap is initialized. Runtime metadata grows with available
memory; the old manifest/profile and 128-hole quotas no longer apply. Intention
slots are admitted before descriptor publication, so committing a prepared
mapping cannot allocate. Alias checks, exact mapping identities, hardware table
capacity, bounded publication journals, existing large-allocation chunking and
failed-owner quarantine remain unchanged. `cargo test -p aluminos-memory` checks
8,194 simultaneous intentions with both encoders, dynamic lookup, rejected
transactions without descriptor mutation, and fragmented VA reuse. Earlier
finite limits and guest evidence below describe the original implementation.

## Preserved boundary and authority

The pre-VM capabilities archive remains immutable at
`personality/libc/runtime/evidence/capabilities-frozen-0068/` (archive SHA256
`ae2e8901be96b63843e5c3fc4319e8a9830bd082f78fb2606409b6c622ff64d7`). The separately
reviewable initial-cwd correction is `tests/personality-backend/evidence/cwd-fix-0068/`.
Neither is rewritten as VM evidence.

NativeServices adds affine `Mapping: MappingLease` and `map_zeroed`, `map_file`,
`protect_mapping`, `release_mapping`. Native enums are `MappingAccess::{ReadOnly,
ReadWrite}` and `FileView::{Private, Immutable}`. The owner only reveals address,
size and access; no numeric address manufactures authority. C flags, fds, errno,
length rounding and the private owner ledger stay in runtime/src/vm.rs. No native
syscall/POSIX interface, kernel/arch policy edit or new native mapping mechanism.

The real Backend consumes Frames::Pages through Host::map_owned(Layout::Plain),
protects through Host::protect_owned, and obtains Pages back only after successful
Host::unmap_owned. All allocation/population/drop paths mask IRQs. File copying
finishes before Pages transfer; no HHDM slice/pointer is retained or used afterward.
The HHDM still physically exists; this is API ownership, not physical isolation.
Native views are NX, at [4 TiB,5 TiB), with a 7168-page per-allocation ceiling and
further native manifest/arena limits. Native VA reservations are monotonic; physical
frames may be released after verified unmap, but VA recycling is not promised.

## Additive activation and actual malloc route

Existing runtime Config and backend constructor/Hooks field signatures do not
change. Before publication, parent may call:

```rust
unsafe {
    backend.configure_vm(VmAdmission {
        current_stack: authentic_stack_admission,
        anonymous: true,
    })?;
}
```

Without this opt-in, existing Cxx AnonAllocate/AnonFree remain Frames/HHDM leases;
VM operations return unsupported. `anonymous: false` enables VM only. `true`
selects genuine low-VA owned RW views for future AnonAllocate leases, using the
existing exact-size memory ledger. NativePages retains the correct backing variant;
its Drop checks admission, consumes the real owner, verifies unmap through Host,
and only then drops returned Pages. Dropping runtime ledgers never frees live C
pointers. Allocation failure is not silently replaced with HHDM memory.

Admission callback authenticates owning context and a retained >=1 MiB usable
stack with sufficient remaining mapping-call allowance (native mapping frame is
approximately 193 KiB plus callers/inspectors). Every owned operation, including
AnonFree destruction, rechecks it. Parent may adapt the thread backend's authentic
`current_stack()` (hardware FS + real scheduler task + retained owner registry).
Before initial task/FS publication the bootstrap stack must be independently
qualified by its real retained owner. Missing registry/FS never means success.

Bounded nested Host IRQ masking in the callback is allowed: admission is always
called **outside Host::with**, though an outer IRQ token can be held. The token is
not a Host borrow. All callback Host/registry borrows and nested masks finish
before return. No scheduling, allocator/foreign callback or adapter reentry. No
borrow, runtime lock or mask survives compare_park/yield/exit.

Inspected pinned LibGC BlockAllocator uses posix_memalign; mlibc's normal slab
policy reaches AnonAllocate. The native AnonymousBuffer patch uses aligned_alloc
and reaches that same policy. WeakBlock uses private anonymous RW mmap. Thus
mmap exports alone cannot move normal GC allocations low. Low views avoid the
address concern without asserting that all canonical high x86 pointers are
unrepresentable: pinned x86 JS boxing sign-extends bit47 (ADR0020/browser README).
No full GC execution or 57-bit address support is claimed.

## Supported finite semantics

* VmMap: anonymous private zeroed RO/RW, private file copy RO/RW, and immutable
  file snapshot RO for MAP_SHARED. An ordinary hint is advisory and ignored.
* Files must be authentic readable regular-file capabilities. Immutable means
  the underlying object grants no writes to any capability and the private store
  has no chmod, remove, replacement or rename API; read-only fd alone is inadequate.
  Imported immutable resources satisfy this. A shared snapshot cannot upgrade RW.
  No writable shared memory/file mapping, shared mutation, writeback or IPC claim.
* File reads honor offset, loop over actual partial reads, and zero the final EOF
  page tail. The whole page-backed file portion is copied even if requested length
  stops earlier in that page. Ranges covering a page wholly beyond EOF reject:
  no fabricated SIGBUS behavior. Unexpected short EOF/error before publication
  disposes only unpublished Pages and leaves the C result pointer untouched.
* VmProtect/VmUnmap require exact base and exact page-rounded allocation length.
  Original unrounded length is accepted when it denotes that same whole page range.
  Interior/partial/unowned ranges fail, never report partial success. Protect always
  invokes the native operation, including an unchanged permitted access mode.
* PROT_NONE, executable/write-only access, fixed placement, all extra mmap flags,
  shared anonymous and writable shared file views reject. No guard-reservation
  emulation or split allocation. PROT/flag errors do not mutate the owner or outputs.
* Mapping table has M entries independently of the M-entry AnonAllocate ledger.
  FutexWait pins either ledger before parking and unpins after return, with no
  borrow/mask held while suspended. Whole protect/unmap reject a pinned view.
  Other foreign pointers, stacks, TLS and suspended task references remain the
  caller's explicit quiescence obligation; this is not a general pointer tracker.

Fontconfig fccache.c requests MAP_SHARED RO and falls back to malloc/read when
mapping fails. LibCore::MappedFile ReadOnly and System's copy operation also request
MAP_SHARED RO; the immutable resource grant handles them without knowingly forcing
startup failure. MappedFile ReadWrite requests MAP_PRIVATE and is supported. The
inspected LibGC/LibJS/LibCore paths use whole release. The inspected pinned mlibc
build has MLIBC_DEBUG_ALLOCATOR=0; its PROT_NONE/MAP_FIXED debug allocator is inactive.
A future enabled debug allocator, partial mapping user or VM/executable subsystem
is a real integration blocker, not something this adapter claims to support.

## Failure, quarantine and C safety

Predictable argument, descriptor, admission, file and Frames errors return honest
positive errno with C outputs untouched. Runtime quarantines an owner after a
backend protection error; release consumes ownership even on failure. Generic
backends must not allow a failed owner to be reused or free still-mapped pages.
The actual Host poisons on native owner failure. Backend therefore invokes the
actual nonpanicking fatal callback immediately after map/protect/unmap failure,
before any outer mask destructor can reenter poisoned Host::with. Fatal must be
terminal and usable without Host, scheduling or unwinding; masks and owners may
remain intentionally retained. A malformed native view is an invariant fatal.

Ordinary extern C boundaries prevent unwinding across C; backend/callback contract
is nonpanicking. The kernel remains panic=unwind for its existing recovery model.
No whole-image abort policy, fake success or resource reclamation through live C
pointers is introduced.

## Evidence and limits

`tests/personality-backend/evidence/vm-0070/` records five mutation-red checks then
14 passing host tests, plus the original runtime's 15 passing host tests. The pin
mutation deliberately triggers an assertion inside a non-unwinding C call and
aborts the test process; this is a failing mutation, not hardware fault testing.
Other regressions cover whole ranges, partial file population/zero tail, immutable
upgrade denial and quarantine. Actual export calls use real FileStore helpers with
a private host memory model; host RO/protect operations are ownership-state tests,
not hardware permissions evidence.

Spark2 x86 actual Backend/Host/Frames/Scheduler object contains 85 C exports and an
additional Rust fixture retaining genuine configure_vm/owned allocator paths. No
fake admission callback is supplied or executed. ABI evidence under
`personality/libc/runtime/evidence/vm-0070-abi/` checks all 85 signatures and pinned
x86 flags/layouts. Commands use at most eight jobs, native host tests and x86 only;
no local builds/tests, VM or ARM-target run.

The five remaining measured imports are AllocateTcb, Clone, Exit,
GetCurrentStackInfo and PrepareStack, delegated separately; TcbSet also remains
outside the measured retained closure. This milestone does not implement them.
Unsafe token counts use the existing comment/literal-masking source scanner:
backend 14, vm.rs 4, native.rs 4, exports.rs 217; full per-file counts and hashes
are retained. Parent owns any policy changes. The parent's earlier owned-VM guest
is separate evidence; this adapter does not claim browser execution or protection
fault probes.
