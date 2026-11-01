# ADR 0135: Explicit owned x86 KVM wall-clock pairing

Status: implementation boundary reviewed; runtime integration and guest
qualification pending. This accepts only the individually described ownership
and unsafe sites below. ADR0053's finite300/450-second policies remain unchanged.

## Contract and ownership

The explicit `kvm-pairing-v1` build selects only x86 single-CPU BrowserGpu with
shell-input and a separate authenticated launch contract. Other architectures,
SMP, local-desktop mixing, malformed values and run/test actions reject before
provisioning. The existing shared runtime adapters are unchanged and still
reject this new contract. Runtime qualification requires their later reviewed
wiring to actual sample records, not an environment flag bypass.

`Frames::allocate(1,1)` supplies an authentic zeroed contiguous Normal RW/NX RAM
lease. `Pages::range()` supplies GPA; `Pages::address()` supplies its permanent
HHDM view. These are projections of the same consumed allocation. No caller
numeric constructor or VA==GPA arithmetic is admitted. The source validates
8-byte alignment, >=64-byte extent and both address additions; only the first
64 bytes are used. The actual page remains owned until Source drop (the current
Services owner is retained forever). Synchronous hypercall return ends all host
writes, so failed construction can return the page and no late writer exists.

KVM vendor discovery plus Intel/AMD conduit selection precede allocation/use.
The source retains the fixed local APIC identity, invariant-TSC frequency and
conduit. Every read masks local IRQs, rejects a wrong CPU, and acquires an atomic
nonreentrant guard before touching RAM. Source has no Clone/Send/Sync contract;
its PhantomData and UnsafeCell prevent automatic cross-thread authority.
There is no Host/HostState pointer, allocator or callback in the hardware source.
No Host lock or mutable RAM reference is retained across the hypercall.

The actual64-byte repr(C) KVM pairing payload is poisoned before every call.
RAX9/RBXGPA/RCX0/RDX0/RSI0 implement the documented ABI. RBX is explicitly
saved/restored; no nomem/readonly/pure/preserves_flags claim is made. VMCall or
VMMCall is selected without writable code patching. Return errors yield no
payload. A volatile copy after synchronous success validates signed seconds,
0<=nsec<1e9, zero flags/reserved, conversion overflow and paired TSC inside the
before/after bracket. A bracket over1s or counter regression rejects. The UTC
return is the actual pairing sample, never extrapolated to receive time.

The Q35 explicit constructor owns the source and an initial real UTC/paired-TSC
anchor. Initial launch-stamp freshness remains <=300s; later reads require a new
sample within300s of the anchor plus actual paired counter elapsed, as ARM does.
The anchor supplies validation only. No failed read returns cached UTC, launch
stamp extrapolation, local-desktop exemption, RTC or MSR fallback.

## Proposed unsafe sites and evidence

`arch/x86_64/wall_clock.rs`:16 keywords/sites requested, individually:

- Two unsafe provider traits (RAM lifetime/extent/exclusion; mask/conduit/TSC).
- One unsafe invoke declaration plus its native unsafe implementation method
  and one forwarding unsafe call; only the owned checked GPA is passed.
- Four source operations: guarded owner metadata borrow, poison write,
  synchronous platform invocation, and completed volatile payload copy.
- One native Platform unsafe impl; CLI/RFLAGS mask, TSC read and STI restoration
  account for three assembly blocks with explicit guard lifetime.
- One unsafe hypercall entry and two conduit assembly blocks, explicitly
  preserving RBX/stack and allowing full compiler memory clobber.

`board/qemu-q35/network.rs`:one unsafe impl for the actual Frames Pages lease,
using only its authenticated address/range/size projections. No new unsafe
operation is added to KernelBackend, browser_guest, Host or existing time code.

`tests/x86-platform/clock_protocol.rs`:12 test-only sites: two inert provider
impls, invoke signature, three inert pointer operations, reentrant-test pointer
borrow and five System allocator forwarding/trap declarations/operations.
`fixtures/clock-evidence.rs`:five System allocator forwarding/trap sites.
These fixtures create no hardware Host/Frames authority. Existing clock-open
fixture's one ManuallyDrop Arc destruction remains under ADR0053 separately.

Mind tests execute real pure protocol/owner/cadence code and extracted wall
hook. They cover full layout, discovery, both drift boundaries, paired origin,
overflow/regression, wrong-home/mask/reentrancy, affine drop, partial/failed-call
poison, and zero allocations on read/error/logging. The actual hypercall body is
compiled with x86 kernel/no-red-zone flags and disassembled. Only an inert
instruction substitute executes on the host, checking argument registers,
result, host-written bytes and RBX preservation; removing save/restore fails.
No actual hypercall, page allocation under real guest mappings or new guest
UTC accuracy has yet been exercised.

## Evidence and qualification boundary

Owned mind tree: `AluminOS-platform-20261031-d4420fc8`, evidence under
`artifacts/platform/kvm-clock-checkpoint01/`; isolated source/type-test copy in
`target/kvm-clock-checkpoint-source01/`. Eight protocol/owner/cadence tests,
wall-hook success/two fatal controls, six host-window/selector tests,
three candidate and nine network tests pass (two existing live fixture tests
ignored). All21 existing board clock policy controls pass. Architecture policy
passes; the initial missing metadata output is retained.

Spark2 owned cross tree: `target/kvm-clock-checkpoint-source01/` successfully
checks the full kernel with real Pages adapter/new feature, pinned x86 SDK and
unchanged image15 native inputs/assets, -j2. This is cargo check only, not an
image or native archive build/promotion; log and exact source/command pins are
under `artifacts/x86-context/kvm-clock-checkpoint01/`.

The bounded reliable evidence hook runs after source guards end, uses only
integer formatting and the proven foreground console exclusion, and fatally
rejects console reentry/write failure. It never calls wall/libc/Host from a
console holder. Initial, periodic and first actual450s-crossing records include
UTC, paired/received TSC ns, origin and source/status. Actual UTC is returned
unchanged even when cadence suppresses a diagnostic record.

The pure host validator requires those actual successful records, initial UTC
admission, later >=450s boundary, bounded per-record host realtime brackets and global monotonic continuity, leaf+CA
validity and exact single-CPU KVM argv/bundle proof. Legacy ClockWindow remains
exact. No shared QMP/workspace edits are included. Before image16 or a guest,
review this boundary and the separate adapter/host-window integration hunks;
then freeze exact image15 plus approved clock delta and review all image pins.

Coordinator review independently executed the eight protocol tests, inert ABI
and extracted evidence-hook controls, six fresh-window tests, candidate/network
tests, seven board-clock tests and source policy against commit `a41d0a53` on
mind. Evidence is retained in
`AluminOS-clock-parent-review-20261101/target/clock-parent01/`.
The actual hypercall and long-running guest remain unqualified.
